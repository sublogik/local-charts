//! Reconciling the outbox with everything stored, for changes the write hooks never saw.

use super::{OutboxOp, OutboxState, is_mass_delete_count};
use crate::store::Store;
use crate::sync::record::policy::{EntityKind, TablePolicy, category_of, table_policy};
use crate::sync::record::project::{Projected, project_row_in, project_transaction};
use std::collections::{HashMap, HashSet};

/// What a reconcile pass queued.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reconciled {
    pub upserts: usize,
    pub deletes: usize,
}

impl Store {
    /// Brings the outbox in line with everything stored, for changes the write hooks never saw:
    /// edits made by an older build, script files changed in Finder, and data that existed
    /// before sync was turned on. Safe to run repeatedly: an entity already queued, or already
    /// matching the cloud, is left alone.
    pub fn reconcile_stored(&self) -> rusqlite::Result<Reconciled> {
        let mut by_kind: HashMap<EntityKind, HashMap<String, Projected>> = HashMap::new();
        for kind in [
            EntityKind::Layout,
            EntityKind::LayoutDrawing,
            EntityKind::SyncedDrawing,
            EntityKind::Watchlist,
            EntityKind::ChartTemplate,
            EntityKind::DrawingTemplate,
            EntityKind::EditorTheme,
            EntityKind::AppTheme,
            EntityKind::Alert,
            EntityKind::Portfolio,
            EntityKind::PortfolioTransaction,
            EntityKind::PaperAccount,
            EntityKind::Setting,
        ] {
            by_kind.insert(kind, HashMap::new());
        }
        let ids = self.id_space();
        let mut unreadable_local: HashMap<EntityKind, HashSet<String>> = HashMap::new();
        let mut unreadable_layouts: HashSet<String> = HashSet::new();
        let (paper_entities, unreadable_paper) = self.stored_paper_entities()?;
        for entity in paper_entities {
            by_kind
                .entry(entity.kind)
                .or_default()
                .insert(entity.sync_id.clone(), entity);
        }
        if !unreadable_paper.is_empty() {
            unreadable_local
                .entry(EntityKind::PaperAccount)
                .or_default()
                .extend(unreadable_paper);
        }
        for table in crate::store::DOCUMENT_TABLES {
            // Pictures are large and immutable: they are looked at by id below, never read whole.
            let TablePolicy::Synced(table_kind) = table_policy(table) else {
                continue;
            };
            if table == crate::store::asset_store::TABLE {
                continue;
            }
            let mut statement = self
                .connection
                .prepare(&format!("SELECT id, payload FROM {table}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, payload) in rows {
                if !super::row_decodes(table, &payload) {
                    unreadable_local
                        .entry(table_kind)
                        .or_default()
                        .insert(id.clone());
                    if table == "saved_view" {
                        unreadable_layouts.insert(id);
                    }
                    continue;
                }
                for entity in project_row_in(ids, table, &id, &payload) {
                    by_kind
                        .entry(entity.kind)
                        .or_default()
                        .insert(entity.sync_id.clone(), entity);
                }
            }
        }
        {
            let mut statement = self
                .connection
                .prepare("SELECT id, payload FROM portfolio_transaction")?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, payload) in rows {
                if !super::row_decodes("portfolio_transaction", &payload) {
                    unreadable_local
                        .entry(EntityKind::PortfolioTransaction)
                        .or_default()
                        .insert(id);
                    continue;
                }
                if let Some(entity) = project_transaction(ids, &id, &payload) {
                    by_kind
                        .entry(entity.kind)
                        .or_default()
                        .insert(entity.sync_id.clone(), entity);
                }
            }
        }
        let mut statement = self.connection.prepare("SELECT key, value FROM setting")?;
        let settings = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (key, value) in settings {
            if let Some(entity) = self.project_local_setting(&key, Some(&value))? {
                by_kind
                    .entry(EntityKind::Setting)
                    .or_default()
                    .insert(entity.sync_id.clone(), entity);
            }
        }
        let mut total = Reconciled::default();
        total.upserts += self.reconcile_assets()?;
        let mut kinds: Vec<_> = by_kind.into_iter().collect();
        kinds.sort_by_key(|(kind, _)| kind.prefix());
        for (kind, current) in kinds {
            let done = self.reconcile_kind_with_unreadable(
                kind,
                &current,
                unreadable_local.get(&kind),
                (kind == EntityKind::LayoutDrawing).then_some(&unreadable_layouts),
                |_| true,
            )?;
            total.upserts += done.upserts;
            total.deletes += done.deletes;
        }
        Ok(total)
    }

