//! What the alert runtime writes and when: an idle second nothing, a change only itself, and
//! never less than a restart needs to fire the same alerts.

use super::runtime::{AlertRuntimeRunner, agent_heartbeat_is_fresh};
use super::*;
use crate::model::alert::notification::NotificationContent;
use crate::model::alert::{
    AlertAsset, AlertCondition, AlertFrequency, AlertNotificationPermission, AlertRuntimeCommand,
    AlertRuntimeCommandPayload, AlertRuntimeOwner, AlertServiceState, AlertState, PriceAlert,
};
use crate::model::watchlist::quote::WatchlistQuote;
use crate::service::watchlist_quotes::{Config, QuoteProvider, Supply, WatchlistQuoteCoordinator};
use crate::store::other_writer::database;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market_core::market::quote::OwnReading;
use local_charts_market_core::{DataSource, InstrumentId, Listing};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const T0: i64 = 1_700_000_000_000;

fn btc() -> InstrumentId {
    InstrumentId::new(DataSource::Binance, "BTCUSDT")
}

fn alert(id: u64, instrument: InstrumentId) -> PriceAlert {
    let condition = AlertCondition::CrossesAbove { target: 100.0 };
    let mut alert = PriceAlert::new(AlertAsset::new(instrument, "BTC", "Bitcoin"), condition, T0);
    alert.id = id;
    alert.frequency = AlertFrequency::EveryTime;
    alert
}

fn save(alert: PriceAlert) -> AlertRuntimeCommandPayload {
    AlertRuntimeCommandPayload::Save {
        alert: Box::new(alert),
        baseline: Some(90.0),
    }
}

fn queue(store: &Store, payload: AlertRuntimeCommandPayload, now: i64) -> u64 {
    let command = AlertRuntimeCommand::new(payload, now);
    store.enqueue_alert_command(&command).unwrap();
    command.id
}

/// A notifier that can be made to fail, so that a trigger is tried again later.
#[derive(Default)]
struct Post {
    down: AtomicBool,
}

impl Notifier for Post {
    fn deliver(&self, _: &NotificationContent) -> Result<(), String> {
        if self.down.load(Ordering::Relaxed) {
            Err("down".into())
        } else {
            Ok(())
        }
    }

    fn permission(&self) -> AlertNotificationPermission {
        AlertNotificationPermission::Authorized
    }
}

struct Silent;

impl Sounder for Silent {
    fn play(&self, _: crate::service::sound::Sound) {}

    fn play_alert(&self, _: crate::model::alert::AlertSoundChoice) {}
}

struct NoNetwork;

impl QuoteProvider for NoNetwork {
    fn supply(&self, _: Listing) -> Supply {
        Supply::Polled
    }

    fn quotes(&self, _: Listing, _: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::default())
    }

    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

/// The save at the end of a second.
fn save_second(host: &mut AlertHost, store: &Store, now: i64) {
    host.save_due(store, now);
}

/// One second of a host as the runtime drives it, without the quote layer.
fn second(
    host: &mut AlertHost,
    store: &Store,
    book: &WatchlistQuoteBook,
    post: &Post,
    now: i64,
) -> Vec<AlertTriggerEvent> {
    host.drain_commands(store, now);
    let events = host.evaluate_from_book_with_rates(book, &Default::default(), now);
    host.dispatch_notifications(post, now);
    save_second(host, store, now);
    events
}

fn price(book: &WatchlistQuoteBook, instrument: &InstrumentId, last: f64, at: i64) {
    let quote = WatchlistQuote {
        last: Some(last),
        timestamp_ms: Some(at),
        ..Default::default()
    };
    book.apply(HashMap::from([(instrument.key(), quote)]));
}

/// The runtime over a store file, one tick at a time.
struct Rig {
    store: SharedStore,
    host: AlertHost,
    runner: AlertRuntimeRunner,
    owner: AlertRuntimeOwner,
    book: WatchlistQuoteBook,
    coordinator: WatchlistQuoteCoordinator,
    now: i64,
}

impl Rig {
    fn new(store: Store, owner: AlertRuntimeOwner) -> Self {
        let book = WatchlistQuoteBook::default();
        Self {
            host: AlertHost::load(&store, T0),
            store: Arc::new(Mutex::new(store)),
            runner: AlertRuntimeRunner::new(owner),
            owner,
            coordinator: WatchlistQuoteCoordinator::with_provider(
                // A book of its own: with no network it would mark the test's quotes as gone.
                WatchlistQuoteBook::default(),
                Arc::new(|| {}),
                Arc::new(NoNetwork),
                Config::default(),
            ),
            book,
            now: T0,
        }
    }

    fn tick(&mut self) -> usize {
        self.now += 1_000;
        self.runner
            .tick(
                &mut self.host,
                &self.store,
                &self.book,
                &self.coordinator,
                &Post::default(),
                &Silent,
                &HashMap::new(),
                AlertServiceState::Enabled,
                self.now,
            )
            .len()
    }

    /// The process dies between two ticks: nothing in memory reaches the store.
    fn crash(&mut self) {
        self.host = AlertHost::load(&self.store.lock().unwrap(), self.now);
        self.runner = AlertRuntimeRunner::new(self.owner);
    }

