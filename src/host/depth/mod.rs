//! The order-book feeds' owner, shared by every window: it opens the socket of each market a panel
//! asks about while one is drawn, closes it when none is, and hands each frame the latest
//! [`DepthSnapshot`] without blocking or recomputing it when nothing changed. The feeds' lifetimes are a
//! [`LeaseMap`], one entry per market.

use crate::clock::now_ms;
use crate::host::lease_map::{LeaseMap, Running, Terminal};
use crate::host::memo::Memo;
#[cfg(not(test))]
use crate::service::depth::new_record;
use crate::service::depth::DepthFeed;
use eframe::egui;
use local_charts_market_core::depth::{
    DepthMarket, DepthRecord, DepthSnapshot, Link, Price, TapeView, View,
};
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A ladder's pulling and stacking roll off as time passes, so the panel looks again this often
/// even when the book is quiet.
#[cfg(not(test))]
const REFRESH: Duration = Duration::from_secs(1);

/// What a snapshot was made for: the record's revision, the second and the view.
type Made = (u64, i64, View);

/// Lightweight trade-tape snapshot sharing the exact same socket and [`DepthRecord`] as the ladder
/// without thrashing the ladder's [`Memo`] cache when Depth and Time & Sales panels sit side by side.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthTapeSnapshot {
    pub link: Link,
    pub tick: Price,
    pub tape: TapeView,
}

#[cfg(test)]
impl DepthTapeSnapshot {
    pub fn waiting(link: Link, tick: Option<Price>) -> Self {
        Self {
            link,
            tick: tick.unwrap_or_default(),
            tape: TapeView::default(),
        }
    }
}

#[derive(Default)]
struct DepthCache {
    ladder: Memo<Made, DepthSnapshot>,
    tape: Memo<u64, DepthTapeSnapshot>,
}

type Feeds<F> = LeaseMap<DepthMarket, DepthRecord, F, DepthCache>;

/// A cheap handle: clones share the feeds.
#[derive(Clone)]
pub struct DepthHost {
    feeds: Arc<Mutex<Feeds<DepthFeed>>>,
    watchers: Arc<Mutex<std::collections::HashMap<DepthMarket, crate::host::Watchers>>>,
    #[cfg(test)]
    seeded: Arc<Mutex<std::collections::HashMap<DepthMarket, Arc<Mutex<DepthRecord>>>>>,
    #[cfg(test)]
    demand_count: Arc<std::sync::atomic::AtomicUsize>,
}

impl Running for DepthFeed {
    fn is_running(&self) -> bool {
        DepthFeed::is_running(self)
    }
}

impl Terminal for DepthRecord {
    fn is_terminal(&self) -> bool {
        self.is_unlisted()
    }
}

impl Default for DepthHost {
    fn default() -> Self {
        Self {
            feeds: Arc::new(Mutex::new(LeaseMap::default())),
            watchers: Arc::new(Mutex::new(std::collections::HashMap::new())),
            #[cfg(test)]
            seeded: Arc::new(Mutex::new(std::collections::HashMap::new())),
            #[cfg(test)]
            demand_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }
}

impl DepthHost {
    /// Seeds a deterministic offline [`DepthRecord`] for tests and offscreen PNG captures so
    /// [`Self::watch`] and [`Self::watch_tape`] exercise real snapshot math with zero live sockets.
    #[cfg(test)]
    pub fn seed_record(&self, market: DepthMarket, record: DepthRecord) {
        lock(&self.seeded).insert(market, Arc::new(Mutex::new(record)));
    }

