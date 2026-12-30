//! Applies fetched changes to the local stores, as one transaction.
//!
//! The rules this layer enforces:
//! * Every remote row is checked against this version's own model before it is written, and a
//!   table holding a row this version cannot read is never rewritten. What cannot be applied is
//!   kept in the inbox, not dropped.
//! * Before writing, the entity is recorded as "the cloud holds exactly this", so the write is
//!   not mistaken for a local edit and echoed back. Only what a merge added on top is uploaded.
//! * An edit beats a delete, whether the delete was fetched or is still queued here, and a Mac's
//!   Favorites list is never deleted by another Mac.
//! * Nothing is acknowledged to the core until the whole batch committed.
//!
//! This file holds the batch, the working copy of the tables, the dispatch by kind and the delete
//! of a plain row. Each kind's rules are in its own file (`simple`, `asset`, `script`, `alert`,
//! `layout`, `drawing`, `synced`, `paper`, `portfolio`); `retry` looks again at what the inbox kept.

use super::core::{RemoteBatch, RemoteRecord};
use super::merge::{Outcome, Side, Stamp, base_with_unanswered, conflict_copy_name, merge};
use crate::model::encoding::sha256_hex;
use crate::store::Store;
pub use crate::store::sync::DELETE_PENDING;
use crate::store::sync::{
    CATEGORY_OFF, CloudVersion, ConflictRecord, EntityLink, EntityMeta, InboxRecord, Load,
    OutboxOp, row_decodes,
};
use crate::sync::engine::SyncError;
use crate::sync::record::policy::{EntityKind, Merge, category_of, merge_of, setting_is_portable};
use crate::sync::record::project::{
    Projected, canonical_json, project_row_in, project_setting, project_transaction,
};
use crate::sync::record::scripts::ScriptSink;
use crate::sync::record::{FAVORITES_ID, RecordName};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod alert;
mod asset;
mod drawing;
mod layout;
mod paper;
mod portfolio;
mod retry;
mod script;
mod simple;
mod synced;

/// Why a fetched record was kept in the inbox, for the reasons an update can fix.
pub const UNKNOWN_TYPE: &str = "unknown_type";
pub const NEWER_SCHEMA: &str = "newer_schema";
/// A record this version cannot make a row of. Often it is one a newer version wrote under the
/// same schema number, naming something this one does not have (a new data source).
pub const INVALID: &str = "invalid";
/// The setting naming the version that last looked at the [`INVALID`] records again.
pub const INVALID_SEEN_BY: &str = "sync.invalid_seen_by";
/// A record kept because a table holds a row this version cannot read, so it cannot be rewritten.
pub const LOCAL_UNREADABLE: &str = "local_unreadable";
/// A transaction or drawing kept until its portfolio or layout is here.
pub const ORPHAN: &str = "orphan";

/// Who is applying, and when. Passed in so applying is deterministic under test.
#[derive(Debug, Clone)]
pub struct ApplyCtx {
    pub device_id: String,
    pub device_name: String,
    pub now_ms: i64,
    /// `YYYY-MM-DD`, for naming conflict copies.
    pub date: String,
}

/// A record kept in the inbox, ready to be applied again.
pub fn remote_from_inbox(entry: &InboxRecord) -> Option<RemoteRecord> {
    let name = RecordName::parse(&entry.record_name)?;
    let value = serde_json::from_slice::<Value>(&entry.payload).ok()?;
    Some(RemoteRecord {
        record: crate::sync::record::SyncRecord {
            name,
            schema_version: entry.schema_version,
            revision: entry.revision,
            origin_device: entry.origin_device.clone(),
            modified_ms: entry.modified_ms,
            server_modified_ms: entry.server_modified_ms,
            payload: entry.payload.clone(),
        },
        value,
        system_fields: entry.system_fields.clone().unwrap_or_default(),
    })
}

/// What changed, so live owners (the watchlist store, the template stores) can reload.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    pub tables: BTreeSet<String>,
    pub settings: BTreeSet<String>,
    pub applied: usize,
    pub kept_local: usize,
    pub inboxed: usize,
    pub conflicts: usize,
    /// Alert changes queued for whichever process owns alert evaluation.
    pub alert_commands: usize,
}

