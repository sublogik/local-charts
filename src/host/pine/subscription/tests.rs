use super::*;
use crate::model::alert::pine::PineAlertState;
use local_charts_market::error::ErrorKind;
use local_charts_market_core::{DataSource, Kline};
use local_charts_pine::builtins::alert::call::call_sites;
use local_charts_pine::compiler::{self, NoLibraries};
use std::sync::Arc;

const SYMBOL: &str = "BINANCE:BTCUSDT";
const TF: Timeframe = Timeframe::HOUR_1;
const HOUR: i64 = 3_600_000;
const NOW: i64 = 4 * HOUR + 100;
const CALL: &str = "//@version=6\nindicator(\"S\")\nalert(\"any\", alert.freq_all)";
const MIXED: &str = "//@version=6\nindicator(\"S\")\nalertcondition(close > 100, \"Buy\", \"first\")\n\
    alertcondition(close > 100, \"Buy\", \"second\")\nalert(\"any\", alert.freq_all)";

thread_local! {
    /// Text whose scripts panic in their next runs on this test's thread.
    static PANIC_ON: std::cell::RefCell<Option<&'static str>> = const { std::cell::RefCell::new(None) };
}

/// Stands in for a fault in the interpreter or a data provider, which no valid script provokes.
pub(super) fn panic_if_marked(source: &str) {
    if PANIC_ON.with(|marker| {
        marker
            .borrow()
            .is_some_and(|marker| source.contains(marker))
    }) {
        panic!("injected interpreter fault");
    }
}

fn row(id: u64, source: &str) -> PineAlertSubscription {
    PineAlertSubscription {
        id,
        workspace_id: None,
        chart_id: 0,
        instance_id: None,
        script_id: None,
        script_name: "S".into(),
        source: source.into(),
        inputs: HashMap::new(),
        symbol_key: SYMBOL.into(),
        timeframe: TF.interval(),
        source_hash: crate::store::scripts::hash_source(source),
        note: String::new(),
        state: PineAlertState::Active,
        created_at_ms: 0,
        webhook_endpoint_ids: Vec::new(),
        snapshot: Some(PineAlertSnapshot::default()),
    }
}

fn select(row: &mut PineAlertSubscription, condition: usize, frequency: PineAlertFrequency) {
    let source = compiler::compile(&row.source, Limits::default(), &NoLibraries);
    assert!(source.is_valid(), "{:?}", source.diagnostics);
    let site = call_sites(&source.statements)
        .into_iter()
        .filter(|site| site.is_condition)
        .nth(condition)
        .expect("condition");
    let snapshot = row.snapshot.as_mut().expect("snapshot");
    snapshot.selector = PineAlertSelector::Condition(site.site);
    snapshot.frequency = frequency;
}

fn setup(rows: &[PineAlertSubscription]) -> (Store, PineSubscriptionHost) {
    let store = Store::open_in_memory().expect("open");
    store.replace_pine_subscriptions(rows).expect("write");
    let host = PineSubscriptionHost::load(&store);
    (store, host)
}

fn market() -> MarketSnapshot {
    MarketSnapshot {
        bars: Arc::new(
            (0..5)
                .map(|index| Kline {
                    open_time: index * HOUR,
                    close_time: (index + 1) * HOUR,
                    open: 100.0,
                    high: 105.0,
                    low: 99.0,
                    close: 101.0,
                    volume: 1.0,
                })
                .collect(),
        ),
        restated: 0,
        error: None,
        freshness: Default::default(),
    }
}

fn update(
    host: &mut PineSubscriptionHost,
    data: &MarketSnapshot,
    time: i64,
) -> Vec<(PineAlertSubscription, AlertEvent)> {
    host.prepare(time);
    host.evaluate(|_| Some(data), time)
}

/// Passes every minute from `from` up to `until`, as the worker keeps polling, with nothing new:
/// a run that is not updated for a while has not followed the feed.
fn follow(host: &mut PineSubscriptionHost, data: &MarketSnapshot, from: i64, until: i64) {
    let mut time = from;
    while time < until {
        assert!(update(host, data, time).is_empty(), "at {time}");
        time += 60_000;
    }
}

