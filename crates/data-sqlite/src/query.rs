//! A query of the user's own against a SQLite file of theirs, which is only ever read: the file is
//! opened read-only, and the statement may do nothing but read.

use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde_json::{Number, Value};
use std::path::Path;
use std::time::Duration;

#[derive(Debug)]
pub enum QueryError {
    /// The file could not be opened, or is not a database.
    Open(String),
    /// What the database says of the query.
    Query(String),
    /// The query does more than read.
    NotReadOnly,
    /// `keep` said to stop.
    Stopped,
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(error) | Self::Query(error) => formatter.write_str(error),
            Self::NotReadOnly => formatter.write_str("the query may only read"),
            Self::Stopped => formatter.write_str("the query was stopped"),
        }
    }
}

impl std::error::Error for QueryError {}

/// How many steps of the database pass between two looks at whether to go on.
const STEPS: i32 = 10_000;
/// Matches `local_charts_data::decode::MAX_LINE_BYTES`: no row longer than this can be ingested.
const MAX_VALUE_BYTES: usize = 1 << 20;
/// Allows reading rows containing larger BLOBs (returned as `"(binary)"`) while bounding SQLite's
/// own allocations to the same 64 MiB ceiling as `service::custom::database::MAX_BYTES`.
const MAX_SQLITE_LENGTH: i32 = 64 << 20;

fn only_reading(context: AuthContext<'_>) -> Authorization {
    match context.action {
        AuthAction::Select
        | AuthAction::Read { .. }
        | AuthAction::Function { .. }
        | AuthAction::Recursive => Authorization::Allow,
        _ => Authorization::Deny,
    }
}

fn value(value: ValueRef<'_>) -> Result<Value, QueryError> {
    Ok(match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => number.into(),
        // JSON has no infinity: the text says what it was, and is refused as a number.
        ValueRef::Real(number) => {
            Number::from_f64(number).map_or_else(|| number.to_string().into(), Value::Number)
        }
        ValueRef::Text(text) => {
            if text.len() > MAX_VALUE_BYTES {
                return Err(QueryError::Query("a value is too large".to_owned()));
            }
            String::from_utf8_lossy(text).into_owned().into()
        }
        ValueRef::Blob(_) => "(binary)".into(),
    })
}

fn bound(value: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as Sql;
    match value {
        Value::Number(number) => number
            .as_i64()
            .map_or_else(|| Sql::Real(number.as_f64().unwrap_or(0.0)), Sql::Integer),
        Value::String(text) => Sql::Text(text.clone()),
        Value::Bool(truth) => Sql::Integer(i64::from(*truth)),
        _ => Sql::Null,
    }
}

