use super::engine::AlertEngine;
use super::watch::{Cadence, Filter, Measure};
use super::*;
use local_charts_market_core::{Kline, Timeframe, VenueSymbol};

const START: i64 = 1_700_000_040_000;
const MINUTE: Timeframe = Timeframe::MINUTE_1;

fn rule() -> PriceAlert {
    let mut alert = PriceAlert::new(
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTC",
            "Bitcoin",
        ),
        AlertCondition::Crosses { target: 100. },
        START,
    );
    alert.frequency = AlertFrequency::EveryTime;
    alert
}

fn setup(alert: PriceAlert) -> AlertEngine {
    let mut engine = AlertEngine::new(None);
    engine.save_alert(alert, Some(90.), START);
    engine
}

fn spike(at: i64) -> Kline {
    Kline {
        open_time: at,
        close_time: at + 59_999,
        open: 90.,
        low: 89.,
        high: 101.,
        close: 95.,
        volume: 125.,
    }
}

fn market() -> VenueSymbol {
    VenueSymbol::new(DataSource::Binance, "BTCUSDT")
}

fn trade(engine: &mut AlertEngine, at: i64, price: f64) -> Vec<AlertTriggerEvent> {
    let q = MarketQuote {
        asset: engine.snapshot().alerts[0].asset.clone(),
        price,
        unit: PriceUnit::Quote,
        source_timestamp_ms: at,
        received_at_ms: at,
        maximum_age_secs: 30.,
        fingerprint: format!("{at}:{price}"),
        own: vec![],
    };
    engine.process(&q, None, None)
}

fn handover(engine: &mut AlertEngine) {
    let encoded = serde_json::to_vec(engine.snapshot()).unwrap();
    *engine = AlertEngine::new(Some(serde_json::from_slice(&encoded).unwrap()));
}

#[test]
fn a_spike_during_sleep_is_proved_once_with_both_times_and_no_partial_bar() {
    let mut alert = rule();
    alert.created_at_ms = START + 1;
    alert.watch.expires_at_ms = Some(START + 150_000);
    let mut engine = setup(alert);
    let candles: Vec<_> = (0..4).map(|i| spike(START + i * 60_000)).collect();
    assert!(
        engine
            .replay(&market(), MINUTE, &candles, START + 110_000)
            .is_empty()
    );
    let now = START + 3_600_000;
    let events = engine.replay(&market(), MINUTE, &candles, now);
    assert_eq!(events.len(), 2);
    for event in events {
        assert_eq!(event.delivery.crossed_at_ms, Some(START + 60_000));
        assert_eq!(event.delivery.crossed_by_ms, Some(START + 119_999));
        assert_eq!(event.timestamp_ms, now);
        assert_eq!(event.origin, AlertEventOrigin::CatchUp);
    }
    engine.clear_history();
    handover(&mut engine);
    assert!(engine.replay(&market(), MINUTE, &candles, now).is_empty());
}

#[test]
fn adjacent_quotes_and_history_share_the_same_claim_even_if_history_arrives_late() {
    let mut engine = setup(rule());
    let now = START + 120_000;
    assert_eq!(trade(&mut engine, START + 1_000, 101.).len(), 1);
    handover(&mut engine);
    assert_eq!(trade(&mut engine, START + 61_000, 95.).len(), 1);
    assert!(
        engine
            .replay(&market(), MINUTE, &[spike(START)], now)
            .is_empty()
    );
    assert_eq!(
        engine.snapshot().alerts[0].previous_at_ms,
        Some(START + 61_000)
    );
    assert!(trade(&mut engine, START + 5_000, 102.).is_empty());
    assert_eq!(trade(&mut engine, now, 102.).len(), 1);
}