fn tick(data: &mut MarketSnapshot) {
    Arc::make_mut(&mut data.bars)[4].close += 0.1;
}

#[test]
fn group_fans_out_selected_calls_and_conditions_without_replaying_history() {
    let (mut first, mut second) = (row(1, MIXED), row(2, MIXED));
    select(&mut first, 0, PineAlertFrequency::OncePerBarClose);
    first.snapshot.as_mut().unwrap().message = Some("confirmed {{close}}".into());
    select(&mut second, 1, PineAlertFrequency::All);
    let (_, mut host) = setup(&[first, second, row(3, MIXED)]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    assert_eq!(host.running.len(), 1);
    tick(&mut data);
    let fired = update(&mut host, &data, NOW + 1);
    assert_eq!(
        fired
            .iter()
            .map(|(row, event)| (row.id, event.message.as_str()))
            .collect::<Vec<_>>(),
        [(2, "second"), (3, "any")]
    );
    follow(&mut host, &data, NOW + 2, 5 * HOUR);
    let fired = update(&mut host, &data, 5 * HOUR + 30_000);
    let (_, close) = fired
        .iter()
        .find(|(row, _)| row.id == 1)
        .expect("selected close");
    assert_eq!(close.message, "confirmed 101.1");
    assert_eq!(close.frequency, AlertFrequency::OncePerBarClose);
    assert!(close.is_confirmed);
}

#[test]
fn identical_configurations_with_many_deliveries_only_have_one_run() {
    let rows = (1..=100)
        .map(|id| {
            let mut row = row(id, CALL);
            let snapshot = row.snapshot.as_mut().unwrap();
            snapshot.name = format!("Alert {id}");
            snapshot.revision = id;
            row
        })
        .collect::<Vec<_>>();
    let (_, mut host) = setup(&rows);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    assert_eq!(host.running.len(), 1);
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 1).len(), rows.len());
}

#[test]
fn delivery_edits_keep_execution_state_and_pause_discards_it() {
    let (store, mut host) = setup(&[row(1, CALL)]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    let mut edited = row(1, CALL);
    edited.note = "Desk".into();
    edited.snapshot.as_mut().unwrap().revision = 2;
    store.replace_pine_subscriptions(&[edited.clone()]).unwrap();
    host.reload(&store);
    tick(&mut data);
    let fired = update(&mut host, &data, NOW + 1);
    assert_eq!(fired[0].0, edited);
    let mut paused = edited.clone();
    paused.state = PineAlertState::Paused;
    store.replace_pine_subscriptions(&[paused]).unwrap();
    host.reload(&store);
    tick(&mut data);
    assert!(update(&mut host, &data, NOW + 2).is_empty());
    assert_eq!(host.running_scripts(), 0);
    assert_eq!(host.data_status(1), None);

    store.replace_pine_subscriptions(&[edited]).unwrap();
    host.reload(&store);
    assert!(update(&mut host, &data, NOW + 3).is_empty());
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 4).len(), 1);
}

#[test]
fn expiration_stops_dispatch_and_owner_handoff_warms_up_again() {
    let mut expired = row(1, CALL);
    expired.snapshot.as_mut().unwrap().expires_at_ms = Some(NOW + 1);
    let (_, mut host) = setup(&[expired, row(2, CALL)]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    tick(&mut data);
    let fired = update(&mut host, &data, NOW + 1);
    assert_eq!(fired.iter().map(|(row, _)| row.id).collect::<Vec<_>>(), [2]);
    assert_eq!(host.data_status(1), None);
    assert_eq!(host.running_scripts(), 1);
    host.suspend();
    assert_eq!(host.running_scripts(), 0);
    assert_eq!(host.data_status(2), None);
    tick(&mut data);
    assert!(update(&mut host, &data, NOW + 2).is_empty());
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 3).len(), 1);
}

