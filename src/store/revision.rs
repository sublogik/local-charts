//! Counters the database raises itself, one for a table whose readers cannot afford to read it
//! again after a write to something else.
//!
//! Triggers raise a counter in the statement that changes a row, so it moves whoever writes: this
//! connection, another process, iCloud Sync, raw SQL, an older build that has never heard of it.
//! It is undone with a rollback, like the rows. A counter alone does not see the table being
//! dropped, renamed or losing its triggers; a [`Revision`] therefore holds the schema's version
//! too, and there is none while the triggers are not all in place. `store::changed_rows` makes them.

use super::Store;

const EVENTS: [&str; 3] = ["INSERT", "UPDATE", "DELETE"];

/// The state of a counted table: while it is the same, so are the rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Revision {
    count: i64,
    schema: i64,
}

impl Store {
    /// A session only trusts rows it validated at its last successful commit.
    pub(crate) fn tab_revision(&self) -> Option<Revision> {
        self.revision("tab")
    }

    /// Where `table` stands; `None` when its changes are not being counted. Not to be kept from
    /// inside a transaction, which may roll back and leave its number to another change.
    pub(in crate::store) fn revision(&self, table: &str) -> Option<Revision> {
        let triggers = EVENTS
            .map(|event| format!("'{table}_counted_{event}'"))
            .join(", ");
        let (count, schema, counting): (i64, i64, i64) = self
            .connection
            .prepare_cached(&format!(
                "SELECT (SELECT n FROM document_revision WHERE name = '{table}'),
                    schema_version,
                    (SELECT COUNT(*) FROM sqlite_schema
                     WHERE type = 'trigger' AND tbl_name = '{table}' AND name IN ({triggers}))
                 FROM pragma_schema_version"
            ))
            .ok()?
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .ok()?;
        (counting == EVENTS.len() as i64).then_some(Revision { count, schema })
    }
}

#[cfg(test)]
mod tests {
    use crate::model::SavedView;
    use crate::store::chart::saved_view::{LayoutIndex, LayoutsStamp};
    use crate::store::other_writer::database;
    use crate::store::{Store, chart::kept_timeframes};
    use local_charts_market_core::Timeframe;
    use rusqlite::{Connection, params};
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn view(id: u64, name: &str) -> SavedView {
        SavedView {
            id,
            name: name.to_owned(),
            timeframe: Timeframe::HOUR_1,
            created_at_ms: 1_000,
            charts: Vec::new(),
            columns: None,
            candle_count: 0,
            last_opened_at_ms: None,
            autosave: None,
            sync: Default::default(),
            panels: None,
        }
    }

    /// The index as it was built before anything about it was kept: every layout decoded whole.
    fn uncached(store: &Store) -> LayoutIndex {
        let views = store.layouts();
        LayoutIndex {
            layouts: views.iter().map(SavedView::preview).collect(),
            autosave: views
                .iter()
                .filter(|v| v.autosave == Some(true))
                .map(|v| v.id)
                .collect(),
            templates: store
                .layout_templates()
                .into_iter()
                .map(|v| v.preview())
                .collect(),
        }
    }

    struct Rng(u64);

    impl Rng {
        fn roll(&mut self, sides: u64) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % sides
        }

        fn views(&mut self) -> Vec<SavedView> {
            let from = self.roll(4) + 1;
            (from..from + self.roll(5))
                .map(|id| view(id, &format!("name {}", self.roll(4))))
                .collect()
        }

