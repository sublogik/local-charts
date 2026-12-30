//! The order-book feeds' owner, shared by every window: it opens the socket of each market a panel
//! asks about while one is drawn, closes it when none is, and hands each frame the latest
//! [`DepthSnapshot`] without blocking or recomputing it when nothing changed. The feeds' lifetimes are a
//! [`LeaseMap`], one entry per market.

use crate::clock::now_ms;
use crate::host::lease_map::{LeaseMap, Running, Terminal};
use crate::host::memo::Memo;
use crate::service::depth::{DepthFeed, new_record};
use eframe::egui;
use local_charts_market_core::depth::{DepthMarket, DepthRecord, DepthSnapshot, View};
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A ladder's pulling and stacking roll off as time passes, so the panel looks again this often
/// even when the book is quiet.
const REFRESH: Duration = Duration::from_secs(1);

/// What a snapshot was made for: the record's revision, the second and the view.
type Made = (u64, i64, View);

type Feeds<F> = LeaseMap<DepthMarket, DepthRecord, F, Memo<Made, DepthSnapshot>>;

/// A cheap handle: clones share the feeds.
#[derive(Clone)]
pub struct DepthHost {
    feeds: Arc<Mutex<Feeds<DepthFeed>>>,
    watchers: Arc<Mutex<std::collections::HashMap<DepthMarket, crate::host::Watchers>>>,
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
        }
    }
}

impl DepthHost {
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
        snapshot(&entry.record, &mut entry.cache, view, now)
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
            let seen = snapshot(&entry.record, &mut entry.cache, view, now);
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
}
