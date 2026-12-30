//! Opt-in end-to-end timing. Real worker wake, SQLite/WAL with sync, sound
//! queue and egui card. The feed, device and window system are substitutes.
use super::*;
use crate::host::alert::runtime::tests::NoNetwork;
use crate::model::alert::{
    AlertAsset, AlertCondition, AlertFrequency, AlertRuntimeCommand, AlertRuntimeCommandPayload,
    PriceAlert,
};
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::alert::macos_notifications::NullNotifier;
use crate::service::watchlist_quotes::Config;
use crate::store::Store;
use local_charts_bars::synthetic::{Construction, build_with};
use local_charts_market_core::{DataSource, InstrumentId, Kline};
use std::sync::{Barrier, mpsc};
use std::time::Instant;

const START: i64 = 1_700_000_040_000;

#[test]
#[ignore = "run alone with --release --nocapture to time the delivery path"]
fn measure_card_and_playback_while_hidden_and_loading_twelve_charts() {
    for loading in [false, true] {
        let path = std::env::temp_dir().join(format!(
            "alert-latency-{}.sqlite",
            crate::model::watchlist::new_id()
        ));
        let store = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let book = WatchlistQuoteBook::default();
        let coordinator = WatchlistQuoteCoordinator::with_provider(
            book.clone(),
            Arc::new(|| {}),
            Arc::new(NoNetwork),
            Config::default(),
        );
        let instrument = InstrumentId::new(DataSource::Binance, "TEST");
        let mut alert = PriceAlert::new(
            AlertAsset::new(instrument.clone(), "TEST", "Test"),
            AlertCondition::Crosses { target: 100. },
            START,
        );
        alert.frequency = AlertFrequency::EveryTime;
        alert.sound_choice = Some(Default::default());
        lock(&store)
            .enqueue_alert_command(&AlertRuntimeCommand::new(
                AlertRuntimeCommandPayload::Save {
                    alert: Box::new(alert),
                    baseline: Some(90.),
                },
                START,
            ))
            .unwrap();
        let banner = SharedAlertBanner::default();
        let ctx = egui::Context::default();
        let cards = Cards {
            banner: banner.clone(),
            ctx: ctx.clone(),
            book: book.clone(),
            trails: Default::default(),
        };
        let (sound, heard) = mpsc::channel();
        let (card, shown) = mpsc::channel();
        let (ready, start) = mpsc::channel();
        let stop = AtomicBool::new(false);
        let (mut sound_times, mut card_times) = (Vec::new(), Vec::new());
        thread::scope(|scope| {
            struct Stop<'a>(&'a AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _stop = Stop(&stop);
            let go = Barrier::new(if loading { 4 } else { 1 });
            // Twelve active chart loads spread across three workers, leaving
            // the machine's fourth core available for the rest of the app.
            let go = Arc::new(go);
            for _ in 0..if loading { 3 } else { 0 } {
                let barrier = go.clone();
                let stop = &stop;
                scope.spawn(move || {
                    let mut charts: Vec<Vec<Kline>> = (0..4).map(|_| vec![]).collect();
                    barrier.wait();
                    while !stop.load(Ordering::Acquire) {
                        for candles in &mut charts {
                            candles.clear();
                            candles.extend((0..10_000).map(|i| Kline {
                                open_time: START + i * 60_000,
                                close_time: START + i * 60_000 + 59_999,
                                open: 90.,
                                close: 95.,
                                low: 85.,
                                high: 101.,
                                volume: 100.,
                            }));
                            std::hint::black_box(build_with(
                                Construction::HeikinAshi,
                                candles,
                                START + 700_000_000,
                            ));
                        }
                    }
                });
            }
            let worker = scope.spawn(|| {
                let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::App);
                let sounder = crate::service::sound::test_player(move || {
                    sound.send(Instant::now()).unwrap();
                });
                runner.on_committed(Box::new(move |events, settings, now| {
                    cards.show(events, settings, now);
                    card.send(now).unwrap();
                }));
                let store = lock(&store).alert_connection().unwrap();
                let mut host = AlertHost::load(&lock(&store), START);
                let mut ready = Some(ready);
                let mut n = 1;
                while !stop.load(Ordering::Acquire) {
                    let events = runner.tick(
                        &mut host,
                        &store,
                        &book,
                        &coordinator,
                        &NullNotifier,
                        &sounder,
                        &Default::default(),
                        AlertServiceState::Disabled,
                        START + n,
                    );
                    n += events.len() as i64;
                    if let Some(sender) = ready.take() {
                        sender.send(()).unwrap();
                    }
                    thread::park_timeout(Duration::from_millis(500));
                }
            });
            go.wait();
            start.recv_timeout(Duration::from_secs(10)).unwrap();
            for i in 1..=100 {
                let mut input = egui::RawInput::default();
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .minimized = Some(loading);
                let price = if i % 2 == 1 { 110. } else { 90. };
                let before = Instant::now();
                book.apply(
                    [(
                        instrument.key(),
                        WatchlistQuote {
                            freshness: Freshness::Live,
                            last: Some(price),
                            timestamp_ms: Some(START + i),
                            ..Default::default()
                        },
                    )]
                    .into(),
                );
                let now = shown.recv_timeout(Duration::from_secs(2)).unwrap();
                let output = ctx.run_ui(input, |ui| {
                    banner.show(ui.ctx(), now);
                });
                assert!(!output.shapes.is_empty());
                card_times.push(before.elapsed().as_micros());
                sound_times.push(
                    heard
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap()
                        .duration_since(before)
                        .as_micros(),
                );
            }
            stop.store(true, Ordering::Release);
            worker.thread().unpark();
        });
        assert_eq!(
            lock(&store)
                .load_alert_snapshot()
                .unwrap()
                .unwrap()
                .history
                .len(),
            100
        );
        drop(store);
        let _ = std::fs::remove_file(path);
        for (what, mut samples) in [("card", card_times), ("playback", sound_times)] {
            samples.sort_unstable();
            eprintln!(
                "loading twelve charts and minimized = {loading}, {what} microseconds p50={} p99={} max={}",
                samples[49], samples[98], samples[99]
            );
            assert!(samples[99] < 50_000);
        }
    }
}