    /// Rows this connection wrote since the last call.
    fn rows_written(&self, seen: &mut u64) -> u64 {
        let total = self.store.lock().unwrap().raw_connection().total_changes();
        total - std::mem::replace(seen, total)
    }
}

fn stored(store: &Store) -> AlertPersistenceSnapshot {
    store.load_alert_snapshot().unwrap().expect("a snapshot")
}

#[test]
fn an_idle_second_of_the_app_writes_nothing_and_shows_a_current_heartbeat() {
    let store = Store::open_in_memory().unwrap();
    queue(&store, save(alert(1, btc())), T0);
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    price(&rig.book, &btc(), 95.0, T0 + 1_000);
    rig.tick();
    let stamp = rig.store.lock().unwrap().change_stamp();
    for _ in 0..120 {
        assert_eq!(rig.tick(), 0);
        assert_eq!(rig.host.health().heartbeat_ms, Some(rig.now));
    }
    assert_eq!(rig.store.lock().unwrap().change_stamp(), stamp);
    // The next run of the app starts with the same standing: still nothing to write.
    rig.crash();
    rig.tick();
    assert_eq!(rig.store.lock().unwrap().change_stamp(), stamp);
}

#[test]
fn the_login_items_heartbeat_is_one_setting_that_the_app_sees_without_reading_the_alerts() {
    let path = database("alert-agent-beat");
    let store = Store::open(&path).unwrap();
    queue(&store, save(alert(1, btc())), T0);
    let mut agent = Rig::new(store, AlertRuntimeOwner::Agent);
    agent.tick();
    let gui = Store::open(&path).unwrap();
    let mut shown = AlertHost::load(&gui, T0);
    let revision = shown.snapshot().revision;
    let mut seen = 0;
    agent.rows_written(&mut seen);
    for _ in 0..20 {
        agent.tick();
        assert_eq!(agent.rows_written(&mut seen), 1);
        assert!(shown.reload_from_store(&gui, agent.now).is_empty());
        assert_eq!(shown.health(), agent.host.health());
        assert!(agent_heartbeat_is_fresh(shown.health(), agent.now));
        assert_eq!(shown.snapshot().revision, revision);
    }
    // What the agent does after that still arrives, once.
    price(&agent.book, &btc(), 101.0, agent.now + 1_000);
    assert_eq!(agent.tick(), 1);
    assert_eq!(shown.reload_from_store(&gui, agent.now).len(), 1);
    assert!(shown.reload_from_store(&gui, agent.now).is_empty());
    assert_eq!(shown.snapshot(), agent.host.snapshot());
}

#[test]
fn a_busy_alert_view_catches_up_on_quotes_and_completed_bars_without_a_trigger() {
    use crate::model::alert::health::Coverage;
    use local_charts_market_core::{Kline, Timeframe};

    let store = Store::open_in_memory().unwrap();
    let mut host = AlertHost::load(&store, T0);
    host.watch_view();
    let view = Mutex::new(AlertHost::load(&store, T0));
    queue(&store, save(alert(1, btc())), T0);
    let euro = InstrumentId::new(DataSource::Ibkr, "EUR@IDEALPRO.USD.CASH.1");
    let fx = alert(2, euro);
    let market = fx.market();
    queue(&store, save(fx), T0);
    host.drain_commands(&store, T0);
    let start = T0 + 40_000;
    let now = start + 60_000;
    host.update_health(AlertRuntimeHealth {
        owner: AlertRuntimeOwner::App,
        heartbeat_ms: Some(now),
        ..Default::default()
    });
    assert!(host.save_if_dirty(&store));
    assert!(host.publish_view(&view, &store, now));
    let busy = view.lock().unwrap();
    let initial = busy.chart_rules();
    for rule in initial.iter() {
        assert_eq!(busy.health().coverage(rule, now), Coverage::Waiting);
    }

    let book = WatchlistQuoteBook::default();
    price(&book, &btc(), 95., now);
    assert!(
        host.evaluate_from_book_with_rates(&book, &FxRates::default(), now)
            .is_empty()
    );
    assert!(host.save_if_dirty(&store));
    assert!(!host.publish_view(&view, &store, now));
    let candle = Kline {
        open_time: start,
        close_time: now - 1,
        open: 90.,
        low: 89.,
        high: 96.,
        close: 95.,
        volume: 10.,
    };
    assert!(
        host.engine
            .replay(&market, Timeframe::MINUTE_1, &[candle], now)
            .is_empty()
    );
    assert!(host.save_if_dirty(&store));
    drop(busy);

    let expected = [Coverage::Rotating, Coverage::CompletedBars];
    let coverage = |host: &AlertHost, rules: &[PriceAlert]| {
        rules
            .iter()
            .map(|a| host.health().coverage(a, now))
            .collect::<Vec<_>>()
    };
    assert_eq!(coverage(&host, &host.snapshot().alerts), expected);
    let repaint = host.publish_view(&view, &store, now);
    let shown = view.lock().unwrap();
    assert_eq!(coverage(&shown, &shown.snapshot().alerts), expected);
    assert_eq!(coverage(&shown, &shown.chart_rules()), expected);
    assert_eq!(coverage(&shown, &initial), [Coverage::Waiting; 2]);
    assert!(
        repaint,
        "a completed evaluation is visible without any event"
    );
    assert!(shown.snapshot().history.is_empty());
    drop(shown);
    assert!(!host.publish_view(&view, &store, now));
}

