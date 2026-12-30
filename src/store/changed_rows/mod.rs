//! Writing what changed: every write of a document table goes through here and touches only the
//! rows it changes.
//!
//! A write must still refuse a table holding a row this build cannot read, whichever row it was
//! about. Decoding every row to find out is what made saving one layout cost as much as the whole
//! library, so for the tables with large rows ([`COUNTED`]) a [`Store`] remembers that it has
//! decoded them. The database counts the changes to those tables itself, whoever makes them; while
//! the count is the one this store left, the rows are the ones it wrote, in the order `0..n`, and
//! only those it has written since it last looked are decoded. After anyone else's change (iCloud
//! Sync, another process, raw SQL) and after a transaction that was undone, the next write reads
//! and validates the whole table again. Only the edited row and actual repairs are re-encoded.

use super::{Document, Kept, Records, Store, Writer, chart, undecodable};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::TypeId;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The tables whose changes the database counts: their rows hold whole charts.
const COUNTED: [&str; 4] = [
    "saved_view",
    "tab",
    crate::model::panel::record::LAYOUTS,
    crate::model::panel::record::TEMPLATES,
];

/// A table this store wrote and nobody has changed since.
struct Known {
    /// What its rows were decoded as.
    model: TypeId,
    /// The table's count of changes as this store left it.
    revision: i64,
    /// The rows written since they were last decoded. What was encoded need not decode (a number
    /// that is not finite does not).
    unread: HashSet<String>,
}

/// The tables this store knows, by name.
#[derive(Default)]
pub(super) struct KnownTables(RefCell<HashMap<String, Known>>);

impl KnownTables {
    /// A transaction was undone, and with it perhaps the writes this was learned from: the count
    /// may reach the same number again with other rows.
    pub(super) fn forget(&self) {
        self.0.borrow_mut().clear();
    }
}

/// A document as it is stored: its id, its place and its text.
type Row = (String, i64, String);

fn decoded<T: DeserializeOwned>(payload: &str, kept: Option<&Kept>) -> rusqlite::Result<T> {
    if let Some(kept) = kept {
        let mut row = serde_json::from_str(payload).map_err(undecodable)?;
        super::restore_kept(kept, std::slice::from_mut(&mut row));
        serde_json::from_value(row).map_err(undecodable)
    } else {
        serde_json::from_str(payload).map_err(undecodable)
    }
}

/// A single-document edit must never route an upsert to another document.
fn check_key(key: &str, embedded: &str) -> rusqlite::Result<()> {
    if key != embedded {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "document {key} has a different payload id"
        )));
    }
    Ok(())
}

fn encoded<T: Serialize + Document>(item: &T, position: i64) -> rusqlite::Result<Row> {
    let payload = serde_json::to_string(item)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    Ok((item.document_id(), position, payload))
}

fn all_encoded<T: Serialize + Document>(items: &[T]) -> rusqlite::Result<Vec<Row>> {
    (0..)
        .zip(items)
        .map(|(at, item)| encoded(item, at))
        .collect()
}

/// Script maps can encode in a different order on each save. Compare the
/// original stored value, before restoring missing fields, so an actual
/// repair still reaches disk. Received documents keep their sender's bytes.
fn same_payload(table: &str, writer: Writer, old: &str, new: &str) -> rusqlite::Result<bool> {
    if old == new {
        return Ok(true);
    }
    if writer != Writer::App || !chart::kept_timeframes::keeps(table) {
        return Ok(false);
    }
    let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).map_err(undecodable);
    Ok(json(old)? == json(new)?)
}

struct Written<'a> {
    row: &'a Row,
    is_new: bool,
}

/// What one write does to a table.
#[derive(Default)]
struct Changes<'a> {
    removed: Vec<String>,
    /// Rows that only change places.
    moved: Vec<(String, i64)>,
    written: Vec<Written<'a>>,
}