    /// Queues the upload of every kept picture the cloud is not known to have and that is not
    /// already queued, from the ids alone: a picture's name is the hash of its bytes, so one that
    /// is known never needs its bytes looked at again. Nothing is ever queued for deletion: a
    /// picture is not deleted.
    fn reconcile_assets(&self) -> rusqlite::Result<usize> {
        let Some(state) = self.sync_state()? else {
            return Ok(0);
        };
        let kind = EntityKind::DrawingAsset;
        if self.disabled_categories().contains(&kind.category()) {
            return Ok(0);
        }
        let queued: HashSet<String> = self
            .outbox()?
            .into_iter()
            .filter(|row| row.kind == kind)
            .map(|row| row.sync_id)
            .collect();
        let mut queued_now = 0;
        for id in self.asset_ids()? {
            let known = self
                .entity_mark(kind, &id)?
                .is_some_and(|mark| !mark.deleted && mark.synced_hash.is_some());
            if known || queued.contains(&id) {
                continue;
            }
            let entity = Projected {
                kind,
                sync_id: id.clone(),
                local_id: id,
                payload: Vec::new(),
                hash: String::new(),
            };
            self.queue_upsert(&entity, &state.device_id)?;
            queued_now += 1;
        }
        Ok(queued_now)
    }

    /// Reconciles one kind against the complete set of entities that currently exist for it.
    pub fn reconcile_kind(
        &self,
        kind: EntityKind,
        current: &HashMap<String, Projected>,
    ) -> rusqlite::Result<Reconciled> {
        self.reconcile_kind_with_deletions(kind, current, |_| true)
    }

    /// A script scan can know its files without knowing which old ids went away.
    /// Keep unconfirmed ids intact without holding up changes to the rest.
    pub(crate) fn reconcile_kind_with_deletions(
        &self,
        kind: EntityKind,
        current: &HashMap<String, Projected>,
        can_confirm_deletion: impl Fn(&str) -> bool,
    ) -> rusqlite::Result<Reconciled> {
        self.reconcile_kind_with_unreadable(kind, current, None, None, can_confirm_deletion)
    }

