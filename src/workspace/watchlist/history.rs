//! Daily bars for the range scales and non-standard column periods. Reuse the
//! providers' glance path (one bounded read, including on IBKR). Do not open a
//! chart or start a streaming subscription for a sidebar.
use crate::service::{
    self,
    notify::Notify,
    work_queue::{self, Pending},
};
use crate::ui::watchlist::{sidebar::WatchlistSidebarState, values::History};
use local_charts_market_core::{InstrumentId, Kline, Timeframe};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const CONCURRENT: usize = 2;
const MAX_BARS: usize = 512_000;
const MAX_SLOTS: usize = 2048;
const RETRY_MS: i64 = 300_000;
const EXPIRE_MS: i64 = 600_000;

struct Read {
    key: String,
    limit: u32,
    pending: Pending<Option<Vec<Kline>>>,
}

#[derive(Default)]
pub(super) struct Daily {
    pub bars: HashMap<String, History>,
    pub revision: u64,
    generation: Option<u64>,
    /// Keep failed and short reads, too. A younger listing cannot grow ten
    /// years of history by being asked for it again on every frame.
    checked: HashMap<String, (u32, i64)>,
    pending: Vec<Read>,
    cursor: usize,
    selected: Option<(String, Instant)>,
    size: usize,
}

fn valid(bars: &[Kline], now: i64) -> bool {
    !bars.is_empty()
        && bars.iter().all(|b| {
            b.open_time > i64::MIN + 3651 * 86_400_000
                && b.open_time <= now
                && b.close_time >= b.open_time
                && [b.low, b.high, b.open, b.close]
                    .iter()
                    .all(|v| v.is_finite())
                && b.low <= b.open.min(b.close)
                && b.high >= b.open.max(b.close)
        })
        && bars
            .windows(2)
            .all(|pair| pair[0].open_time < pair[1].open_time)
}

impl Daily {
    fn remove(&mut self, key: &str) {
        if let Some(previous) = self.bars.remove(key) {
            self.size -= previous.bars.len();
            self.revision = self.revision.wrapping_add(1);
        }
        self.checked.remove(key);
    }

