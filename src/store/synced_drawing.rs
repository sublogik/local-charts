//! Drawings shared between charts ([`SyncedDrawing`]), one row each.
//!
//! Rows are written and removed one at a time, never as a collection: a row a newer build wrote
//! (with a scope this one does not know, say) is left where it is and holds nothing else up.

use super::Store;
use crate::model::Drawing;
use crate::model::drawings::synced::{Scope, SyncedDrawing};
use crate::model::panel::record::DRAWINGS as PANEL_TABLE;
use crate::sync::record::policy::EntityKind;
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

pub const TABLE: &str = "synced_drawing";

/// A typed edit must carry an unknown tool through unchanged. Sync and
/// panel migration transfer the stored document under their own rules.
enum Edit<'a> {
    Put(&'a Drawing),
    Remove,
    Transfer,
}

impl Store {
    /// A counter the database itself raises on every change to the rows, whoever makes it, so a
    /// reader can ask cheaply whether to read them again.
    pub(in crate::store) fn create_synced_revision(&self) -> rusqlite::Result<()> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS synced_revision (n INTEGER NOT NULL);
             INSERT INTO synced_revision (n)
                SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM synced_revision);",
        )?;
        self.count_drawing_changes(TABLE)
    }

    /// Makes every change to the drawings in `table` raise the counter.
    pub(in crate::store) fn count_drawing_changes(&self, table: &str) -> rusqlite::Result<()> {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            self.connection.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS {table}_{event} AFTER {event} ON {table}
                 BEGIN UPDATE synced_revision SET n = n + 1; END;"
            ))?;
        }
        Ok(())
    }

    /// Changes whenever a shared drawing does.
    pub fn synced_revision(&self) -> rusqlite::Result<i64> {
        self.connection
            .prepare_cached("SELECT n FROM synced_revision")?
            .query_row([], |row| row.get(0))
    }

    /// Every shared drawing of this table this build can read, in no particular order. Those within
    /// layouts with panels are apart (`Store::shared_drawings` reads both).
    pub fn synced_drawings(&self) -> rusqlite::Result<Vec<SyncedDrawing>> {
        self.drawings_in(TABLE, |payload| {
            serde_json::from_str::<SyncedDrawing>(payload)
                .ok()
                .filter(SyncedDrawing::is_sound)
        })
    }

    /// The rows of `table` that `read` understands. The others stay where they are.
    pub(in crate::store) fn drawings_in(
        &self,
        table: &str,
        read: impl Fn(&str) -> Option<SyncedDrawing>,
    ) -> rusqlite::Result<Vec<SyncedDrawing>> {
        let mut statement = self
            .connection
            .prepare(&format!("SELECT id, payload FROM {table}"))?;
        let mut rows = statement.query([])?;
        let mut drawings = Vec::new();
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let payload: String = row.get(1)?;
            if let Some(drawing) = read(&payload)
                && drawing.id.to_string() == key
            {
                drawings.push(drawing);
            }
        }
        Ok(drawings)
    }

    /// The ids taken: of every row, readable or not, and of those deleted while sync was on.
    pub fn known_synced_ids(&self) -> rusqlite::Result<HashSet<u64>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT id FROM {TABLE}
             UNION SELECT id FROM {PANEL_TABLE}
             UNION SELECT sync_id FROM sync_entity WHERE entity_type = ?1 AND deleted = 1"
        ))?;
        let ids = statement
            .query_map([EntityKind::SyncedDrawing.prefix()], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.iter().filter_map(|id| id.parse().ok()).collect())
    }

    /// Writes `rows` over those of the same ids. With sync on, what changed is queued for upload
    /// in the same step.
    pub fn put_synced_drawings(&self, rows: &[SyncedDrawing]) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            for row in rows {
                let payload = serde_json::to_string(row)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
                self.write_synced(&row.id.to_string(), &payload, Edit::Put(&row.drawing))?;
            }
            Ok(())
        })
    }

    /// Removes the drawings `ids`. With sync on, other Macs remove them too.
    pub fn remove_synced_drawings(&self, ids: &[u64]) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            for id in ids {
                self.delete_synced(&id.to_string(), Edit::Remove)?;
            }
            Ok(())
        })
    }

    /// Removes what is shared within `layouts`, which are gone.
    pub(in crate::store) fn remove_synced_of_layouts(
        &self,
        layouts: &HashSet<u64>,
    ) -> rusqlite::Result<()> {
        if layouts.is_empty() {
            return Ok(());
        }
        let ids: Vec<u64> = self
            .synced_drawings()?
            .into_iter()
            // As with panel layouts, leave tools this version cannot edit in place.
            .filter(|row| row.drawing.tool().is_some())
            .filter(|row| matches!(row.scope, Scope::Layout(layout) if layouts.contains(&layout)))
            .map(|row| row.id)
            .collect();
        self.remove_synced_drawings(&ids)
    }

    /// The stored row `id`, as text.
    pub(crate) fn synced_payload(&self, id: &str) -> rusqlite::Result<Option<String>> {
        self.connection
            .query_row(
                &format!("SELECT payload FROM {TABLE} WHERE id = ?1"),
                [id],
                |row| row.get(0),
            )
            .optional()
    }

    /// A tab can still hold a drawing after a newer build has changed its scope.
    /// With the write lock held, check the row we would actually replace or erase.
    fn synced_payload_for_edit(
        &self,
        id: &str,
        edit: Edit<'_>,
    ) -> rusqlite::Result<Option<String>> {
        let old = self.synced_payload(id)?;
        if let Some(payload) = &old {
            let row: SyncedDrawing = serde_json::from_str(payload).map_err(super::undecodable)?;
            let loses_tool = matches!(row.drawing, Drawing::Unreadable(_))
                && match edit {
                    Edit::Put(drawing) => drawing != &row.drawing,
                    Edit::Remove => true,
                    Edit::Transfer => false,
                };
            if !row.is_sound() || row.id.to_string() != id || loses_tool {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
        }
        Ok(old)
    }

    /// Writes one row's text, queued for upload when it differs from what was there.
    pub(crate) fn write_synced_payload(&self, id: &str, payload: &str) -> rusqlite::Result<()> {
        self.write_synced(id, payload, Edit::Transfer)
    }

    fn write_synced(&self, id: &str, payload: &str, edit: Edit<'_>) -> rusqlite::Result<()> {
        let old = self.synced_payload_for_edit(id, edit)?;
        if old.as_deref() == Some(payload) {
            return Ok(());
        }
        self.connection.execute(
            &format!("INSERT OR REPLACE INTO {TABLE} (id, position, payload) VALUES (?1, 0, ?2)"),
            params![id, payload],
        )?;
        if self.sync_enabled() {
            let old: Vec<_> = old.into_iter().map(|old| (id.to_owned(), old)).collect();
            self.track_documents(TABLE, &old, &[(id.to_owned(), 0, payload.to_owned())])?;
        }
        Ok(())
    }

    /// Removes one row, queued as a delete.
    pub(crate) fn delete_synced_payload(&self, id: &str) -> rusqlite::Result<()> {
        self.delete_synced(id, Edit::Transfer)
    }

    fn delete_synced(&self, id: &str, edit: Edit<'_>) -> rusqlite::Result<()> {
        let Some(old) = self.synced_payload_for_edit(id, edit)? else {
            return Ok(());
        };
        self.connection
            .execute(&format!("DELETE FROM {TABLE} WHERE id = ?1"), [id])?;
        if self.sync_enabled() {
            self.track_documents(TABLE, &[(id.to_owned(), old)], &[])?;
        }
        Ok(())
    }
}
