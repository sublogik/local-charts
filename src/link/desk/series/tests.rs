use super::*;
use crate::link::wire::pc::ToPhone;
use local_charts_market_core::market::session::SessionMode;
use std::collections::BTreeMap;

fn key(symbol: &str, timeframe: Timeframe, session: SessionMode) -> Key {
    Key::wanted(symbol, timeframe, session).unwrap()
}

fn minutes(symbol: &str) -> Key {
    key(symbol, Timeframe::MINUTE_1, SessionMode::Regular)
}

fn candle(t: i64, close: f64) -> Candle {
    Candle(t, close, close, close, close, Some(1.0))
}

/// What a phone does with what it is sent, by the rules of the protocol.
#[derive(Default)]
pub(in crate::link) struct PhoneCopy {
    pub have: Option<Have>,
    pub candles: BTreeMap<i64, Candle>,
}

impl PhoneCopy {
    /// Returns whether the message fits what is held.
    pub(in crate::link) fn apply(&mut self, message: &ToPhone) -> bool {
        match message {
            ToPhone::Snapshot {
                epoch,
                rev,
                reset,
                candles,
                ..
            } => {
                let prices = |candle: &Candle| (candle.1, candle.2, candle.3, candle.4);
                let joins = candles.first().filter(|first| {
                    let held = self.candles.get(&first.0);
                    !reset && held.is_some_and(|held| prices(held) == prices(first))
                });
                match joins {
                    Some(first) => drop(self.candles.split_off(&first.0)),
                    None => self.candles.clear(),
                }
                self.candles
                    .extend(candles.iter().map(|candle| (candle.0, *candle)));
                self.have = Some(Have {
                    epoch: epoch.clone(),
                    rev: *rev,
                });
                true
            }
            ToPhone::Update {
                epoch,
                from,
                rev,
                candles,
                ..
            } => {
                let Some(have) = &mut self.have else {
                    return false;
                };
                if *epoch != have.epoch || *from > have.rev {
                    return false;
                }
                if *rev > have.rev {
                    self.candles
                        .extend(candles.iter().map(|candle| (candle.0, *candle)));
                    have.rev = *rev;
                }
                true
            }
            _ => true,
        }
    }

    pub(in crate::link) fn closes(&self) -> Vec<(i64, f64)> {
        self.candles
            .values()
            .map(|candle| (candle.0, candle.4))
            .collect()
    }
}

/// Phones that drop and come back at any moment, one that is slow and one that sees everything: all
/// end with what a full read holds.
#[test]
fn a_phone_that_missed_changes_ends_with_the_same_candles() {
    let mut random = 0x2545_f491_4f6c_dd1du64;
    let mut next = |below: u64| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random % below
    };
    let mut series = Series::new(minutes("BTC@PAXOS.USD.CRYPTO.1"), true);
    let mut truth: Vec<Candle> = (0..500).map(|index| candle(index, index as f64)).collect();
    series.put(truth.clone(), false);
    let mut phones: Vec<PhoneCopy> = (0..5).map(|_| PhoneCopy::default()).collect();
    for step in 0..6_000 {
        match next(10) {
            0 => {
                let t = truth.last().unwrap().0 + 1;
                truth.push(candle(t, step as f64));
            }
            // A correction of one that had closed.
            1 => {
                let index = truth.len() - 1 - next(40) as usize;
                truth[index].4 = step as f64;
            }
            _ => truth.last_mut().unwrap().4 = step as f64,
        }
        let from = truth.len().saturating_sub(KEPT);
        truth.drain(..from);
        series.put(truth.clone(), false);
        for (index, phone) in phones.iter_mut().enumerate() {
            // The first always reads; the others less and less often.
            if next(1 + 60 * (index * index) as u64) == 0 {
                let (message, holds) = series.since(1, phone.have.as_ref()).unwrap();
                assert!(phone.apply(&message));
                assert_eq!(phone.have.as_ref(), Some(&holds));
                let newest: Vec<Candle> = phone
                    .candles
                    .values()
                    .copied()
                    .skip(phone.candles.len() - truth.len())
                    .collect();
                assert_eq!(newest, truth, "phone {index} at {step}");
            }
        }
    }
    assert!(truth[0].0 > 0, "the series has moved on past what it keeps");
}

/// The PC forgot the series and there was a split since: the phone's older candles are of another scale.
#[test]
fn older_candles_stay_only_beside_a_candle_that_is_still_the_same() {
    let run = |close: f64| (0..20).map(|t| candle(t, close)).collect::<Vec<_>>();
    for (now, stay) in [(1.0, true), (0.5, false)] {
        let mut phone = PhoneCopy::default();
        let mut before = Series::new(minutes("BTC@PAXOS.USD.CRYPTO.1"), true);
        before.put(run(1.0), false);
        assert!(phone.apply(&before.since(1, None).unwrap().0));
        let mut after = Series::new(minutes("BTC@PAXOS.USD.CRYPTO.1"), true);
        after.put(run(now)[10..].to_vec(), false);
        assert!(phone.apply(&after.since(1, phone.have.as_ref()).unwrap().0));
        let first = phone.candles.first_key_value().unwrap();
        assert_eq!(*first.0 == 0, stay);
        assert!(phone.candles.values().all(|candle| candle.4 == now));
    }
}

