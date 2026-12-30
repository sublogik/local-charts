//! Layouts and templates with panels or stacked contents, and the drawings shared within such
//! layouts (`model::panel::record`).
//!
//! Tables of their own, which older versions neither list nor rewrite. They are not in
//! `DOCUMENT_TABLES`: sync does not know them yet. Rows are written one at a time, never as a
//! collection, and one of a newer version is left exactly as it is.

use super::Store;
use crate::model::SavedView;
use crate::model::drawings::synced::{Scope, SyncedDrawing};
use crate::model::panel::record::{self, DRAWINGS, LAYOUTS, TEMPLATES};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::collections::HashSet;

fn unwritable(error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

/// A stored row this version may not write over.
fn newer(id: u64) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(
        crate::i18n::tr!(
            "Layout {id} was saved by a newer version of the app.",
            id = id
        )
        .into(),
    )
}

/// A damaged row cannot point a read or an edit at a different layout.
fn stored_view(key: &str, payload: &str) -> Option<SavedView> {
    let view = record::decode(&serde_json::from_str(payload).ok()?)?;
    (view.id.to_string() == key).then_some(view)
}

impl Store {
    pub(in crate::store) fn create_panel_schema(&self) -> rusqlite::Result<()> {
        for table in [LAYOUTS, TEMPLATES, DRAWINGS] {
            self.connection.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    id TEXT PRIMARY KEY,
                    position INTEGER NOT NULL,
                    payload TEXT NOT NULL
                );"
            ))?;
        }
        self.count_drawing_changes(DRAWINGS)
    }

    // MARK: Rows

    fn panel_row(&self, table: &str, id: u64) -> rusqlite::Result<Option<String>> {
        self.connection
            .prepare_cached(&format!("SELECT payload FROM {table} WHERE id = ?1"))?
            .query_row([id.to_string()], |row| row.get(0))
            .optional()
    }

    /// The rows of `table` this version reads. The others stay where they are.
    fn panel_rows(&self, table: &str) -> Vec<SavedView> {
        let Ok(mut statement) = self.connection.prepare(&format!(
            "SELECT id, payload FROM {table} ORDER BY position, id"
        )) else {
            return Vec::new();
        };
        let Ok(rows) = statement.query_map([], |row| {
            let key: String = row.get(0)?;
            let payload: String = row.get(1)?;
            Ok(stored_view(&key, &payload))
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).flatten().collect()
    }

    /// Writes one layout or template.
    fn put_panel_row(&self, table: &str, view: &SavedView) -> rusqlite::Result<()> {
        let row = record::encode(view).map_err(unwritable)?;
        self.merge_panel_row(table, view.id, row, |old| {
            record::decode(old)
                .filter(|known| known.id == view.id)
                .and_then(|known| record::encode(&known).ok())
        })
    }

    /// Writes `row`, keeping what the stored one says that this version does not understand.
    /// `known` is the stored one as this version reads and writes it, `None` if it cannot.
    fn merge_panel_row(
        &self,
        table: &str,
        id: u64,
        mut row: Value,
        known: impl FnOnce(&Value) -> Option<Value>,
    ) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            let Some(stored) = self.panel_row(table, id)? else {
                return self.insert_panel_row(table, id, &row.to_string());
            };
            let old: Value = serde_json::from_str(&stored).map_err(super::undecodable)?;
            let known = known(&old).ok_or_else(|| newer(id))?;
            record::carry_unknown(&old, &known, &mut row);
            if old == row {
                return Ok(());
            }
            self.connection.execute(
                &format!("UPDATE {table} SET payload = ?2 WHERE id = ?1"),
                params![id.to_string(), row.to_string()],
            )?;
            Ok(())
        })
    }

    /// Conversion only creates rows. A collision must roll back the whole move.
    fn insert_panel_row(&self, table: &str, id: u64, payload: &str) -> rusqlite::Result<()> {
        self.connection.execute(
            &format!(
                "INSERT INTO {table} (id, position, payload)
                 VALUES (?1, (SELECT COALESCE(MAX(position), -1) + 1 FROM {table}), ?2)"
            ),
            params![id.to_string(), payload],
        )?;
        Ok(())
    }

    /// Removes a row of a version this build reads.
    fn delete_panel_row(&self, table: &str, id: u64) -> rusqlite::Result<()> {
        let Some(stored) = self.panel_row(table, id)? else {
            return Ok(());
        };
        // As for a chart row, an unreadable record must survive a delete as well as a save.
        let row: Value = serde_json::from_str(&stored).map_err(super::undecodable)?;
        let stored_id = if table == DRAWINGS {
            record::decode_drawing(&row).map(|drawing| drawing.id)
        } else {
            record::decode(&row).map(|layout| layout.id)
        };
        if stored_id != Some(id) {
            return Err(newer(id));
        }
        self.connection.execute(
            &format!("DELETE FROM {table} WHERE id = ?1"),
            [id.to_string()],
        )?;
        Ok(())
    }

    // MARK: Layouts

    /// Whether the layout is one of these: an unreadable one counts too.
    pub fn is_panel_layout(&self, id: u64) -> rusqlite::Result<bool> {
        Ok(self.panel_row(LAYOUTS, id)?.is_some())
    }

    pub(in crate::store) fn panel_layout(&self, id: u64) -> Option<SavedView> {
        let row = self.panel_row(LAYOUTS, id).ok()??;
        stored_view(&id.to_string(), &row)
    }

    /// Every saved layout, with panels or without.
    pub fn layouts(&self) -> Vec<SavedView> {
        let with_panels = self.panel_rows(LAYOUTS);
        let mut all = self.saved_views();
        all.retain(|view| with_panels.iter().all(|other| other.id != view.id));
        all.extend(with_panels);
        all
    }

    /// Writes one layout to the table it belongs in: that of panels once it is there or has any.
    pub fn put_layout(&self, view: SavedView) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            if view.panels.is_some() || self.is_panel_layout(view.id)? {
                return self.put_panel_row(LAYOUTS, &view);
            }
            self.edit_saved_view(view.id, |_| Some(view))
        })
    }

    /// Changes one stored layout. Nothing happens when it is not there.
    pub fn edit_layout(&self, id: u64, edit: impl FnOnce(&mut SavedView)) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            if self.is_panel_layout(id)? {
                let mut view = self.panel_layout(id).ok_or_else(|| newer(id))?;
                edit(&mut view);
                if view.id != id {
                    return Err(newer(id));
                }
                return self.put_panel_row(LAYOUTS, &view);
            }
            self.edit_saved_view(id, |mut view| {
                if let Some(view) = &mut view {
                    edit(view);
                }
                view
            })
        })
    }

    /// Removes one layout and what is shared within it. That of a layout with panels takes a chart
    /// layout of the same id along: an old copy of it another device brought back, which was not
    /// listed beside it.
    pub fn delete_layout(&self, id: u64) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            if self.is_panel_layout(id)? {
                self.delete_panel_row(LAYOUTS, id)?;
                for drawing in self.panel_drawings()? {
                    if drawing.scope == Scope::Layout(id) {
                        self.delete_panel_row(DRAWINGS, drawing.id)?;
                    }
                }
                if self.panel_row("saved_view", id)?.is_none() {
                    return Ok(());
                }
            }
            self.edit_saved_view(id, |_| None)
        })
    }

    /// Whether a chart layout may become one with panels under its own id. Not one that sync has
    /// told other devices about, be it on now or not: the next time it runs it would find the
    /// layout gone, have them delete theirs, and send nothing for it.
    pub fn can_convert_layout(&self, id: u64) -> rusqlite::Result<bool> {
        if record::SYNCED {
            return Ok(true);
        }
        if self.sync_state()?.is_some_and(|state| state.enabled) {
            return Ok(false);
        }
        let shared = self
            .synced_drawings()?
            .into_iter()
            .filter(|drawing| drawing.scope == Scope::Layout(id))
            .map(|drawing| drawing.id);
        Ok(!self.sync_knows_layout(id, shared)?)
    }

    /// Makes a stored chart layout one that can hold panels: same id, same content to the last
    /// field, and the drawings shared within it. All in one step, the new row before the old goes.
    pub fn convert_layout(&self, id: u64) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            if self.is_panel_layout(id)? {
                return Ok(());
            }
            if !self.can_convert_layout(id)? {
                return Err(rusqlite::Error::ToSqlConversionFailure(
                    crate::i18n::tr!(
                        "This layout is shared with your other devices, so it stays as it is."
                    )
                    .into(),
                ));
            }
            let Some(stored) = self.panel_row("saved_view", id)? else {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            };
            let mut layout: Value = serde_json::from_str(&stored).map_err(super::undecodable)?;
            if let Some(kept) = self.kept_of("saved_view")? {
                super::restore_kept(&kept, std::slice::from_mut(&mut layout));
            }
            let row = record::converted(id, layout);
            // A row that could not be read back would be a lost layout.
            record::decode(&row).ok_or_else(|| newer(id))?;
            self.insert_panel_row(LAYOUTS, id, &row.to_string())?;
            for drawing in self.synced_drawings()? {
                if drawing.scope == Scope::Layout(id) {
                    self.move_to_panel_drawings(drawing.id)?;
                }
            }
            // Only after the drawings have moved. This also removes the recovery records
            // for this id and preserves the order and records of the other layouts.
            self.edit_saved_view(id, |_| None)
        })
    }

    // MARK: Templates

    pub fn layout_templates(&self) -> Vec<SavedView> {
        self.panel_rows(TEMPLATES)
    }

    pub fn layout_template(&self, id: u64) -> Option<SavedView> {
        let row = self.panel_row(TEMPLATES, id).ok()??;
        stored_view(&id.to_string(), &row)
    }

    pub fn put_layout_template(&self, template: &SavedView) -> rusqlite::Result<()> {
        self.put_panel_row(TEMPLATES, template)
    }

    pub fn delete_layout_template(&self, id: u64) -> rusqlite::Result<()> {
        self.in_transaction(|| self.delete_panel_row(TEMPLATES, id))
    }

    // MARK: Drawings

    /// The drawings within layouts with panels. Rows of a newer version stay where they are.
    fn panel_drawings(&self) -> rusqlite::Result<Vec<SyncedDrawing>> {
        self.drawings_in(DRAWINGS, |payload| {
            record::decode_drawing(&serde_json::from_str(payload).ok()?)
        })
    }

    /// Every shared drawing: those of chart layouts and of every layout, and those within layouts
    /// with panels.
    pub fn shared_drawings(&self) -> rusqlite::Result<Vec<SyncedDrawing>> {
        let mut rows = self.synced_drawings()?;
        rows.extend(self.panel_drawings()?);
        Ok(rows)
    }

    /// Writes shared drawings, each to the table its reach belongs in.
    pub fn put_shared_drawings(&self, rows: &[SyncedDrawing]) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            let mut with_panels = HashSet::new();
            for row in rows {
                if let Scope::Layout(layout) = row.scope
                    && self.is_panel_layout(layout)?
                {
                    with_panels.insert(layout);
                }
            }
            for row in rows {
                let in_panel =
                    matches!(row.scope, Scope::Layout(layout) if with_panels.contains(&layout));
                self.put_shared_drawing(row, in_panel)?;
            }
            Ok(())
        })
    }

    /// A shared edit names only an id. If a pull or an older build brought a second
    /// drawing back under that id, neither one can safely be chosen or erased.
    fn synced_for_shared_edit(&self, id: u64) -> rusqlite::Result<Option<(Value, SyncedDrawing)>> {
        let Some(payload) = self.synced_payload(&id.to_string())? else {
            return Ok(None);
        };
        if self.panel_row(DRAWINGS, id)?.is_some() {
            return Err(newer(id));
        }
        let old: Value = serde_json::from_str(&payload).map_err(super::undecodable)?;
        let drawing = record::editable_drawing(&old)
            .filter(|drawing| drawing.id == id)
            .ok_or_else(|| newer(id))?;
        Ok(Some((old, drawing)))
    }

    /// The drawing keeps its extra fields across changes of scope. Only panel rows carry
    /// the panel format version. Both writes run in the caller's transaction.
    fn put_shared_drawing(&self, row: &SyncedDrawing, in_panel: bool) -> rusqlite::Result<()> {
        let key = row.id.to_string();
        let synced = self.synced_for_shared_edit(row.id)?;
        let mut edited = serde_json::to_value(row).map_err(unwritable)?;
        if let Some((old, drawing)) = &synced {
            let known = serde_json::to_value(drawing).map_err(unwritable)?;
            record::carry_unknown(old, &known, &mut edited);
            if !in_panel && old == &edited {
                return Ok(());
            }
        }

        let known_panel = |old: &Value| {
            record::decode_drawing(old)
                .filter(|known| known.id == row.id)
                .and_then(|known| record::encode_drawing(&known).ok())
        };
        if in_panel {
            let encoded = record::converted_drawing(edited);
            self.merge_panel_row(DRAWINGS, row.id, encoded, known_panel)?;
            if synced.is_some() {
                self.delete_synced_payload(&key)?;
            }
        } else {
            let panel = if synced.is_none() {
                self.panel_row(DRAWINGS, row.id)?
            } else {
                None
            };
            if let Some(payload) = &panel {
                let old: Value = serde_json::from_str(payload).map_err(super::undecodable)?;
                let known = known_panel(&old).ok_or_else(|| newer(row.id))?;
                record::carry_unknown(&old, &known, &mut edited);
            }
            self.write_synced_payload(&key, &edited.to_string())?;
            if panel.is_some() {
                self.delete_panel_row(DRAWINGS, row.id)?;
            }
        }
        Ok(())
    }

    pub fn remove_shared_drawings(&self, ids: &[u64]) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            for &id in ids {
                if self.synced_for_shared_edit(id)?.is_some() {
                    self.delete_synced_payload(&id.to_string())?;
                } else {
                    self.delete_panel_row(DRAWINGS, id)?;
                }
            }
            Ok(())
        })
    }

    /// Moves one drawing over with everything its row says.
    fn move_to_panel_drawings(&self, id: u64) -> rusqlite::Result<()> {
        if let Some(payload) = self.synced_payload(&id.to_string())? {
            let drawing = serde_json::from_str(&payload).map_err(super::undecodable)?;
            let row = record::converted_drawing(drawing);
            if self.panel_row(DRAWINGS, id)?.is_some() {
                return Err(newer(id));
            }
            self.insert_panel_row(DRAWINGS, id, &row.to_string())?;
            self.delete_synced_payload(&id.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