pub fn apply_batch(
    store: &Store,
    scripts: &mut dyn ScriptSink,
    batch: &RemoteBatch,
    ctx: &ApplyCtx,
) -> Result<ApplyReport, SyncError> {
    store.in_transaction(|| {
        let mut work = Work::new(store, scripts, ctx);
        work.gone
            .extend(batch.deletions.iter().map(RecordName::render));
        let kept = store.inbox()?.into_iter();
        work.gone.extend(
            kept.filter(|entry| entry.reason == DELETE_PENDING)
                .map(|entry| entry.record_name),
        );
        let copies = batch.records.iter().filter(|r| r.is_derived_copy());
        work.copied
            .extend(copies.map(|r| r.record.origin_device.clone()));
        let mut delete_marks = work.store.delete_marks_for(batch.id)?;
        let mut records: Vec<&RemoteRecord> = batch.records.iter().collect();
        // Drawings in id order, so a fresh Mac stacks them in the order they were drawn.
        records.sort_by_key(|r| {
            (
                r.record.name.kind.prefix(),
                // A copy takes its drawings from the version it was, before that is replaced.
                !r.is_derived_copy(),
                r.record.name.layout_drawing_parts().unwrap_or_default(),
                r.record.name.id.clone(),
            )
        });
        for record in records {
            work.apply_record(record)?;
        }
        // The drawing records follow their layouts. Copy them before a deletion can
        // take the originals, in the same transaction as the layouts and outbox.
        work.copy_shared_drawings()?;
        // Merge newly-writable pending deletions ahead of fresh ones so parent records (Layouts
        // and Portfolios) run before any child deletion and duplicate fresh deletions never
        // overwrite a pending deletion's original arrival timestamp or sequence across clock jumps.
        let (ready_pending, mut pending_deletes) = work.ready_pending_deletions()?;
        let mut deletions: Vec<(RecordName, i64, Option<i64>, bool)> = ready_pending
            .into_iter()
            .map(|(name, as_of_ms, event_seq)| (name, as_of_ms, event_seq, true))
            .collect();
        deletions.extend(batch.deletions.iter().cloned().map(|name| {
            let rendered = name.render();
            let (as_of_ms, event_seq) = delete_marks
                .remove(&rendered)
                .map_or((work.ctx.now_ms, None), |(ms, seq)| (ms, Some(seq)));
            (name, as_of_ms, event_seq, false)
        }));
        deletions.sort_by_key(|(name, as_of_ms, _, is_pending)| {
            (deletion_order(name), !*is_pending, *as_of_ms)
        });
        let mut seen = std::collections::HashSet::new();
        for (name, as_of_ms, event_seq, _) in deletions {
            let rendered = name.render();
            if seen.insert(rendered.clone()) {
                let (effective_ms, effective_seq) = pending_deletes
                    .remove(&rendered)
                    .unwrap_or((as_of_ms, event_seq));
                work.apply_deletion_at(&name, effective_ms, effective_seq)?;
            }
        }
        work.retry_local_unreadable()?;
        work.retry_set_aside()?;
        work.retry_category_off()?;
        work.retry_orphans()?;
        work.retry_orphan_transactions()?;
        work.retry_held_ledgers()?;
        work.retry_busy_scripts()?;
        work.finish_ledgers()?;
        // A retry from the inbox can itself have made a conflict copy.
        work.copy_shared_drawings()?;
        work.flush()?;
        work.drop_settled_edits()?;
        work.flush_ledger_history()?;
        work.store.clear_delete_marks_for(batch.id)?;
        Ok(work.report)
    })
}

/// Layouts go first: a layout's drawings follow it, and a kept layout keeps its drawings.
/// Portfolios too: a portfolio that is kept keeps its transactions.
fn deletion_order(name: &RecordName) -> (bool, bool) {
    (
        name.kind != EntityKind::Layout,
        name.kind != EntityKind::Portfolio,
    )
}

/// The local side of one entity.
struct Local {
    /// Index into the table's rows; unused for settings.
    index: usize,
    row: Value,
    projected_value: Value,
    hash: String,
    local_id: String,
}

struct Work<'a> {
    store: &'a Store,
    scripts: &'a mut dyn ScriptSink,
    ctx: &'a ApplyCtx,
    tables: HashMap<&'static str, Vec<Value>>,
    writable: HashMap<&'static str, bool>,
    dirty: BTreeSet<&'static str>,
    settings: BTreeMap<String, Option<Value>>,
    disabled: std::collections::HashSet<crate::sync::record::policy::Category>,
    report: ApplyReport,
    ids: crate::sync::record::ids::IdSpace,
    ledger: portfolio::Ledger,
    /// What the workspace no longer holds, as this batch or a deletion kept from an earlier one
    /// says.
    gone: HashSet<String>,
    /// The records applied, with the tag of each.
    arrived: Vec<(RecordName, Vec<u8>)>,
    /// The layout versions this batch brings a copy of, by their hash.
    copied: HashSet<String>,
    /// Each original layout and the copies that need their own shared drawings.
    layout_copies: HashMap<u64, Vec<u64>>,
    kept_layouts: HashSet<u64>,
}