#[test]
fn a_phone_behind_what_is_kept_is_given_a_new_set() {
    let mut series = Series::new(minutes("BTC@PAXOS.USD.CRYPTO.1"), true);
    let mut held: Vec<Candle> = (0..KEPT as i64).map(|t| candle(t, 1.0)).collect();
    series.put(held.clone(), false);
    let (_, old) = series.since(1, None).unwrap();
    for t in 0..KEPT as i64 + 5 {
        held.push(candle(KEPT as i64 + t, 1.0));
        held.remove(0);
        // As the desk does it: one longer than is kept, then cut.
        let mut longer = held.clone();
        longer.insert(0, candle(t, 1.0));
        assert!(series.put(longer, false));
    }
    assert!(matches!(
        series.since(1, Some(&old)).unwrap().0,
        ToPhone::Snapshot { reset: false, .. }
    ));
    let (_, now) = series.since(1, None).unwrap();
    assert!(series.is_held(&now));
    assert!(matches!(
        series.since(1, Some(&now)).unwrap().0,
        ToPhone::Update { candles, .. } if candles.is_empty()
    ));
}

#[test]
fn what_no_longer_stands_starts_another_epoch() {
    let begin = || {
        let mut series = Series::new(minutes("BTC@PAXOS.USD.CRYPTO.1"), true);
        series.put((10..20).map(|t| candle(t, 1.0)).collect(), false);
        let have = series.since(1, None).unwrap().1;
        (series, have)
    };
    let epoch = |candles: Vec<Candle>, rewritten: bool| {
        let (mut series, have) = begin();
        series.put(candles, rewritten);
        match series.since(1, Some(&have)).unwrap().0 {
            ToPhone::Snapshot { reset, .. } => Some(reset),
            _ => None,
        }
    };
    let run = |from: i64, to: i64| (from..to).map(|t| candle(t, 1.0)).collect::<Vec<_>>();
    assert_eq!(epoch(run(10, 21), false), None, "one more");
    assert_eq!(epoch(run(5, 21), false), None, "older ones are a page's");
    assert_eq!(epoch(run(30, 40), false), Some(false), "a gap");
    assert_eq!(epoch(run(10, 21), true), Some(true), "said to be rewritten");
    let mut hole = run(10, 21);
    hole.remove(4);
    assert_eq!(epoch(hole, false), Some(true), "one is gone");
    let mut between = run(10, 21);
    between[3].0 = 12;
    between[2].0 = 11;
    between[1].0 = 10;
    between[0].0 = 9;
    assert_eq!(epoch(between, false), Some(true), "others than were held");
}

/// Dates and times survive the way to the phone and back on every kind of market.
#[test]
fn a_time_sent_is_the_trading_date_and_leads_back_to_the_candle() {
    const DAY: i64 = 86_400_000;
    // Monday 2026-03-02, a week before New York's clocks change; the days after cross it.
    let monday = 20_514 * DAY;
    let markets = [
        ("AAPL", SessionMode::Regular, "America/New_York"),
        ("AAPL", SessionMode::ExtendedDays, "America/New_York"),
        ("RY@TSE.CAD.1", SessionMode::Regular, "America/Toronto"),
        ("000660@KRX.KRW.1", SessionMode::Regular, "Asia/Seoul"),
        ("SAP@IBIS.EUR.1", SessionMode::Regular, "Europe/Berlin"),
        (
            "EUR@IDEALPRO.USD.CASH.1",
            SessionMode::Regular,
            "America/New_York",
        ),
        (
            "MES@CME.USD.CONTFUT.1",
            SessionMode::Regular,
            "America/New_York",
        ),
        (
            "ZCK6@CBOT.USD.FUT.1",
            SessionMode::Regular,
            "America/New_York",
        ),
        ("BTC@PAXOS.USD.CRYPTO.1", SessionMode::Regular, "UTC"),
    ];
    for (symbol, session, zone) in markets {
        for timeframe in [Timeframe::DAY_1, Timeframe::WEEK_1, Timeframe::MONTH_1] {
            let key = key(symbol, timeframe, session);
            assert_eq!(key.zone(), zone, "{symbol}");
            let grid = key.market.grid();
            for day in 0..14 {
                let date = monday + day * DAY;
                if day % 7 > 4 {
                    continue;
                }
                let stamped = key.open_ms(date).unwrap();
                assert_eq!(key.sent_ms(stamped), date, "{symbol} {session:?}");
                // The bucket of a longer candle opens on its first date.
                let opens = grid.bucket_start_ms(timeframe, stamped);
                let sent = key.sent_ms(opens);
                assert_eq!(sent % DAY, 0, "{symbol} {timeframe}");
                assert!(
                    sent <= date && date - sent < 31 * DAY,
                    "{symbol} {timeframe}"
                );
                assert_eq!(key.open_ms(sent), Some(opens), "{symbol} {timeframe}");
            }
        }
        let short = key(symbol, Timeframe::MINUTE_5, session);
        assert_eq!(short.sent_ms(monday + 1), monday + 1);
        assert_eq!(short.open_ms(monday + 1), Some(monday + 1));
    }
}