#[test]
fn a_change_among_many_writes_only_its_own_rows() {
    let store = Store::open_in_memory().unwrap();
    let other = InstrumentId::new(DataSource::Binance, "ETHUSDT");
    let snapshot = AlertPersistenceSnapshot {
        alerts: (1..500)
            .map(|id| alert(id, other.clone()))
            .chain([alert(500, btc())])
            .collect(),
        ..Default::default()
    };
    store
        .save_alert_snapshot_and_acknowledge(&snapshot, &[])
        .unwrap();
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    price(&rig.book, &btc(), 95.0, T0 + 1_000);
    price(&rig.book, &other, 95.0, T0 + 1_000);
    rig.tick();
    let mut seen = 0;
    rig.rows_written(&mut seen);
    price(&rig.book, &btc(), 101.0, T0 + 2_000);
    assert_eq!(rig.tick(), 1);
    // The alert, its pending trigger and the revision, then the delivery
    // outcome and its revision. Effects must follow the first durable commit.
    assert_eq!(rig.rows_written(&mut seen), 5);
    queue(
        &rig.store.lock().unwrap(),
        AlertRuntimeCommandPayload::Delete(7),
        T0,
    );
    rig.rows_written(&mut seen);
    rig.tick();
    // The alert, the revision, the two lists of command ids and the command.
    assert_eq!(rig.rows_written(&mut seen), 5);
}

#[test]
fn checkpointed_quotes_are_local_and_block_a_stale_writer() {
    let store = Store::open_in_memory().unwrap();
    let mut state = store.ensure_sync_state("PC", "hw").unwrap();
    state.enabled = true;
    state.initial_sync_done = true;
    store.save_sync_state(&state).unwrap();
    let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT");
    queue(&store, save(alert(1, btc())), T0);
    queue(&store, save(alert(2, eth.clone())), T0);
    let mut owner = AlertHost::load(&store, T0);
    owner.drain_commands(&store, T0);
    assert!(owner.save_due(&store, T0));
    let revision = owner.snapshot().revision;
    let uploads = store.outbox().unwrap();
    let mut mirror = AlertHost::load(&store, T0);
    let mut stale = AlertHost::load(&store, T0);
    let book = WatchlistQuoteBook::default();
    price(&book, &btc(), 91., T0 + 1_000);
    price(&book, &eth, 92., T0 + 1_000);
    let now = T0 + 2_000;
    assert!(second(&mut owner, &store, &book, &Post::default(), now).is_empty());
    assert_eq!(owner.snapshot().revision, revision);
    assert_eq!(stored(&store).alerts, owner.snapshot().alerts);
    assert_eq!(store.outbox().unwrap(), uploads);
    assert!(mirror.reload_from_store(&store, now).is_empty());
    assert_eq!(mirror.snapshot().alerts, owner.snapshot().alerts);

    let stamp = store.change_stamp();
    assert!(second(&mut owner, &store, &book, &Post::default(), now + 1).is_empty());
    assert_eq!(store.change_stamp(), stamp, "no new quotes");
    let delayed = WatchlistQuoteBook::default();
    price(&delayed, &btc(), 105., T0 + 500);
    let old = stale.evaluate_from_book_with_rates(&delayed, &FxRates::default(), now);
    assert_eq!(old.len(), 1);
    assert!(!stale.save_due(&store, now));
    assert!(stored(&store).history.is_empty());

    let rows = || -> i64 {
        store
            .raw_connection()
            .query_row("SELECT count(*) FROM alert_quote_checkpoint", [], |r| {
                r.get(0)
            })
            .unwrap()
    };
    assert_eq!(rows(), 2);
    queue(&store, AlertRuntimeCommandPayload::Delete(1), now);
    owner.drain_commands(&store, now);
    assert!(owner.save_due(&store, now));
    assert_eq!(rows(), 1);
    assert!(mirror.reload_from_store(&store, now).is_empty());
    assert_eq!(mirror.snapshot().alerts, owner.snapshot().alerts);
    assert_eq!(mirror.snapshot().alerts[0].previous_value, Some(92.));
    assert!(owner.save_if_dirty(&store));
    assert_eq!(rows(), 0);
    assert_eq!(stored(&store).alerts, owner.snapshot().alerts);
}

