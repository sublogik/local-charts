//! Drawings shared between charts, applied one row at a time: the later edit wins, and an edit
//! beats a delete. One for a layout this Mac does not hold is stored all the same: nothing shows
//! it until the layout is there.

use super::{
    EntityKind, EntityLink, LOCAL_UNREADABLE, Local, OutboxOp, Projected, RemoteRecord, Work,
    canonical_json, project_row_in, sha256_hex,
};
use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};
use crate::store::synced_drawing::TABLE;
use crate::sync::engine::SyncError;
use serde_json::Value;

const KIND: EntityKind = EntityKind::SyncedDrawing;

/// The row `value` holds, when it is one this version can show.
pub(super) fn row_of(value: &Value) -> Option<SyncedDrawing> {
    serde_json::from_value::<SyncedDrawing>(value.clone())
        .ok()
        .filter(SyncedDrawing::is_sound)
}

impl Work<'_> {
    /// Scan once for the whole batch, including shared rows that arrived with
    /// these layouts. Global drawings already show on both layouts.
    pub(super) fn copy_shared_drawings(&mut self) -> Result<(), SyncError> {
        if self.layout_copies.is_empty() {
            return Ok(());
        }
        let copies = std::mem::take(&mut self.layout_copies);
        let mut taken = self.store.known_synced_ids()?;
        let mut rows = Vec::new();
        for row in self.store.synced_drawings()? {
            if let Scope::Layout(original) = row.scope
                && let Some(layouts) = copies.get(&original)
            {
                for &layout in layouts {
                    // Several devices may hold the same losing layout when they
                    // see the conflict. They must upload the same copy, and never
                    // replace an edit or a removal that has already arrived.
                    let key = format!("layout.{layout}.shared.{}", row.id);
                    let hash = sha256_hex(key.as_bytes());
                    // 52 bits above FIRST_ID still fit in the exact JSON range.
                    let id = FIRST_ID + u64::from_str_radix(&hash[..13], 16).expect("hex digest");
                    if !taken.insert(id) || self.gone.contains(&format!("{}.{id}", KIND.prefix())) {
                        continue;
                    }
                    let mut copy = row.clone().with_id(id);
                    copy.scope = Scope::Layout(layout);
                    rows.push(copy);
                }
            }
        }
        if !rows.is_empty() {
            self.store.put_synced_drawings(&rows)?;
            self.report.tables.insert(TABLE.to_string());
        }
        Ok(())
    }

    /// This Mac's row `id`, in the local and the shared form.
    pub(super) fn synced_local(&self, id: &str) -> Result<Option<Local>, SyncError> {
        let Some(payload) = self.store.synced_payload(id)? else {
            return Ok(None);
        };
        let Some(entity) = project_row_in(self.ids, TABLE, id, &payload).pop() else {
            return Ok(None);
        };
        Ok(Some(Local {
            index: 0,
            row: serde_json::from_str(&payload).unwrap_or(Value::Null),
            projected_value: serde_json::from_slice(&entity.payload).unwrap_or(Value::Null),
            hash: entity.hash,
            local_id: id.to_string(),
        }))
    }

    pub(super) fn apply_synced_drawing(&mut self, record: &RemoteRecord) -> Result<(), SyncError> {
        let id = record.record.name.id.clone();
        if row_of(&record.value).is_none_or(|row| row.id.to_string() != id) {
            return self.keep(record, "invalid");
        }
        let local = self.synced_local(&id)?;
        // A row a newer version wrote here is not one to write over.
        if local.as_ref().is_some_and(|l| row_of(&l.row).is_none()) {
            return self.keep(record, LOCAL_UNREADABLE);
        }
        let meta = self.store.entity_meta(KIND, &id)?;
        let Some(value) = self.merged_value(record, KIND, &id, meta.as_ref(), local.as_ref())?
        else {
            return Ok(());
        };
        if row_of(&value).is_none() {
            return self.keep(record, "invalid");
        }
        // Linked first, so that writing what the cloud holds is not queued back to it.
        self.store.link_entity(&EntityLink {
            kind: KIND,
            sync_id: id.clone(),
            local_id: id.clone(),
            synced_hash: sha256_hex(&canonical_json(&record.value)),
            system_fields: record.system_fields.clone(),
            server_modified_ms: record.record.server_modified_ms,
            base_payload: None,
            revision: record.record.revision as i64,
            origin_device: record.record.origin_device.clone(),
            now_ms: self.ctx.now_ms,
        })?;
        if local.is_none_or(|local| local.projected_value != value) {
            let payload = String::from_utf8_lossy(&canonical_json(&value)).into_owned();
            self.store.write_synced_payload(&id, &payload)?;
            self.report.tables.insert(TABLE.to_string());
        }
        self.report.applied += 1;
        match row_of(&value).map(|row| row.scope) {
            Some(Scope::Layout(layout)) => self.return_with_layout(layout, KIND, &id),
            _ => Ok(()),
        }
    }

    pub(super) fn synced_drawing_readable(&self, id: &str) -> Result<bool, SyncError> {
        let Some(payload) = self.store.synced_payload(id)? else {
            return Ok(true);
        };
        Ok(serde_json::from_str::<Value>(&payload)
            .ok()
            .and_then(|value| row_of(&value))
            .is_some())
    }

    /// The layout id a synced drawing belongs to, if scoped to one layout (reading raw JSON as
    /// fallback so unreadable rows still coordinate with their layout).
    pub(super) fn synced_drawing_layout(&self, id: &str) -> Result<Option<u64>, SyncError> {
        let Some(payload) = self.store.synced_payload(id)? else {
            return Ok(None);
        };
        let Ok(value) = serde_json::from_str::<Value>(&payload) else {
            return Ok(None);
        };
        if let Some(row) = row_of(&value) {
            return Ok(match row.scope {
                Scope::Layout(layout_id) => Some(layout_id),
                Scope::Global => None,
            });
        }
        Ok(value
            .get("scope")
            .and_then(|scope| scope.get("layout"))
            .and_then(Value::as_u64))
    }

    /// Whether deleting this synced drawing can safely run now: a layout-scoped drawing waits
    /// alongside its layout while `saved_view` holds an unreadable row.
    pub(super) fn synced_drawing_writable(&mut self, id: &str) -> Result<bool, SyncError> {
        if !self.synced_drawing_readable(id)? {
            return Ok(false);
        }
        if self.synced_drawing_layout(id)?.is_some() {
            return self.table_writable("saved_view");
        }
        Ok(true)
    }

    pub(super) fn delete_synced_drawing(
        &mut self,
        name: &crate::sync::record::RecordName,
        as_of_ms: i64,
        delete_seq: Option<i64>,
    ) -> Result<(), SyncError> {
        let id = name.id.as_str();
        if let Some(layout_id) = self.synced_drawing_layout(id)?
            && self.kept_layouts.contains(&layout_id)
        {
            if self.synced_drawing_readable(id)? {
                self.bring_back(KIND, id)?;
            } else {
                self.store.forget_synced(KIND, id)?;
            }
            self.report.kept_local += 1;
            return Ok(());
        }
        if !self.synced_drawing_writable(id)? {
            return self.keep_deletion_at(name, as_of_ms, delete_seq);
        }
        let Some(local) = self.synced_local(id)? else {
            return self.gone_on_both_sides(KIND, id, None);
        };
        let meta = self.store.entity_meta(KIND, id)?;
        let edited_since = meta.is_none_or(|m| m.synced_hash.as_deref() != Some(&*local.hash))
            || self
                .store
                .outbox_entry(KIND, id)?
                .is_some_and(|row| row.op == OutboxOp::Upsert);
        if edited_since {
            self.report.kept_local += 1;
            return self.bring_back(KIND, id);
        }
        self.drop_synced(id)
    }

    /// Removes a row another Mac removed, without telling it back.
    pub(super) fn drop_synced(&mut self, id: &str) -> Result<(), SyncError> {
        self.store.tombstone_entity(KIND, id, id, self.ctx.now_ms)?;
        self.store.cancel_outbox(KIND, id)?;
        self.store.delete_synced_payload(id)?;
        self.report.tables.insert(TABLE.to_string());
        self.report.applied += 1;
        Ok(())
    }

    /// What is shared within the charts of `layout`: it goes with it, or stays with it.
    pub(super) fn shared_on(&self, layout: &str) -> Result<Vec<Projected>, SyncError> {
        let Ok(layout) = layout.parse::<u64>() else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for row in self.store.synced_drawings()? {
            let id = row.id.to_string();
            if row.scope == Scope::Layout(layout)
                && let Some(payload) = self.store.synced_payload(&id)?
            {
                found.extend(project_row_in(self.ids, TABLE, &id, &payload));
            }
        }
        Ok(found)
    }
}