/// The alert worker holds a system activity for as long as `running_scripts` says a script runs,
/// and syncs it after every pass: a pass that panicked suspends the runner, which must end the
/// hold too, or a process with no script left stays out of the system's reach for good.
#[test]
fn the_activity_follows_the_running_scripts_through_a_suspend() {
    use crate::host::alert::activity::AlertActivity;
    let (_, mut host) = setup(&[row(1, CALL)]);
    let data = market();
    let mut activity = AlertActivity::default();
    activity.sync(host.running_scripts());
    assert!(!activity.is_held());
    update(&mut host, &data, NOW);
    activity.sync(host.running_scripts());
    assert!(activity.is_held());
    host.suspend();
    activity.sync(host.running_scripts());
    assert!(!activity.is_held());
}

#[test]
fn restatement_rebuilds_silently_and_a_broken_stream_waits_for_its_repair() {
    let (_, mut host) = setup(&[row(1, CALL)]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    tick(&mut data);
    data.restated += 1;
    assert!(update(&mut host, &data, NOW + 1).is_empty());
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 2).len(), 1);
    let error = ProviderError::new(DataSource::Binance, ErrorKind::Interrupted);
    data.error = Some(error.clone());
    data.freshness.gap = true;
    tick(&mut data);
    assert!(update(&mut host, &data, NOW + 3).is_empty());
    assert_eq!(host.data_status(1), Some(PineAlertDataStatus::Stale(error)));
    // Repaired: the bars still continue the ones seen, so the forming bar just ticks on.
    data.error = None;
    data.freshness.gap = false;
    assert_eq!(update(&mut host, &data, NOW + 4).len(), 1);
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 5).len(), 1);
}