pub fn table_of(kind: EntityKind) -> Option<&'static str> {
    match kind {
        EntityKind::Watchlist => Some("watchlist"),
        EntityKind::ChartTemplate => Some("chart_template"),
        EntityKind::EditorTheme => Some("editor_theme"),
        EntityKind::AppTheme => Some("app_theme"),
        EntityKind::DrawingTemplate => Some("drawing_template"),
        EntityKind::Layout | EntityKind::LayoutDrawing => Some("saved_view"),
        EntityKind::DrawingAsset => Some("drawing_asset"),
        EntityKind::SyncedDrawing => Some(crate::store::synced_drawing::TABLE),
        EntityKind::Alert => Some("price_alert"),
        EntityKind::Portfolio => Some("portfolio"),
        EntityKind::PortfolioTransaction => Some(portfolio::TRANSACTIONS),
        EntityKind::Setting | EntityKind::Script | EntityKind::PaperAccount => None,
    }
}

impl<'a> Work<'a> {
    fn new(store: &'a Store, scripts: &'a mut dyn ScriptSink, ctx: &'a ApplyCtx) -> Self {
        Self {
            store,
            scripts,
            ctx,
            tables: HashMap::new(),
            writable: HashMap::new(),
            dirty: BTreeSet::new(),
            settings: BTreeMap::new(),
            disabled: store.disabled_categories(),
            report: ApplyReport::default(),
            ids: store.id_space(),
            ledger: portfolio::Ledger::default(),
            gone: HashSet::new(),
            arrived: Vec::new(),
            copied: HashSet::new(),
            layout_copies: HashMap::new(),
            kept_layouts: HashSet::new(),
        }
    }

    // MARK: Table access

    /// Whether every existing row of the table is one this version can read and rewrite.
    fn table_writable(&mut self, table: &'static str) -> Result<bool, SyncError> {
        if let Some(known) = self.writable.get(table) {
            return Ok(*known);
        }
        let ok = match self.store.raw_rows(table) {
            Ok(rows) => rows.iter().all(|row| row_decodes(table, &row.to_string())),
            Err(_) => false,
        };
        self.writable.insert(table, ok);
        Ok(ok)
    }

    fn rows(&mut self, table: &'static str) -> Result<&mut Vec<Value>, SyncError> {
        if !self.tables.contains_key(table) {
            let rows = self.store.raw_rows(table)?;
            self.tables.insert(table, rows);
        }
        Ok(self.tables.get_mut(table).expect("just inserted"))
    }

    fn row_id(row: &Value) -> String {
        match row.get("id") {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        }
    }

    fn find_local(&mut self, kind: EntityKind, sync_id: &str) -> Result<Option<Local>, SyncError> {
        if kind == EntityKind::Setting {
            let current = match self.settings.get(sync_id) {
                Some(pending) => pending.clone(),
                None => self.store.raw_setting(sync_id)?,
            };
            let Some(row) = current else { return Ok(None) };
            let projected = if self.settings.contains_key(sync_id) {
                // Pending settings are still in their portable form.
                project_setting(sync_id, &row.to_string())
            } else {
                self.store
                    .project_local_setting(sync_id, Some(&row.to_string()))?
            };
            let Some(projected) = projected else {
                return Ok(None);
            };
            return Ok(Some(Local {
                index: 0,
                projected_value: serde_json::from_slice(&projected.payload).unwrap_or(Value::Null),
                hash: projected.hash,
                local_id: sync_id.to_string(),
                row,
            }));
        }
        // One row at a time: loading the table would read every shared drawing.
        if kind == EntityKind::SyncedDrawing {
            return self.synced_local(sync_id);
        }
        let Some(table) = table_of(kind) else {
            return Ok(None);
        };
        let ids = self.ids;
        let rows = self.rows(table)?;
        let favorites = kind == EntityKind::Watchlist && sync_id == FAVORITES_ID;
        for (index, row) in rows.iter().enumerate() {
            let id = Self::row_id(row);
            // An entity's sync id is its row id (apart from the Favorites list, found by its
            // flag), so only the matching row needs projecting. Without this, applying n records
            // would project n rows n times.
            if favorites {
                if row.get("is_favorites").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
            } else if kind != EntityKind::LayoutDrawing {
                // Only portfolios have counter ids that change on the way out.
                let row_sync_id = if matches!(
                    kind,
                    EntityKind::Portfolio | EntityKind::PortfolioTransaction
                ) {
                    ids.to_global_string(&id)
                } else {
                    id.clone()
                };
                if row_sync_id != sync_id {
                    continue;
                }
            }
            let entities = if kind == EntityKind::PortfolioTransaction {
                project_transaction(ids, &id, &row.to_string())
                    .into_iter()
                    .collect()
            } else {
                project_row_in(ids, table, &id, &row.to_string())
            };
            for entity in entities {
                if entity.kind == kind && entity.sync_id == sync_id {
                    return Ok(Some(Local {
                        index,
                        projected_value: serde_json::from_slice(&entity.payload)
                            .unwrap_or(Value::Null),
                        hash: entity.hash,
                        local_id: id,
                        row: row.clone(),
                    }));
                }
            }
        }
        Ok(None)
    }

