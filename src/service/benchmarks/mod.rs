//! Transport, parsers, and local disk cache for Industry Benchmarks & Commodities.
//!
//! - Tier A sources work out-of-the-box keyless through `service::net::http` (so user proxy & DNS
//!   settings always apply).
//! - Tier B optional providers (MemoryIndex.io, FRED official API, EIA v2, Ornn OCPI) are strictly
//!   fail-closed until a local key is stored in OS Credential Manager (`ApiKeyStore`), and each
//!   key is sent ONLY to its own provider host. `fredgraph.csv` is NEVER scraped.

pub mod fetch;
pub mod parsers;

#[cfg(test)]
mod tests;

use crate::model::panel::benchmarks::{
    BenchmarkSeries, Cadence, KeyStatus, OptionalProvider, SeriesHistory,
};
use crate::service::keychain::api_keys::ApiKeyStore;
use crate::service::webhook::delivery::SecretStoreError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const CACHE_FILE: &str = "benchmarks-history-v1.json";
static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FetchError {
    #[error("optional key required for {0:?}")]
    KeyRequired(OptionalProvider),
    #[error("rate limited by provider")]
    RateLimited,
    #[error("HTTP {0}")]
    Status(u16),
    #[error("{0}")]
    Network(String),
    #[error("response format could not be parsed")]
    Parse(String),
}

/// Returns the local OS Credential Manager store for an optional Tier B provider.
pub fn key_store(provider: OptionalProvider) -> &'static ApiKeyStore {
    match provider {
        OptionalProvider::MemoryIndex => ApiKeyStore::memory_index(),
        OptionalProvider::Fred => ApiKeyStore::fred(),
        OptionalProvider::Eia => ApiKeyStore::eia(),
        OptionalProvider::Ornn => ApiKeyStore::ornn(),
    }
}

/// Reads the current configured status of all 4 optional Tier B providers.
pub fn sample_key_status() -> KeyStatus {
    KeyStatus {
        memory_index: key_store(OptionalProvider::MemoryIndex).is_configured(),
        fred: key_store(OptionalProvider::Fred).is_configured(),
        eia: key_store(OptionalProvider::Eia).is_configured(),
        ornn: key_store(OptionalProvider::Ornn).is_configured(),
    }
}

/// Non-blocking atomic stamp combining all 4 optional key stores so frames never touch Keychain.
pub fn combined_key_stamp() -> u64 {
    let mut sum = 0_u64;
    for p in OptionalProvider::ALL {
        let stamp = key_store(p).stamp();
        sum = sum
            .wrapping_mul(31)
            .wrapping_add(stamp.revision)
            .wrapping_add(u64::from(stamp.configured.unwrap_or(false)));
    }
    sum
}

/// Saves or clears a local optional provider key in OS Credential Manager.
pub fn save_optional_key(provider: OptionalProvider, raw: &str) -> Result<bool, SecretStoreError> {
    let store = key_store(provider);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        store.remove()?;
        Ok(false)
    } else {
        store.save(trimmed)?;
        Ok(true)
    }
}

/// On-disk JSON cache of downloaded benchmark histories keyed by `BenchmarkSeries::id`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DiskCache {
    pub version: u32,
    pub series: BTreeMap<String, SeriesHistory>,
}

impl DiskCache {
    pub const CURRENT_VERSION: u32 = 1;

    pub fn is_fresh(history: &SeriesHistory, cadence: Cadence, now_ms: i64) -> bool {
        if history.points.is_empty() || history.fetched_at_ms <= 0 {
            return false;
        }
        now_ms.saturating_sub(history.fetched_at_ms) < cadence.cache_ttl_ms()
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(parsed) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        if parsed.version != Self::CURRENT_VERSION {
            return Self::default();
        }
        parsed
    }

    #[cfg(test)]
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        self.save_merging(path, &BTreeSet::new())
    }

    /// Saves atomically using a unique temporary file while merging newer entries from any
    /// concurrent writer (such as Screener Commodities and a Benchmarks panel flushing together)
    /// and honoring explicit `deleted` removals (e.g. when a Tier B key is removed).
    pub fn save_merging(&self, path: &Path, deleted: &BTreeSet<String>) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut merged = Self::load_from(path);
        merged.version = Self::CURRENT_VERSION;
        for id in deleted {
            merged.series.remove(id);
        }
        for (id, hist) in &self.series {
            if deleted.contains(id) {
                continue;
            }
            let keep_new = merged
                .series
                .get(id)
                .is_none_or(|existing| hist.fetched_at_ms >= existing.fetched_at_ms);
            if keep_new {
                merged.series.insert(id.clone(), hist.clone());
            }
        }
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
        let data = serde_json::to_vec(&merged).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, data)?;
        if std::fs::rename(&tmp, path).is_err() {
            // On Windows, `rename` fails if the target exists; copy/replace or remove+rename.
            let _ = std::fs::remove_file(path);
            if let Err(err) = std::fs::rename(&tmp, path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(err);
            }
        }
        Ok(())
    }
}

/// Default disk cache path inside `paths::cache_dir()`.
pub fn default_cache_path() -> Option<PathBuf> {
    crate::paths::cache_dir().map(|dir| dir.join(CACHE_FILE))
}

/// Fetches a single series live (respecting optional key gating).
pub fn fetch_series(series: &BenchmarkSeries, now_ms: i64) -> Result<SeriesHistory, FetchError> {
    fetch::fetch_series(series, now_ms)
}