/// One failed request (a 429 on a paced source) leaves the bars as they were, only older, while a
/// stream may keep them moving: the script keeps running on them, and nothing is replayed.
#[test]
fn a_failed_request_keeps_running_continuous_bars_and_loses_no_close() {
    let close = "//@version=6\nindicator(\"S\")\nalert(\"tick\", alert.freq_all)\n\
        alert(\"close\", alert.freq_once_per_bar_close)";
    let (_, mut host) = setup(&[row(1, close)]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    let error = ProviderError::new(DataSource::Binance, ErrorKind::RateLimited);
    data.error = Some(error.clone());
    tick(&mut data);
    let fired = update(&mut host, &data, NOW + 1);
    assert_eq!(fired.len(), 1);
    assert_eq!(host.data_status(1), Some(PineAlertDataStatus::Stale(error)));
    // The bar closes while the request is still failing.
    follow(&mut host, &data, NOW + 2, 5 * HOUR);
    let fired = update(&mut host, &data, 5 * HOUR + 31_000);
    let messages: Vec<_> = fired
        .iter()
        .map(|(_, event)| event.message.as_str())
        .collect();
    assert_eq!(messages, ["tick", "close"]);
    data.error = None;
    assert!(update(&mut host, &data, 5 * HOUR + 32_000).is_empty());
}

/// A slow poll: the data stops moving shortly before the forming bar closes, and the next answer
/// brings two bars more. The bar that closed within the catch-up reach is delivered, once; the
/// one whose close is reported an hour late is caught up silently, and nothing is replayed.
#[test]
fn a_late_answer_delivers_the_recent_close_it_skipped_once() {
    let close = "//@version=6\nindicator(\"S\")\nalert(\"close\", alert.freq_once_per_bar_close)";
    let (_, mut host) = setup(&[row(1, close)]);
    let mut data = market();
    let stalled = 5 * HOUR - 60_000;
    data.freshness.as_of_ms = Some(stalled);
    let mut now = stalled;
    while now < 6 * HOUR + 60_000 {
        assert!(update(&mut host, &data, now).is_empty(), "at {now}");
        now += 60_000;
    }
    let bars = Arc::make_mut(&mut data.bars);
    for index in 5..7 {
        bars.push(Kline {
            open_time: index * HOUR,
            close_time: (index + 1) * HOUR,
            ..bars[4]
        });
    }
    data.freshness.as_of_ms = Some(now);
    let fired = update(&mut host, &data, now);
    let times: Vec<_> = fired.iter().map(|(_, event)| event.time).collect();
    assert_eq!(times, [5 * HOUR]);
    assert!(update(&mut host, &data, now + 1_000).is_empty());
}

/// A close that is reported late belongs to the alerts that were running when the bar closed. One
/// created (or resumed) after that, into the same run, does not take it.
#[test]
fn a_late_close_is_not_delivered_to_an_alert_that_joined_the_run_after_it() {
    let close = "//@version=6\nindicator(\"S\")\nalert(\"close\", alert.freq_once_per_bar_close)";
    let (store, mut host) = setup(&[row(1, close)]);
    let mut data = market();
    let stalled = 5 * HOUR - 60_000;
    data.freshness.as_of_ms = Some(stalled);
    let mut now = stalled;
    while now < 6 * HOUR + 60_000 {
        assert!(update(&mut host, &data, now).is_empty(), "at {now}");
        now += 60_000;
    }
    // Bar 5 closed at 6 h, unseen; a second alert of the same execution is created after that.
    let mut joined = row(2, close);
    joined.snapshot.as_mut().unwrap().revision = 2;
    store
        .replace_pine_subscriptions(&[row(1, close), joined])
        .unwrap();
    host.reload(&store);
    assert!(update(&mut host, &data, now).is_empty());
    assert_eq!(host.running.len(), 1, "one run serves both");
    now += 60_000;
    let bars = Arc::make_mut(&mut data.bars);
    for index in 5..7 {
        bars.push(Kline {
            open_time: index * HOUR,
            close_time: (index + 1) * HOUR,
            ..bars[4]
        });
    }
    data.freshness.as_of_ms = Some(now);
    let fired = update(&mut host, &data, now);
    let who: Vec<_> = fired.iter().map(|(row, _)| row.id).collect();
    assert_eq!(who, [1], "only the alert running at the close is told");
}

#[test]
fn distinct_inputs_markets_or_construction_keep_separate_controllers() {
    let source = "//@version=6\nindicator(\"S\")\namount = input.int(1)\nalert(str.tostring(amount), alert.freq_all)";
    let mut inputs = row(2, source);
    inputs.inputs.insert("amount".into(), StoredInput::Int(7));
    let mut symbol = row(3, source);
    symbol.symbol_key = "BINANCE:ETHUSDT".into();
    let mut synthetic = row(4, source);
    synthetic.snapshot.as_mut().unwrap().construction = Some(synthetic::Construction::HeikinAshi);
    let (_, mut host) = setup(&[row(1, source), inputs, symbol, synthetic]);
    assert!(update(&mut host, &market(), NOW).is_empty());
    assert_eq!(host.running.len(), 4);
}

#[test]
fn legacy_rows_wait_for_review_unless_one_chart_verifies_the_old_attachment() {
    let mut legacy = row(1, CALL);
    legacy.snapshot = None;
    legacy.chart_id = 10;
    legacy.workspace_id = Some(2);
    legacy.instance_id = Some(4);
    let (_, mut host) = setup(&[legacy.clone()]);
    assert!(update(&mut host, &market(), NOW).is_empty());
    assert!(host.running.is_empty());
    let chart = |workspace_id| ChartFeed {
        on: ChartKey {
            workspace_id,
            chart_id: 10,
        },
        symbol_key: SYMBOL.to_owned(),
        timeframe: TF.interval().to_owned(),
        construction: None,
        instances: vec![PineInstance::new(4, None, "S", CALL)],
    };
    assert_eq!(
        confirmed_legacy(&[legacy.clone()], &[chart(1), chart(2)]),
        [1]
    );
    assert!(confirmed_legacy(&[legacy.clone()], &[chart(1), chart(3)]).is_empty());
    let mut duplicate = legacy.clone();
    duplicate.id = 2;
    assert!(confirmed_legacy(&[legacy, duplicate], &[chart(2)]).is_empty());
}

#[test]
fn stopped_script_recovers_on_a_successful_restatement_and_status_is_mirrored() {
    let source = "//@version=6\nindicator(\"S\")\nif barstate.isrealtime and close > 102\n    runtime.error(\"late\")\nalert(\"hi\", alert.freq_all)";
    let (store, mut host) = setup(&[row(1, source)]);
    let mut view = PineSubscriptionHost::load(&store);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    Arc::make_mut(&mut data.bars)[4].close = 103.0;
    assert!(update(&mut host, &data, NOW + 1).is_empty());
    host.publish_status(&mut view);
    let Some(ScriptFailure::Runtime(diagnostic)) = view.failure(1) else {
        panic!("runtime error is visible without accessing the controller");
    };
    assert_eq!(diagnostic.message, "late");
    Arc::make_mut(&mut data.bars)[4].close = 101.0;
    assert!(update(&mut host, &data, NOW + 2).is_empty());
    assert!(host.failure(1).is_some());
    data.restated += 1;
    assert!(update(&mut host, &data, NOW + 3).is_empty());
    assert_eq!(host.failure(1), None);
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 4).len(), 1);
}