#[test]
fn a_watchlist_checkpoint_follows_the_right_member_across_reordering() {
    use crate::model::watchlist::{Watchlist, WatchlistInstrument};

    let store = Store::open_in_memory().unwrap();
    let mut list = Watchlist::new("Pair");
    let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT");
    for instrument in [eth.clone(), btc()] {
        let name = instrument.symbol.clone();
        list.add(WatchlistInstrument::new(instrument, &name, &name), None)
            .unwrap();
    }
    list.updated_at_ms = T0;
    let mut rule = alert(1, btc());
    rule.watch.list = Some(list.id);
    store
        .replace_documents("watchlist", &[list.clone()])
        .unwrap();
    queue(&store, save(rule), T0);
    let mut host = AlertHost::load(&store, T0);
    let book = WatchlistQuoteBook::default();
    let post = Post::default();
    price(&book, &eth, 90., T0 + 1_000);
    price(&book, &btc(), 92., T0 + 1_000);
    assert!(second(&mut host, &store, &book, &post, T0 + 1_000).is_empty());
    let revision = host.snapshot().revision;
    price(&book, &btc(), 95., T0 + 3_000);
    assert!(second(&mut host, &store, &book, &post, T0 + 3_000).is_empty());
    assert_eq!(host.snapshot().revision, revision);
    assert_eq!(stored(&store).alerts, host.snapshot().alerts);

    list.entries.reverse();
    store.replace_documents("watchlist", &[list]).unwrap();
    host = AlertHost::load(&store, T0 + 4_000);
    host.drain_commands(&store, T0 + 4_000);
    assert!(host.save_due(&store, T0 + 4_000));
    assert_eq!(stored(&store).alerts, host.snapshot().alerts);
    host = AlertHost::load(&store, T0 + 4_000);
    let delayed = WatchlistQuoteBook::default();
    price(&delayed, &eth, 105., T0 + 2_000);
    price(&delayed, &btc(), 105., T0 + 2_000);
    let events = second(&mut host, &store, &delayed, &post, T0 + 5_000);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].asset.instrument, eth);
}

#[test]
fn same_side_quotes_checkpoint_only_the_order_between_full_saves() {
    let store = Store::open_in_memory().unwrap();
    queue(&store, save(alert(1, btc())), T0);
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    price(&rig.book, &btc(), 90.0, T0 + 1_000);
    rig.tick();
    let mut seen = 0;
    rig.rows_written(&mut seen);
    let revision = rig.host.snapshot().revision;
    let mut writes = Vec::new();
    for n in 0..90 {
        price(&rig.book, &btc(), 91.0 + f64::from(n % 5), rig.now + 1_000);
        rig.tick();
        writes.push(rig.rows_written(&mut seen));
    }
    assert_eq!(rig.host.snapshot().revision, revision + 2);
    assert_eq!(writes.iter().filter(|&&rows| rows == 1).count(), 88);
    // Both complete saves also retire the previous quote row.
    assert_eq!(writes.iter().filter(|&&rows| rows == 3).count(), 2);
    price(&rig.book, &btc(), 99.0, rig.now + 1_000);
    rig.tick();
    rig.host.save_if_dirty(&rig.store.lock().unwrap());
    assert_eq!(
        stored(&rig.store.lock().unwrap()).alerts,
        rig.host.snapshot().alerts
    );
    rig.rows_written(&mut seen);
    rig.host.save_if_dirty(&rig.store.lock().unwrap());
    assert_eq!(rig.rows_written(&mut seen), 0, "nothing is left to save");
}

#[test]
fn a_late_quote_after_a_crash_does_not_consume_a_one_shot() {
    for restart in [false, true] {
        let store = Store::open_in_memory().unwrap();
        let mut once = alert(1, btc());
        once.frequency = AlertFrequency::Once;
        queue(&store, save(once), T0);
        let mut host = AlertHost::load(&store, T0);
        let step = |host: &mut AlertHost, last, at: i64, received: i64| {
            // A fresh book each time so an older message reaches the engine after a restart.
            let book = WatchlistQuoteBook::default();
            price(&book, &btc(), last, T0 + at);
            second(host, &store, &book, &Post::default(), T0 + received)
        };
        host.drain_commands(&store, T0);
        assert!(host.save_due(&store, T0));
        assert!(step(&mut host, 90., 1_000, 1_000).is_empty());
        assert!(step(&mut host, 95., 11_000, 11_000).is_empty());
        if restart {
            host = AlertHost::load(&store, T0 + 12_000);
        }
        assert!(
            step(&mut host, 105., 6_000, 13_000).is_empty(),
            "a delayed crossing fired after restart={restart}"
        );
        assert_eq!(host.snapshot().alerts[0].state, AlertState::Active);
        // A genuinely newer quote can arrive late too. The restart clock is not a cutoff.
        assert_eq!(step(&mut host, 106., 11_500, 14_000).len(), 1);
        assert_eq!(host.snapshot().alerts[0].state, AlertState::Triggered);
        assert_eq!(host.snapshot().history.len(), 1);
    }
}

#[test]
fn a_crossing_right_after_a_crash_fires_once() {
    let store = Store::open_in_memory().unwrap();
    queue(&store, save(alert(1, btc())), T0);
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    for last in [110.0, 99.0, 98.0] {
        price(&rig.book, &btc(), last, rig.now + 1_000);
        rig.tick();
    }
    // The full document can still say 99. The local quote checkpoint carries 98.
    let history = rig.host.snapshot().history.len();
    rig.crash();
    price(&rig.book, &btc(), 101.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 1);
    rig.crash();
    assert_eq!(rig.tick(), 0, "the same quote again");
    price(&rig.book, &btc(), 102.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 0);
    assert_eq!(rig.host.snapshot().history.len(), history + 1);
}

/// A small deterministic generator, so that a failing case can be run again.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}

