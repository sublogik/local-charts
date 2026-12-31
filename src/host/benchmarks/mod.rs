//! Stateful coordinator for Industry Benchmarks & Dedicated Commodities.
//!
//! Bridges `model::panel::benchmarks`, `service::benchmarks`, local SQLite hide/show preferences,
//! disk history caching, and OS Credential Manager optional Tier B API keys. Never blocks the UI
//! thread: disk cache loads once, network fetches run on `service::work_queue`, and key state uses
//! atomic stamps on frames.

#[cfg(test)]
mod tests;

use crate::model::panel::benchmarks::prefs::BENCHMARKS_PREFS_KEY;
use crate::model::panel::benchmarks::{
    BenchmarkPrefs, BenchmarkSeries, BenchmarksSnapshot, CATALOG, Industry, KeyStatus,
    OptionalProvider, RowState, SeriesHistory, SeriesRow, series_by_id,
};
use crate::service::benchmarks::{
    self, DiskCache, FetchError, combined_key_stamp, default_cache_path, sample_key_status,
};
use crate::service::notify::Notify;
use crate::service::work_queue::{self, Pending};
use crate::store::SharedStore;
use crate::store::frame_cache::ChangeStamp;
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Maximum concurrent in-flight benchmark fetches per panel host so we stay polite to free APIs.
const MAX_CONCURRENT_FETCHES: usize = 4;
/// Backoff after a transient fetch failure before auto-retrying (2 minutes).
const ERROR_BACKOFF_MS: i64 = 2 * 60 * 1_000;

struct InFlight {
    id: &'static str,
    pending: Pending<Result<SeriesHistory, FetchError>>,
}

/// Stateful host backing `PanelKind::Benchmarks`, right-rail/detached Benchmarks, and the
/// Screener's dedicated Commodities universe tab.
pub struct BenchmarksHost {
    store: SharedStore,
    cache_path: Option<PathBuf>,
    disk_cache_loaded: bool,
    disk_cache_loading: Option<Pending<DiskCache>>,
    disk_cache_dirty: bool,
    deleted_cache_ids: BTreeSet<String>,
    histories: BTreeMap<&'static str, SeriesHistory>,
    from_cache: BTreeSet<&'static str>,
    errors: BTreeMap<&'static str, (String, i64)>,
    in_flight: Vec<InFlight>,
    prefs: BenchmarkPrefs,
    prefs_stamp: Option<ChangeStamp>,
    keys: KeyStatus,
    key_sample_job: Option<Pending<(KeyStatus, u64)>>,
    last_key_stamp: u64,
    keys_sampled: bool,
    asleep: bool,
    revision: u64,
    last_refresh_ms: Option<i64>,
    snapshot: BenchmarksSnapshot,
}

