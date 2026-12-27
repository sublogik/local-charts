//! Share the underlying regular-session daily pages of a stock between the chart,
//! scripts and screener. Every page is private to a connected Gateway. A newer
//! connection gets new slots even if the previous socket is still answering.
use local_charts_market::ports::gateway::{Bar, Error, Stamp};
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const CAP: usize = 128;
const FRESH: Duration = Duration::from_secs(30);
const PAST: Duration = Duration::from_secs(180);

type Key = (String, End);
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum End {
    Recent(i64),
    Before(i64),
}
struct Page {
    arrived: Instant,
    count: usize,
    rows: Result<Vec<Bar>, Error>,
}
#[derive(Default)]
struct Slot {
    answer: Mutex<Option<Page>>,
}
#[derive(Default)]
pub(super) struct Pages {
    slots: Mutex<HashMap<Key, (Instant, Arc<Slot>)>>,
}
impl Pages {
    pub(super) fn clear(&self) {
        lock(&self.slots).clear();
    }

    pub(super) fn read(
        &self,
        ticker: &str,
        end: i64,
        count: usize,
        now: i64,
        fetch: impl FnOnce() -> Result<Vec<Bar>, Error>,
    ) -> Result<Vec<Bar>, Error> {
        // Exact historical boundaries keep replay independent of live data.
        let current = end >= now.saturating_sub(1_000);
        let key = (
            ticker.to_owned(),
            if current {
                End::Recent(now.div_euclid(DAY))
            } else {
                End::Before(end)
            },
        );
        let ttl = if current || end > now.saturating_sub(DAY) {
            FRESH
        } else {
            PAST
        };
        let slot = {
            let mut map = lock(&self.slots);
            if !map.contains_key(&key)
                && map.len() >= CAP
                && let Some(old) = map
                    .iter()
                    .filter(|(_, (_, s))| Arc::strong_count(s) == 1)
                    .min_by_key(|(_, v)| v.0)
                    .map(|(k, _)| k.clone())
            {
                map.remove(&old);
            }
            let item = map
                .entry(key)
                .or_insert_with(|| (Instant::now(), Arc::default()));
            item.0 = Instant::now();
            Arc::clone(&item.1)
        };
        // Hold only the lock for this symbol and end. The connection lock can
        // invalidate the entire map while a worker is still on the wire.
        let mut answer = lock(&slot.answer);
        if let Some(page) = answer.as_ref() {
            let elapsed = page.arrived.elapsed();
            match &page.rows {
                Ok(bars) if elapsed < ttl && (page.count >= count || bars.len() >= count) => {
                    let len = bars.partition_point(
                        |b| matches!(b.stamp,Stamp::Day(d) if d.saturating_mul(DAY)<end),
                    );
                    return Ok(bars[len.saturating_sub(count)..len].to_vec());
                }
                Err(reason) if elapsed < Duration::from_secs(3) => return Err(reason.clone()),
                _ => {}
            }
        }
        let rows = fetch();
        // Only ordered, date-stamped answers can serve a second consumer.
        if rows.as_ref().map_or(true, |r| {
            !r.is_empty()
                && r.len() <= 4200
                && r.iter().all(|b| matches!(b.stamp, Stamp::Day(_)))
                && r.windows(2)
                    .all(|p| matches!((p[0].stamp,p[1].stamp),(Stamp::Day(a),Stamp::Day(b)) if a<b))
        }) {
            *answer = Some(Page {
                arrived: Instant::now(),
                count,
                rows: rows.clone(),
            });
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn series() -> Vec<Bar> {
        (1..=200)
            .map(|i| Bar {
                stamp: Stamp::Day(i),
                open: i as f64,
                high: i as f64,
                low: i as f64,
                close: i as f64,
                volume: Some(1.),
            })
            .collect()
    }
    #[test]
    fn concurrent_daily_reads_share_coverage_and_respect_symbol_date_and_reconnect() {
        let pages = Pages::default();
        let n = std::sync::atomic::AtomicUsize::default();
        let end = DAY * 201;
        let read = || {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(series())
        };
        std::thread::scope(|scope| {
            for _ in 0..12 {
                scope.spawn(|| {
                    assert_eq!(pages.read("AAA", end, 200, end, read).unwrap().len(), 200)
                });
            }
        });
        assert_eq!(
            pages.read("AAA", end + 30, 10, end + 29, read).unwrap()[0].close,
            191.
        );
        assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 1);
        pages.read("AAA", end - 2 * DAY, 10, end, read).unwrap();
        pages.read("BBB", end, 10, end, read).unwrap();
        pages.clear();
        pages.read("AAA", end, 200, end, read).unwrap();
        assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 4);
    }
    #[test]
    fn refused_siblings_do_not_retry_or_hide_errors() {
        let p = Pages::default();
        assert_eq!(
            p.read("XYZ", 12, 30, 12, || Err(Error::TimedOut)),
            Err(Error::TimedOut)
        );
        assert_eq!(
            p.read("XYZ", 12, 100, 12, || panic!("duplicate request")),
            Err(Error::TimedOut)
        );
    }
}