    fn received(&mut self, key: String, limit: u32, bars: Option<Vec<Kline>>, now: i64) {
        // A venue can return more than requested. Keep only the tail we asked for.
        let bars = bars.and_then(|mut b| {
            if b.len() > limit as usize {
                b.drain(..b.len() - limit as usize);
            }
            valid(&b, now).then_some(b)
        });
        let count = bars.as_ref().map_or(0, Vec::len);
        if bars.is_some() {
            self.remove(&key);
        }
        while self.size + count > MAX_BARS || self.checked.len() >= MAX_SLOTS {
            let Some(oldest) = self
                .checked
                .iter()
                .min_by_key(|(_, (_, checked))| *checked)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
        self.checked.insert(key.clone(), (limit, now));
        if let Some(bars) = bars {
            self.size += count;
            self.bars.insert(
                key,
                History {
                    bars: bars.into(),
                    fetched_ms: now,
                },
            );
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Clear the old connection before allowing a new account to draw. Dropping
    /// its channels also discards late results, including for the same ticker.
    pub fn poll(&mut self, generation: u64, now: i64) {
        if self.generation != Some(generation) {
            *self = Self {
                generation: Some(generation),
                revision: self.revision.wrapping_add(1),
                ..Default::default()
            };
        }
        let mut i = 0;
        while i < self.pending.len() {
            if let Some(reply) = self.pending[i].pending.poll_or(|| None) {
                let read = self.pending.swap_remove(i);
                self.received(read.key, read.limit, reply, now);
            } else {
                i += 1;
            }
        }
    }

    fn due(&self, key: &str, limit: u32, now: i64) -> bool {
        limit > 0
            && self.pending.len() < CONCURRENT
            && !self.pending.iter().any(|r| r.key == key)
            && self.checked.get(key).is_none_or(|&(count, at)| {
                limit > count || !(0..RETRY_MS).contains(&now.saturating_sub(at))
            })
    }

    fn start(&mut self, id: &InstrumentId, limit: u32, now: i64, notify: &Notify) -> bool {
        let key = id.key();
        if !self.due(&key, limit, now) {
            return false;
        }
        let source = id.source;
        let symbol = id.canonical_symbol();
        let pending = work_queue::start_background_for(source, Some(notify.clone()), move || {
            service::glance_klines(source, &symbol, Timeframe::DAY_1, limit).ok()
        });
        self.pending.push(Read {
            key,
            limit,
            pending,
        });
        true
    }

    pub fn request(
        &mut self,
        ctx: &eframe::egui::Context,
        sidebar: &WatchlistSidebarState,
        now: i64,
        notify: &Notify,
    ) {
        let selected = sidebar.detail_demand().filter(|_| sidebar.detail_days > 0);
        let key = selected.map(InstrumentId::key);
        if self.selected.as_ref().map(|(key, _)| key) != key.as_ref() {
            self.selected = key.map(|k| (k, Instant::now()));
        }
        if let Some(id) = selected
            && let Some((_, since)) = &self.selected
        {
            // Holding the arrow down must not queue a read per visited card.
            let delay = Duration::from_millis(300).saturating_sub(since.elapsed());
            if delay.is_zero() {
                self.start(
                    id,
                    sidebar.detail_days.max(sidebar.columns.daily),
                    now,
                    notify,
                );
            } else {
                ctx.request_repaint_after(delay);
            }
        }
        if sidebar.columns.daily == 0 {
            return;
        }
        for id in sidebar.drawn_markets() {
            if self.pending.len() >= CONCURRENT {
                return;
            }
            self.start(id, sidebar.columns.daily, now, notify);
        }
        if sidebar.sorting.daily > 0 && self.pending.len() < CONCURRENT {
            // Bound the work per frame even when a sort has thousands of candidates.
            for (i, id) in sidebar.candidates(self.cursor).take(16) {
                self.cursor = i + 1;
                if self.start(id, sidebar.sorting.daily, now, notify) {
                    break;
                }
            }
        }
    }

    pub fn expire(&mut self, now: i64) {
        let size = &mut self.size;
        let revision = &mut self.revision;
        self.bars.retain(|_, item| {
            if (0..EXPIRE_MS).contains(&now.saturating_sub(item.fetched_ms)) {
                true
            } else {
                *size -= item.bars.len();
                *revision = revision.wrapping_add(1);
                false
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(time: i64) -> Kline {
        Kline {
            open_time: time,
            close_time: time + 1,
            open: 1.,
            low: 0.,
            high: 4.,
            close: 2.,
            volume: 9.,
        }
    }

    #[test]
    fn short_or_malformed_histories_cannot_spin_or_supply_a_range() {
        let mut daily = Daily::default();
        daily.poll(0, 50);
        daily.received("a".into(), 366, Some(vec![bar(10)]), 50);
        assert_eq!(daily.bars["a"].range(364), None);
        assert!(!daily.due("a", 366, 51));
        assert!(daily.due("a", 500, 51));
        assert!(daily.due("a", 366, 50 + RETRY_MS));
        let mut invalid = bar(10);
        invalid.high = 1.;
        for bad in [
            vec![],
            vec![bar(200)],
            vec![bar(30), bar(10)],
            vec![bar(10), bar(10)],
            vec![invalid],
        ] {
            daily.received("b".into(), 20, Some(bad), 50);
            assert!(!daily.bars.contains_key("b"));
            assert!(!daily.due("b", 20, 51));
        }
        daily.received("a".into(), 366, None, 51);
        assert!(daily.bars.contains_key("a"));
        daily.expire(50 + EXPIRE_MS);
        assert!(daily.bars.is_empty());
        assert_eq!(daily.size, 0);
    }

    #[test]
    fn a_new_connection_drops_the_previous_markets_and_late_replies() {
        let mut daily = Daily::default();
        daily.poll(1, 50);
        daily.received("a".into(), 2, Some(vec![bar(10), bar(20), bar(30)]), 50);
        assert_eq!(daily.bars["a"].bars.len(), 2);
        let pending = work_queue::start(None, || Some(vec![bar(10)]));
        daily.pending.push(Read {
            key: "b".into(),
            limit: 2,
            pending,
        });
        assert!(!daily.due("b", 2, 51));
        daily.poll(2, 51);
        assert!(daily.bars.is_empty());
        assert!(daily.pending.is_empty());
        assert!(daily.due("b", 2, 51));
        assert!(daily.due("a", 2, 51));
    }
}