/// A panic while one group runs stops that group only: its alerts show a runtime failure and
/// stay quiet (not re-run on every pass) while every other group keeps alerting. A pause and
/// resume starts the script afresh.
#[test]
fn a_panicking_script_stops_only_its_own_alerts_until_restarted() {
    let faulty = "//@version=6\nindicator(\"Faulty\")\nalert(\"faulty\", alert.freq_all)";
    let (store, mut host) = setup(&[row(1, faulty), row(2, CALL)]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());
    PANIC_ON.with(|marker| *marker.borrow_mut() = Some("Faulty"));
    tick(&mut data);
    let fired = update(&mut host, &data, NOW + 1);
    assert_eq!(fired.iter().map(|(row, _)| row.id).collect::<Vec<_>>(), [2]);
    let Some(ScriptFailure::Runtime(diagnostic)) = host.failure(1) else {
        panic!("the fault is shown as the alert's failure");
    };
    assert_eq!(diagnostic.code, "PINE9999");
    assert_eq!(host.failure(2), None);
    // Not retried: the fault would recur on every pass.
    PANIC_ON.with(|marker| *marker.borrow_mut() = None);
    tick(&mut data);
    let fired = update(&mut host, &data, NOW + 2);
    assert_eq!(fired.iter().map(|(row, _)| row.id).collect::<Vec<_>>(), [2]);
    assert!(host.failure(1).is_some());

    let mut paused = row(1, faulty);
    paused.state = PineAlertState::Paused;
    store
        .replace_pine_subscriptions(&[paused, row(2, CALL)])
        .unwrap();
    host.reload(&store);
    assert_eq!(update(&mut host, &data, NOW + 3).len(), 0);
    store
        .replace_pine_subscriptions(&[row(1, faulty), row(2, CALL)])
        .unwrap();
    host.reload(&store);
    assert!(update(&mut host, &data, NOW + 4).is_empty());
    assert_eq!(host.failure(1), None);
    tick(&mut data);
    assert_eq!(update(&mut host, &data, NOW + 5).len(), 2);
}

#[test]
fn an_alert_still_fires_while_the_attached_study_is_hidden_on_this_timeframe() {
    use crate::model::indicators::intervals::{Intervals, Rule};
    let mut instance = PineInstance::new(4, None, "S", CALL);
    let mut subscription = row(7, CALL);
    subscription.instance_id = Some(instance.id);
    let (_, mut host) = setup(&[subscription.clone()]);
    let mut data = market();
    assert!(update(&mut host, &data, NOW).is_empty());

    instance.set_rule(Rule {
        intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
        ..Default::default()
    });
    assert!(!instance.runs_on(Some(TF)));
    tick(&mut data);
    let events = update(&mut host, &data, NOW + 1);
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].0.id, events[0].1.message.as_str()), (7, "any"));

    // An alert created before snapshots existed can still find this instance.
    subscription.snapshot = None;
    let chart = ChartFeed {
        on: ChartKey {
            workspace_id: 1,
            chart_id: subscription.chart_id,
        },
        symbol_key: SYMBOL.into(),
        timeframe: TF.interval(),
        construction: None,
        instances: vec![instance],
    };
    assert_eq!(confirmed_legacy(&[subscription], &[chart]), [7]);
}

