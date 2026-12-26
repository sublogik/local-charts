//! Shared, bounded stock levels for the screener and the expanded watchlist.
//! Keep the averages and seven reference closes, releasing all raw history after calculation.
use super::{DAY, last_closed_day};
use crate::service::fetch_candles;
use degenview_market::error::{ErrorKind, ProviderError};
use degenview_market::venue::candles::CandleRequest;
use degenview_market_core::lock::lock;
use degenview_market_core::market::session::{self, SessionMode};
use degenview_market_core::screener::{MovingAverages, Performance};
use degenview_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

type Key = (DataSource, String);
type Saved = (i64, MovingAverages);
struct Entry {
    saved: Saved,
    anchors: Performance,
}
static LEVELS: LazyLock<Mutex<HashMap<Key, Entry>>> = LazyLock::new(Mutex::default);

pub(super) fn anchors(source: DataSource, ticker: &str, day: i64) -> Option<Performance> {
    lock(&LEVELS)
        .get(&(source, ticker.to_owned()))
        .filter(|entry| entry.saved.1.day == day)
        .map(|entry| entry.anchors)
}

/// Read only. Painting and sorting never contact the provider.
pub fn cached(source: DataSource, ticker: &str) -> Option<Saved> {
    lock(&LEVELS)
        .get(&(source, ticker.to_owned()))
        .map(|v| v.saved)
}

fn reusable(saved: Saved, now: i64, known: Option<MovingAverages>) -> Option<MovingAverages> {
    let (stamp, levels) = saved;
    if !(0..DAY).contains(&(now - stamp)) {
        return None;
    }
    if let Some(today) = known {
        return levels.marked(today.day, today.close);
    }
    (now - stamp < 60_000 && levels.day >= last_closed_day(now)).then_some(levels)
}

pub fn recent(source: DataSource, ticker: &str, now: i64) -> Option<MovingAverages> {
    reusable(cached(source, ticker)?, now, None)
}

/// A historical range always supplies an explicit end. Gateway's "latest"
/// form would create a subscription, even for a single read.
pub fn obtain(
    source: DataSource,
    ticker: &str,
    now: i64,
    known: Option<MovingAverages>,
) -> Result<MovingAverages, ProviderError> {
    if let Some(saved) = cached(source, ticker)
        && let Some(held) = reusable(saved, now, known)
    {
        return Ok(held);
    }
    let bars = history(source, ticker, now, 18)?;
    save(source, ticker, now, known, &bars)
}

pub(super) fn history(
    source: DataSource,
    ticker: &str,
    now: i64,
    years: i64,
) -> Result<Vec<Kline>, ProviderError> {
    let market = VenueSymbol::new(source, ticker).in_session(SessionMode::Regular);
    let request = CandleRequest::between(
        &market,
        Timeframe::DAY_1,
        now - years * 366 * DAY,
        now + 1,
        if years == 18 { 4600 } else { 6400 },
    );
    fetch_candles(&request)
}
pub(super) fn save(
    source: DataSource,
    ticker: &str,
    now: i64,
    known: Option<MovingAverages>,
    bars: &[Kline],
) -> Result<MovingAverages, ProviderError> {
    let missing = || ProviderError::new(source, ErrorKind::NoData);
    let raw = MovingAverages::from_daily(bars).ok_or_else(missing)?;
    if raw.day < last_closed_day(now) || raw.day > session::local_day(now) {
        return Err(missing());
    }
    let levels = if let Some(today) = known {
        // A different trading day or a shorter response cannot replace
        // better data that already made it into the table.
        let mut same = raw.marked(today.day, today.close).ok_or_else(missing)?;
        for (dest, recent) in same.levels.iter_mut().zip(today.levels) {
            if recent.is_some() {
                *dest = recent;
            }
        }
        same
    } else {
        raw
    };
    let mut cache = lock(&LEVELS);
    if cache.len() >= 256
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, v)| v.saved.0)
            .map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(
        (source, ticker.to_owned()),
        Entry {
            saved: (now, levels),
            anchors: Performance::from_daily(bars),
        },
    );
    Ok(levels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_day_snapshots_can_reprice_all_levels_but_never_cross_dates() {
        let a = MovingAverages {
            day: 7,
            close: 90.0,
            levels: [Some(50.0); 12],
        };
        let mut today = MovingAverages { close: 110.0, ..a };
        let fresh = reusable((2000, a), 4000, Some(today)).unwrap();
        assert_eq!(fresh.levels[0], Some(51.0));
        assert_eq!(fresh.levels[11], Some(50.1));
        assert_eq!(reusable((2000, a), DAY + 2000, Some(today)), None);
        today.day = 8;
        assert_eq!(reusable((2000, a), 4000, Some(today)), None);
    }
}