    /// Number of watch/watch_tape calls observed in tests (for verifying pause/sleep demand drop).
    #[cfg(test)]
    pub fn test_demand_calls(&self) -> usize {
        self.demand_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn watchers_for(
        &self,
        feeds: &Feeds<DepthFeed>,
        market: &DepthMarket,
    ) -> crate::host::Watchers {
        let mut watchers = lock(&self.watchers);
        if let Some(existing) = watchers.get(market) {
            let found = existing.clone();
            if watchers.len() > feeds.len() {
                watchers.retain(|key, _| key == market || feeds.contains(key));
            }
            return found;
        }
        watchers.retain(|key, _| feeds.contains(key));
        watchers.entry(market.clone()).or_default().clone()
    }

    /// Called by a panel each frame it is drawn: keeps the socket of `market` open (opening it,
    /// with an empty record, if it is not) and returns its depth for `view`.
    pub fn watch(
        &self,
        ctx: &egui::Context,
        market: &DepthMarket,
        view: View,
    ) -> Arc<DepthSnapshot> {
        #[cfg(test)]
        {
            self.demand_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(record) = lock(&self.seeded).get(market).cloned() {
                return Arc::new(lock(&record).snapshot(view, now_ms()));
            }
            let _ = ctx;
            return Arc::new(DepthSnapshot::waiting(Link::Connecting, None));
        }
        #[cfg(not(test))]
        {
            let mut feeds = lock(&self.feeds);
            let watchers = self.watchers_for(&feeds, market);
            watchers.add(ctx);
            let now = now_ms();
            let entry = feeds.entry_for(
                market,
                now,
                || new_record(market),
                |record, lease| {
                    DepthFeed::start(
                        market.clone(),
                        Arc::clone(record),
                        lease.clone(),
                        watchers.notify(ctx),
                    )
                },
            );
            ctx.request_repaint_after(REFRESH);
            snapshot(&entry.record, &mut entry.cache.ladder, view, now)
        }
    }

    /// Called by a Time & Sales panel each frame it is drawn: renews the exact same shared feed
    /// lease for `market` (zero duplicate sockets when Depth is also open) and returns only the
    /// latest trades tape without invalidating the ladder cache.
    pub fn watch_tape(
        &self,
        ctx: &egui::Context,
        market: &DepthMarket,
    ) -> Arc<DepthTapeSnapshot> {
        #[cfg(test)]
        {
            self.demand_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(record) = lock(&self.seeded).get(market).cloned() {
                let snap = lock(&record).snapshot(
                    View {
                        group: None,
                        centre: None,
                        rows: 1,
                    },
                    now_ms(),
                );
                return Arc::new(DepthTapeSnapshot {
                    link: snap.link,
                    tick: snap.tick,
                    tape: snap.tape,
                });
            }
            let _ = ctx;
            return Arc::new(DepthTapeSnapshot::waiting(Link::Connecting, None));
        }
        #[cfg(not(test))]
        {
            let mut feeds = lock(&self.feeds);
            let watchers = self.watchers_for(&feeds, market);
            watchers.add(ctx);
            let now = now_ms();
            let entry = feeds.entry_for(
                market,
                now,
                || new_record(market),
                |record, lease| {
                    DepthFeed::start(
                        market.clone(),
                        Arc::clone(record),
                        lease.clone(),
                        watchers.notify(ctx),
                    )
                },
            );
            ctx.request_repaint_after(REFRESH);
            tape_snapshot(&entry.record, &mut entry.cache.tape, now)
        }
    }
}

/// The snapshot for `view` as of `now_ms`, reused while the record's revision, the second and the
/// view hold.
fn snapshot(
    record: &Mutex<DepthRecord>,
    cache: &mut Memo<Made, DepthSnapshot>,
    view: View,
    now_ms: i64,
) -> Arc<DepthSnapshot> {
    let record = lock(record);
    cache.get_or((record.revision(), now_ms / 1_000, view), || {
        record.snapshot(view, now_ms)
    })
}

/// The tape snapshot as of `now_ms`, reused while the record's revision holds.
fn tape_snapshot(
    record: &Mutex<DepthRecord>,
    cache: &mut Memo<u64, DepthTapeSnapshot>,
    now_ms: i64,
) -> Arc<DepthTapeSnapshot> {
    let record = lock(record);
    cache.get_or(record.revision(), || {
        let snap = record.snapshot(
            View {
                group: None,
                centre: None,
                rows: 1,
            },
            now_ms,
        );
        DepthTapeSnapshot {
            link: snap.link,
            tick: snap.tick,
            tape: snap.tape,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::depth::{
        BookEvent, Event, Levels, Link, Price, Snapshot, SnapshotAndDeltas,
    };

    const NOW: i64 = 5_000_000_000;

    fn price(text: &str) -> Price {
        Price::parse(text).unwrap()
    }

    fn live_record() -> Mutex<DepthRecord> {
        let mut record = DepthRecord::new(Box::new(SnapshotAndDeltas::default()));
        record.set_tick(price("0.01"));
        record.link(true);
        record.apply(
            Event::Book(BookEvent::Snapshot(Snapshot {
                id: 1,
                levels: Levels {
                    bids: vec![(price("99"), 1.0)],
                    asks: vec![(price("101"), 1.0)],
                },
            })),
            NOW,
        );
        Mutex::new(record)
    }

    #[test]
    fn lane_d2_reopening_the_same_unlisted_book_after_a_lapsed_lease_asks_again() {
        use local_charts_market_core::exchange::{Exchange, ExchangeMarket, Market};
        let market = DepthMarket {
            venue: ExchangeMarket {
                exchange: Exchange::Binance,
                market: Market::Spot,
            },
            symbol: "NOPEUSDT".to_owned(),
            quote: Some("USDT".to_owned()),
        };
        let host = DepthHost::default();
        let mut feeds = lock(&host.feeds);
        let mut starts = 0;
        // Two frames on the first visit, then no book panel anywhere for an hour.
        for now in [NOW, NOW + 16, NOW + 3_600_000] {
            feeds.entry_for(
                &market,
                now,
                || DepthRecord::new(Box::new(SnapshotAndDeltas::default())),
                |record, lease| {
                    starts += 1;
                    DepthFeed::lane_d_unlisted(record, lease.clone())
                },
            );
        }
        assert_eq!(starts, 2, "the fresh visit never checked the listing again");
    }

    #[test]
    fn lane_d_an_unlisted_book_survives_the_next_panel_frame() {
        use local_charts_market_core::depth::DiffStream;
        use local_charts_market_core::exchange::{Exchange, ExchangeMarket, Market};

        let market = DepthMarket {
            venue: ExchangeMarket {
                exchange: Exchange::Binance,
                market: Market::Spot,
            },
            symbol: "NOPEUSDT".to_owned(),
            quote: Some("USDT".to_owned()),
        };
        let view = View {
            group: None,
            centre: None,
            rows: 30,
        };
        let host = DepthHost::default();
        let mut feeds = lock(&host.feeds);
        let mut starts = 0;
        for now in [NOW, NOW + 16, NOW + 32] {
            // The same entry and snapshot as watch(), with the tick lookup resolved inline.
            let entry = feeds.entry_for(
                &market,
                now,
                || DepthRecord::new(Box::new(DiffStream::default())),
                |record, lease| {
                    starts += 1;
                    DepthFeed::lane_d_unlisted(record, lease.clone())
                },
            );
            let seen = snapshot(&entry.record, &mut entry.cache.ladder, view, now);
            assert_eq!(seen.link, Link::Unlisted);
        }
        assert_eq!(starts, 1, "repainting retried an unlisted book");
    }

    #[test]
    fn a_snapshot_is_reused_until_the_book_the_second_or_the_view_changes() {
        let record = live_record();
        let mut cache = Memo::default();
        let view = View {
            group: None,
            centre: None,
            rows: 30,
        };
        let first = snapshot(&record, &mut cache, view, NOW);
        assert_eq!(first.link, Link::Live);
        assert!(Arc::ptr_eq(
            &first,
            &snapshot(&record, &mut cache, view, NOW + 500)
        ));

        let later = snapshot(&record, &mut cache, view, NOW + 1_000);
        assert!(!Arc::ptr_eq(&first, &later));

        let grouped = View {
            group: Some(price("0.05")),
            ..view
        };
        let regrouped = snapshot(&record, &mut cache, grouped, NOW + 1_000);
        assert!(!Arc::ptr_eq(&later, &regrouped));
        assert_eq!(regrouped.ladder.group, price("0.05"));

        let taller = View {
            rows: 31,
            ..grouped
        };
        let resized = snapshot(&record, &mut cache, taller, NOW + 1_000);
        assert!(!Arc::ptr_eq(&regrouped, &resized));
        assert_eq!(resized.ladder.rows.len(), 31);

        lock(&record).link(false);
        let dropped = snapshot(&record, &mut cache, taller, NOW + 1_000);
        assert!(!Arc::ptr_eq(&resized, &dropped));
        assert_eq!(dropped.link, Link::Reconnecting);
    }

    #[test]
    fn watchers_are_kept_per_market_so_one_symbol_does_not_drain_another() {
        use local_charts_market_core::exchange::{Exchange, ExchangeMarket, Market};

        let market = |symbol: &str| DepthMarket {
            venue: ExchangeMarket {
                exchange: Exchange::Binance,
                market: Market::Spot,
            },
            symbol: symbol.to_owned(),
            quote: Some("USDT".to_owned()),
        };
        let btc = market("BTCUSDT");
        let eth = market("ETHUSDT");
        let host = DepthHost::default();
        let mut feeds = lock(&host.feeds);
        feeds.entry_for(
            &btc,
            NOW,
            || DepthRecord::new(Box::new(SnapshotAndDeltas::default())),
            |record, lease| DepthFeed::lane_d_unlisted(record, lease.clone()),
        );
        feeds.entry_for(
            &eth,
            NOW,
            || DepthRecord::new(Box::new(SnapshotAndDeltas::default())),
            |record, lease| DepthFeed::lane_d_unlisted(record, lease.clone()),
        );
        let btc_watchers = host.watchers_for(&feeds, &btc);
        let eth_watchers = host.watchers_for(&feeds, &eth);
        drop(feeds);

        let ctx = egui::Context::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let out = Arc::clone(&seen);
        ctx.set_request_repaint_callback(move |info| {
            lock(&out).push(info.viewport_id);
        });
        let a = egui::ViewportId::from_hash_of("btc panel");
        let b = egui::ViewportId::from_hash_of("eth panel");
        for (id, watchers) in [(a, &btc_watchers), (b, &eth_watchers)] {
            for _ in 0..6 {
                let mut raw = egui::RawInput::default();
                raw.viewport_id = id;
                raw.viewports.insert(id, egui::ViewportInfo::default());
                let mut output = ctx.run_ui(raw, |ui| watchers.add(ui.ctx()));
                output.textures_delta.clear();
                if output
                    .viewport_output
                    .get(&id)
                    .is_some_and(|o| o.repaint_delay > Duration::from_secs(1))
                {
                    break;
                }
            }
        }
        lock(&seen).clear();
        btc_watchers.notify(&ctx).notify();
        assert_eq!(*lock(&seen), vec![a]);
        lock(&seen).clear();
        eth_watchers.notify(&ctx).notify();
        assert_eq!(*lock(&seen), vec![b]);
    }

    #[test]
    fn depth_and_tape_share_one_lease_keep_independent_caches_and_drop_only_when_both_stop() {
        use local_charts_market_core::depth::Trade;
        use local_charts_market_core::exchange::{Exchange, ExchangeMarket, Market};
        use local_charts_market_core::taker_flow::Taker;

        let market = DepthMarket {
            venue: ExchangeMarket {
                exchange: Exchange::Binance,
                market: Market::Spot,
            },
            symbol: "BTCUSDT".to_owned(),
            quote: Some("USDT".to_owned()),
        };
        let view = View {
            group: None,
            centre: None,
            rows: 10,
        };
        let host = DepthHost::default();
        let mut feeds = lock(&host.feeds);
        let mut starts = 0usize;

        let make_record = || {
            let mut record = DepthRecord::new(Box::new(SnapshotAndDeltas::default()));
            record.set_tick(price("0.50"));
            record.link(true);
            record.apply(
                Event::Book(BookEvent::Snapshot(Snapshot {
                    id: 1,
                    levels: Levels {
                        bids: vec![(price("100.00"), 2.0)],
                        asks: vec![(price("100.50"), 3.0)],
                    },
                })),
                NOW,
            );
            record.apply(
                Event::Trade(Trade {
                    time_ms: NOW,
                    price: price("100.50"),
                    size: 1.5,
                    taker: Taker::Buy,
                }),
                NOW,
            );
            record
        };

        // Depth viewer and Time & Sales viewer both query the same market -> only 1 feed starts.
        let (l1, t1) = {
            let entry = feeds.entry_for(&market, NOW, make_record, |record, lease| {
                starts += 1;
                DepthFeed::lane_d_unlisted(record, lease.clone())
            });
            let l = snapshot(&entry.record, &mut entry.cache.ladder, view, NOW);
            let t = tape_snapshot(&entry.record, &mut entry.cache.tape, NOW);
            (l, t)
        };
        assert_eq!(starts, 1);

        // Alternating ladder and tape queries on the same second & revision reuse BOTH caches
        // without thrashing each other!
        let (l2, t2) = {
            let entry = feeds.entry_for(&market, NOW + 200, make_record, |record, lease| {
                starts += 1;
                DepthFeed::lane_d_unlisted(record, lease.clone())
            });
            let t = tape_snapshot(&entry.record, &mut entry.cache.tape, NOW + 200);
            let l = snapshot(&entry.record, &mut entry.cache.ladder, view, NOW + 200);
            (l, t)
        };
        assert_eq!(starts, 1, "shared market must never open a duplicate feed");
        assert!(Arc::ptr_eq(&l1, &l2), "tape query must not thrash ladder Memo");
        assert!(Arc::ptr_eq(&t1, &t2), "ladder query must not thrash tape Memo");

        // One viewer pauses/closes while the other keeps renewing past LEASE (3s): feed stays alive!
        for step in [NOW + 2_000, NOW + 4_000, NOW + 6_000] {
            let entry = feeds.entry_for(&market, step, make_record, |record, lease| {
                starts += 1;
                DepthFeed::lane_d_unlisted(record, lease.clone())
            });
            let _ = tape_snapshot(&entry.record, &mut entry.cache.tape, step);
        }
        assert_eq!(
            starts, 1,
            "stopping one viewer while another still watches must keep the shared feed alive"
        );

        // Both viewers stop for > LEASE (10s later): lapsed entry is dropped and a fresh visit starts anew.
        let _ = feeds.entry_for(&market, NOW + 16_000, make_record, |record, lease| {
            starts += 1;
            DepthFeed::lane_d_unlisted(record, lease.clone())
        });
        assert_eq!(
            starts, 2,
            "once all viewers stop past LEASE, the lapsed feed must be released"
        );
    }
}
