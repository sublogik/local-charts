//! The first-time merge: what happens the first time a database syncs, whether it is the first
//! Mac to use iCloud for DegenView or the second joining data that is already there.
//!
//! While this has not run, the core reads iCloud's data but applies and uploads nothing. The
//! user sees what was found and chooses how to combine it; only then are the fetched records
//! applied (with the ordinary merge rules, so nothing on either side is silently discarded) and
//! this Mac's own data queued to upload. An empty iCloud is never a reason to delete local data.

use super::account::{disable, stash};
use super::apply::{ApplyCtx, ApplyReport, DELETE_PENDING, apply_batch, remote_from_inbox};
use super::core::{RemoteBatch, RemoteRecord};
use crate::model::encoding::sha256_hex;
use crate::store::Store;
use crate::sync::engine::SyncError;
use crate::sync::engine::scripts::scan_scripts;
use crate::sync::record::policy::EntityKind;
use crate::sync::record::project::canonical_json;
use crate::sync::record::scripts::{ScriptCache, ScriptSink};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PENDING: &str = "initial_pending";

/// How many of each kind of thing. Drawings are counted with their layouts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub watchlists: usize,
    pub layouts: usize,
    pub templates: usize,
    pub scripts: usize,
    pub alerts: usize,
    pub portfolios: usize,
    pub paper_accounts: usize,
    pub settings: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.watchlists
            + self.layouts
            + self.templates
            + self.scripts
            + self.alerts
            + self.portfolios
            + self.paper_accounts
            + self.settings
    }

    fn add(&mut self, kind: EntityKind, count: usize) {
        match kind {
            EntityKind::Watchlist => self.watchlists += count,
            EntityKind::Layout => self.layouts += count,
            EntityKind::ChartTemplate
            | EntityKind::DrawingTemplate
            | EntityKind::EditorTheme
            | EntityKind::AppTheme => self.templates += count,
            EntityKind::Script => self.scripts += count,
            EntityKind::Alert => self.alerts += count,
            EntityKind::Portfolio => self.portfolios += count,
            EntityKind::PaperAccount => self.paper_accounts += count,
            EntityKind::Setting => self.settings += count,
            // Counted with their portfolio and layout.
            EntityKind::LayoutDrawing
            | EntityKind::SyncedDrawing
            | EntityKind::DrawingAsset
            | EntityKind::PortfolioTransaction => {}
        }
    }
}

/// What the user is shown before choosing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinSummary {
    /// What iCloud already holds.
    pub cloud: Counts,
    /// What this Mac holds that would sync.
    pub local: Counts,
    /// The Macs that wrote iCloud's data, by device id.
    pub cloud_devices: BTreeSet<String>,
}

