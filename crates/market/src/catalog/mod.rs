//! A provider's list of tradable symbols, downloaded once and searched locally.
//!
//! Binance, Coinbase and Alpaca have no search endpoint: they hand over the whole list (megabytes
//! for Binance and Alpaca) and the app filters it. Without a cache that download repeated for
//! every keystroke. A `Catalog` keeps the list in memory, mirrors it to the lookup cache so a
//! relaunch starts warm, and refreshes it after `TTL`. When a refresh fails the previous list is
//! served and the provider is left alone for `FAILURE_BACKOFF`, so an outage costs a search
//! nothing and does not turn into a retry per keystroke.
//!
//! The lookup cache is a port (`ports::cache`) the catalog is built with.
//!
//! A list has an owner. Most providers publish one list for everybody; a list that depends on who
//! asks (an account's instruments) is asked for by that owner, and no owner is ever answered with
//! another's. Memory holds the list of the last owner asked for, the lookup cache each owner's.
//!
//! [`search`] is how a venue answers a query from its list, and [`registry`] lists every venue's
//! catalog, so the lists held in memory are forgotten together when the cache is cleared.

pub mod registry;
pub(crate) mod search;
pub(crate) mod us;

use crate::error::ProviderError;
use crate::ports::cache::CacheStore;
use crate::ports::context::MarketContext;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{
    Listing,
    cache::{Budget, Class, Resident},
};
use registry::Held;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a downloaded list is used without asking again by default.
pub const TTL: Duration = Duration::from_secs(24 * 3_600);
/// How long to leave a provider alone after a failed (or empty) download.
const FAILURE_BACKOFF: Duration = Duration::from_secs(300);
/// How old a list must be before it is downloaded again for lacking a market asked for.
const RECHECK_AFTER: Duration = Duration::from_secs(300);
/// The owner of a list that is the same for everybody.
const EVERYONE: &str = "all";

/// String storage of the typed rows, estimated while the existing
/// serialization is in hand. Object keys are field names. The outer
/// vector and the fields inside each row are charged separately.
fn text_bytes(rows: &Value) -> usize {
    fn bytes(value: &Value) -> usize {
        match value {
            Value::String(s) => s.capacity(),
            // Vectors of strings within a row (Kalshi tags) also allocate the string headers.
            Value::Array(values) => values
                .iter()
                .map(|v| bytes(v) + usize::from(v.is_string()) * size_of::<String>())
                .sum(),
            Value::Object(fields) => fields.values().map(bytes).sum(),
            _ => 0,
        }
    }
    rows.as_array()
        .map_or(0, |rows| rows.iter().map(bytes).sum())
}

struct Loaded<T> {
    owner: String,
    items: Resident<Vec<T>>,
    /// The list is used as it is until then.
    fresh_until: Instant,
    /// A market it lacks is not looked for in a new one before then.
    recheck_after: Instant,
    /// Why the last download failed, when the list is held in spite of it.
    failed: Option<ProviderError>,
}

pub struct Catalog<T> {
    /// Whose list it is, which is who is named when it comes back empty.
    venue: Listing,
    namespace: &'static str,
    ttl: Duration,
    cache: Arc<dyn CacheStore>,
    pool: Budget,
    registry: Arc<registry::Registry>,
    /// Also held by the context's `registry`, which clears it with the cache.
    memory: Arc<Mutex<Option<Loaded<T>>>>,
    /// Held while downloading, so concurrent searches share one request.
    refresh: Mutex<()>,
}

impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Catalog<T> {
    /// A catalog of `venue`'s list kept under `namespace` in the context's cache, and registered
    /// with the context, which clears what it holds in memory when the cache is cleared.
    pub fn new(venue: Listing, namespace: &'static str, context: &MarketContext) -> Self {
        let memory = Arc::new(Mutex::new(None));
        let held: Arc<dyn Held> = memory.clone();
        context.catalogs.register(&held);
        Self {
            venue,
            namespace,
            ttl: TTL,
            cache: context.cache.clone(),
            pool: context.cache.memory(),
            registry: context.catalogs.clone(),
            memory,
            refresh: Mutex::new(()),
        }
    }

    /// Use the same lifetime for the in-memory list and the copy in the lookup cache.
    pub(crate) fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// The provider's public list: `get_for` for everybody.
    pub fn get(
        &self,
        download: impl FnOnce() -> Result<Vec<T>, ProviderError>,
    ) -> Result<Arc<Vec<T>>, ProviderError> {
        self.get_for(EVERYONE, download)
    }

    /// The public list for a market `listed` accepts. A list without one may be older than the
    /// market, so it is downloaded again, though not within `RECHECK_AFTER` of the last time:
    /// a market that does not exist must not cost a download at every retry. A list that could
    /// not be brought up to date says nothing of what it lacks: that is the download's error.
    pub fn get_listing(
        &self,
        listed: impl Fn(&T) -> bool,
        download: impl Fn() -> Result<Vec<T>, ProviderError>,
    ) -> Result<Arc<Vec<T>>, ProviderError> {
        let revision = self.registry.generation();
        let items = self.get_for(EVERYONE, &download)?;
        if items.iter().any(&listed) {
            return Ok(items);
        }
        let _refreshing = lock(&self.refresh);
        let current = match self.held(EVERYONE) {
            // Too new to ask again, or another caller has just done so.
            Some((held, _, recheck_after)) if Instant::now() < recheck_after => held,
            _ => self.refresh_from(EVERYONE, Some(items), revision, download)?,
        };
        match self.failure(EVERYONE) {
            Some(error) if !current.iter().any(&listed) => Err(error),
            _ => Ok(current),
        }
    }

    /// `owner`'s list, from memory, the lookup cache or — only when neither is fresh —
    /// `download`.
    pub fn get_for(
        &self,
        owner: &str,
        download: impl FnOnce() -> Result<Vec<T>, ProviderError>,
    ) -> Result<Arc<Vec<T>>, ProviderError> {
        let revision = self.registry.generation();
        if let Some(items) = self.fresh(owner) {
            return Ok(items);
        }
        let _refreshing = lock(&self.refresh);
        // Another search may have finished the download while this one waited.
        if let Some(items) = self.fresh(owner) {
            return Ok(items);
        }
        let stale = match self.held(owner) {
            Some((items, ..)) => Some(items),
            None => {
                let cached = self
                    .cache
                    .get_value(self.namespace, owner, self.ttl)
                    .and_then(|hit| {
                        let text = text_bytes(&hit.value);
                        let items = serde_json::from_value::<Vec<T>>(hit.value).ok()?;
                        if items.is_empty() {
                            return None;
                        }
                        let items = Arc::new(items);
                        self.keep(owner, &items, text, revision, Some((hit.age, hit.fresh)));
                        Some(items)
                    });
                if let Some(items) = self.fresh(owner) {
                    return Ok(items);
                }
                cached
            }
        };
        if stale.is_none()
            && let Some(error) = lock(&self.memory)
                .as_ref()
                .filter(|last| last.owner == owner && Instant::now() < last.recheck_after)
                .and_then(|last| last.failed.clone())
        {
            // The stale disk copy may have disappeared too. Do not
            // turn a missing file into one retry per keystroke.
            return Err(error);
        }
        self.refresh_from(owner, stale, revision, download)
    }

    /// Downloads `owner`'s list and keeps it, or `stale` when that fails. The caller holds
    /// `refresh`.
    fn refresh_from(
        &self,
        owner: &str,
        stale: Option<Arc<Vec<T>>>,
        revision: u64,
        download: impl FnOnce() -> Result<Vec<T>, ProviderError>,
    ) -> Result<Arc<Vec<T>>, ProviderError> {
        // A download that panics has failed like one that errs: asked again at every search it
        // would never stop (Alpaca's list is tens of megabytes).
        let downloaded = match catch_unwind(AssertUnwindSafe(download)) {
            Ok(downloaded) => downloaded,
            Err(panic) => {
                if let Some(items) = &stale {
                    self.keep_stale(owner, items, ProviderError::interrupted(self.venue));
                }
                resume_unwind(panic);
            }
        };
        match downloaded {
            Ok(items) if !items.is_empty() => {
                let text = if let Ok(value) = serde_json::to_value(&items) {
                    let bytes = text_bytes(&value);
                    self.cache.put_if(self.namespace, owner, value, &|| {
                        self.registry.generation() == revision
                    });
                    bytes
                } else {
                    0
                };
                let items = Arc::new(items);
                self.keep(owner, &items, text, revision, None);
                Ok(items)
            }
            // An empty list is a provider hiccup, not an answer worth a day.
            Ok(_) => self.fall_back(
                owner,
                stale,
                ProviderError::malformed(self.venue, "the provider returned no symbols"),
            ),
            Err(error) => self.fall_back(owner, stale, error),
        }
    }

    fn fall_back(
        &self,
        owner: &str,
        stale: Option<Arc<Vec<T>>>,
        error: ProviderError,
    ) -> Result<Arc<Vec<T>>, ProviderError> {
        let Some(items) = stale else {
            return Err(error);
        };
        self.keep_stale(owner, &items, error);
        Ok(items)
    }

    /// Keeps `items` after a failed download and leaves the provider alone for `FAILURE_BACKOFF`.
    fn keep_stale(&self, owner: &str, items: &Arc<Vec<T>>, error: ProviderError) {
        let mut memory = lock(&self.memory);
        if let Some(loaded) = memory
            .as_mut()
            .filter(|list| list.owner == owner && list.items.contains(items))
        {
            let after = Instant::now() + FAILURE_BACKOFF;
            loaded.fresh_until = loaded.fresh_until.max(after);
            loaded.recheck_after = after;
            loaded.failed = Some(error);
        }
    }

    /// `owner`'s list if memory holds it, until when it is used as it is, and from when it may
    /// be rechecked.
    fn held(&self, owner: &str) -> Option<(Arc<Vec<T>>, Instant, Instant)> {
        let memory = lock(&self.memory);
        let loaded = memory.as_ref().filter(|loaded| loaded.owner == owner)?;
        Some((
            loaded.items.get()?,
            loaded.fresh_until,
            loaded.recheck_after,
        ))
    }

    /// Why `owner`'s list in memory could not be brought up to date, if the last try failed.
    fn failure(&self, owner: &str) -> Option<ProviderError> {
        let memory = lock(&self.memory);
        memory
            .as_ref()
            .filter(|loaded| loaded.owner == owner)?
            .failed
            .clone()
    }

    fn fresh(&self, owner: &str) -> Option<Arc<Vec<T>>> {
        self.held(owner)
            .filter(|(_, fresh_until, _)| Instant::now() < *fresh_until)
            .map(|(items, ..)| items)
    }

    fn keep(
        &self,
        owner: &str,
        items: &Arc<Vec<T>>,
        text: usize,
        revision: u64,
        stored: Option<(Duration, bool)>,
    ) {
        let mut memory = lock(&self.memory);
        if self.registry.generation() != revision {
            return;
        }
        let now = Instant::now();
        let bytes = size_of::<Loaded<T>>() + owner.len() + items.capacity() * size_of::<T>() + text;
        let resident = self.pool.keep(Class::Parsed, bytes, items.clone());
        // Dropping prices or search rows must not erase retry state.
        if stored.is_some()
            && let Some(last) = memory.as_mut().filter(|list| {
                list.owner == owner && list.failed.is_some() && list.recheck_after > now
            })
        {
            last.items = resident;
            return;
        }
        let (age, fresh) = stored.unwrap_or((Duration::ZERO, true));
        let fresh_for = if fresh {
            self.ttl.saturating_sub(age)
        } else {
            Duration::ZERO
        };
        let recheck_in = RECHECK_AFTER.saturating_sub(age);
        *memory = Some(Loaded {
            owner: owner.to_owned(),
            items: resident,
            fresh_until: now + fresh_for,
            recheck_after: now + recheck_in,
            failed: None,
        });
    }
}

#[cfg(test)]
mod tests;