/// Forex, metals, CFDs and bonds report no volume (`NaN`): an alert on one hears each new price and
/// each close, as on any other market, and nothing when nothing is new.
#[test]
fn a_market_without_volume_alerts_as_any_other_does() {
    let calls = "//@version=6\nindicator(\"S\")\nalert(\"tick\", alert.freq_all)\n\
        alert(\"close\", alert.freq_once_per_bar_close)";
    for volume in [1.0, f64::NAN] {
        let (_, mut host) = setup(&[row(1, calls)]);
        let mut data = market();
        for bar in Arc::make_mut(&mut data.bars) {
            bar.volume = volume;
        }
        assert!(update(&mut host, &data, NOW).is_empty());
        tick(&mut data);
        let heard = |fired: Vec<(PineAlertSubscription, AlertEvent)>| -> Vec<String> {
            fired.into_iter().map(|(_, event)| event.message).collect()
        };
        assert_eq!(heard(update(&mut host, &data, NOW + 1)), ["tick"]);
        assert!(update(&mut host, &data, NOW + 2).is_empty());
        follow(&mut host, &data, NOW + 3, 5 * HOUR);
        let closed = heard(update(&mut host, &data, 5 * HOUR + 31_000));
        assert_eq!(closed, ["tick", "close"], "volume {volume}");
    }
}

/// An alert made before the app was last closed, on a market without volume: the bars that came
/// meanwhile are caught up silently, and it speaks with the first price and the first close after.
#[test]
fn a_saved_alert_without_volume_says_nothing_of_the_bars_before_the_launch() {
    let calls = "//@version=6\nindicator(\"S\")\nalert(\"tick\", alert.freq_all)\n\
        alert(\"close\", alert.freq_once_per_bar_close)";
    for volume in [1.0, f64::NAN] {
        let (_, mut host) = setup(&[row(1, calls)]);
        let hours = |range: std::ops::Range<i64>| -> MarketSnapshot {
            let known = market();
            // The market is shut in the hour of the launch.
            let bars = range.filter(|index| *index != 9).map(|index| Kline {
                open_time: index * HOUR,
                close_time: (index + 1) * HOUR,
                volume,
                ..known.bars[0].clone()
            });
            MarketSnapshot {
                bars: Arc::new(bars.collect()),
                ..known
            }
        };
        let heard = |fired: Vec<(PineAlertSubscription, AlertEvent)>| -> Vec<String> {
            fired.into_iter().map(|(_, event)| event.message).collect()
        };
        // The saved history ends hours ago; the provider's then brings the rest, and older bars.
        let launch = 9 * HOUR + HOUR / 2;
        for (at, known) in [hours(3..5), hours(3..9), hours(0..9)].iter().enumerate() {
            let told = heard(update(&mut host, known, launch + at as i64));
            assert!(told.is_empty(), "volume {volume}, look {at}: {told:?}");
        }
        follow(&mut host, &hours(0..9), launch + 3, 10 * HOUR);
        let opened = heard(update(&mut host, &hours(0..11), 10 * HOUR + 100));
        assert_eq!(opened, ["tick"], "volume {volume}");
        follow(&mut host, &hours(0..11), 10 * HOUR + 200, 11 * HOUR);
        let closed = heard(update(&mut host, &hours(0..11), 11 * HOUR + 31_000));
        assert_eq!(closed, ["tick", "close"], "volume {volume}");
    }
}