impl Store {
    pub(super) fn create_document_revisions(&self) -> rusqlite::Result<()> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS document_revision (
                name TEXT PRIMARY KEY,
                n INTEGER NOT NULL
            );",
        )?;
        for table in COUNTED {
            self.connection.execute(
                "INSERT OR IGNORE INTO document_revision (name, n) VALUES (?1, 0)",
                [table],
            )?;
            for event in ["INSERT", "UPDATE", "DELETE"] {
                self.connection.execute_batch(&format!(
                    "CREATE TRIGGER IF NOT EXISTS {table}_counted_{event} AFTER {event} ON {table}
                     BEGIN UPDATE document_revision SET n = n + 1 WHERE name = '{table}'; END;"
                ))?;
            }
        }
        Ok(())
    }

    /// The count of changes to `table`: `None` for one that is not counted.
    fn document_revision(&self, table: &str) -> rusqlite::Result<Option<i64>> {
        if !COUNTED.contains(&table) {
            return Ok(None);
        }
        self.connection
            .prepare_cached("SELECT n FROM document_revision WHERE name = ?1")?
            .query_row([table], |row| row.get(0))
            .optional()
    }

    /// The rows still to be decoded before `table` may be written, when the others are known to
    /// be readable as `T`. `None` when nothing is known of the table.
    fn unread_rows<T: 'static>(&self, table: &str) -> rusqlite::Result<Option<HashSet<String>>> {
        let revision = self.document_revision(table)?;
        let known = self.known_tables.0.borrow();
        Ok(known
            .get(table)
            .filter(|known| known.model == TypeId::of::<T>() && Some(known.revision) == revision)
            .map(|known| known.unread.clone()))
    }

    fn remember<T: 'static>(&self, table: &str, unread: HashSet<String>) -> rusqlite::Result<()> {
        if let Some(revision) = self.document_revision(table)? {
            let known = Known {
                model: TypeId::of::<T>(),
                revision,
                unread,
            };
            self.known_tables
                .0
                .borrow_mut()
                .insert(table.to_owned(), known);
        }
        Ok(())
    }

    /// The place, text and content of row `id`. A row that no longer decodes fails the read.
    fn stored_document<T: DeserializeOwned + Document>(
        &self,
        table: &str,
        id: &str,
        kept: Option<&Kept>,
    ) -> rusqlite::Result<Option<(i64, String, T)>> {
        self.connection
            .prepare_cached(&format!(
                "SELECT position, payload FROM {table} WHERE id = ?1"
            ))?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .map(|(position, payload): (i64, String)| {
                let item: T = decoded(&payload, kept)?;
                check_key(id, &item.document_id())?;
                Ok((position, payload, item))
            })
            .transpose()
    }

    /// A session save must check the exact keys it may replace or remove.
    /// Read each alongside its payload, including any recovered chart settings.
    pub(crate) fn stored_tabs<T: DeserializeOwned>(&self) -> rusqlite::Result<Vec<(String, T)>> {
        let kept = self.kept_of("tab")?;
        self.connection
            .prepare_cached("SELECT id, payload FROM tab")?
            .query_map([], |row| {
                let tab = decoded(row.get_ref(1)?.as_str()?, kept.as_ref())?;
                Ok((row.get(0)?, tab))
            })?
            .collect()
    }

    /// Makes `items` the documents of `table`, in this order. Refused when a stored row cannot be
    /// read by this build, which also protects callers of the lossy [`Store::documents`].
    pub fn replace_documents<T: Serialize + DeserializeOwned + Document + 'static>(
        &self,
        table: &str,
        items: &[T],
    ) -> rusqlite::Result<()> {
        self.replace_written_by(table, items, Writer::App)
    }

    /// [`Self::replace_documents`], saying whose rows these are.
    pub(in crate::store) fn replace_written_by<T>(
        &self,
        table: &str,
        items: &[T],
        writer: Writer,
    ) -> rusqlite::Result<()>
    where
        T: Serialize + DeserializeOwned + Document + 'static,
    {
        self.replace_reporting(table, items, writer).map(|_| ())
    }

    /// [`Self::replace_written_by`], answering the ids of the rows removed.
    pub(in crate::store) fn replace_reporting<T>(
        &self,
        table: &str,
        items: &[T],
        writer: Writer,
    ) -> rusqlite::Result<Vec<String>>
    where
        T: Serialize + DeserializeOwned + Document + 'static,
    {
        let mut rows = all_encoded(items)?;
        // Asked with the write lock held, so the rows found readable are the ones replaced.
        self.in_transaction(|| {
            let unread = self.unread_rows::<T>(table)?;
            match &unread {
                Some(unread) => {
                    let kept = self.kept_of(table)?;
                    for id in unread {
                        self.stored_document::<T>(table, id, kept.as_ref())?;
                    }
                }
                None => {
                    self.documents_strict::<T>(table)?;
                }
            }
            self.rewrite::<T>(table, &mut rows, unread.is_some(), writer)
        })
    }

    /// Makes `rows` those of `table`, whose stored rows were found readable. `known` says the
    /// rows left alone need no other look.
    fn rewrite<T: 'static>(
        &self,
        table: &str,
        rows: &mut [Row],
        known: bool,
        writer: Writer,
    ) -> rusqlite::Result<Vec<String>> {
        // With sync on, the upload intent commits with the rows or not at all.
        let tracked = self.tracked_old_rows(table)?;
        let (changes, rows) = self.compare(table, rows, writer)?;
        // A tab can explicitly decline rules added to its saved layout since
        // the last write, even if the tab itself is byte-for-byte unchanged.
        let removed = self.write_changes::<T>(
            table,
            changes,
            (!known || table == "tab").then_some(rows),
            writer,
        )?;
        if let Some(old) = tracked {
            self.track_documents(table, &old, rows)?;
        }
        Ok(removed)
    }

    /// After an outside write, check every row and reestablish its position.
    /// Preserve the original text except where a recovery record or a missing
    /// navigation default repairs an older chart. A newer field must survive
    /// even when that same row needs a repair.
    fn checked_rows<T: Serialize + DeserializeOwned + Document>(
        &self,
        table: &str,
        target: &str,
        kept: Option<&Kept>,
    ) -> rusqlite::Result<Vec<Row>> {
        let defaults = serde_json::to_value(crate::model::ChartSyncSettings::default())
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT id, payload FROM {table} ORDER BY position"
        ))?;
        let mut stored = statement.query([])?;
        let mut rows = Vec::new();
        while let Some(row) = stored.next()? {
            let key: String = row.get(0)?;
            let mut payload: String = row.get(1)?;
            let position = rows.len() as i64;
            if key != target {
                let mut value: serde_json::Value =
                    serde_json::from_str(&payload).map_err(undecodable)?;
                let mut repaired = false;
                if let Some(kept) = kept {
                    let before = value.clone();
                    super::restore_kept(kept, std::slice::from_mut(&mut value));
                    repaired = value != before;
                }
                if table == "saved_view"
                    && let Some(sync) = value
                        .get_mut("sync")
                        .and_then(serde_json::Value::as_object_mut)
                    && let Some(fields) = defaults.as_object()
                {
                    for (name, default) in fields {
                        if !sync.contains_key(name) {
                            sync.insert(name.clone(), default.clone());
                            repaired = true;
                        }
                    }
                }
                let restored = repaired.then(|| value.clone());
                let item: T = serde_json::from_value(value).map_err(undecodable)?;
                check_key(&key, &item.document_id())?;
                if let Some(restored) = restored {
                    // Use the normal encoding when it is lossless, keeping the
                    // restored JSON itself when the model lacks any of its fields.
                    let text = encoded(&item, position)?.2;
                    payload = if serde_json::from_str::<serde_json::Value>(&text)
                        .map_err(undecodable)?
                        == restored
                    {
                        text
                    } else {
                        restored.to_string()
                    };
                }
            }
            rows.push((key, position, payload));
        }
        Ok(rows)
    }

    /// Edits the one document `id` of `table`: `edit` is given it, or `None` when there is none,
    /// and answers what it is to be, `None` for removed. A new one goes last. Refused like
    /// [`Self::replace_documents`], whichever row cannot be read. The ids of the rows removed.
    pub(in crate::store) fn edit_document<T>(
        &self,
        table: &str,
        id: &str,
        edit: impl FnOnce(Option<T>) -> rusqlite::Result<Option<T>>,
    ) -> rusqlite::Result<Vec<String>>
    where
        T: Serialize + DeserializeOwned + Document + 'static,
    {
        self.in_transaction(|| {
            let kept = self.kept_of(table)?;
            let Some(unread) = self.unread_rows::<T>(table)? else {
                let mut rows = self.checked_rows::<T>(table, id, kept.as_ref())?;
                let at = rows.iter().position(|row| row.0 == id);
                let current = at
                    .map(|i| decoded::<T>(&rows[i].2, kept.as_ref()))
                    .transpose()?;
                if let Some(item) = &current {
                    check_key(id, &item.document_id())?;
                }
                match (at, edit(current)?) {
                    (at, Some(item)) => {
                        let row = encoded(&item, at.unwrap_or(rows.len()) as i64)?;
                        check_key(id, &row.0)?;
                        if let Some(at) = at {
                            rows[at] = row;
                        } else {
                            rows.push(row);
                        }
                    }
                    (None, None) => return Ok(Vec::new()),
                    (Some(at), None) => {
                        rows.remove(at);
                        for row in &mut rows[at..] {
                            row.1 -= 1;
                        }
                    }
                }
                return self.rewrite::<T>(table, &mut rows, false, Writer::App);
            };
            for other in unread.iter().filter(|other| *other != id) {
                self.stored_document::<T>(table, other, kept.as_ref())?;
            }
            let (stored, current) = match self.stored_document::<T>(table, id, kept.as_ref())? {
                Some((position, payload, item)) => (Some((position, payload)), Some(item)),
                None => (None, None),
            };
            let position = match &stored {
                Some((position, _)) => *position,
                None => self
                    .connection
                    .prepare_cached(&format!("SELECT COUNT(*) FROM {table}"))?
                    .query_row([], |row| row.get(0))?,
            };
            let row = edit(current)?
                .map(|item| encoded(&item, position))
                .transpose()?;
            if let Some((key, _, _)) = &row {
                check_key(id, key)?;
            }
            let mut changes = Changes::default();
            match (&stored, &row) {
                (None, None) => return Ok(Vec::new()),
                (Some((_, old)), Some((_, _, new)))
                    if same_payload(table, Writer::App, old, new)? =>
                {
                    return Ok(Vec::new());
                }
                (_, Some(row)) => changes.written.push(Written {
                    row,
                    is_new: stored.is_none(),
                }),
                (Some(_), None) => {
                    changes.removed.push(id.to_owned());
                    changes.moved = self
                        .connection
                        .prepare_cached(&format!(
                            "SELECT id, position - 1 FROM {table} WHERE position > ?1"
                        ))?
                        .query_map([position], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                }
            }
            let removed = self.write_changes::<T>(table, changes, None, Writer::App)?;
            if self.sync_enabled() {
                // The rows left alone are not named: they queue nothing, and how many there are
                // only matters to a write that removes several.
                let old: Vec<_> = stored
                    .map(|(_, payload)| (id.to_owned(), payload))
                    .into_iter()
                    .collect();
                self.track_documents(table, &old, row.as_slice())?;
            }
            Ok(removed)
        })
    }

    /// What has to be written for `table` to hold `rows`, in their order.
    fn compare<'a>(
        &self,
        table: &str,
        rows: &'a mut [Row],
        writer: Writer,
    ) -> rusqlite::Result<(Changes<'a>, &'a [Row])> {
        let mut changes = Changes::default();
        let mut wanted = HashMap::with_capacity(rows.len());
        // Subsequent occurrences of an id are inserts, which SQLite rejects.
        let mut writes = vec![Some(true); rows.len()];
        for (at, (id, position, payload)) in rows.iter_mut().enumerate() {
            wanted
                .entry(id.as_str())
                .or_insert((at, *position, payload));
        }
        let mut statement = self
            .connection
            .prepare_cached(&format!("SELECT id, position, payload FROM {table}"))?;
        let mut stored = statement.query([])?;
        while let Some(old) = stored.next()? {
            // Compared where SQLite holds it: the text of an unchanged row is never copied.
            let (id, payload) = (old.get_ref(0)?.as_str()?, old.get_ref(2)?.as_str()?);
            let Some((at, position, new)) = wanted.remove(id) else {
                changes.removed.push(id.to_owned());
                continue;
            };
            if same_payload(table, writer, payload, new)? {
                writes[at] = None;
                if payload != new {
                    // Sync must see the bytes left on disk, including object order.
                    payload.clone_into(new);
                }
                if old.get::<_, i64>(1)? != position {
                    changes.moved.push((id.to_owned(), position));
                }
            } else {
                writes[at] = Some(false);
            }
        }
        changes.written = rows
            .iter()
            .zip(writes)
            .filter_map(|(row, write)| write.map(|is_new| Written { row, is_new }))
            .collect();
        Ok((changes, rows))
    }

    /// Writes `changes` in the open transaction, with what an older build would drop from the
    /// rows. `all` is every row the table then holds, given for a cold write or when replacing a whole session.
    fn write_changes<T: 'static>(
        &self,
        table: &str,
        changes: Changes,
        all: Option<&[Row]>,
        writer: Writer,
    ) -> rusqlite::Result<Vec<String>> {
        if !changes.removed.is_empty() {
            let mut remove = self
                .connection
                .prepare_cached(&format!("DELETE FROM {table} WHERE id = ?1"))?;
            for id in &changes.removed {
                remove.execute([id])?;
            }
        }
        if !changes.moved.is_empty() {
            let mut place = self
                .connection
                .prepare_cached(&format!("UPDATE {table} SET position = ?2 WHERE id = ?1"))?;
            for (id, position) in &changes.moved {
                place.execute(params![id, position])?;
            }
        }
        for Written { row, is_new } in &changes.written {
            let sql = if *is_new {
                format!("INSERT INTO {table} (id, position, payload) VALUES (?1, ?2, ?3)")
            } else {
                // Rewritten in place, so only the pages that differ are written. An upsert and no
                // plain update: whatever stops a row being inserted stops this too.
                format!(
                    "INSERT INTO {table} (id, position, payload) VALUES (?1, ?2, ?3)
                     ON CONFLICT (id) DO UPDATE
                     SET position = excluded.position, payload = excluded.payload"
                )
            };
            let (id, position, payload) = row;
            let rows = self
                .connection
                .prepare_cached(&sql)?
                .execute(params![id, position, payload])?;
            if rows != 1 {
                return Err(rusqlite::Error::StatementChangedRows(rows));
            }
        }
        let previous = self.kept_timeframes(table).unwrap_or_default();
        let mut unread: HashSet<String> = changes
            .written
            .iter()
            .map(|written| written.row.0.clone())
            .collect();
        if chart::kept_timeframes::keeps(table) {
            let records = match all {
                Some(rows) => {
                    // These were decoded with their records put back, not as they are stored.
                    unread.extend(previous.keys().cloned());
                    kept_records(rows.iter(), &previous, writer)
                }
                None => {
                    let mut records = previous.clone();
                    records.retain(|id, _| !unread.contains(id) && !changes.removed.contains(id));
                    records.extend(kept_records(
                        changes.written.iter().map(|written| written.row),
                        &previous,
                        writer,
                    ));
                    records
                }
            };
            if records != previous {
                self.write_kept(table, records)?;
            }
            match all {
                Some(rows) => chart::kept_studies::save(self, table, rows.iter(), None, writer)?,
                None => chart::kept_studies::save(
                    self,
                    table,
                    changes.written.iter().map(|entry| entry.row),
                    Some(&changes.removed),
                    writer,
                )?,
            }
        }
        if writer == Writer::App {
            self.remember::<T>(table, unread)?;
        }
        Ok(changes.removed)
    }

    fn write_kept(&self, table: &str, records: Records) -> rusqlite::Result<()> {
        use chart::kept_timeframes::KEY;
        let mut kept: Records = self.setting(KEY).unwrap_or_default();
        if records.is_empty() {
            kept.remove(table);
        } else {
            kept.insert(table.to_owned(), records.into());
        }
        self.set_setting(KEY, &kept)
    }
}

/// What an older build would drop from `rows` as they are written. `previous` are the records from
/// before the write.
fn kept_records<'a>(
    rows: impl Iterator<Item = &'a Row>,
    previous: &Records,
    writer: Writer,
) -> Records {
    use chart::kept_timeframes::{Says, says};
    let mut records = Records::new();
    for (id, _, payload) in rows {
        // Most rows say nothing, and with nothing to carry over need no parsing.
        let carried = previous.get(id).filter(|_| writer == Writer::Elsewhere);
        if carried.is_none()
            && !payload.split("\"timeframe\"").skip(1).any(|tail| {
                tail.trim_start()
                    .strip_prefix(':')
                    .is_some_and(|value| value.trim_start().starts_with("false"))
            })
        {
            continue;
        }
        let Ok(json) = serde_json::from_str(payload) else {
            continue;
        };
        let record = match says(&json) {
            Says::Unlinked(record) => Some(record),
            Says::Linked => None,
            Says::Nothing => carried.cloned(),
        };
        if let Some(record) = record {
            records.insert(id.clone(), record);
        }
    }
    records
}

#[cfg(test)]
mod tests;