    fn put_row(
        &mut self,
        table: &'static str,
        index: Option<usize>,
        row: Value,
    ) -> Result<(), SyncError> {
        let rows = self.rows(table)?;
        match index {
            Some(index) => rows[index] = row,
            None => rows.push(row),
        }
        self.dirty.insert(table);
        self.report.tables.insert(table.to_string());
        Ok(())
    }

    fn remove_row(&mut self, table: &'static str, index: usize) -> Result<(), SyncError> {
        self.rows(table)?.remove(index);
        self.dirty.insert(table);
        self.report.tables.insert(table.to_string());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), SyncError> {
        let dirty: Vec<_> = self.dirty.iter().copied().collect();
        for table in dirty {
            let rows = self.tables.get(table).cloned().unwrap_or_default();
            self.store.write_raw_rows(table, &rows)?;
        }
        for (key, mut value) in std::mem::take(&mut self.settings) {
            // The batch may have just assigned Favorites its first local id.
            if let Some(setting) = &mut value {
                self.store.map_favorites_display(
                    &key,
                    setting,
                    crate::sync::record::ids::Direction::ToLocal,
                )?;
            }
            self.store.write_raw_setting(&key, value.as_ref())?;
            self.report.settings.insert(key);
        }
        Ok(())
    }

    // MARK: Inbox

    fn keep(&mut self, record: &RemoteRecord, reason: &str) -> Result<(), SyncError> {
        self.store.put_inbox(
            &InboxRecord {
                record_name: record.record.name.render(),
                entity_type: record.record.name.kind.prefix().to_string(),
                schema_version: record.record.schema_version,
                reason: reason.to_string(),
                payload: record.record.payload.clone(),
                system_fields: Some(record.system_fields.clone()),
                revision: record.record.revision,
                origin_device: record.record.origin_device.clone(),
                modified_ms: record.record.modified_ms,
                server_modified_ms: record.record.server_modified_ms,
                event_seq: None,
            },
            self.ctx.now_ms,
        )?;
        self.report.inboxed += 1;
        Ok(())
    }

    // MARK: Records

    fn apply_record(&mut self, record: &RemoteRecord) -> Result<(), SyncError> {
        // A late copy of a version iCloud has since replaced says nothing: not that another Mac
        // edited what is queued for deletion here, nor what a waiting edit should be merged with.
        let name = &record.record.name;
        if self
            .store
            .is_late_copy(&name.render(), record.record.server_modified_ms)?
        {
            self.report.kept_local += 1;
            return Ok(());
        }
        // What was kept of this record is out of date: this copy replaces it, and is kept in
        // turn if it cannot be applied either. A stale one left behind would be applied by a
        // later update over what came after it.
        self.store.remove_inbox(&record.record.name.render())?;
        // A category the user switched off waits in the inbox, to be applied if it is switched on.
        let name = &record.record.name;
        if self.disabled.contains(&category_of(name.kind, &name.id)) {
            return self.keep(record, CATEGORY_OFF);
        }
        // What was changed here since a version this device sent is newer than it.
        if self
            .store
            .recognise_own(&record.record, &record.value, &record.system_fields)?
            && self
                .store
                .outbox_entry(name.kind, &name.id)?
                .is_some_and(|row| row.op == OutboxOp::Upsert)
        {
            self.report.kept_local += 1;
            return Ok(());
        }
        self.save_layout_drawn_on(record)?;
        if self.queued_delete_stands(record)? {
            return Ok(());
        }
        self.arrived
            .push((record.record.name.clone(), record.system_fields.clone()));
        self.apply_kind(record)
    }

