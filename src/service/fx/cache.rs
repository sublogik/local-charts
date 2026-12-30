//! The rates kept on disk between runs, so a restart (or a network outage) still has a rate.

use super::FxRateService;
use super::bitcoin::DailyClose;
use crate::service::cache::disk::write_atomic;
use local_charts_market_core::cache::{Class, Resident};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub(super) const CURRENT_FILE: &str = "alert_fx_rates.json";
pub(super) const HISTORICAL_FILE: &str = "portfolio_fx_history.json";
pub(super) const BITCOIN_FILE: &str = "bitcoin_power_law_history.json";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct CurrentCache {
    pub(super) fetched_at: i64,
    pub(super) rates: HashMap<String, f64>,
    /// Source observation day by quote. Older caches have no reliable dates.
    #[serde(default)]
    pub(super) observed: HashMap<String, i64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct HistoricalCache {
    #[serde(default)]
    pub(super) rates_by_day: BTreeMap<String, HashMap<String, f64>>,
    /// Days missing from a successful range, and when the range was read.
    /// An older cache has no evidence that a gap was ever checked.
    #[serde(default)]
    pub(super) checked_empty: BTreeMap<String, i64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct BitcoinCache {
    pub(super) fetched_at: i64,
    pub(super) closes: Vec<DailyClose>,
}

/// Data loaded lazily on the FX worker. A whole range operation shares
/// one read guard, including when the history is bigger than the pool.
#[derive(Default)]
pub(super) struct File<T> {
    cached: Option<Resident<T>>,
    // Current quotes serve alerts between refreshes. Failed writes
    // keep their last known answer as well.
    protected: Option<Arc<T>>,
}

pub(super) trait Payload:
    Serialize + for<'de> Deserialize<'de> + Send + Sync + 'static
{
    const NAME: &'static str;
    const ALERT_INPUT: bool = false;
    fn bytes(&self) -> usize;
}

fn map_bytes<T>(values: &HashMap<String, T>) -> usize {
    values.capacity() * size_of::<(String, T)>()
        + values.keys().map(String::capacity).sum::<usize>()
}

impl Payload for CurrentCache {
    const NAME: &'static str = CURRENT_FILE;
    const ALERT_INPUT: bool = true;
    fn bytes(&self) -> usize {
        size_of::<Self>() + map_bytes(&self.rates) + map_bytes(&self.observed)
    }
}

impl Payload for HistoricalCache {
    const NAME: &'static str = HISTORICAL_FILE;
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self
                .checked_empty
                .keys()
                .map(|day| size_of::<(String, i64)>() + day.capacity())
                .sum::<usize>()
            + self
                .rates_by_day
                .iter()
                .map(|(day, rates)| {
                    size_of::<(String, HashMap<String, f64>)>() + day.capacity() + map_bytes(rates)
                })
                .sum::<usize>()
    }
}

impl Payload for BitcoinCache {
    const NAME: &'static str = BITCOIN_FILE;
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.closes.capacity() * size_of::<DailyClose>()
    }
}

impl<T: Payload> File<T> {
    pub(super) fn held(&self) -> Option<Arc<T>> {
        self.cached.as_ref()?.get()
    }

    pub(super) fn read(&mut self, service: &FxRateService) -> Option<Arc<T>> {
        if let Some(cached) = self.held() {
            return Some(cached);
        }
        let data = std::fs::read(service.directory.as_ref()?.join(T::NAME)).ok()?;
        let value = Arc::new(serde_json::from_slice(&data).ok()?);
        self.remember(service, &value, true);
        Some(value)
    }

    pub(super) fn save(&mut self, service: &FxRateService, value: &Arc<T>) {
        let saved = service.directory.as_ref().is_some_and(|directory| {
            serde_json::to_vec(&**value)
                .is_ok_and(|bytes| write_atomic(&directory.join(T::NAME), &bytes))
        });
        self.remember(service, value, saved);
    }

    fn remember(&mut self, service: &FxRateService, value: &Arc<T>, saved: bool) {
        self.cached = None;
        self.protected =
            (T::ALERT_INPUT || (!saved && service.directory.is_some())).then(|| value.clone());
        let class = if saved && !T::ALERT_INPUT {
            Class::SavedHistory
        } else {
            Class::Parsed
        };
        self.cached = Some(service.pool.keep(class, value.bytes(), value.clone()));
    }
}