#[test]
fn frequency_volume_and_joint_conditions_apply_to_the_same_closed_bar() {
    let mut alert = rule();
    alert.watch.cadence = Cadence::PerBar;
    let mut engine = setup(alert.clone());
    assert_eq!(trade(&mut engine, START + 10, 101.).len(), 1);
    handover(&mut engine);
    assert!(trade(&mut engine, START + 11, 95.).is_empty());
    assert_eq!(trade(&mut engine, START + 60_000, 102.).len(), 1);
    alert.watch.cadence = Cadence::Close;
    alert.watch.filters = vec![Filter::VolumeAtLeast(120.), Filter::Below(105.)];
    let mut engine = setup(alert.clone());
    let now = START + 180_000;
    assert!(trade(&mut engine, START + 10, 102.).is_empty());
    assert!(
        engine
            .replay(&market(), MINUTE, &[spike(START)], now)
            .is_empty()
    );
    let mut second = spike(START + 60_000);
    second.close = 101.;
    assert_eq!(
        engine
            .replay(&market(), MINUTE, &[second.clone()], now)
            .len(),
        1
    );
    second.volume = 110.;
    assert!(
        setup(alert.clone())
            .replay(&market(), MINUTE, &[second.clone()], now)
            .is_empty()
    );
    second.volume = 130.;
    second.high = 110.;
    second.close = 107.;
    assert!(
        setup(alert.clone())
            .replay(&market(), MINUTE, &[second.clone()], now)
            .is_empty()
    );
    alert.watch.filters.clear();
    alert.watch.measure = Measure::Volume;
    let volume = setup(alert).replay(&market(), MINUTE, &[second], now);
    assert_eq!(volume.len(), 1);
    assert!(volume[0].delivery.volume);
    assert_eq!(volume[0].observed_value, 130.);
}

#[test]
fn a_trading_schedule_does_not_spend_the_rule_during_quiet_hours() {
    use crate::model::timezone::ChartTimezone;
    let mut alert = rule();
    alert.frequency = AlertFrequency::Once;
    alert.watch.scheduled = true;
    let minute = (START / 60_000 % 1440) as u16;
    alert.schedule = Some(schedule::NotificationSchedule {
        zone: ChartTimezone::Utc,
        days: [schedule::DayWindow {
            enabled: true,
            start: minute + 1,
            end: minute + 2,
        }; 7],
    });
    let mut engine = setup(alert);
    assert!(trade(&mut engine, START + 55_000, 102.).is_empty());
    assert!(
        engine
            .replay(&market(), MINUTE, &[spike(START)], START + 60_000)
            .is_empty()
    );
    assert!(trade(&mut engine, START + 60_001, 90.).is_empty());
    assert_eq!(trade(&mut engine, START + 60_002, 101.).len(), 1);
}

#[test]
fn no_crossing_is_inferred_across_an_unscheduled_night_or_a_local_mute() {
    use crate::model::timezone::ChartTimezone;
    let mut alert = rule();
    let id = alert.id;
    let minute = (START / 60_000 % 1440) as u16;
    alert.watch.scheduled = true;
    alert.schedule = Some(schedule::NotificationSchedule {
        zone: ChartTimezone::Utc,
        days: [schedule::DayWindow {
            enabled: true,
            start: minute,
            end: minute + 2,
        }; 7],
    });
    let mut engine = setup(alert);
    let tomorrow = START + 86_400_000;
    assert!(trade(&mut engine, tomorrow, 110.).is_empty());
    let bar = Kline {
        low: 104.,
        high: 110.,
        open: 110.,
        close: 109.,
        ..spike(tomorrow)
    };
    assert!(
        engine
            .replay(&market(), MINUTE, &[bar], tomorrow + 60_000)
            .is_empty()
    );
    engine.set_muted_at([id].into(), tomorrow + 60_000);
    engine.set_muted_at(Default::default(), tomorrow + 2 * 86_400_000);
    assert!(
        engine
            .replay(
                &market(),
                MINUTE,
                &[spike(tomorrow + 86_400_000)],
                tomorrow + 3 * 86_400_000
            )
            .is_empty()
    );
}