#[test]
fn only_finite_candles_in_order_are_sent_and_a_volume_that_is_not_known_is_none() {
    let kline = |open_time: i64, close: f64, volume: f64| Kline {
        open_time,
        close_time: open_time,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close,
        volume,
    };
    let held = [
        kline(1, 1.0, 5.0),
        kline(2, 1.0, f64::NAN),
        kline(2, 1.0, 5.0),
        kline(3, f64::NAN, 5.0),
        kline(4, 1.0, 0.0),
    ];
    let volumes = |symbol| {
        minutes(symbol)
            .sent(&held)
            .iter()
            .map(|candle| (candle.0, candle.5))
            .collect::<Vec<_>>()
    };
    assert_eq!(volumes("AAPL"), [(1, Some(5.0)), (2, None), (4, Some(0.0))]);
    assert_eq!(
        volumes("EUR@IDEALPRO.USD.CASH.1"),
        [(1, None), (2, None), (4, None)]
    );
}

/// The phone counts the day's change from the last price before `day`. A future's and a pair's day open
/// the evening before, so the phone's midnight is in the middle of them.
#[test]
fn a_phone_is_told_when_the_trading_day_of_the_newest_candle_opened() {
    const HOUR: i64 = 3_600_000;
    // Midnight in New York as Wednesday 2026-12-16 begins.
    let midnight = 20_803 * 24 * HOUR + 5 * HOUR;
    let told = |series: &Series, have: Option<&Have>| match series.since(1, have).unwrap() {
        (ToPhone::Snapshot { day, .. } | ToPhone::Update { day, .. }, have) => (day, have),
        other => panic!("{other:?}"),
    };
    let regular = SessionMode::Regular;
    for (symbol, session, at, opened) in [
        ("MES@CME.USD.CONTFUT.1", regular, 10, Some(-6)),
        ("MESH7@CME.USD.FUT.1", regular, -1, Some(-6)),
        ("MESH7@CME.USD.FUT.1", regular, 16, Some(-6)),
        ("MESH7@CME.USD.FUT.1", regular, 18, Some(18)),
        ("ZCH7@CBOT.USD.FUT.1", regular, 10, Some(-4)),
        ("EUR@IDEALPRO.USD.CASH.1", regular, 10, Some(-7)),
        ("EUR@IDEALPRO.USD.CASH.1", regular, 17, Some(17)),
        ("AAPL", SessionMode::Hours24, 10, Some(-4)),
        ("BTC@PAXOS.USD.CRYPTO.1", regular, 10, Some(-5)),
        // 09:00 to 17:30 in Frankfurt, six hours ahead.
        ("SAP@IBIS.EUR.1", regular, 5, Some(-6)),
        ("000660@KRX.KRW.1", regular, -3, Some(-14)),
        // An exchange whose hours the PC does not know: no guess.
        ("BHP@ASX.AUD.1", regular, -3, None),
    ] {
        let mut series = Series::new(key(symbol, Timeframe::MINUTE_5, session), true);
        series.put(vec![candle(midnight + at * HOUR, 1.0)], false);
        let expected = opened.map(|hours| midnight + hours * HOUR);
        assert_eq!(told(&series, None).0, expected, "{symbol} at {at}");
    }
    let share = Series {
        rows: vec![Row {
            candle: candle(midnight + 15 * HOUR, 1.0),
            rev: 1,
        }],
        ..Series::new(key("AAPL", Timeframe::MINUTE_5, regular), true)
    };
    assert_eq!(told(&share, None).0, Some(midnight + 9 * HOUR + HOUR / 2));
    // A chart that stays open while the day turns.
    let mut open = Series::new(key("MESH7@CME.USD.FUT.1", Timeframe::HOUR_1, regular), true);
    open.put(vec![candle(midnight + 16 * HOUR, 1.0)], false);
    let (_, have) = told(&open, None);
    open.put(
        vec![
            candle(midnight + 16 * HOUR, 1.0),
            candle(midnight + 18 * HOUR, 2.0),
        ],
        false,
    );
    assert_eq!(told(&open, Some(&have)).0, Some(midnight + 18 * HOUR));
    // A phone that kept candles from before it knew of the day gets it with an update of nothing.
    let (_, have) = told(&open, None);
    assert_eq!(told(&open, Some(&have)).0, Some(midnight + 18 * HOUR));
    let mut daily = Series::new(key("MESH7@CME.USD.FUT.1", Timeframe::DAY_1, regular), true);
    daily.put(vec![candle(midnight - 5 * HOUR, 1.0)], false);
    assert_eq!(told(&daily, None).0, None);
}