#[cfg(test)]
std::thread_local! {
    static TEST_SEED: std::cell::RefCell<Option<(BTreeMap<&'static str, SeriesHistory>, i64)>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` with every `BenchmarksHost::new` created on this thread pre-seeded with deterministic
/// offline histories (zero network traffic, ideal for offscreen workspace grid screenshots).
#[cfg(test)]
pub(crate) fn with_test_seed<R>(
    seeded: BTreeMap<&'static str, SeriesHistory>,
    now_ms: i64,
    f: impl FnOnce() -> R,
) -> R {
    TEST_SEED.with(|cell| *cell.borrow_mut() = Some((seeded, now_ms)));
    let out = f();
    TEST_SEED.with(|cell| *cell.borrow_mut() = None);
    out
}

impl BenchmarksHost {
    pub fn new(store: SharedStore) -> Self {
        let (prefs, prefs_stamp) = load_prefs_with_stamp(&store);
        let mut host = Self {
            store,
            cache_path: if cfg!(test) {
                None
            } else {
                default_cache_path()
            },
            disk_cache_loaded: false,
            disk_cache_loading: None,
            disk_cache_dirty: false,
            deleted_cache_ids: BTreeSet::new(),
            histories: BTreeMap::new(),
            from_cache: BTreeSet::new(),
            errors: BTreeMap::new(),
            in_flight: Vec::new(),
            prefs,
            prefs_stamp,
            keys: KeyStatus::default(),
            key_sample_job: None,
            last_key_stamp: combined_key_stamp(),
            keys_sampled: false,
            asleep: false,
            revision: 0,
            last_refresh_ms: None,
            snapshot: BenchmarksSnapshot::default(),
        };
        #[cfg(test)]
        TEST_SEED.with(|cell| {
            if let Some((seeded, now_ms)) = cell.borrow().as_ref() {
                host.seed_histories(seeded.clone(), *now_ms);
            }
        });
        host.rebuild_snapshot();
        host
    }

    /// Creates a host using a specific disk cache path (for deterministic tests).
    #[cfg(test)]
    pub fn with_cache_path(store: SharedStore, cache_path: PathBuf) -> Self {
        let mut host = Self::new(store);
        host.cache_path = Some(cache_path);
        host
    }

    /// Populates histories directly (for offline tests & offscreen PNG gallery renders).
    #[cfg(test)]
    pub fn seed_histories(&mut self, seeded: BTreeMap<&'static str, SeriesHistory>, now_ms: i64) {
        self.disk_cache_loaded = true;
        self.keys_sampled = true;
        self.keys = sample_key_status();
        for (id, hist) in seeded {
            self.histories.insert(id, hist);
        }
        self.last_refresh_ms = Some(now_ms);
        self.revision = self.revision.saturating_add(1);
        self.rebuild_snapshot();
    }

    pub fn snapshot(&self) -> &BenchmarksSnapshot {
        &self.snapshot
    }

    #[cfg(test)]
    pub fn prefs(&self) -> &BenchmarkPrefs {
        &self.prefs
    }

    pub fn sleep(&mut self) {
        self.asleep = true;
        self.in_flight.clear();
        self.flush_cache_if_dirty();
    }

    pub fn wake(&mut self) {
        self.asleep = false;
    }

    /// Reloads preferences from SQLite only when the database `ChangeStamp` has advanced,
    /// avoiding per-frame SQLite JSON deserialization.
    pub fn sync_prefs(&mut self) {
        let Ok(db) = self.store.try_lock() else {
            return;
        };
        let stamp = db.change_stamp();
        if stamp.is_some() && self.prefs_stamp == stamp {
            return;
        }
        let latest = db
            .setting::<BenchmarkPrefs>(BENCHMARKS_PREFS_KEY)
            .unwrap_or_default();
        self.prefs_stamp = stamp;
        drop(db);
        if latest != self.prefs {
            self.prefs = latest;
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    fn persist_prefs(&mut self) {
        if let Ok(db) = self.store.lock() {
            let _ = db.set_setting(BENCHMARKS_PREFS_KEY, &self.prefs);
            self.prefs_stamp = db.change_stamp();
        }
    }

    pub fn hide_series(&mut self, id: &str) {
        if self.prefs.hide_series(id) {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    pub fn show_series(&mut self, id: &str) {
        if self.prefs.show_series(id) {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    pub fn hide_category(&mut self, industry: Industry, category: &str) {
        if self.prefs.hide_category(industry, category) {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    pub fn show_category(&mut self, industry: Industry, category: &str) {
        if self.prefs.show_category(industry, category) {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    pub fn hide_industry(&mut self, industry: Industry) {
        if self.prefs.hide_industry(industry) {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    pub fn show_industry(&mut self, industry: Industry) {
        if self.prefs.show_industry(industry) {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    pub fn restore_all_hidden(&mut self) {
        if self.prefs.restore_all() {
            self.persist_prefs();
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    /// Saves or clears a local BYO API key in OS Credential Manager and immediately unlocks or
    /// re-gates that provider's series. Clearing a key also purges that provider's cached data
    /// from the local disk cache.
    pub fn set_optional_key(
        &mut self,
        provider: OptionalProvider,
        key: &str,
    ) -> Result<bool, String> {
        let configured = benchmarks::save_optional_key(provider, key).map_err(|e| e.0)?;
        self.keys = sample_key_status();
        self.last_key_stamp = combined_key_stamp();
        self.keys_sampled = true;
        self.key_sample_job = None;
        let mut purged_any = false;
        for s in CATALOG
            .iter()
            .filter(|s| s.source.optional_provider() == Some(provider))
        {
            self.errors.remove(s.id);
            if !configured {
                self.histories.remove(s.id);
                self.from_cache.remove(s.id);
                self.deleted_cache_ids.insert(s.id.to_owned());
                purged_any = true;
            } else {
                self.deleted_cache_ids.remove(s.id);
            }
        }
        if purged_any {
            self.disk_cache_dirty = true;
            self.flush_cache_if_dirty();
        }
        self.revision = self.revision.saturating_add(1);
        self.rebuild_snapshot();
        Ok(configured)
    }

    /// Clears errors and forces fresh fetches for the currently requested series on next `poll`.
    pub fn force_refresh(&mut self, visible_ids: &[&'static str]) {
        self.errors.clear();
        for &id in visible_ids {
            if let Some(hist) = self.histories.get_mut(id) {
                hist.fetched_at_ms = 0;
            }
        }
        self.revision = self.revision.saturating_add(1);
        self.rebuild_snapshot();
    }

    /// Advances background work once per frame. Never blocks.
    /// `visible_ids` lists the series currently visible in the user's active view/filter so we
    /// fetch lazily on demand instead of flooding external APIs.
    pub fn poll(&mut self, ctx: &egui::Context, visible_ids: &[&'static str], now_ms: i64) {
        if self.asleep {
            return;
        }
        let mut changed = false;

        // 1. Load disk cache asynchronously off the UI thread once on first active poll.
        if !self.disk_cache_loaded {
            if let Some(job) = self.disk_cache_loading.as_mut() {
                if let Some(cache) = job.poll() {
                    self.disk_cache_loading = None;
                    self.disk_cache_loaded = true;
                    for (id_str, hist) in cache.series {
                        if let Some(series) = series_by_id(&id_str)
                            && !hist.points.is_empty()
                            && !self.deleted_cache_ids.contains(series.id)
                        {
                            self.histories.entry(series.id).or_insert(hist);
                            self.from_cache.insert(series.id);
                            changed = true;
                        }
                    }
                }
            } else if let Some(path) = self.cache_path.clone() {
                let notify: Notify = ctx.into();
                self.disk_cache_loading = Some(work_queue::start(Some(notify), move || {
                    DiskCache::load_from(&path)
                }));
            } else {
                self.disk_cache_loaded = true;
            }
        }

        // 2. Sample optional key status off the UI thread (never blocks Keychain on a frame).
        let stamp = combined_key_stamp();
        if let Some(job) = self.key_sample_job.as_mut() {
            if let Some((next_keys, sampled_stamp)) = job.poll() {
                self.key_sample_job = None;
                self.keys_sampled = true;
                self.last_key_stamp = sampled_stamp;
                if next_keys != self.keys {
                    self.keys = next_keys;
                    changed = true;
                }
            }
        } else if !self.keys_sampled || stamp != self.last_key_stamp {
            let notify: Notify = ctx.into();
            self.key_sample_job = Some(work_queue::start(Some(notify), move || {
                (sample_key_status(), combined_key_stamp())
            }));
        }

        if !self.disk_cache_loaded || !self.keys_sampled {
            if changed {
                self.revision = self.revision.saturating_add(1);
                self.rebuild_snapshot();
            }
            return;
        }

        // 3. Drain completed background jobs.
        let mut still_running = Vec::with_capacity(self.in_flight.len());
        for mut job in self.in_flight.drain(..) {
            if let Some(result) = job.pending.poll() {
                changed = true;
                match result {
                    Ok(hist) => {
                        self.histories.insert(job.id, hist);
                        self.from_cache.remove(job.id);
                        self.errors.remove(job.id);
                        self.last_refresh_ms = Some(now_ms);
                        self.disk_cache_dirty = true;
                    }
                    Err(FetchError::KeyRequired(_)) => {
                        self.errors.remove(job.id);
                    }
                    Err(err) => {
                        self.errors
                            .insert(job.id, (err.to_string(), now_ms.saturating_add(ERROR_BACKOFF_MS)));
                    }
                }
            } else {
                still_running.push(job);
            }
        }
        self.in_flight = still_running;

        // 4. Flush updated disk cache once all active fetches settle.
        if self.in_flight.is_empty() && self.disk_cache_dirty {
            self.flush_cache_if_dirty();
        }

        // 5. Schedule lazy fetches for visible, unhidden, stale series (respecting concurrency cap).
        // Unit tests stay strictly offline and deterministic unless they call `service::benchmarks`
        // directly; real app builds (`!cfg!(test)`) fetch live series on demand.
        if !cfg!(test) {
            for &id in visible_ids {
                if self.in_flight.len() >= MAX_CONCURRENT_FETCHES {
                    break;
                }
                let Some(series) = series_by_id(id) else {
                    continue;
                };
                if self.prefs.is_series_hidden(series) {
                    continue;
                }
                if let Some(provider) = series.source.optional_provider()
                    && !self.keys.is_configured(provider)
                {
                    continue;
                }
                if self.in_flight.iter().any(|f| f.id == id) {
                    continue;
                }
                if let Some((_, next_try)) = self.errors.get(id)
                    && now_ms < *next_try
                {
                    continue;
                }
                let fresh = self
                    .histories
                    .get(id)
                    .is_some_and(|h| DiskCache::is_fresh(h, series.cadence, now_ms));
                if fresh {
                    continue;
                }
                let notify: Notify = ctx.into();
                let pending = work_queue::start(
                    Some(notify),
                    move || benchmarks::fetch_series(series, now_ms),
                );
                self.in_flight.push(InFlight { id, pending });
                changed = true;
            }
        }

        if changed {
            self.revision = self.revision.saturating_add(1);
            self.rebuild_snapshot();
        }
    }

    fn flush_cache_if_dirty(&mut self) {
        if !self.disk_cache_dirty {
            return;
        }
        self.disk_cache_dirty = false;
        let Some(path) = self.cache_path.clone() else {
            return;
        };
        let mut cache = DiskCache {
            version: DiskCache::CURRENT_VERSION,
            series: BTreeMap::new(),
        };
        for (&id, hist) in &self.histories {
            cache.series.insert(id.to_owned(), hist.clone());
        }
        let deleted = std::mem::take(&mut self.deleted_cache_ids);
        work_queue::start(None, move || {
            let _ = cache.save_merging(&path, &deleted);
        });
    }

    fn row_state(&self, series: &BenchmarkSeries) -> RowState {
        if let Some(provider) = series.source.optional_provider()
            && !self.keys.is_configured(provider)
        {
            return RowState::KeyRequired(provider);
        }
        if self.in_flight.iter().any(|f| f.id == series.id) {
            return RowState::Loading;
        }
        if self.histories.contains_key(series.id) {
            return RowState::Ready;
        }
        if let Some((msg, _)) = self.errors.get(series.id) {
            return RowState::Error(msg.clone());
        }
        RowState::Idle
    }

    fn rebuild_snapshot(&mut self) {
        let mut rows = Vec::with_capacity(CATALOG.len());
        for series in CATALOG {
            let state = self.row_state(series);
            let row = if let Some(hist) = self.histories.get(series.id) {
                let display_state = if matches!(state, RowState::KeyRequired(_)) {
                    state
                } else if matches!(state, RowState::Loading) {
                    RowState::Loading
                } else {
                    RowState::Ready
                };
                SeriesRow::from_history(
                    series,
                    hist,
                    display_state,
                    self.from_cache.contains(series.id),
                )
            } else {
                SeriesRow::empty(series, state)
            };
            rows.push(row);
        }
        self.snapshot = BenchmarksSnapshot {
            rows,
            histories: self.histories.clone(),
            prefs: self.prefs.clone(),
            keys: self.keys,
            loading_count: self.in_flight.len(),
        };
    }
}

impl Drop for BenchmarksHost {
    fn drop(&mut self) {
        self.in_flight.clear();
    }
}

fn load_prefs_with_stamp(store: &SharedStore) -> (BenchmarkPrefs, Option<ChangeStamp>) {
    store
        .lock()
        .ok()
        .map(|db| {
            let prefs = db
                .setting::<BenchmarkPrefs>(BENCHMARKS_PREFS_KEY)
                .unwrap_or_default();
            (prefs, db.change_stamp())
        })
        .unwrap_or_default()
}