    /// An edit that was waiting and lost to the version that arrived, or was the same, is not sent.
    /// It would look like a new change to whoever has changed the item since.
    fn drop_settled_edits(&mut self) -> Result<(), SyncError> {
        for (name, system_fields) in std::mem::take(&mut self.arrived) {
            if let Some(row) = self.store.outbox_entry(name.kind, &name.id)?
                && row.op == OutboxOp::Upsert
                && let Some(meta) = self.store.entity_meta(name.kind, &name.id)?
                && meta.system_fields.as_ref() == Some(&system_fields)
                && let Load::Found(entity) = self.store.load_projected(name.kind, &name.id)?
                && meta.synced_hash.as_ref() == Some(&entity.hash)
            {
                self.store.remove_outbox(row.seq)?;
            }
        }
        Ok(())
    }

    fn apply_kind(&mut self, record: &RemoteRecord) -> Result<(), SyncError> {
        match record.record.name.kind {
            EntityKind::Watchlist
            | EntityKind::ChartTemplate
            | EntityKind::DrawingTemplate
            | EntityKind::EditorTheme
            | EntityKind::AppTheme
            | EntityKind::Portfolio
            | EntityKind::Setting => self.apply_simple(record),
            EntityKind::PortfolioTransaction => self.apply_transaction(record),
            EntityKind::Layout => self.apply_layout(record),
            EntityKind::LayoutDrawing => self.apply_drawing(record),
            EntityKind::SyncedDrawing => self.apply_synced_drawing(record),
            EntityKind::DrawingAsset => self.apply_asset(record),
            EntityKind::Alert => self.apply_alert(record),
            EntityKind::Script => self.apply_script(record),
            EntityKind::PaperAccount => self.apply_paper(record),
        }
    }

    /// Whether this is the content of the record that this Mac last agreed on with the cloud.
    fn already_seen(&self, record: &RemoteRecord) -> Result<bool, SyncError> {
        let name = &record.record.name;
        let seen = self
            .store
            .entity_meta(name.kind, &name.id)?
            .and_then(|meta| meta.synced_hash);
        Ok(seen == Some(sha256_hex(&canonical_json(&record.value))))
    }

    /// Someone drew on a layout after this Mac last saw it, and its delete is queued here. Drawing
    /// on a layout is editing it, so the delete is withdrawn. The layout is fetched again, since
    /// only the drawing is sent.
    fn save_layout_drawn_on(&mut self, record: &RemoteRecord) -> Result<(), SyncError> {
        let name = &record.record.name;
        let layout = match name.kind {
            EntityKind::LayoutDrawing => name.layout_drawing_parts().map(|(layout, ..)| layout),
            EntityKind::SyncedDrawing => record
                .value
                .pointer("/scope/layout")
                .and_then(Value::as_u64),
            _ => None,
        };
        let Some(layout) = layout.map(|id| id.to_string()) else {
            return Ok(());
        };
        if self.store.delete_queued(EntityKind::Layout, &layout)? && !self.already_seen(record)? {
            self.store.withdraw_delete(EntityKind::Layout, &layout)?;
            self.store.owe_refetch()?;
        }
        Ok(())
    }

