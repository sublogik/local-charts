//! A desk can have several views of one market. Keep only weak references
//! here. A replay, a different construction or a late correction may have
//! the same market key and still need a different snapshot.
mod inputs;
use super::{Series, candles_fingerprint};
pub(crate) use inputs::ChartBars;
use local_charts_market_core::{Kline, Timeframe, lock::lock, market::bucket::Grid};
use local_charts_pine::compiler::program::SymbolInfo;
use local_charts_pine::runtime::bars::BarSnapshot;
use std::sync::{Arc, Mutex, Weak};

#[derive(Clone, Debug, PartialEq)]
struct Key {
    ticker_id: String,
    timeframe: Option<Timeframe>,
    grid: Grid,
}

impl Key {
    fn matches(&self, symbol: &SymbolInfo, timeframe: Option<Timeframe>) -> bool {
        self.ticker_id == symbol.ticker_id
            && self.timeframe == timeframe
            && self.grid == symbol.grid
    }
}

struct Entry {
    key: Key,
    fingerprint: u64,
    bars: Weak<BarSnapshot>,
}

static PUBLISHED: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

pub(super) struct HandedBars {
    key: Key,
    pub(super) bars: Arc<BarSnapshot>,
    pub(super) fingerprint: u64,
}

impl HandedBars {
    pub(super) fn matches(&self, series: &Series, bars: &[Kline]) -> bool {
        self.key.matches(&series.symbol, series.timeframe) && self.bars.matches(bars)
    }

    pub(super) fn publish(series: &Series, bars: &[Kline]) -> Self {
        publish(&series.symbol, series.timeframe, bars, None)
    }
}

pub(crate) fn for_alert(
    symbol: &SymbolInfo,
    timeframe: Timeframe,
    bars: Arc<Vec<Kline>>,
) -> Arc<BarSnapshot> {
    publish(symbol, Some(timeframe), &bars, Some(&bars)).bars
}

fn publish(
    symbol: &SymbolInfo,
    timeframe: Option<Timeframe>,
    bars: &[Kline],
    owned: Option<&Arc<Vec<Kline>>>,
) -> HandedBars {
    let key = Key {
        ticker_id: symbol.ticker_id.clone(),
        timeframe,
        grid: symbol.grid,
    };
    let fingerprint = candles_fingerprint(bars);
    // Hashing, prefix checks and copying happen outside the registry lock.
    let mut registry = lock(&PUBLISHED);
    registry.retain(|entry| entry.bars.strong_count() > 0);
    let candidates: Vec<_> = registry
        .iter()
        .rev()
        .filter(|entry| entry.key == key)
        .filter_map(|entry| entry.bars.upgrade().map(|bars| (entry.fingerprint, bars)))
        .collect();
    drop(registry);
    let exact =
        |(hash, snapshot): &(u64, Arc<BarSnapshot>)| *hash == fingerprint && snapshot.matches(bars);
    if let Some((_, snapshot)) = candidates.iter().find(|entry| exact(entry)) {
        return HandedBars {
            key,
            bars: Arc::clone(snapshot),
            fingerprint,
        };
    }
    let snapshot = candidates
        .iter()
        .find_map(|(_, previous)| previous.with_tail(bars))
        .unwrap_or_else(|| {
            Arc::new(BarSnapshot::new(
                owned
                    .cloned()
                    .or_else(|| inputs::current(&key, bars))
                    .unwrap_or_else(|| Arc::new(bars.to_vec())),
            ))
        });

    // Another chart or alert may have published these bars in the meantime.
    let mut registry = lock(&PUBLISHED);
    if let Some(existing) = registry
        .iter()
        .rev()
        .filter(|entry| entry.key == key && entry.fingerprint == fingerprint)
        .filter_map(|entry| entry.bars.upgrade())
        .find(|snapshot| snapshot.matches(bars))
    {
        return HandedBars {
            key,
            bars: existing,
            fingerprint,
        };
    }
    registry.push(Entry {
        key: key.clone(),
        fingerprint,
        bars: Arc::downgrade(&snapshot),
    });
    HandedBars {
        key,
        bars: snapshot,
        fingerprint,
    }
}