/// Markets whose quotes the engine judges in different ways: two that trade, a series of the
/// user's own and a formula made with one.
fn markets() -> [InstrumentId; 4] {
    [
        btc(),
        InstrumentId::new(DataSource::Binance, "ETHUSDT"),
        InstrumentId::new(DataSource::Custom, "NETFLOW"),
        InstrumentId::new(DataSource::Formula, "BINANCE:BTCUSDT*CUSTOM:NETFLOW"),
    ]
}

fn random_alert(dice: &mut Dice, id: u64) -> PriceAlert {
    let mut alert = alert(id, markets()[dice.roll(4) as usize].clone());
    alert.condition = match dice.roll(5) {
        0 => AlertCondition::CrossesAbove { target: 100.0 },
        1 => AlertCondition::CrossesBelow { target: 100.0 },
        2 => AlertCondition::Crosses { target: 100.0 },
        3 => AlertCondition::rises_by(25.0, 80.0),
        _ => AlertCondition::falls_by(50.0, 200.0),
    };
    if dice.roll(3) == 0 {
        alert.frequency = AlertFrequency::Once;
    }
    alert
}

/// Moves some of the markets. A trade has a time of its own; the user's values can also be
/// restated, under the time they had. `all` moves every one, each to a new time.
fn random_quotes(
    dice: &mut Dice,
    book: &WatchlistQuoteBook,
    own_at: &mut i64,
    now: i64,
    all: bool,
) {
    for instrument in markets() {
        if !all && dice.roll(3) == 0 {
            continue;
        }
        let mut quote = WatchlistQuote {
            last: Some(97.0 + dice.roll(7) as f64),
            timestamp_ms: Some(now),
            ..Default::default()
        };
        match instrument.source {
            DataSource::Custom => {
                if all || dice.roll(3) > 0 {
                    *own_at = now;
                }
                quote.timestamp_ms = Some(*own_at);
            }
            DataSource::Formula => {
                quote.own = vec![OwnReading {
                    series: "NETFLOW".into(),
                    known_ms: *own_at,
                    value: dice.roll(3) as f64,
                }];
            }
            _ => {}
        }
        book.apply(HashMap::from([(instrument.key(), quote)]));
    }
}

fn what_fired(events: &[AlertTriggerEvent]) -> Vec<(u64, f64, i64, String)> {
    events
        .iter()
        .map(|event| {
            (
                event.alert_id,
                event.observed_value,
                event.timestamp_ms,
                event.quote_fingerprint.clone(),
            )
        })
        .collect()
}

/// The guarantee the longer wait for a drifting price rests on: a runtime killed after any
/// second, over and over, fires what one that never stopped fires, no more and no less.
#[test]
fn a_runtime_killed_after_any_second_fires_what_an_unbroken_one_does() {
    let (mut fired, mut crashes) = (0, 0);
    for seed in 0..60 {
        let mut dice = Dice(seed);
        let (steady_store, broken_store) = (
            Store::open_in_memory().unwrap(),
            Store::open_in_memory().unwrap(),
        );
        let mut steady = AlertHost::load(&steady_store, T0);
        let mut broken = AlertHost::load(&broken_store, T0);
        let (book, post) = (WatchlistQuoteBook::default(), Post::default());
        for id in 1..=12 {
            let alert = random_alert(&mut dice, id);
            queue(&steady_store, save(alert.clone()), T0);
            queue(&broken_store, save(alert), T0);
        }
        let mut own_at = T0;
        for step in 1..=150 {
            let now = T0 + step * 1_000;
            // Exercise edits with a fresh value even on the markets that usually stand still.
            let edits = dice.roll(6) == 0;
            random_quotes(&mut dice, &book, &mut own_at, now, edits);
            if edits {
                let id = dice.roll(12) + 1;
                let state = if dice.roll(3) == 0 {
                    AlertState::Paused
                } else {
                    AlertState::Active
                };
                for store in [&steady_store, &broken_store] {
                    let baseline = None;
                    let payload = AlertRuntimeCommandPayload::SetState {
                        id,
                        state,
                        baseline,
                    };
                    queue(store, payload, now);
                }
            }
            let expected = second(&mut steady, &steady_store, &book, &post, now);
            let found = second(&mut broken, &broken_store, &book, &post, now);
            assert_eq!(
                what_fired(&found),
                what_fired(&expected),
                "seed {seed} step {step}"
            );
            fired += found.len();
            if dice.roll(4) == 0 {
                crashes += 1;
                broken = AlertHost::load(&broken_store, now);
            }
        }
        assert_eq!(
            what_fired(&broken.snapshot().history),
            what_fired(&steady.snapshot().history),
            "every trigger outlived the crashes"
        );
    }
    assert!(fired > 1_000 && crashes > 1_000, "{fired} {crashes}");
}