    /// A fetched record meets a delete queued here. As this Mac last saw it, nobody has edited
    /// it and the delete stands; changed, the edit wins and the delete is withdrawn.
    fn queued_delete_stands(&mut self, record: &RemoteRecord) -> Result<bool, SyncError> {
        let name = &record.record.name;
        if !self.store.delete_queued(name.kind, &name.id)? {
            return Ok(false);
        }
        let seen = self.already_seen(record)?;
        if seen {
            // It is this version that the delete is for, by whatever tag it has now.
            self.store.set_system_fields(
                name.kind,
                &name.id,
                CloudVersion {
                    system_fields: &record.system_fields,
                    server_modified_ms: record.record.server_modified_ms,
                },
            )?;
        }
        // What a drawing or a transaction was deleted along with: its layout or portfolio.
        let parent = match name.kind {
            EntityKind::LayoutDrawing => name
                .layout_drawing_parts()
                .map(|(layout, ..)| (EntityKind::Layout, layout.to_string())),
            EntityKind::SyncedDrawing => record
                .value
                .pointer("/scope/layout")
                .and_then(Value::as_u64)
                .map(|layout| (EntityKind::Layout, layout.to_string())),
            EntityKind::PortfolioTransaction => record
                .value
                .get("portfolio_id")
                .and_then(Value::as_u64)
                .map(|portfolio| (EntityKind::Portfolio, portfolio.to_string())),
            _ => None,
        };
        if let Some((kind, id)) = parent {
            // Alone it cannot bring back what it was deleted with.
            if self.store.delete_queued(kind, &id)? {
                return Ok(true);
            }
            let revived = match name.kind {
                EntityKind::PortfolioTransaction => self.store.revival_covers(&id, &name.id),
                EntityKind::SyncedDrawing => self.store.layout_revival_covers(&id, &name.id),
                _ => false,
            };
            if revived {
                self.store.withdraw_delete(name.kind, &name.id)?;
                return Ok(false);
            }
        }
        if seen {
            return Ok(true);
        }
        self.store.withdraw_delete(name.kind, &name.id)?;
        Ok(false)
    }

    /// What an entity should become when the cloud's version meets this Mac's, in the shared
    /// (not the local) form. `None` when this Mac already holds something newer.
    fn merged_value(
        &mut self,
        record: &RemoteRecord,
        kind: EntityKind,
        id: &str,
        meta: Option<&EntityMeta>,
        local: Option<&Local>,
    ) -> Result<Option<Value>, SyncError> {
        let remote_hash = sha256_hex(&canonical_json(&record.value));
        let value = match local {
            None => record.value.clone(),
            Some(local) if local.hash == remote_hash => record.value.clone(),
            Some(local) => {
                let unchanged = meta.is_some_and(|m| {
                    !m.deleted && m.synced_hash.as_deref() == Some(local.hash.as_str())
                });
                // We already hold something newer than this record: ignore the stale one.
                if unchanged && meta.is_some_and(|m| m.holds_newer(&record.record)) {
                    self.report.kept_local += 1;
                    return Ok(None);
                }
                // The same as was agreed on is a change if something else was sent in between.
                let unanswered = self.store.unanswered(kind, id)?;
                if unchanged && unanswered.is_empty() {
                    record.value.clone()
                } else {
                    let base: Option<Value> = (merge_of(kind, id) == Merge::ThreeWay)
                        .then(|| meta.and_then(|m| m.base_payload.as_deref()))
                        .flatten()
                        .and_then(|bytes| serde_json::from_slice(bytes).ok());
                    let base = base_with_unanswered(base, &unanswered, &record.value);
                    let modified = self
                        .store
                        .outbox_entry(kind, id)?
                        .map_or(self.ctx.now_ms, |row| row.queued_ms);
                    let local_stamp = Stamp::new(
                        meta.map_or(1, |m| m.revision.max(1)) as u64,
                        modified,
                        self.ctx.device_id.clone(),
                    );
                    let remote_stamp = Stamp::new(
                        record.record.revision,
                        record.record.modified_ms,
                        record.record.origin_device.clone(),
                    );
                    match merge(
                        kind,
                        base.as_ref(),
                        Side {
                            value: &local.projected_value,
                            stamp: local_stamp,
                        },
                        Side {
                            value: &record.value,
                            stamp: remote_stamp,
                        },
                    ) {
                        Outcome::Resolved(value) | Outcome::Conflict { winner: value, .. } => value,
                    }
                }
            }
        };
        Ok(Some(value))
    }

    /// Whether the cloud has been given this content, and nothing is queued to send it again.
    fn is_sent(&self, entity: &Projected) -> Result<bool, SyncError> {
        let meta = self.store.entity_meta(entity.kind, &entity.sync_id)?;
        let agreed = meta
            .is_some_and(|m| !m.deleted && m.synced_hash.as_deref() == Some(entity.hash.as_str()));
        Ok(agreed
            && self
                .store
                .outbox_entry(entity.kind, &entity.sync_id)?
                .is_none_or(|row| row.op != OutboxOp::Upsert))
    }

    fn is_gone(&self, entity: &Projected) -> bool {
        self.gone
            .contains(&format!("{}.{}", entity.kind.prefix(), entity.sync_id))
    }