    fn reconcile_kind_with_unreadable(
        &self,
        kind: EntityKind,
        current: &HashMap<String, Projected>,
        unreadable_local: Option<&HashSet<String>>,
        unreadable_layouts: Option<&HashSet<String>>,
        can_confirm_deletion: impl Fn(&str) -> bool,
    ) -> rusqlite::Result<Reconciled> {
        let Some(state) = self.sync_state()? else {
            return Ok(Reconciled::default());
        };
        // Settings sit in different categories by key, so they are judged one by one below.
        let off = self.disabled_categories();
        if kind != EntityKind::Setting && off.contains(&kind.category()) {
            return Ok(Reconciled::default());
        }
        let enabled = |sync_id: &str| !off.contains(&category_of(kind, sync_id));
        let is_unreadable = |local_id: &str| {
            unreadable_local.is_some_and(|set| set.contains(local_id))
                || unreadable_layouts.is_some_and(|layouts| {
                    local_id
                        .split('.')
                        .next()
                        .is_some_and(|layout| layouts.contains(layout))
                })
        };
        let device = state.device_id;
        let mut done = Reconciled::default();

        if unreadable_local.is_some_and(|set| !set.is_empty())
            || unreadable_layouts.is_some_and(|set| !set.is_empty())
        {
            let mut stmt = self.connection.prepare(
                "SELECT o.seq, o.sync_id, e.local_id
                 FROM sync_outbox AS o
                 JOIN sync_entity AS e
                   ON e.entity_type = o.entity_type AND e.sync_id = o.sync_id
                 WHERE o.entity_type = ?1 AND o.op = 'delete'",
            )?;
            let queued_deletes: Vec<(i64, String, String)> = stmt
                .query_map([kind.prefix()], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (seq, sync_id, local_id) in queued_deletes {
                if is_unreadable(&local_id) {
                    self.cancel_unreadable_delete(kind, &sync_id, Some(seq))?;
                }
            }
        }

        let queued_upserts: HashSet<String> = self
            .outbox()?
            .into_iter()
            .filter(|row| row.kind == kind && row.op == OutboxOp::Upsert)
            .map(|row| row.sync_id)
            .collect();
        let pending_deletes: HashSet<String> = self
            .inbox()?
            .into_iter()
            .filter(|entry| entry.reason == crate::sync::engine::apply::DELETE_PENDING)
            .filter_map(|entry| crate::sync::record::RecordName::parse(&entry.record_name))
            .filter(|name| name.kind == kind)
            .map(|name| name.id)
            .collect();
        // Alerts arrive through the command queue and only reach the table when the alert owner
        // next runs. While commands are waiting, an absent alert may just not have landed yet.
        let alerts_in_flight = kind == EntityKind::Alert
            && self
                .connection
                .query_row("SELECT COUNT(*) FROM alert_command", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap_or(1)
                > 0;
        let mut ids: Vec<_> = current.keys().filter(|id| enabled(id)).collect();
        ids.sort();
        for id in ids {
            let entity = &current[id];
            if is_unreadable(&entity.local_id) {
                continue;
            }
            let mark = self.entity_mark(kind, id)?;
            let matches_cloud = mark.as_ref().is_some_and(|m| {
                !m.deleted && m.synced_hash.as_deref() == Some(entity.hash.as_str())
            });
            let already_pending =
                queued_upserts.contains(id) && mark.as_ref().is_some_and(|m| !m.deleted);
            // A deletion that arrived from another Mac is applied to the table by the alert owner
            // through the command queue; until it runs, the row still there is not a new edit.
            let delete_in_flight = pending_deletes.contains(id)
                || (alerts_in_flight && mark.as_ref().is_some_and(|m| m.deleted));
            if !matches_cloud && !already_pending && !delete_in_flight {
                self.queue_upsert(entity, &device)?;
                done.upserts += 1;
            }
        }

        let mut statement = self.connection.prepare(
            "SELECT sync_id, local_id FROM sync_entity WHERE entity_type = ?1 AND deleted = 0",
        )?;
        let known = statement
            .query_map([kind.prefix()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut missing: Vec<_> = known
            .iter()
            .filter(|(sync_id, local_id)| {
                !alerts_in_flight
                    && !pending_deletes.contains(sync_id)
                    && !is_unreadable(local_id)
                    && enabled(sync_id)
                    && !current.contains_key(sync_id)
                    && can_confirm_deletion(sync_id)
            })
            .collect();
        missing.sort();
        // A layout's drawings follow the layout; only parents are judged for a mass delete. One
        // shared between charts does not say here which layout it was on, so it waits for any.
        let held_layouts: HashSet<String> = match kind {
            EntityKind::LayoutDrawing | EntityKind::SyncedDrawing => self
                .outbox()?
                .into_iter()
                .filter(|row| row.kind == EntityKind::Layout && row.state == OutboxState::Held)
                .map(|row| row.sync_id)
                .collect(),
            _ => HashSet::new(),
        };
        let held_all = match kind {
            EntityKind::LayoutDrawing => false,
            EntityKind::SyncedDrawing if !held_layouts.is_empty() => true,
            _ => is_mass_delete_count(missing.len(), known.len()),
        };
        for (sync_id, local_id) in missing {
            let gone = Projected {
                kind,
                sync_id: sync_id.clone(),
                local_id: local_id.clone(),
                payload: Vec::new(),
                hash: String::new(),
            };
            let layout = sync_id.split('.').next().unwrap_or_default();
            let state = if held_all || held_layouts.contains(layout) {
                OutboxState::Held
            } else {
                OutboxState::Pending
            };
            self.queue_delete(&gone, &device, state)?;
            done.deletes += 1;
        }
        Ok(done)
    }
}