/// Each minute contains one excursion from its open and a return, or a
/// monotone move. These are the paths whose crossing counts a candle proves.
/// An independent observer sees all three prints, even during outages.
#[test]
fn days_of_trades_against_a_slow_judge_with_gaps_halts_and_handover() {
    let mut seed = 0x532a_14df_2918_b86eu64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut engine = setup(rule());
    let mut before = 90.;
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    let days = if cfg!(debug_assertions) { 3 } else { 90 };
    for minute in 0..days * 1_440 {
        let at = START + minute * 60_000;
        if random() % 13 == 0 {
            // A halt has no invented trades or candles.
            handover(&mut engine);
            continue;
        }
        let high = (random() % 22 + 89) as f64;
        let close = if random() & 1 == 0 { high } else { before };
        let prices = [before, high, close];
        let outage = random() % 3 == 0;
        let bar = Kline {
            open_time: at,
            close_time: at + 59_999,
            open: before,
            high: high.max(before),
            low: high.min(before),
            close,
            volume: 1.,
        };
        for (index, price) in prices.into_iter().enumerate() {
            if before < 100. && price >= 100. {
                expected.push((minute, true));
            }
            if before > 100. && price <= 100. {
                expected.push((minute, false));
            }
            before = price;
            if !outage && random() % 3 != 0 {
                for e in trade(&mut engine, at + index as i64 * 10_000, price) {
                    actual.push((
                        minute,
                        e.delivery.side.unwrap() == local_charts_alert_core::price::Side::Up,
                    ));
                }
            }
            handover(&mut engine);
        }
        let mut correction = bar.clone();
        correction.high = 999.;
        assert!(
            engine
                .replay(&market(), MINUTE, &[correction.clone()], at + 30_000)
                .is_empty()
        );
        for e in engine.replay(&market(), MINUTE, &[bar], at + 61_000) {
            actual.push((
                minute,
                e.delivery.side.unwrap() == local_charts_alert_core::price::Side::Up,
            ));
        }
        handover(&mut engine);
        assert!(
            engine
                .replay(&market(), MINUTE, &[correction], at + 62_000)
                .is_empty()
        );
        engine.clear_history();
        assert_eq!(expected, actual, "minute {minute} at {prices:?}");
        expected.clear();
        actual.clear();
    }
}

fn rules_snapshot() -> AlertPersistenceSnapshot {
    let mut snapshot = AlertPersistenceSnapshot::default();
    for i in 0..500 {
        let symbol = format!("TEST{i}");
        let asset = AlertAsset::new(
            InstrumentId::new(DataSource::Binance, &symbol),
            &symbol,
            &symbol,
        );
        for j in 0..20 {
            let mut rule = PriceAlert::new(
                asset.clone(),
                AlertCondition::CrossesAbove {
                    target: 100. + f64::from(j),
                },
                START,
            );
            rule.previous_value = Some(90.);
            snapshot.alerts.push(rule);
        }
    }
    snapshot
}

fn arrival(asset: &AlertAsset, n: i64, price: f64) -> MarketQuote {
    MarketQuote {
        asset: asset.clone(),
        price,
        unit: PriceUnit::Quote,
        source_timestamp_ms: START + n,
        received_at_ms: START + n,
        maximum_age_secs: 1.,
        fingerprint: n.to_string(),
        own: vec![],
    }
}

#[test]
fn ten_thousand_rules_keep_independent_market_state_and_no_application_cap() {
    let mut engine = AlertEngine::new(Some(rules_snapshot()));
    assert_eq!(engine.active_assets().len(), 500);
    let asset = engine.snapshot().alerts[211 * 20].asset.clone();
    let events = engine.process(&arrival(&asset, 1, 105.), None, None);
    assert_eq!(events.len(), 6);
    assert_eq!(engine.changed_alerts.len(), 20);
    assert!(events.iter().all(|e| e.asset == asset));
    engine.checkpointed();
    let events = engine.process(&arrival(&asset, 2, 121.), None, None);
    assert_eq!(events.len(), 14);
    assert_eq!(engine.changed_alerts.len(), 14);
    assert_eq!(engine.active_assets().len(), 499);
    assert_eq!(engine.snapshot().alerts.len(), 10_000);
}