/// Any run of edits, triggers, failed deliveries and clears leaves the store, and the uploads
/// queued with it, as writing the whole snapshot every second did.
#[test]
fn saving_what_changed_leaves_the_store_as_saving_everything_did() {
    let (mut compared, mut uploads) = (0, 0);
    for seed in 0..40 {
        let mut dice = Dice(1_000 + seed);
        let [store, whole] = [0, 1].map(|_| {
            let store = Store::open_in_memory().unwrap();
            let mut state = store.ensure_sync_state("PC", "hw").unwrap();
            state.enabled = true;
            state.initial_sync_done = true;
            store.save_sync_state(&state).unwrap();
            store
        });
        let mut host = AlertHost::load(&store, T0);
        let (book, post) = (WatchlistQuoteBook::default(), Post::default());
        let (mut now, mut own_at) = (T0, T0);
        for step in 0..80 {
            now += 1_000 * (1 + dice.roll(20) as i64);
            for _ in 0..dice.roll(4) {
                let id = dice.roll(10) + 1;
                let payload = match dice.roll(12) {
                    0..=5 => save(random_alert(&mut dice, id)),
                    6 => AlertRuntimeCommandPayload::Delete(id),
                    7 => AlertRuntimeCommandPayload::SetState {
                        id,
                        state: AlertState::Paused,
                        baseline: None,
                    },
                    8 => AlertRuntimeCommandPayload::SetState {
                        id,
                        state: AlertState::Active,
                        baseline: Some(95.0),
                    },
                    9 if dice.roll(3) == 0 => AlertRuntimeCommandPayload::ClearHistory,
                    10 => AlertRuntimeCommandPayload::UpdateSettings(AlertNotificationSettings {
                        in_app_banners_enabled: dice.roll(2) == 0,
                        ..Default::default()
                    }),
                    // Most of the list at once, which sync holds for confirmation; one comes back.
                    11 if dice.roll(3) == 0 => {
                        for id in 1..=8 {
                            queue(&store, AlertRuntimeCommandPayload::Delete(id), now);
                        }
                        save(random_alert(&mut dice, id))
                    }
                    _ => AlertRuntimeCommandPayload::RequestNotificationAuthorization,
                };
                queue(&store, payload, now);
            }
            post.down.store(dice.roll(2) == 0, Ordering::Relaxed);
            random_quotes(&mut dice, &book, &mut own_at, now, false);
            second(&mut host, &store, &book, &post, now);
            whole
                .save_alert_snapshot_and_acknowledge(host.snapshot(), &[])
                .unwrap();

            let at = format!("seed {seed} step {step}");
            assert!(store.pending_alert_commands().is_empty(), "{at}");
            if dice.roll(3) == 0 {
                host.save_if_dirty(&store);
                let found = store.load_alert_snapshot().unwrap().unwrap_or_default();
                assert_eq!(&found, host.snapshot(), "{at}");
            }
            // Nothing is stored before the first change.
            let found = store.load_alert_snapshot().unwrap().unwrap_or_default();
            let expected = stored(&whole);
            let ids = |snapshot: &AlertPersistenceSnapshot| -> Vec<u64> {
                snapshot.alerts.iter().map(|alert| alert.id).collect()
            };
            assert_eq!(ids(&found), ids(&expected), "{at}");
            for (found, expected) in found.alerts.iter().zip(&expected.alerts) {
                assert!(found.same_definition(expected), "{at}");
                assert!(found.judges_like(expected), "{at}");
            }
            assert_eq!(found.history, expected.history, "{at}");
            assert_eq!(found.settings, expected.settings, "{at}");
            assert_eq!(
                found.processed_command_ids, expected.processed_command_ids,
                "{at}"
            );
            assert_eq!(found.rejected_commands, expected.rejected_commands, "{at}");
            let queued = |store: &Store| -> Vec<_> {
                let rows = store.outbox().unwrap().into_iter();
                rows.map(|row| (row.kind, row.sync_id, row.op, row.state))
                    .collect()
            };
            assert_eq!(queued(&store), queued(&whole), "{at}");
            compared += 1;
            uploads += queued(&store).len();
        }
    }
    assert!(compared == 3_200 && uploads > 3_200, "{uploads}");
}

