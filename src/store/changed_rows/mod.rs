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
//! and re-encodes the whole table again.

use super::{Document, Records, Store, Writer, chart, undecodable};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::TypeId;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The tables whose changes the database counts: their rows hold whole charts.
const COUNTED: [&str; 2] = ["saved_view", "tab"];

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
    fn stored_document<T: DeserializeOwned>(
        &self,
        table: &str,
        id: &str,
    ) -> rusqlite::Result<Option<(i64, String, T)>> {
        self.connection
            .prepare_cached(&format!(
                "SELECT position, payload FROM {table} WHERE id = ?1"
            ))?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .map(|(position, payload): (i64, String)| {
                let item = serde_json::from_str(&payload).map_err(undecodable)?;
                Ok((position, payload, item))
            })
            .transpose()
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
        let rows = all_encoded(items)?;
        // Asked with the write lock held, so the rows found readable are the ones replaced.
        self.in_transaction(|| {
            let unread = self.unread_rows::<T>(table)?;
            match &unread {
                Some(unread) => {
                    for id in unread {
                        self.stored_document::<T>(table, id)?;
                    }
                }
                None => {
                    self.documents_strict::<T>(table)?;
                }
            }
            self.rewrite::<T>(table, &rows, unread.is_some(), writer)
        })
    }

    /// Makes `rows` those of `table`, whose stored rows were found readable. `known` says the
    /// rows left alone need no other look.
    fn rewrite<T: 'static>(
        &self,
        table: &str,
        rows: &[Row],
        known: bool,
        writer: Writer,
    ) -> rusqlite::Result<Vec<String>> {
        // With sync on, the upload intent commits with the rows or not at all.
        let tracked = self.tracked_old_rows(table)?;
        let changes = self.compare(table, rows)?;
        let removed = self.write_changes::<T>(table, changes, (!known).then_some(rows), writer)?;
        if let Some(old) = tracked {
            self.track_documents(table, &old, rows)?;
        }
        Ok(removed)
    }

    /// Edits the one document `id` of `table`: `edit` is given it, or `None` when there is none,
    /// and answers what it is to be, `None` for removed. A new one goes last. Refused like
    /// [`Self::replace_documents`], whichever row cannot be read. The ids of the rows removed.
    pub(in crate::store) fn edit_document<T>(
        &self,
        table: &str,
        id: &str,
        edit: impl FnOnce(Option<T>) -> Option<T>,
    ) -> rusqlite::Result<Vec<String>>
    where
        T: Serialize + DeserializeOwned + Document + 'static,
    {
        self.in_transaction(|| {
            let Some(unread) = self.unread_rows::<T>(table)? else {
                let mut items = self.documents_strict::<T>(table)?;
                let at = items.iter().position(|item| item.document_id() == id);
                let current = at.map(|at| items.remove(at));
                match edit(current) {
                    Some(item) => items.insert(at.unwrap_or(items.len()), item),
                    None if at.is_none() => return Ok(Vec::new()),
                    None => {}
                }
                return self.rewrite::<T>(table, &all_encoded(&items)?, false, Writer::App);
            };
            for other in unread.iter().filter(|other| *other != id) {
                self.stored_document::<T>(table, other)?;
            }
            let (stored, current) = match self.stored_document::<T>(table, id)? {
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
            let row = edit(current)
                .map(|item| encoded(&item, position))
                .transpose()?;
            let mut changes = Changes::default();
            match (&stored, &row) {
                (None, None) => return Ok(Vec::new()),
                (Some((_, old)), Some((_, _, new))) if old == new => return Ok(Vec::new()),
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
    fn compare<'a>(&self, table: &str, rows: &'a [Row]) -> rusqlite::Result<Changes<'a>> {
        let mut changes = Changes::default();
        let mut wanted: HashMap<&str, usize> = HashMap::with_capacity(rows.len());
        for (at, row) in rows.iter().enumerate() {
            wanted.entry(&row.0).or_insert(at);
        }
        // An id given twice is stored once at most: the second is a new row, which the table
        // refuses.
        let mut is_new = vec![true; rows.len()];
        let mut statement = self
            .connection
            .prepare_cached(&format!("SELECT id, position, payload FROM {table}"))?;
        let mut stored = statement.query([])?;
        while let Some(old) = stored.next()? {
            // Compared where SQLite holds it: the text of an unchanged row is never copied.
            let (id, payload) = (old.get_ref(0)?.as_str()?, old.get_ref(2)?.as_str()?);
            let Some(&at) = wanted.get(id) else {
                changes.removed.push(id.to_owned());
                continue;
            };
            is_new[at] = false;
            let row = &rows[at];
            if row.2 != payload {
                changes.written.push(Written { row, is_new: false });
            } else if old.get::<_, i64>(1)? != row.1 {
                changes.moved.push((id.to_owned(), row.1));
            }
        }
        let new_rows = rows.iter().zip(is_new).filter(|(_, is_new)| *is_new);
        changes
            .written
            .extend(new_rows.map(|(row, is_new)| Written { row, is_new }));
        Ok(changes)
    }

    /// Writes `changes` in the open transaction, with what an older build would drop from the
    /// rows. `all` is every row the table then holds, given when nothing was known of it before.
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
        let previous = self.kept_of(table).unwrap_or_default();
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
        if carried.is_none() && !payload.contains("\"timeframe\":false") {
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