/// Runs `sql` with `values` for its `?N`. `row` takes the column names and one row's values at a
/// time and says whether to go on; `keep` is asked now and then while the database works, and
/// ends the query by saying no.
pub fn query(
    path: &Path,
    sql: &str,
    values: &[Value],
    mut keep: impl FnMut() -> bool + Send + 'static,
    mut row: impl FnMut(&[String], Vec<Value>) -> bool,
) -> Result<Vec<String>, QueryError> {
    // Not a URI: a path cannot ask to be opened any other way.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    // SQLite ends some of these with the file's whole path, and they reach logs and MCP clients.
    let open = |error: rusqlite::Error| {
        let whole = path.to_string_lossy();
        let name = path.file_name().map(|name| name.to_string_lossy());
        QueryError::Open(
            error
                .to_string()
                .replace(&*whole, &name.unwrap_or_default()),
        )
    };
    let mut connection = Connection::open_with_flags(path, flags).map_err(open)?;
    connection
        .set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_SQLITE_LENGTH)
        .map_err(open)?;
    connection
        .set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(open)?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(open)?;
    connection
        .progress_handler(STEPS, Some(move || !keep()))
        .map_err(open)?;
    // Without it the query is not run at all.
    connection.authorizer(Some(only_reading)).map_err(open)?;
    let said = |error: rusqlite::Error| match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::OperationInterrupted) => QueryError::Stopped,
        Some(rusqlite::ErrorCode::AuthorizationForStatementDenied) => QueryError::NotReadOnly,
        Some(rusqlite::ErrorCode::NotADatabase) => QueryError::Open(error.to_string()),
        _ => QueryError::Query(error.to_string()),
    };
    let mut statement = connection.prepare(sql).map_err(said)?;
    let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let mut rows = statement
        .query(params_from_iter(values.iter().map(bound)))
        .map_err(said)?;
    while let Some(found) = rows.next().map_err(said)? {
        let mut values = Vec::with_capacity(columns.len());
        for index in 0..columns.len() {
            let raw = found.get_ref(index).map_err(said)?;
            values.push(value(raw)?);
        }
        if !row(&columns, values) {
            break;
        }
    }
    Ok(columns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn database(name: &str) -> Scratch {
        let path = std::env::temp_dir().join(format!(
            "degenview-query-{name}-{:?}.db",
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE t (at INTEGER, price REAL, note TEXT, raw BLOB);
                 INSERT INTO t VALUES (1, 1.5, 'a', x'00'), (2, NULL, NULL, NULL);",
            )
            .unwrap();
        Scratch(path)
    }

    fn rows(path: &Path, sql: &str, values: &[Value]) -> Result<Vec<Vec<Value>>, QueryError> {
        let mut rows = Vec::new();
        query(
            path,
            sql,
            values,
            || true,
            |_, row| {
                rows.push(row);
                true
            },
        )?;
        Ok(rows)
    }

    #[test]
    fn rows_come_with_their_names_and_values_are_bound() {
        let file = database("read");
        let mut names = Vec::new();
        let columns = query(
            &file.0,
            "SELECT at, price, raw FROM t WHERE at > ?1",
            &[json!(0)],
            || true,
            |columns, row| {
                names = columns.to_vec();
                assert_eq!(row, [json!(1), json!(1.5), json!("(binary)")]);
                false
            },
        )
        .unwrap();
        assert_eq!(columns, ["at", "price", "raw"]);
        assert_eq!(names, columns);
    }

    #[test]
    fn nothing_but_reading_is_done() {
        let file = database("write");
        for sql in [
            "DELETE FROM t",
            "UPDATE t SET at = 0",
            "CREATE TABLE u (x)",
            "ATTACH DATABASE ':memory:' AS other",
            "PRAGMA journal_mode = DELETE",
        ] {
            assert!(
                matches!(rows(&file.0, sql, &[]), Err(QueryError::NotReadOnly)),
                "{sql}"
            );
        }
        assert_eq!(
            rows(&file.0, "SELECT count(*) FROM t", &[]).unwrap()[0],
            [2]
        );
    }

    #[test]
    fn a_query_that_runs_too_long_is_stopped_and_a_wrong_file_is_said() {
        let file = database("long");
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
                       SELECT count(*) FROM n";
        let stopped = query(&file.0, endless, &[], || false, |_, _| true);
        assert!(matches!(stopped, Err(QueryError::Stopped)), "{stopped:?}");
        let missing = query(
            Path::new("/nowhere/at/all.db"),
            "SELECT 1",
            &[],
            || true,
            |_, _| true,
        );
        // Which file, but not where it is: this reaches logs and MCP clients.
        match missing {
            Err(QueryError::Open(said)) => assert!(!said.contains("/nowhere"), "{said}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            rows(&file.0, "SELECT nothing FROM t", &[]),
            Err(QueryError::Query(_))
        ));
    }

    #[test]
    fn oversized_values_from_scalar_functions_are_refused() {
        let file = database("limit");
        for sql in [
            "SELECT printf('%5000000c', 'a')",
            "SELECT hex(zeroblob(5000000))",
            "SELECT printf('%70000000c', 'a')",
        ] {
            let result = rows(&file.0, sql, &[]);
            assert!(
                matches!(result, Err(QueryError::Query(_))),
                "{sql}: {result:?}"
            );
        }
    }

    #[test]
    fn rows_with_large_blobs_still_return_binary_placeholder() {
        let file = database("blob");
        let connection = Connection::open(&file.0).unwrap();
        connection
            .execute_batch("CREATE TABLE blobs (t INTEGER, p REAL, raw BLOB)")
            .unwrap();
        connection
            .execute(
                "INSERT INTO blobs VALUES (1, 2.5, ?1)",
                [vec![0xABu8; 2 << 20]],
            )
            .unwrap();
        let result = rows(&file.0, "SELECT t, p, raw FROM blobs", &[]).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0][2], Value::String("(binary)".to_owned()));
    }
}