impl JoinSummary {
    /// iCloud has nothing yet: this Mac is first, and nothing needs choosing.
    pub fn cloud_is_empty(&self) -> bool {
        self.cloud.total() == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinMode {
    /// Combine both. Nothing is discarded on either side.
    Merge,
    /// Use iCloud's watchlists, layouts and templates in place of this Mac's, after stashing a
    /// recoverable copy. Alerts and scripts are always merged, never replaced.
    UseCloud,
    /// Do not sync this database.
    KeepLocalOnly,
}

/// Counts what iCloud holds (read, not yet applied) next to what this Mac holds.
pub fn summarize(store: &Store, local_scripts: usize) -> Result<JoinSummary, SyncError> {
    let mut cloud = Counts::default();
    let mut cloud_devices = BTreeSet::new();
    for (entity, device, count) in store.inbox_groups(PENDING)? {
        if let Some(kind) = EntityKind::from_prefix(&entity) {
            cloud.add(kind, count);
            if !device.is_empty() {
                cloud_devices.insert(device);
            }
        }
    }
    let [
        watchlists,
        layouts,
        templates,
        alerts,
        portfolios,
        paper_accounts,
    ] = store.sync_collection_sizes()?;
    let local = Counts {
        watchlists,
        layouts,
        templates,
        scripts: local_scripts,
        alerts,
        portfolios,
        paper_accounts,
        settings: 0,
    };
    Ok(JoinSummary {
        cloud,
        local,
        cloud_devices,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinOutcome {
    pub report: ApplyReport,
    /// Where this Mac's replaced data was stashed, for `UseCloud`.
    pub backup: Option<PathBuf>,
}

/// Runs the first-time merge in the chosen mode. Safe to run again after an interruption: the
/// records it applies are still in the inbox until they succeed, and applying is idempotent.
pub fn finish_join(
    store: &Store,
    scripts: &mut dyn ScriptSink,
    script_cache: &ScriptCache,
    mode: JoinMode,
    backups_dir: &Path,
    ctx: &ApplyCtx,
) -> Result<JoinOutcome, SyncError> {
    if mode == JoinMode::KeepLocalOnly {
        store.in_transaction(|| {
            for entry in store.inbox()?.into_iter().filter(|e| e.reason == PENDING) {
                store.remove_inbox(&entry.record_name)?;
            }
            disable(store)
        })?;
        return Ok(JoinOutcome {
            report: ApplyReport::default(),
            backup: None,
        });
    }

    let mut backup = None;
    let portable = store.sync_state()?.is_some_and(|s| {
        s.environment.as_deref() == Some(crate::sync::transport::portable::ENVIRONMENT)
    });
    let waiting = store.inbox_count(&[PENDING, DELETE_PENDING])? > 0;
    if mode == JoinMode::UseCloud || (portable && waiting) {
        // The copy is a file and stays whatever happens next; that is what it is for.
        backup = Some(stash(store, backups_dir, ctx.now_ms)?);
    }

    // Commit the inbox, local collections, outbox and completion flag together.
    // A failed last write must leave the same review available for a fresh choice.
    // Keep the uploader on its last committed snapshot if the final write fails.
    let staged = ScriptCache::default();
    if let Ok(current) = script_cache.lock() {
        *staged.lock().expect("private script snapshot") = current.clone();
    }
    let report = store.in_transaction(|| {
        if mode == JoinMode::UseCloud {
            store.clear_replaceable_collections()?;
        } else if store.restore_agreed()? {
            // Joining a workspace again: what was changed or deleted here meanwhile meets what is
            // there as it would have after a time offline.
            store.reconcile_stored()?;
        }
        let mut records = Vec::new();
        for entry in store.inbox()?.into_iter().filter(|e| e.reason == PENDING) {
            match remote_from_inbox(&entry) {
                // It is dealt with, and must not stand in for a copy the merge sets aside.
                Some(record) if unchanged_since(store, &record)? => {
                    store.hold_version(&record.record, &record.system_fields)?;
                    store.remove_inbox(&entry.record_name)?;
                }
                Some(record) => records.push(record),
                None => store.remove_inbox(&entry.record_name)?,
            }
        }
        let batch = RemoteBatch {
            id: 0,
            records,
            deletions: Vec::new(),
        };
        // The deletions wait in the inbox, and are applied with these.
        let mut report = apply_batch(store, scripts, &batch, ctx)?;
        // Whatever applied is done; anything that could not be applied was re-filed under its own
        // reason, so what still says "pending" has been dealt with.
        for entry in store.inbox()?.into_iter().filter(|e| e.reason == PENDING) {
            store.remove_inbox(&entry.record_name)?;
        }

        // An untouched default paper account would only duplicate the one iCloud brought.
        if !portable && store.drop_untouched_default_paper_account(ctx.now_ms)? {
            report.tables.insert("paper_account".to_string());
        }

        // Now that iCloud's data is linked, queue what is only here or differs from iCloud.
        scan_scripts(store, scripts, &staged)?;
        store.reconcile_stored()?;
        if let Some(mut state) = store.sync_state()? {
            state.initial_sync_done = true;
            store.save_sync_state(&state)?;
        }
        Ok::<_, SyncError>(report)
    })?;
    if let Ok(mut current) = script_cache.lock() {
        *current = std::mem::take(&mut *staged.lock().expect("private script snapshot"));
    }
    Ok(JoinOutcome { report, backup })
}

/// Whether the workspace holds exactly what was agreed on, and the item is still here: nothing of
/// it is to be applied, and what was changed here since is uploaded over it.
fn unchanged_since(store: &Store, record: &RemoteRecord) -> Result<bool, SyncError> {
    let name = &record.record.name;
    store.recognise_own(&record.record, &record.value, &record.system_fields)?;
    Ok(store.entity_meta(name.kind, &name.id)?.is_some_and(|meta| {
        !meta.deleted
            && meta.synced_hash.as_deref()
                == Some(sha256_hex(&canonical_json(&record.value)).as_str())
    }))
}