        /// The SQL value of a payload: mostly a layout, else one of the ways a row cannot be read.
        fn payload(&mut self, id: u64) -> String {
            let row = serde_json::to_value(view(id, &format!("raw {}", self.roll(5)))).unwrap();
            let changed = |field: &str, value: Value| {
                let mut row = row.clone();
                row[field] = value;
                format!("'{row}'")
            };
            match self.roll(12) {
                0 => "'not json'".to_owned(),
                1 => "'{}'".to_owned(),
                // The menu's three fields are fine and the layout is not.
                2 => changed("charts", json!([{"id": 1}])),
                3 => changed("timeframe", json!("fortnight")),
                4 => changed("autosave", json!("yes")),
                5 => "x'7b7d'".to_owned(),
                6 => "CAST(x'ff7b' AS TEXT)".to_owned(),
                // A repeated field: refused from text, taken by way of a JSON value.
                7 => format!("'{}'", row.to_string().replacen('{', r#"{"id":77,"#, 1)),
                8 => changed("from_a_newer_build", json!(true)),
                _ => format!("'{row}'"),
            }
        }

        fn kept(&mut self) -> String {
            match self.roll(4) {
                0 => "not json".to_owned(),
                1 => json!({"saved_view": {}}).to_string(),
                2 => json!({"tab": {"1": {"shared": null}}}).to_string(),
                _ => json!({"saved_view": {"1": {
                    "shared": Timeframe::HOUR_1, "layout": null, "charts": [],
                }}})
                .to_string(),
            }
        }

        /// One statement on `saved_view`, as any program with the file open could run it.
        fn statement(&mut self) -> String {
            let id = self.roll(7) + 1;
            let (payload, position) = (self.payload(id), self.roll(5));
            match self.roll(7) {
                0 => "DELETE FROM saved_view".to_owned(),
                1 => format!("DELETE FROM saved_view WHERE id = '{id}'"),
                2 => format!("UPDATE saved_view SET position = {position} WHERE id = '{id}'"),
                3 => format!("UPDATE saved_view SET payload = {payload} WHERE id = '{id}'"),
                4 => format!(
                    "INSERT INTO saved_view VALUES ('{id}', {position}, {payload})
                     ON CONFLICT (id) DO UPDATE SET payload = excluded.payload"
                ),
                _ => format!(
                    "INSERT OR REPLACE INTO saved_view VALUES ('{id}', {position}, {payload})"
                ),
            }
        }
    }

    /// One reader and what it saw of the layouts at each stamp.
    struct Reader {
        store: Store,
        last: Option<(Arc<LayoutsStamp>, Vec<SavedView>)>,
        kept: usize,
    }

    impl Reader {
        fn open(path: &std::path::Path) -> Self {
            let store = Store::open(path).unwrap();
            store
                .connection
                .execute_batch("PRAGMA synchronous = OFF")
                .unwrap();
            Self {
                store,
                last: None,
                kept: 0,
            }
        }

        /// Both cached answers against reading everything: the index, and "nothing changed".
        fn check(&mut self, after: &str) {
            assert_eq!(
                *self.store.layout_index(),
                uncached(&self.store),
                "after {after}"
            );
            let Some(stamp) = self.store.layouts_stamp() else {
                return;
            };
            let views = self.store.layouts();
            if let Some((seen, before)) = &self.last
                && *seen == stamp
            {
                self.kept += 1;
                assert_eq!(*before, views, "the stamp stood still after {after}");
            }
            self.last = Some((stamp, views));
        }
    }

    #[test]
    fn a_cached_read_of_the_layouts_is_what_reading_them_gives_after_any_write() {
        for seed in 1..=6u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let path = database(&format!("revision-{seed}"));
            let mut readers = [Reader::open(&path), Reader::open(&path)];
            let other = Connection::open(&path).unwrap();
            other
                .execute_batch("PRAGMA synchronous = OFF; ATTACH ':memory:' AS scratch")
                .unwrap();
            let outside = Connection::open_in_memory().unwrap();
            outside
                .execute("ATTACH ?1 AS app", [path.to_str().unwrap()])
                .unwrap();
            for step in 0..400 {
                let writer = rng.roll(2) as usize;
                let store = &readers[writer].store;
                let kind = rng.roll(16);
                let after = format!("seed {seed}, step {step}, write {kind}");
                match kind {
                    // The app's writes; refused, and changing nothing, over an unreadable row.
                    0 | 1 => drop(store.replace_saved_views(&rng.views())),
                    2 => {
                        let rows = rng.views().into_iter().map(serde_json::to_value);
                        let rows: Vec<_> = rows.collect::<Result<_, _>>().unwrap();
                        let _ = store.write_raw_rows("saved_view", &rows);
                    }
                    3 | 4 => store.connection.execute_batch(&rng.statement()).unwrap(),
                    5 | 6 => other.execute_batch(&rng.statement()).unwrap(),
                    7 => {
                        let sql = rng.statement();
                        let sql = sql.replacen(" saved_view", " app.saved_view", 1);
                        outside.execute_batch(&sql).unwrap();
                    }
                    // Writes that have nothing to do with layouts.
                    8 | 9 => store.set_setting("unrelated", &step).unwrap(),
                    10 => {
                        other
                            .execute(
                                "INSERT OR REPLACE INTO setting (key, value) VALUES (?1, ?2)",
                                params![kept_timeframes::KEY, rng.kept()],
                            )
                            .unwrap();
                    }
                    // Given up: here, where what is read meanwhile must not be kept, and elsewhere.
                    11 => {
                        store.connection.execute_batch("BEGIN").unwrap();
                        store.connection.execute_batch(&rng.statement()).unwrap();
                        assert_eq!(*store.layout_index(), uncached(store), "inside, {after}");
                        assert!(store.layouts_stamp().is_none());
                        store.connection.execute_batch("ROLLBACK").unwrap();
                        if rng.roll(2) == 0 {
                            // Takes the number the write given up had.
                            other.execute_batch(&rng.statement()).unwrap();
                        }
                    }
                    12 => {
                        other.execute_batch("BEGIN IMMEDIATE").unwrap();
                        other.execute_batch(&rng.statement()).unwrap();
                        readers[1 - writer].check("a write still open");
                        let end = ["ROLLBACK", "COMMIT"][rng.roll(2) as usize];
                        other.execute_batch(end).unwrap();
                    }
                    13 => {
                        let (kept, undone) = (rng.statement(), rng.statement());
                        store
                            .in_transaction(|| -> rusqlite::Result<()> {
                                store.connection.execute_batch(&kept)?;
                                let part = store.in_transaction(|| -> rusqlite::Result<()> {
                                    store.connection.execute_batch(&undone)?;
                                    Err(rusqlite::Error::InvalidQuery)
                                });
                                assert!(part.is_err());
                                Ok(())
                            })
                            .unwrap();
                    }
                    // The schema: a trigger lost, the table swapped, its counter gone.
                    14 => {
                        let lost = ["INSERT", "UPDATE", "DELETE"][rng.roll(3) as usize];
                        let sql = format!("DROP TRIGGER IF EXISTS saved_view_counted_{lost}");
                        other.execute_batch(&sql).unwrap();
                        readers[0].check(&after);
                        readers[1].check(&after);
                        other.execute_batch(&rng.statement()).unwrap();
                        readers[0].check(&after);
                        if rng.roll(2) == 0 {
                            readers[0].store.create_schema().unwrap();
                        }
                    }
                    _ => {
                        let sql = match rng.roll(3) {
                            0 => "DROP TABLE saved_view".to_owned(),
                            1 => "DELETE FROM document_revision".to_owned(),
                            _ => "ALTER TABLE saved_view RENAME TO aside;
                                  CREATE TABLE saved_view (id TEXT PRIMARY KEY,
                                    position INTEGER NOT NULL, payload TEXT NOT NULL);
                                  INSERT INTO saved_view SELECT * FROM aside LIMIT 1;
                                  DROP TABLE aside"
                                .to_owned(),
                        };
                        other.execute_batch(&sql).unwrap();
                        readers[0].check(&after);
                        readers[1].check(&after);
                        readers[writer].store.create_schema().unwrap();
                    }
                }
                for reader in &mut readers {
                    reader.check(&after);
                }
            }
            // The point of it all: the stamp does stand still for what is not a layout.
            for reader in &readers {
                assert!(reader.kept > 60, "stood still {} times", reader.kept);
            }
            drop((readers, other, outside));
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn a_write_to_something_else_leaves_the_layout_index_alone() {
        let path = database("revision-unrelated");
        let store = Store::open(&path).unwrap();
        store.replace_saved_views(&[view(1, "One")]).unwrap();
        let index = store.layout_index();
        let stamp = store.layouts_stamp();

        store.set_setting("unrelated", &1).unwrap();
        store
            .replace_documents::<SavedView>("tab", &[view(5, "a tab's row")])
            .unwrap();
        let other = Connection::open(&path).unwrap();
        other.execute_batch("DELETE FROM tab").unwrap();

        assert!(Arc::ptr_eq(&index, &store.layout_index()));
        assert_eq!(stamp, store.layouts_stamp());
        drop((store, other));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A database from before the counter, opened by several new processes at once.
    #[test]
    fn opening_an_older_database_twice_at_once_counts_its_changes_once() {
        let path = database("revision-older");
        for _ in 0..10 {
            {
                let older = Store::open(&path).unwrap();
                older
                    .replace_saved_views(&[view(1, "One"), view(2, "Two")])
                    .unwrap();
                older
                    .connection
                    .execute_batch(
                        "DROP TRIGGER saved_view_counted_INSERT;
                         DROP TRIGGER saved_view_counted_UPDATE;
                         DROP TRIGGER saved_view_counted_DELETE;
                         DROP TABLE document_revision",
                    )
                    .unwrap();
            }
            let start = std::sync::Barrier::new(4);
            let stores: Vec<_> = std::thread::scope(|scope| {
                let open = || {
                    start.wait();
                    Store::open(&path).unwrap()
                };
                let threads: Vec<_> = (0..4).map(|_| scope.spawn(open)).collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            for store in &stores {
                let counters = store.connection.query_row(
                    "SELECT COUNT(*) FROM document_revision WHERE name = 'saved_view'",
                    [],
                    |row| row.get::<_, i64>(0),
                );
                assert_eq!(counters, Ok(1));
                assert_eq!(store.layout_index().layouts.len(), 2);
            }
            // What an older build does to save: it empties the table and writes every row.
            let older = Connection::open(&path).unwrap();
            let payload = serde_json::to_string(&view(3, "Three")).unwrap();
            older.execute("DELETE FROM saved_view", []).unwrap();
            older
                .execute("INSERT INTO saved_view VALUES ('3', 0, ?1)", [payload])
                .unwrap();
            for store in &stores {
                assert_eq!(store.layout_index().layouts, [view(3, "Three").preview()]);
            }
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