    /// Whether a layout's deletion was made without knowing of this drawing on it: it has not been
    /// sent as it is now, or it was drawn here and the cloud holds it still.
    fn unknown_to_deletion(&self, drawing: &Projected) -> Result<bool, SyncError> {
        if !self.is_sent(drawing)? {
            return Ok(true);
        }
        Ok(!self.is_gone(drawing)
            && self
                .store
                .entity_meta(drawing.kind, &drawing.sync_id)?
                .is_some_and(|meta| meta.origin_device == self.ctx.device_id))
    }

    /// Uploads an item again that was deleted elsewhere and stays. What was agreed on is still
    /// noted, to tell who changed it since if it is brought back elsewhere too.
    fn bring_back(&mut self, kind: EntityKind, id: &str) -> Result<(), SyncError> {
        self.store.clear_system_fields(kind, id)?;
        Ok(self.store.queue_entity_upsert(kind, id, id)?)
    }

    /// A drawing deleted elsewhere that is not here either. Deleted on its own here, that is still
    /// to be sent: elsewhere it may have gone with its layout and come back with it, and what this
    /// device last saw of it tells that from an edit.
    fn gone_on_both_sides(
        &mut self,
        kind: EntityKind,
        id: &str,
        layout: Option<u64>,
    ) -> Result<(), SyncError> {
        let with_layout = match layout {
            Some(layout) => self
                .store
                .delete_queued(EntityKind::Layout, &layout.to_string())?,
            None => false,
        };
        if self.store.delete_queued(kind, id)? && !with_layout {
            return Ok(self.store.clear_system_fields(kind, id)?);
        }
        Ok(self.store.tombstone_entity(kind, id, id, self.ctx.now_ms)?)
    }

    /// A drawing that arrives on a layout this device is bringing back is uploaded again with it:
    /// the deletion the layout outlives may be about to take the drawing.
    fn return_with_layout(
        &mut self,
        layout: u64,
        kind: EntityKind,
        id: &str,
    ) -> Result<(), SyncError> {
        let layout = layout.to_string();
        let queued = self.store.outbox_entry(EntityKind::Layout, &layout)?;
        let meta = self.store.entity_meta(EntityKind::Layout, &layout)?;
        if queued.is_some_and(|row| row.op == OutboxOp::Upsert)
            && meta.is_some_and(|meta| meta.system_fields.is_none())
        {
            self.bring_back(kind, id)?;
        }
        Ok(())
    }

    /// A transaction or drawing that goes with its portfolio or layout although iCloud still
    /// holds it, since the Mac that deleted the parent did not have it. iCloud does not send an
    /// unchanged record again, so a copy waits in the inbox, as one that arrived before its parent
    /// does: the parent's return brings it back, and the record's own deletion drops the copy.
    fn set_aside_child(&mut self, child: &Projected) -> Result<(), SyncError> {
        let meta = self.store.entity_meta(child.kind, &child.sync_id)?;
        let Some(meta) =
            meta.filter(|meta| !meta.deleted && meta.synced_hash.as_deref() == Some(&child.hash))
        else {
            return Ok(());
        };
        let Some(name) = RecordName::new(child.kind, child.sync_id.clone()) else {
            return Ok(());
        };
        self.store.put_inbox_copy(
            &InboxRecord {
                record_name: name.render(),
                entity_type: child.kind.prefix().to_string(),
                schema_version: crate::sync::record::SCHEMA_VERSION,
                reason: ORPHAN.to_string(),
                payload: child.payload.clone(),
                system_fields: meta.system_fields,
                revision: meta.revision.max(1) as u64,
                origin_device: meta.origin_device,
                modified_ms: meta.cloud_modified_ms.unwrap_or(self.ctx.now_ms),
                server_modified_ms: meta.server_modified_ms,
                event_seq: None,
            },
            self.ctx.now_ms,
        )?;
        Ok(())
    }

    /// Keeps a deletion that cannot be applied yet, by name, so a checkpoint that moves on
    /// does not leave the item here to be uploaded again.
    pub(super) fn keep_deletion_at(
        &mut self,
        name: &RecordName,
        modified_ms: i64,
        event_seq: Option<i64>,
    ) -> Result<(), SyncError> {
        let seq = match event_seq {
            Some(seq) => seq,
            None => self.store.next_sync_event_seq()?,
        };
        self.store.put_inbox(
            &InboxRecord::deletion(name, modified_ms, seq),
            self.ctx.now_ms,
        )?;
        self.report.inboxed += 1;
        Ok(())
    }

