//! A frame's borrow of the focused chart. Nothing here requests or remembers a price.
use super::{Headline, Snapshot, Topic};
use local_charts_market_core::{InstrumentId, Kline, Timeframe};
use std::sync::Arc;

pub(crate) struct Prices {
    pub instrument: InstrumentId,
    pub topic: Topic,
    pub delayed: bool,
    current: bool,
    bars: Arc<Vec<Kline>>,
    start: usize,
    end: usize,
}

pub(crate) struct Reaction<'a> {
    pub prices: &'a Prices,
    pub bars: &'a [Kline],
    pub at: f64,
    pub last: f64,
    pub percent: f64,
    pub close_ms: i64,
}

impl Prices {
    /// A later candle confirms that the preceding one has finished. The clock alone
    /// cannot do that for a suspended chart, a cached reply or a delayed feed.
    pub fn new(
        instrument: InstrumentId,
        topic: Topic,
        bars: &Arc<Vec<Kline>>,
        timeframe: Timeframe,
        through: i64,
        market_now: i64,
        delayed: bool,
    ) -> Option<Self> {
        if !timeframe.is_intraday() || !topic.valid() || through <= 0 {
            return None;
        }
        let step = timeframe.nominal_ms();
        let end = bars
            .partition_point(|b| b.open_time <= through)
            .checked_sub(1)?;
        let valued = |bar: &Kline| {
            bar.open_time > 0
                && bar.close_time >= bar.open_time
                && bar.close_time.saturating_sub(bar.open_time) < step
                && bar.high >= bar.open.max(bar.close)
                && bar.low <= bar.open.min(bar.close)
                && [bar.open, bar.high, bar.low, bar.close]
                    .into_iter()
                    .all(|p| p.is_finite() && p > 0.)
        };
        // A placeholder is no evidence that the previous bar finished.
        if !valued(&bars[end]) {
            return None;
        }
        let mut start = end;
        // Stay in the uninterrupted run ending at the last confirmed close.
        // Bound the check even on charts holding years of one-second bars.
        for i in (end.saturating_sub(4096)..end).rev() {
            let bar = &bars[i];
            if !valued(bar)
                || bar.open_time.checked_add(step) != Some(bars[i + 1].open_time)
                || bar.close_time.checked_add(1) != Some(bars[i + 1].open_time)
            {
                break;
            }
            start = i;
        }
        // A successful reply can still end hours ago. Judge the confirming
        // candle on the feed's clock, independently of when it arrived.
        let grace = crate::model::watchlist::quote::maximum_age_secs(instrument.source) * 1_000;
        (start < end).then(|| Self {
            current: market_now.saturating_sub(bars[end].close_time) <= grace,
            instrument,
            topic,
            delayed,
            bars: bars.clone(),
            start,
            end,
        })
    }

    fn matches(&self, snap: &Snapshot, topic: &Topic) -> bool {
        match (&self.topic, topic) {
            (Topic::Contract(id, _), Topic::Contract(other, _)) => id == other,
            (Topic::Us(us), Topic::Us(other)) => us.eq_ignore_ascii_case(other),
            // Only the worker can supply an alias for the same verified US listing.
            (Topic::Us(us), other) => snap.context.symbol.as_ref().is_some_and(|symbol| {
                symbol.us_ticker.as_ref() == Some(us)
                    && match other {
                        Topic::Contract(id, _) => *id > 0 && *id == symbol.conid,
                        Topic::Cik(id) => symbol.cik == Some(*id),
                        _ => false,
                    }
            }),
            _ => false,
        }
    }

    fn since_publication(&self, snap: &Snapshot, row: &Headline) -> Option<&[Kline]> {
        let published = row.cursor.published?;
        // An interior publication cannot be priced by either end of its bar.
        let run = &self.bars[self.start..self.end];
        if published < run.first()?.open_time || published > run.last()?.open_time {
            return None;
        }
        let index = run.binary_search_by_key(&published, |b| b.open_time).ok()?;
        if !row.topics.iter().any(|topic| self.matches(snap, topic))
            || !snap
                .wants()
                .sources()
                .any(|source| source == &row.key.source)
        {
            return None;
        }
        Some(&run[index..])
    }

    /// A verified historical open remains usable when the latest price lapses.
    pub fn publication(&self, snap: &Snapshot, row: &Headline) -> Option<f64> {
        Some(self.since_publication(snap, row)?.first()?.open)
    }

    pub fn reaction<'a>(&'a self, snap: &Snapshot, row: &Headline) -> Option<Reaction<'a>> {
        if !self.current {
            return None;
        }
        let bars = self.since_publication(snap, row)?;
        let at = bars.first()?.open;
        let end = bars.last()?;
        let last = end.close;
        let percent = (last - at) / at * 100.;
        percent.is_finite().then_some(Reaction {
            prices: self,
            bars,
            at,
            last,
            percent,
            close_ms: end.close_time,
        })
    }
}