#[test]
fn a_script_does_not_fire_on_the_old_bars_of_a_continuous_future_it_reads() {
    use crate::service::chart_fixture::Roll;
    use std::sync::atomic::{AtomicI64, Ordering};
    const MGC: &str = "MGC@COMEX.USD.CONTFUT.711280077";
    /// Wednesday 2026-12-16 10:31:30 in New York.
    static CLOCK: AtomicI64 = AtomicI64::new(1_797_435_090_000);
    let desk = Roll::start(MGC, || CLOCK.load(Ordering::SeqCst));
    let source = format!(
        "//@version=6\nindicator(\"S\")\ngold = request.security(\"IBKR:{MGC}\", \"5\", close)\n\
         if gold > 0\n    alert(\"any\", alert.freq_all)"
    );
    let (_, mut host) = setup(&[row(1, &source)]);
    let mut data = market();
    let now = CLOCK.load(Ordering::SeqCst);
    let first = now - now % HOUR - 4 * HOUR;
    for (index, bar) in Arc::make_mut(&mut data.bars).iter_mut().enumerate() {
        bar.open_time = first + index as i64 * HOUR;
        bar.close_time = bar.open_time + HOUR;
    }
    // A candle of the script's own market closes with each step, and another opens.
    let mut fires = |hours: i64| {
        let now = CLOCK.fetch_add(hours * HOUR, Ordering::SeqCst) + hours * HOUR;
        desk.fake.set_now(now / 1_000);
        let _still = crate::clock::stopped::Stopped::new(now);
        for _ in 0..hours {
            let bars = Arc::make_mut(&mut data.bars);
            let mut next = bars[bars.len() - 1].clone();
            next.open_time += HOUR;
            next.close_time += HOUR;
            bars.push(next);
        }
        let fired = update(&mut host, &data, now).len();
        (fired > 0, host.data_status(1).unwrap())
    };
    assert!(!fires(0).0, "history");
    assert_eq!(fires(1), (true, PineAlertDataStatus::Ready));
    desk.fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    for _ in 0..3 {
        let (fired, status) = fires(1);
        assert!(!fired);
        assert!(matches!(status, PineAlertDataStatus::Stale(_)));
    }
    desk.fake.options().refuse_history = None;
    // Runs that read the same market leave it alone for five seconds after a failure.
    std::thread::sleep(std::time::Duration::from_millis(5_100));
    assert_eq!(fires(1), (true, PineAlertDataStatus::Ready));
}

#[test]
fn a_script_fires_without_a_series_that_a_continuous_future_does_not_have() {
    use crate::service::chart_fixture::Roll;
    const NOW: i64 = 1_797_435_090_000;
    const ZQD: &str = "ZQD@CME.USD.CONTFUT.9200003";
    let desk = Roll::start(ZQD, || NOW);
    desk.fake.set_now(NOW / 1_000);
    // There are no bars under a minute, and the account may not read the others. A script that does
    // not ignore that stops with an error, as with any market nobody serves.
    desk.fake.options().refuse_history = Some((162, "No market data permissions for CME"));
    for (request, interval) in [
        ("request.security_lower_tf", "10S"),
        ("request.security", "5"),
    ] {
        let script = |id, option: &str| {
            let source = format!(
                "//@version=6\nindicator(\"S\")\n\
                 x = {request}(\"IBKR:{ZQD}\", \"{interval}\", close{option})\n\
                 alert(\"{id}\", alert.freq_all)"
            );
            row(id, &source)
        };
        // Independent scripts share the refusal. Only the ones that opted in can continue.
        let ignore = ", ignore_invalid_symbol=true";
        let (_, mut host) = setup(&[script(1, ignore), script(2, ignore), script(3, "")]);
        let mut data = market();
        let first = NOW - NOW % HOUR - 4 * HOUR;
        for (index, bar) in Arc::make_mut(&mut data.bars).iter_mut().enumerate() {
            bar.open_time = first + index as i64 * HOUR;
            bar.close_time = bar.open_time + HOUR;
        }
        let _still = crate::clock::stopped::Stopped::new(NOW);
        assert!(update(&mut host, &data, NOW).is_empty(), "history");
        tick(&mut data);
        let fired = update(&mut host, &data, NOW + 1);
        let Some(ScriptFailure::Runtime(diagnostic)) = host.failure(3) else {
            panic!("{request} should reject an unserved series by default");
        };
        assert_eq!(diagnostic.code, "PINE4022", "{request}");
        for id in [1, 2] {
            assert_eq!(host.failure(id), None, "{request}");
            assert_eq!(
                host.data_status(id),
                Some(PineAlertDataStatus::Ready),
                "{request}"
            );
        }
        let mut ids = fired.into_iter().map(|(row, _)| row.id).collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, [1, 2], "{request}");
    }
}