    fn deletion_writable(&mut self, kind: EntityKind, sync_id: &str) -> Result<bool, SyncError> {
        match kind {
            EntityKind::Portfolio | EntityKind::PortfolioTransaction => Ok(self
                .table_writable("portfolio")?
                && self.table_writable(portfolio::TRANSACTIONS)?),
            EntityKind::PaperAccount => {
                let local_id = self.ids.to_local_string(sync_id);
                self.paper_writable(&local_id)
            }
            EntityKind::SyncedDrawing => self.synced_drawing_writable(sync_id),
            _ => match table_of(kind) {
                Some(table) => self.table_writable(table),
                None => Ok(true),
            },
        }
    }

    fn apply_deletion_at(
        &mut self,
        name: &RecordName,
        as_of_ms: i64,
        delete_seq: Option<i64>,
    ) -> Result<(), SyncError> {
        let (kind, id) = (name.kind, name.id.as_str());
        // A copy set aside is for a record that still exists: it must not come back later.
        self.store.remove_inbox(&name.render())?;
        if kind == EntityKind::Setting && !setting_is_portable(id) {
            // A setting this version keeps on the Mac is not deleted, or tracked, from iCloud.
            return Ok(());
        }
        if self.disabled.contains(&category_of(kind, id)) {
            // Applied if the category returns, where an edit made here meanwhile still beats it.
            return self.keep_deletion_at(name, as_of_ms, delete_seq);
        }
        // Deleted here too and not sent yet. It goes only after one more fetch, so what is
        // uploaded again in between is seen rather than deleted.
        if let Some(queued) = self.store.outbox_entry(kind, id)?
            && queued.op == OutboxOp::Delete
        {
            self.store.renumber_outbox(&[queued.seq])?;
        }
        match kind {
            EntityKind::Layout => return self.delete_layout(name, as_of_ms, delete_seq),
            EntityKind::LayoutDrawing => return self.delete_drawing(name, as_of_ms, delete_seq),
            EntityKind::SyncedDrawing => {
                return self.delete_synced_drawing(name, as_of_ms, delete_seq);
            }
            EntityKind::Alert => return self.delete_alert(id),
            EntityKind::Script => return self.delete_script(id),
            EntityKind::PortfolioTransaction => {
                return self.delete_transaction(name, as_of_ms, delete_seq);
            }
            EntityKind::PaperAccount => return self.delete_paper(name, as_of_ms, delete_seq),
            EntityKind::DrawingAsset => return self.keep_asset(id),
            _ => {}
        }
        if !self.deletion_writable(kind, id)? {
            return self.keep_deletion_at(name, as_of_ms, delete_seq);
        }
        let meta = self.store.entity_meta(kind, id)?;
        let Some(local) = self.find_local(kind, id)? else {
            self.store.tombstone_entity(kind, id, id, self.ctx.now_ms)?;
            return Ok(());
        };
        let edited_since = meta
            .as_ref()
            .is_none_or(|m| m.synced_hash.as_deref() != Some(local.hash.as_str()))
            || self
                .store
                .outbox_entry(kind, id)?
                .is_some_and(|row| row.op == OutboxOp::Upsert);
        let is_favorites = id == FAVORITES_ID;
        // A transaction added here, which the Mac that deleted the portfolio cannot have seen, is an edit.
        let new_transactions = kind == EntityKind::Portfolio
            && match local.row.get("id").and_then(Value::as_u64) {
                Some(portfolio) => self.has_unseen_transactions(portfolio, as_of_ms, delete_seq)?,
                None => false,
            };
        if edited_since || new_transactions || is_favorites {
            // An edit beats a delete: the record comes back from this Mac.
            if kind == EntityKind::Portfolio {
                self.keep_portfolio(&local);
            }
            self.store.forget_synced(kind, id)?;
            self.store.queue_entity_upsert(kind, id, &local.local_id)?;
            self.report.kept_local += 1;
            return Ok(());
        }
        self.store
            .tombstone_entity(kind, id, &local.local_id, self.ctx.now_ms)?;
        self.store.cancel_outbox(kind, id)?;
        match table_of(kind) {
            Some(table) => self.remove_row(table, local.index)?,
            None => {
                self.settings.insert(id.to_string(), None);
            }
        }
        if kind == EntityKind::Portfolio {
            self.cascade_portfolio_delete(&local)?;
        }
        self.report.applied += 1;
        Ok(())
    }
}