#[test]
fn a_command_leaves_the_queue_only_with_what_it_changed() {
    let store = Store::open_in_memory().unwrap();
    queue(&store, save(alert(1, btc())), T0);
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    rig.tick();
    let store = Arc::clone(&rig.store);
    queue(
        &store.lock().unwrap(),
        AlertRuntimeCommandPayload::Delete(1),
        T0,
    );
    let sql = |text: &str| {
        let store = store.lock().unwrap();
        store.raw_connection().execute_batch(text).unwrap();
    };
    // The last statement of the save fails, after the alert's row went.
    sql("CREATE TRIGGER keep BEFORE DELETE ON alert_command
         BEGIN SELECT RAISE(ABORT, 'no'); END;");
    rig.tick();
    assert_eq!(stored(&store.lock().unwrap()).alerts.len(), 1);
    assert_eq!(store.lock().unwrap().pending_alert_commands().len(), 1);
    sql("DROP TRIGGER keep");
    rig.tick();
    assert!(stored(&store.lock().unwrap()).alerts.is_empty());
    assert!(store.lock().unwrap().pending_alert_commands().is_empty());
}

#[test]
fn rows_this_build_cannot_read_are_never_written_over() {
    let store = Store::open_in_memory().unwrap();
    for id in [1, 2] {
        queue(&store, save(alert(id, btc())), T0);
    }
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    price(&rig.book, &btc(), 101.0, T0 + 1_000);
    assert_eq!(rig.tick(), 2);
    let store = Arc::clone(&rig.store);
    let count = |sql: &str| -> i64 {
        let store = store.lock().unwrap();
        let connection = store.raw_connection();
        connection.query_row(sql, [], |row| row.get(0)).unwrap()
    };
    let raw = |sql: &str| {
        let store = store.lock().unwrap();
        store.raw_connection().execute_batch(sql).unwrap();
    };
    // Another build rewrites a trigger and an alert while this one runs.
    raw(
        "UPDATE alert_event SET payload = 'newer' WHERE alert_id = '1';
         UPDATE price_alert SET payload = 'newer' WHERE id = '1';",
    );
    let unread = "SELECT (SELECT COUNT(*) FROM alert_event WHERE payload = 'newer')
                       + (SELECT COUNT(*) FROM price_alert WHERE payload = 'newer')";
    for payload in [
        AlertRuntimeCommandPayload::ClearHistory,
        AlertRuntimeCommandPayload::Delete(1),
        save(alert(1, btc())),
    ] {
        queue(&store.lock().unwrap(), payload, T0);
        rig.tick();
        assert_eq!(count(unread), 2);
        assert_eq!(count("SELECT COUNT(*) FROM alert_event"), 2);
        assert!(!store.lock().unwrap().pending_alert_commands().is_empty());
    }
    // A runtime that starts on such rows leaves all of them alone.
    rig.crash();
    assert!(rig.host.load_error().is_some());
    rig.tick();
    rig.host.save_if_dirty(&store.lock().unwrap());
    assert_eq!(count(unread), 2);
    assert_eq!(store.lock().unwrap().pending_alert_commands().len(), 3);
}

#[test]
fn a_trigger_is_appended_beside_an_unreadable_one() {
    let store = Store::open_in_memory().unwrap();
    queue(&store, save(alert(1, btc())), T0);
    let mut rig = Rig::new(store, AlertRuntimeOwner::App);
    rig.tick();
    let store = Arc::clone(&rig.store);
    store
        .lock()
        .unwrap()
        .raw_connection()
        .execute_batch(
            "INSERT INTO alert_event (alert_id, timestamp, payload) VALUES ('9', 1, 'newer')",
        )
        .unwrap();
    price(&rig.book, &btc(), 101.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 1);
    let store = store.lock().unwrap();
    let rows: i64 = store
        .raw_connection()
        .query_row("SELECT COUNT(*) FROM alert_event", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 2);
}

/// Two processes over one file: the second follows the first, then takes over from it.
#[test]
fn a_second_process_takes_over_where_the_first_left_off() {
    let path = database("alert-second-owner");
    let mut first = Rig::new(Store::open(&path).unwrap(), AlertRuntimeOwner::App);
    queue(&first.store.lock().unwrap(), save(alert(1, btc())), T0);
    price(&first.book, &btc(), 90.0, T0 + 1_000);
    first.tick();
    let mut second = Rig::new(Store::open(&path).unwrap(), AlertRuntimeOwner::App);
    price(&first.book, &btc(), 101.0, first.now + 1_000);
    first.tick();
    price(&first.book, &btc(), 103.0, first.now + 1_000);
    first.tick();
    first.host.save_if_dirty(&first.store.lock().unwrap());
    second.now = first.now;
    let news = {
        let store = second.store.lock().unwrap();
        second.host.reload_from_store(&store, second.now)
    };
    assert_eq!(news.len(), 1);
    let with_its_own_heartbeat = AlertPersistenceSnapshot {
        health: second.host.health().clone(),
        ..first.host.snapshot().clone()
    };
    assert_eq!(second.host.snapshot(), &with_its_own_heartbeat);
    for (last, fires) in [(104.0, 0), (99.0, 0), (100.0, 1)] {
        price(&second.book, &btc(), last, second.now + 1_000);
        assert_eq!(second.tick(), fires);
    }
    let store = first.store.lock().unwrap();
    assert_eq!(first.host.reload_from_store(&store, second.now).len(), 1);
    assert_eq!(first.host.snapshot().history.len(), 2);
}

#[test]
fn simultaneous_watchlist_crossings_choose_the_same_one_shot_market() {
    use crate::model::watchlist::{Watchlist, WatchlistInstrument};
    use local_charts_market_core::lock::lock;
    let mut rig = Rig::new(Store::open_in_memory().unwrap(), AlertRuntimeOwner::App);
    let mut list = Watchlist::new("Pair");
    let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT");
    for instrument in [eth.clone(), btc()] {
        let name = instrument.symbol.clone();
        list.add(WatchlistInstrument::new(instrument, &name, &name), None)
            .unwrap();
    }
    list.updated_at_ms = T0;
    let mut rule = alert(1, btc());
    rule.frequency = AlertFrequency::Once;
    rule.watch.list = Some(list.id);
    lock(&rig.store)
        .replace_documents("watchlist", &[list])
        .unwrap();
    queue(&lock(&rig.store), save(rule), T0);
    assert_eq!(rig.tick(), 0);

    for (last, fired) in [(95., 0), (105., 1)] {
        let quote = WatchlistQuote {
            last: Some(last),
            timestamp_ms: Some(rig.now + 1_000),
            freshness: Freshness::Live,
            ..Default::default()
        };
        rig.book
            .apply([(eth.key(), quote.clone()), (btc().key(), quote)].into());
        assert_eq!(rig.tick(), fired);
    }
    assert_eq!(rig.host.snapshot().history[0].asset.instrument, btc());
}

#[test]
fn a_resumed_or_edited_alert_still_crosses_from_the_price_that_stood_there() {
    let path = database("alert-resumed");
    let mut rig = Rig::new(Store::open(&path).unwrap(), AlertRuntimeOwner::App);
    let send = |rig: &Rig, payload| queue(&rig.store.lock().unwrap(), payload, rig.now);
    send(&rig, save(alert(1, btc())));
    price(&rig.book, &btc(), 95.0, T0 + 1_000);
    assert_eq!(rig.tick(), 0);
    // Off and on again while the market stands still.
    for state in [AlertState::Paused, AlertState::Active] {
        let payload = AlertRuntimeCommandPayload::SetState {
            id: 1,
            state,
            baseline: None,
        };
        send(&rig, payload);
        assert_eq!(rig.tick(), 0);
    }
    price(&rig.book, &btc(), 101.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 1, "95 to 101 crosses 100");

    price(&rig.book, &btc(), 96.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 0);
    // A webhook it used was deleted: the alert is saved again, with no price to start from.
    let mut edited = rig.host.snapshot().alerts[0].clone();
    edited.webhook_endpoint_ids.clear();
    edited.note = "edited".into();
    let payload = AlertRuntimeCommandPayload::Save {
        alert: Box::new(edited),
        baseline: None,
    };
    send(&rig, payload);
    price(&rig.book, &btc(), 102.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 1, "the edit changed nothing about the crossing");

    // Edited in the window, which hands in the price it shows: already past the level, before the
    // alert has judged it.
    price(&rig.book, &btc(), 97.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 0);
    let mut edited = rig.host.snapshot().alerts[0].clone();
    edited.note = "edited again".into();
    let payload = AlertRuntimeCommandPayload::Save {
        alert: Box::new(edited),
        baseline: Some(103.0),
    };
    send(&rig, payload);
    price(&rig.book, &btc(), 103.0, rig.now + 1_000);
    assert_eq!(rig.tick(), 1, "97 to 103 crosses 100");
}

/// Nobody asked for the market while its alert was paused, so the book holds the price from then.
#[test]
fn a_resumed_alert_waits_for_a_price_from_after_the_pause() {
    let store = Store::open_in_memory().unwrap();
    let book = WatchlistQuoteBook::default();
    let mut host = AlertHost::load(&store, T0);
    queue(&store, save(alert(1, btc())), T0);
    for state in [AlertState::Paused, AlertState::Active] {
        let payload = AlertRuntimeCommandPayload::SetState {
            id: 1,
            state,
            baseline: None,
        };
        queue(&store, payload, T0);
    }
    host.drain_commands(&store, T0);
    let mut look = |unconfirmed: &[String], last: f64, at: i64| {
        price(&book, &btc(), last, at);
        let unconfirmed = unconfirmed.iter().cloned().collect();
        host.evaluate_confirmed(&book, &unconfirmed, &Default::default(), at)
            .len()
    };
    assert_eq!(look(&[btc().key()], 95.0, T0), 0);
    assert_eq!(look(&[], 105.0, T0 + 1_000), 0, "it was there already");
    assert_eq!(look(&[], 99.0, T0 + 2_000), 0);
    assert_eq!(look(&[], 101.0, T0 + 3_000), 1);
}

#[test]
fn resumed_ibkr_crossings_require_a_price_confirmed_since_activation() {
    use local_charts_market_core::lock::lock;
    use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
    for reconfirmed in [false, true] {
        let mut rig = Rig::new(Store::open_in_memory().unwrap(), AlertRuntimeOwner::App);
        let aapl = InstrumentId::new(DataSource::Ibkr, "AAPL");
        let post = |rig: &Rig, price, trade, received| {
            let quote = WatchlistQuote {
                last: Some(price),
                timestamp_ms: Some(trade),
                freshness: Freshness::Live,
                delivery: Some(QuoteDelivery {
                    kind: MarketDataKind::Realtime,
                    received_at_ms: received,
                }),
                ..Default::default()
            };
            rig.book.apply(HashMap::from([(aapl.key(), quote)]));
        };
        queue(&lock(&rig.store), save(alert(1, aapl.clone())), rig.now);
        let first = T0 + 1_000;
        post(&rig, 95., first, first);
        assert_eq!(rig.tick(), 0);
        for state in [AlertState::Paused, AlertState::Active] {
            let change = AlertRuntimeCommandPayload::SetState {
                id: 1,
                state,
                baseline: None,
            };
            queue(&lock(&rig.store), change, rig.now);
            if state == AlertState::Active && reconfirmed {
                // A new snapshot can confirm the very same trade.
                post(&rig, 95., first, rig.now + 500);
            }
            assert_eq!(rig.tick(), 0);
        }
        // A dormant book can still hold a recent price the supplier never reconfirmed.
        let mut trade = |price| {
            let at = rig.now + 1_000;
            post(&rig, price, at, at);
            rig.tick()
        };
        assert_eq!(
            trade(106.),
            usize::from(reconfirmed),
            "reconfirmed={reconfirmed}"
        );
        assert_eq!(trade(97.), 0);
        assert_eq!(trade(107.), 1, "a later actual crossing is still judged");
    }
}