#[test]
#[ignore = "run alone with --release --nocapture to measure the engine"]
fn measure_ten_thousand_rules() {
    use std::time::Instant;
    fn resident_kib() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    }
    let before = resident_kib();
    let mut engine = AlertEngine::new(Some(rules_snapshot()));
    let assets = engine.active_assets();
    assert_eq!(assets.len(), 500);
    let mut samples = Vec::with_capacity(200_000);
    for n in 0..200_500 {
        let q = arrival(&assets[n % 500], n as i64, 90. + (n % 7) as f64);
        let start = Instant::now();
        let events = engine.process(std::hint::black_box(&q), None, None);
        let elapsed = start.elapsed().as_nanos() as u64;
        assert!(events.is_empty());
        if n == 499 {
            let growth = resident_kib()
                .zip(before)
                .map(|(now, old)| now.saturating_sub(old));
            eprintln!(
                "engine resident growth (KiB) = {growth:?}, rule bytes = {}",
                std::mem::size_of::<PriceAlert>()
            );
        } else if n >= 500 {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    let mean = samples.iter().sum::<u64>() as f64 / samples.len() as f64;
    eprintln!(
        "200000 prices, ns/price mean {mean:.1} p50 {} p99 {} p999 {} max {}. At 1000 prices/s, {:.3}% of one core (wall time including preemption).",
        samples[100000],
        samples[198000],
        samples[199800],
        samples.last().unwrap(),
        mean / 10_000.
    );
    assert_eq!(engine.changed_alerts.len(), 10_000);
    assert!(samples[199800] < 1_000_000);
    assert!(mean < 10_000.);
}

#[test]
fn a_list_notification_edit_keeps_member_progress_and_changes_the_next_trigger() {
    use crate::model::watchlist::{Watchlist, WatchlistInstrument};

    // The quote shown in the editor does not belong to every member.
    for (restored, at_creation, at_edit) in [
        (false, Some(90.), None),
        (false, None, Some(105.)),
        (true, None, None),
    ] {
        let mut alert = rule();
        alert.condition = AlertCondition::CrossesAbove { target: 100. };
        alert.note = "old".into();
        alert.sound_choice = Some(AlertSoundChoice::default());
        let mut list = Watchlist::new("Leaders");
        let row = WatchlistInstrument::new(alert.asset.instrument.clone(), "BTC", "Bitcoin");
        list.add(row, None).unwrap();
        alert.watch.list = Some(list.id);
        let mut engine = AlertEngine::new(None);
        engine.save_alert(alert, at_creation, START);
        assert!(engine.follow_lists(std::slice::from_ref(&list), START));
        assert!(trade(&mut engine, START + 1, 95.).is_empty());

        let mut edited = engine.snapshot().alerts[0].clone();
        edited.note = "new".into();
        edited.sound_choice = None;
        if restored {
            // A previously saved list can already have stale member copies.
            let mut snapshot = engine.snapshot().clone();
            snapshot.alerts[0] = edited;
            engine = AlertEngine::new(Some(snapshot));
        } else {
            engine.save_alert(edited, at_edit, START + 2);
        }
        engine.follow_lists(&[list], START + 2);
        let member = engine.snapshot().alerts[0].markets().next().unwrap();
        assert_eq!(
            member.previous_value,
            Some(95.),
            "editor quote {at_edit:?} displaced a member baseline"
        );
        let events = if restored {
            engine.replay(&market(), MINUTE, &[spike(START + 60_000)], START + 120_000)
        } else {
            trade(&mut engine, START + 3, 105.)
        };
        assert_eq!(events.len(), 1, "restored = {restored}");
        assert_eq!(events[0].delivery.note, "new");
        assert_eq!(events[0].sound, None);
        assert_eq!(engine.snapshot().history.last().unwrap(), &events[0]);
    }
}

#[test]
fn a_list_follows_membership_without_sharing_prices_or_duplicating_a_one_shot() {
    use crate::model::watchlist::{Watchlist, WatchlistInstrument};
    let mut list = Watchlist::new("Leaders");
    list.updated_at_ms = START;
    let mut alert = rule();
    let row = |s: &str| WatchlistInstrument::new(InstrumentId::new(DataSource::Binance, s), s, s);
    let btc = row("BTCUSDT");
    let eth = row("ETHUSDT");
    list.add(btc.clone(), None).unwrap();
    list.add(eth, None).unwrap();
    let id = alert.id;
    alert.watch.list = Some(list.id);
    alert.condition = AlertCondition::rises_by(10., 50.);
    let mut engine = setup(alert.clone());
    assert!(
        engine.active_assets().is_empty(),
        "an unknown list must not watch the editor's chart"
    );
    assert!(engine.follow_lists(&[list.clone()], START));
    assert_eq!(engine.active_assets().len(), 2);
    let price = |engine: &mut AlertEngine, s: &str, n, v| {
        let asset = AlertAsset::new(InstrumentId::new(DataSource::Binance, s), s, s);
        engine.process(&arrival(&asset, n, v), None, None)
    };
    assert!(price(&mut engine, "BTCUSDT", 1, 100.).is_empty());
    assert!(price(&mut engine, "ETHUSDT", 2, 1_000.).is_empty());
    handover(&mut engine);
    list.entries.reverse();
    assert!(engine.follow_lists(&[list.clone()], START + 2));
    let event = price(&mut engine, "BTCUSDT", 3, 111.).pop().unwrap();
    assert_eq!(
        (event.alert_id, event.asset.symbol.as_str()),
        (id, "BTCUSDT")
    );
    assert!((event.target - 110.).abs() < 1e-8);
    assert!(price(&mut engine, "ETHUSDT", 4, 1_090.).is_empty());
    assert_eq!(price(&mut engine, "ETHUSDT", 5, 1_110.).len(), 1);
    list.entries.pop();
    list.add(row("SOLUSDT"), None).unwrap();
    list.updated_at_ms = START + 10;
    engine.follow_lists(&[list.clone()], START + 10);
    assert!(price(&mut engine, "BTCUSDT", 11, 80.).is_empty());
    assert!(price(&mut engine, "SOLUSDT", 9, 60.).is_empty());
    assert!(price(&mut engine, "SOLUSDT", 11, 75.).is_empty());
    assert_eq!(price(&mut engine, "SOLUSDT", 12, 90.).len(), 1);
    engine.follow_lists(&[], START + 13);
    assert!(engine.active_assets().is_empty());
    alert.frequency = AlertFrequency::Once;
    let mut engine = setup(alert);
    engine.follow_lists(&[list], START + 14);
    for symbol in ["SOLUSDT", "ETHUSDT"] {
        assert!(price(&mut engine, symbol, 15, 100.).is_empty());
    }
    assert_eq!(price(&mut engine, "SOLUSDT", 16, 115.).len(), 1);
    assert!(price(&mut engine, "ETHUSDT", 17, 115.).is_empty());
    assert_eq!(engine.snapshot().alerts.len(), 1);
    assert!(engine.active_assets().is_empty());
}

#[test]
fn snoozing_a_spent_alert_discards_quiet_prices_and_rearms_fresh_after_restart() {
    let mut alert = rule();
    alert.frequency = AlertFrequency::Once;
    let mut engine = setup(alert);
    let fired = trade(&mut engine, START + 1, 110.).pop().unwrap();
    engine.apply(
        &AlertRuntimeCommand::new(
            AlertRuntimeCommandPayload::FromCard {
                event_id: fired.id,
                snooze_until_ms: Some(START + 60_000),
            },
            START + 2,
        ),
        START + 3,
    );
    handover(&mut engine);
    assert!(trade(&mut engine, START + 4, 90.).is_empty());
    assert!(
        engine
            .replay(&market(), MINUTE, &[spike(START)], START + 60_000)
            .is_empty()
    );
    assert!(trade(&mut engine, START + 60_001, 110.).is_empty());
    assert_eq!(trade(&mut engine, START + 60_002, 90.).len(), 1);
    assert!(trade(&mut engine, START + 60_003, 110.).is_empty());
}

#[test]
fn a_card_turns_off_the_right_rule_and_cannot_overwrite_a_newer_edit() {
    let alert = rule();
    let mut engine = setup(alert.clone());
    let fired = trade(&mut engine, START + 1, 110.).pop().unwrap();
    let action = AlertRuntimeCommandPayload::FromCard {
        event_id: fired.id,
        snooze_until_ms: None,
    };
    engine.apply(
        &AlertRuntimeCommand::new(action.clone(), START + 2),
        START + 2,
    );
    assert_eq!(engine.snapshot().alerts[0].state, AlertState::Paused);
    engine.save_alert(alert, None, START + 3);
    engine.apply(&AlertRuntimeCommand::new(action, START + 4), START + 4);
    assert_eq!(engine.snapshot().alerts[0].state, AlertState::Active);
}

#[test]
fn a_test_alert_has_a_real_delivery_record_without_monitoring_a_synthetic_market() {
    let mut engine = AlertEngine::new(None);
    let test = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::Test, START);
    engine.apply(&test, START);
    handover(&mut engine);
    engine.apply(&test, START + 10);
    assert!(engine.active_assets().is_empty());
    assert_eq!(engine.snapshot().history.len(), 1);
    let event = &engine.snapshot().history[0];
    assert!(event.delivery.test && event.delivery.pending_dispatch);
    assert_eq!(event.delivery.crossed_at_ms, Some(START));
    assert_eq!(event.delivery.state, AlertDeliveryState::Pending);
    assert!(event.sound.is_some());
}
