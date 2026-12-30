//! Offline replays. ES follows the field shapes in ibapi's wire facts
//! (CONTFUT + FUT by id, 588 on delayed data), with synthetic prices and ids.
use super::*;
use crate::model::futures::{Feed, Reference};
use ibapi::contracts::tick_types::TickType::{self, *};
use ibapi::market_data::realtime::{TickPrice, TickPriceSize, TickSize, TickString};
use jiff::{Timestamp, civil::date};
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicI64, AtomicU64, Ordering::SeqCst},
    },
};

fn ms(s: &str) -> i64 {
    s.parse::<Timestamp>().unwrap().as_millisecond()
}

fn es() -> Root {
    Root::parse("ES").unwrap()
}

fn future() -> ContractDetails {
    ContractDetails {
        contract: IbContract {
            symbol: "ES".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            contract_id: 17,
            local_symbol: "ESZ6".into(),
            security_type: Some(SecurityType::Future),
            multiplier: Some(50.0),
            last_trade_date_or_contract_month: Some("20261218".parse().unwrap()),
            ..Default::default()
        },
        min_tick: 0.25,
        price_magnifier: 1,
        contract_month: Some("202612".parse().unwrap()),
        real_expiration_date: Some("20261218".parse().unwrap()),
        time_zone_id: "US/Central".into(),
        last_trade_time: "08:30:00".into(),
        trading_hours: vec![
            "20261215:1700-20261216:1600".into(),
            "20261216:1700-20261217:1600".into(),
            "20261217:1700-20261218:0830".into(),
            "20261219:CLOSED".into(),
        ],
        ..Default::default()
    }
}

fn series(d: &ContractDetails) -> ContractDetails {
    let mut result = d.clone();
    result.contract.security_type = Some(SecurityType::ContinuousFuture);
    result
}

type Queue = Arc<Mutex<VecDeque<Result<QuoteEvent, Error>>>>;

struct Replay {
    now: AtomicI64,
    generation: AtomicU64,
    invalidate: usize,
    advance_on_months: i64,
    advance_on_series: i64,
    advance_on_open: i64,
    advance_on_daily: i64,
    history_requests: Mutex<Vec<history::Query>>,
    daily_bars: Mutex<Vec<Bar>>,
    details: Mutex<VecDeque<Result<Vec<ContractDetails>, Error>>>,
    lookups: Mutex<Vec<IbContract>>,
    grants: Mutex<Vec<(IbContract, GenericTick)>>,
    events: Queue,
    drops: Arc<AtomicU64>,
}

impl Replay {
    fn new(month: ContractDetails) -> Self {
        let front = series(&month);
        Self {
            now: AtomicI64::new(ms("2026-12-16T15:00:00Z")),
            generation: AtomicU64::new(23),
            invalidate: 0,
            advance_on_months: 0,
            advance_on_series: 0,
            advance_on_open: 0,
            advance_on_daily: 0,
            history_requests: Mutex::default(),
            daily_bars: Mutex::default(),
            details: Mutex::new([Ok(vec![month]), Ok(vec![front])].into()),
            lookups: Mutex::default(),
            grants: Mutex::default(),
            events: Arc::default(),
            drops: Arc::default(),
        }
    }
    fn push(&self, tick: TickTypes) {
        lock(&self.events).push_back(Ok(SubscriptionItem::Data(tick)));
    }
    fn line(self: &Arc<Self>) -> Line {
        let reader = Reader(self.clone());
        let chain = reader.chain(&es(), false).unwrap();
        reader.open(&chain, 17).unwrap()
    }
}

impl Wire for Replay {
    fn generation(&self) -> u64 {
        self.generation.load(SeqCst)
    }
    fn now_ms(&self) -> i64 {
        self.now.load(SeqCst)
    }
    fn check(&self, generation: u64) -> Result<(), Error> {
        if generation == self.generation() {
            Ok(())
        } else {
            Err(Error::ConnectionLost)
        }
    }
    fn refused(&self, code: i32, message: String) -> Error {
        Error::Refused { code, message }
    }
    fn details(&self, request: &IbContract) -> Result<Vec<ContractDetails>, Error> {
        let mut requests = lock(&self.lookups);
        requests.push(request.clone());
        if requests.len() == 1 {
            self.now.fetch_add(self.advance_on_months, SeqCst);
        } else if requests.len() == 2 {
            self.now.fetch_add(self.advance_on_series, SeqCst);
        }
        if self.invalidate == requests.len() {
            self.generation.fetch_add(1, SeqCst);
        }
        lock(&self.details).pop_front().unwrap()
    }
    fn daily(&self, query: &history::Query) -> Result<Vec<Bar>, Error> {
        lock(&self.history_requests).push(query.clone());
        self.now.fetch_add(self.advance_on_daily, SeqCst);
        if self.invalidate == 4 {
            self.generation.fetch_add(1, SeqCst);
        }
        Ok(lock(&self.daily_bars).clone())
    }

    fn stream(
        &self,
        request: &IbContract,
        interest: GenericTick,
    ) -> Result<Box<dyn Stream>, Error> {
        lock(&self.grants).push((request.clone(), interest));
        self.now.fetch_add(self.advance_on_open, SeqCst);
        if self.invalidate == 3 {
            self.generation.fetch_add(1, SeqCst);
        }
        Ok(Box::new(Events(self.events.clone(), self.drops.clone())))
    }
}

struct Events(Queue, Arc<AtomicU64>);

impl Stream for Events {
    fn try_tick(&mut self) -> Result<Option<QuoteEvent>, Error> {
        lock(&self.0).pop_front().transpose()
    }
}
impl Drop for Events {
    fn drop(&mut self) {
        self.1.fetch_add(1, SeqCst);
    }
}

#[test]
fn dated_contracts_and_front_share_one_granted_stream_until_hidden() {
    let wire = Arc::new(Replay::new(future()));
    let reader = Reader(wire.clone());
    let chain = reader.chain(&es(), true).unwrap();
    let requests = lock(&wire.lookups);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].security_type, Some(SecurityType::Future));
    assert_eq!(requests[0].last_trade_date_or_contract_month, None);
    assert!(requests[0].include_expired);
    assert_eq!(
        requests[1].security_type,
        Some(SecurityType::ContinuousFuture)
    );
    assert!(!requests[1].include_expired);
    let month = chain.front(wire.now_ms()).unwrap();
    assert_eq!(month.con_id, 17);
    assert!(chain.includes_expired);
    assert_eq!(month.terms.tick_value(), Some(12.5));
    assert_eq!(month.delivery, date(2026, 12, 1));
    assert_eq!(month.first_notice, None);
    assert_eq!(month.expiration, Some(date(2026, 12, 18)));
    assert_eq!(month.stops_ms, Some(ms("2026-12-18T14:30Z")));
    let pause = month.hours.window(wire.now_ms()).unwrap().pause.unwrap();
    assert_eq!(
        (pause.start_ms, pause.end_ms),
        (ms("2026-12-16T22:00Z"), ms("2026-12-16T23:00Z"))
    );
    assert!(reader.open(&chain, 28).is_err());
    let mut line = reader.open(&chain, month.con_id).unwrap();
    assert_eq!(line.poll(), Ok(None));
    let grants = lock(&wire.grants);
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].0.security_type, Some(SecurityType::Future));
    assert_eq!(grants[0].0.contract_id, 17);
    assert_eq!(grants[0].0.exchange.as_str(), "CME");
    assert_eq!(grants[0].1, GenericTick::FUTURES_OPEN_INTEREST);
    assert_eq!(wire.drops.load(SeqCst), 0);
    drop(line);
    assert_eq!(wire.drops.load(SeqCst), 1);
}

#[test]
fn reject_wrong_family_ambiguous_mapping_and_guesses_from_bad_dates() {
    let row = future();
    let mut other = series(&row);
    other.contract.contract_id = 99;
    assert_eq!(details::front_id(&es(), &[series(&row), other]), None);
    assert_eq!(details::front_id(&es(), std::slice::from_ref(&row)), None);
    let mut bad = row.clone();
    bad.contract.exchange = "CBOT".into();
    assert!(details::month(&es(), &bad).is_none());
    bad.contract.exchange = "CME".into();
    bad.contract.currency = "CAD".into();
    assert!(details::month(&es(), &bad).is_none());
    bad.contract.currency = "USD".into();
    bad.contract.symbol = "MES".into();
    assert!(details::month(&es(), &bad).is_none());
    bad = series(&row);
    assert!(details::month(&es(), &bad).is_none());
    bad = row.clone();
    bad.contract.last_trade_date = Some(time::Date::from_ordinal_date(2026, 355).unwrap());
    assert!(details::month(&es(), &bad).is_none());
    bad = row.clone();
    bad.contract_month = None;
    assert!(details::month(&es(), &bad).is_none());
    bad = row;
    bad.contract.last_trade_date_or_contract_month = Some("20261125".parse().unwrap());
    bad.contract.primary_exchange = "CDE".into();
    let m = details::month(&es(), &bad).unwrap();
    assert_eq!(m.delivery, date(2026, 12, 1));
    assert_eq!(m.last_trade, Some(date(2026, 11, 25)));
    assert_eq!(m.listing.as_deref(), Some("CDE"));
    bad.contract.last_trade_date_or_contract_month = bad.contract_month.clone();
    let m = details::month(&es(), &bad).unwrap();
    assert_eq!(m.last_trade, None);
    assert_eq!(m.stops_ms, None);
    assert!(!m.active(ms("2026-12-15T12:00Z")));
    bad.contract.last_trade_date = Some(time::Date::from_ordinal_date(2026, 352).unwrap());
    let m = details::month(&es(), &bad).unwrap();
    assert_eq!(m.last_trade, Some(date(2026, 12, 18)));
    let stop = ms("2026-12-18T14:30Z");
    assert_eq!(m.stops_ms, Some(stop));
    assert!(m.active(stop - 1) && m.expired(stop));
    for malformed in ["", "8.30", "25:15:00", "08:30:00 CST"] {
        bad.last_trade_time = malformed.into();
        let m = details::month(&es(), &bad).unwrap();
        assert_eq!(m.stops_ms, None);
        assert!(!m.active(stop - 1));
    }
}

#[test]
fn corrupt_dst_or_zone_does_not_create_a_trading_session() {
    let mut d = future();
    for entry in [
        "20261101:0130-20261101:0200",
        "20260308:0230-20260308:0500",
        "oops",
    ] {
        d.trading_hours = vec!["20260212:1300-20260212:1600".into(), entry.into()];
        assert!(
            details::month(&es(), &d)
                .unwrap()
                .hours
                .sessions()
                .is_empty()
        );
    }
    d = future();
    d.time_zone_id = "Nowhere".into();
    let m = details::month(&es(), &d).unwrap();
    assert_eq!(m.stops_ms, None);
    assert!(!m.active(ms("2026-10-22T10:20Z")));
}

#[test]
fn absent_continuous_series_keeps_months_only_and_other_refusals_propagate() {
    for code in [200, 10197] {
        let wire = Arc::new(Replay::new(future()));
        let error = Error::Refused {
            code,
            message: String::new(),
        };
        lock(&wire.details)[1] = Err(error.clone());
        let answer = Reader(wire.clone()).chain(&es(), false);
        if code == 200 {
            let chain = answer.unwrap();
            assert!(chain.front(wire.now_ms()).is_none());
            assert_eq!(chain.months().len(), 1);
        } else {
            assert_eq!(answer.unwrap_err(), error);
        }
    }
}

#[test]
fn daily_candles_are_dated_paced_history_not_an_expired_stream() {
    use crate::model::futures::{DailyClose, HistoryKey};
    use local_charts_market::ports::gateway::Stamp;
    let day = |date: &str| ms(&format!("{date}T00:00Z")) / 86_400_000;
    let bar = |stamp, close, volume| Bar {
        stamp,
        open: close,
        high: close,
        low: close,
        close,
        volume: Some(volume),
    };
    for expired in [false, true] {
        let wire = Arc::new(Replay::new(future()));
        if expired {
            wire.now.store(ms("2026-12-24T16:00Z"), SeqCst);
        }
        let reader = Reader(wire.clone());
        let now = wire.now_ms();
        let chain = reader.chain(&es(), expired).unwrap();
        let key = HistoryKey::for_month(&chain.months()[0], chain.generation, now).unwrap();
        assert_eq!(key.expired, expired);
        for bad in [
            HistoryKey { con_id: 18, ..key },
            HistoryKey {
                generation: 22,
                ..key
            },
            HistoryKey {
                expired: !expired,
                ..key
            },
        ] {
            assert!(reader.history(&chain, bad).is_err());
        }
        *lock(&wire.daily_bars) = vec![
            bar(Stamp::Day(day("2026-12-14")), 6010.0, -1.0),
            bar(Stamp::Day(day("2026-12-15")), 6005.0, 2.0),
            bar(Stamp::Day(day("2026-12-16")), 6020.0, 2.5),
            bar(Stamp::Day(day("2026-12-18")), 6030.0, 123.0),
            bar(Stamp::Day(day("2026-12-19")), 999.0, 1.0),
            bar(Stamp::Instant(2), 6050.0, 0.0),
            bar(Stamp::Day(i64::MAX), 777.0, 0.0),
        ];
        let history = reader.history(&chain, key).unwrap();
        assert_eq!(history.key, key);
        assert_eq!(history.at_ms, now);
        assert_eq!(history.days().len(), if expired { 4 } else { 2 });
        assert_eq!(history.days()[0].volume, None);
        let expected = if expired {
            assert!(history.days()[2].volume.is_none());
            DailyClose {
                day: date(2026, 12, 18),
                close: 6030.0,
                volume: Some(123),
            }
        } else {
            DailyClose {
                day: date(2026, 12, 15),
                close: 6005.0,
                volume: Some(2),
            }
        };
        assert_eq!(history.days().last(), Some(&expected));
        assert!(lock(&wire.grants).is_empty());
        let queries = lock(&wire.history_requests);
        assert_eq!(queries.len(), 1);
        let q = &queries[0];
        assert_eq!(q.contract.contract_id, 17);
        assert_eq!(q.contract.exchange.as_str(), "CME");
        assert_eq!(q.contract.security_type, Some(SecurityType::Future));
        assert_eq!(q.ticker, chain.months()[0].symbol().unwrap());
        assert_eq!(q.contract.include_expired, expired);
        assert_eq!(
            q.end_ms,
            if expired {
                ms("2026-12-19T06:00Z")
            } else {
                now
            }
        );
    }
}

#[test]
fn history_grants_select_the_right_delivery_and_validate_before_spending_a_slot() {
    use crate::model::futures::HistoryKey;
    let wire = Arc::new(Replay {
        advance_on_daily: 500,
        ..Replay::new(future())
    });
    let mut next = future();
    next.contract.contract_id = 28;
    next.contract.local_symbol = "ESH7".into();
    next.contract_month = Some("202703".parse().unwrap());
    next.contract.last_trade_date_or_contract_month = Some("20270319".parse().unwrap());
    next.real_expiration_date = Some("20270319".parse().unwrap());
    *lock(&wire.details).front_mut().unwrap() = Ok(vec![future(), next]);
    let now = ms("2026-12-18T14:35Z");
    wire.now.store(now, SeqCst);
    let reader = Reader(wire.clone());
    let chain = reader.chain(&es(), true).unwrap();
    let key = |i: usize| HistoryKey::for_month(&chain.months()[i], chain.generation, now).unwrap();

    wire.generation.fetch_add(1, SeqCst);
    assert_eq!(
        reader.history(&chain, key(0)).unwrap_err(),
        Error::ConnectionLost
    );
    wire.generation.store(chain.generation, SeqCst);
    wire.now.store(now + 900_000, SeqCst);
    assert!(reader.history(&chain, key(0)).is_err());
    assert!(lock(&wire.history_requests).is_empty());

    wire.now.store(now, SeqCst);
    let just_closed = reader.history(&chain, key(0)).unwrap();
    assert!(just_closed.key.expired);
    assert_eq!(just_closed.at_ms, now + 500);
    assert_eq!(lock(&wire.history_requests)[0].end_ms, now);
    let later = reader.history(&chain, key(1)).unwrap();
    assert_eq!(later.at_ms, now + 1_000);
    assert_eq!(later.key.con_id, 28);
    assert_eq!(lock(&wire.history_requests)[1].contract.contract_id, 28);
}

#[test]
fn daily_reply_crossing_a_disconnect_expiry_or_clock_step_is_discarded() {
    use crate::model::futures::HistoryKey;
    for (invalidate, lag) in [(4, 0), (0, 1_000), (0, -1), (0, 900_000)] {
        let wire = Arc::new(Replay {
            invalidate,
            advance_on_daily: lag,
            ..Replay::new(future())
        });
        if lag == 1_000 {
            wire.now.store(ms("2026-12-18T14:29:59.500Z"), SeqCst);
        }
        let reader = Reader(wire.clone());
        let chain = reader.chain(&es(), false).unwrap();
        if lag < 0 {
            // The answer will still be newer than the chain.
            wire.now.fetch_add(100, SeqCst);
        }
        let key =
            HistoryKey::for_month(&chain.months()[0], chain.generation, wire.now_ms()).unwrap();
        assert_eq!(
            reader.history(&chain, key).unwrap_err(),
            if invalidate == 4 {
                Error::ConnectionLost
            } else {
                Error::TimedOut
            }
        );
    }
}

#[test]
fn hang_seng_has_its_own_generic_tick() {
    let mut d = future();
    d.contract.symbol = "HSI".into();
    d.contract.exchange = "HKFE".into();
    d.contract.currency = "HKD".into();
    d.contract.local_symbol = "HSIZ6".into();
    let wire = Arc::new(Replay::new(d));
    let reader = Reader(wire.clone());
    let chain = reader
        .chain(&Root::parse("HSI HKFE HKD").unwrap(), false)
        .unwrap();
    let _line = reader.open(&chain, 17).unwrap();
    assert_eq!(lock(&wire.grants)[0].1, GenericTick::OPTION_OPEN_INTEREST);
    assert!(!lock(&wire.lookups)[0].include_expired);
}

#[test]
fn changing_generation_during_either_lookup_or_open_discards_the_answer() {
    for stage in 1..=3 {
        let wire = Arc::new(Replay {
            invalidate: stage,
            ..Replay::new(future())
        });
        let reader = Reader(wire.clone());
        let chain = reader.chain(&es(), false);
        if stage < 3 {
            assert_eq!(chain.unwrap_err(), Error::ConnectionLost);
            assert_eq!(lock(&wire.lookups).len(), stage);
        } else {
            assert!(matches!(
                reader.open(&chain.unwrap(), 17),
                Err(Error::ConnectionLost)
            ));
            assert_eq!(wire.drops.load(SeqCst), 1);
        }
    }
}

#[test]
fn a_slow_lookup_or_open_cannot_renew_the_age_of_the_contract() {
    let wire = Arc::new(Replay {
        advance_on_months: -1,
        ..Replay::new(future())
    });
    assert_eq!(
        Reader(wire.clone()).chain(&es(), false).unwrap_err(),
        Error::TimedOut
    );
    assert_eq!(lock(&wire.lookups).len(), 1);
    let wire = Arc::new(Replay {
        advance_on_open: -1,
        ..Replay::new(future())
    });
    let reader = Reader(wire.clone());
    let chain = reader.chain(&es(), false).unwrap();
    wire.now.fetch_add(2_000, SeqCst);
    assert!(matches!(reader.open(&chain, 17), Err(Error::TimedOut)));
    assert_eq!(wire.drops.load(SeqCst), 1);
    for delay in [30_000, 900_000, -1] {
        let wire = Arc::new(Replay {
            advance_on_series: delay,
            ..Replay::new(future())
        });
        let received = wire.now_ms();
        let result = Reader(wire).chain(&es(), false);
        if delay == 30_000 {
            assert_eq!(result.unwrap().at_ms, received);
        } else {
            assert_eq!(result.unwrap_err(), Error::TimedOut);
        }
    }
    let wire = Arc::new(Replay {
        advance_on_open: 900_000,
        ..Replay::new(future())
    });
    let reader = Reader(wire.clone());
    let chain = reader.chain(&es(), false).unwrap();
    assert!(matches!(reader.open(&chain, 17), Err(Error::TimedOut)));
    assert_eq!(wire.drops.load(SeqCst), 1);
    let wire = Arc::new(Replay {
        advance_on_open: 200,
        ..Replay::new(future())
    });
    wire.now.store(ms("2026-12-18T14:29:59.900Z"), SeqCst);
    let reader = Reader(wire.clone());
    let chain = reader.chain(&es(), false).unwrap();
    assert!(reader.open(&chain, 17).is_err());
    assert_eq!(wire.drops.load(SeqCst), 1);
}

#[test]
fn old_lines_and_stale_or_expired_grants_cannot_deliver() {
    let wire = Arc::new(Replay::new(future()));
    let reader = Reader(wire.clone());
    let mut chain = reader.chain(&es(), false).unwrap();
    let mut line = reader.open(&chain, 17).unwrap();
    wire.now.fetch_add(900_000, SeqCst);
    assert!(reader.open(&chain, 17).is_err());
    wire.now.store(ms("2026-12-18T14:30Z"), SeqCst);
    chain.at_ms = wire.now_ms();
    assert!(reader.open(&chain, 17).is_err());
    wire.push(size(Volume, 81.0));
    assert!(line.poll().is_err());
    assert_eq!(lock(&wire.events).len(), 1);
    assert_eq!(lock(&wire.grants).len(), 1);
    assert_eq!(wire.drops.load(SeqCst), 1);

    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    wire.push(size(Volume, 32.0));
    wire.generation.fetch_add(1, SeqCst);
    assert_eq!(line.poll(), Err(Error::ConnectionLost));
    assert_eq!(wire.drops.load(SeqCst), 1);
    assert_eq!(lock(&wire.events).len(), 1);
}

#[test]
fn expiry_disconnect_or_a_clock_step_during_drain_cannot_publish_a_quote() {
    struct Transition(Arc<Replay>, usize, bool);
    impl Stream for Transition {
        fn try_tick(&mut self) -> Result<Option<QuoteEvent>, Error> {
            if !self.2 {
                self.2 = true;
                return Ok(Some(SubscriptionItem::Data(size(Volume, 83.0))));
            }
            match self.1 {
                0 => {
                    self.0.generation.fetch_add(1, SeqCst);
                }
                1 => self.0.now.store(ms("2026-12-18T14:30Z"), SeqCst),
                _ => {
                    self.0.now.fetch_sub(1, SeqCst);
                }
            }
            Ok(None)
        }
    }
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    wire.now.fetch_add(5_000, SeqCst);
    assert_eq!(line.poll(), Ok(None));
    wire.now.fetch_sub(1, SeqCst);
    assert_eq!(line.poll(), Err(Error::TimedOut));
    for change in 0..3 {
        let wire = Arc::new(Replay::new(future()));
        let mut line = wire.line();
        line.stream = Some(Box::new(Transition(wire.clone(), change, false)));
        assert_eq!(
            line.poll(),
            Err(if change == 0 {
                Error::ConnectionLost
            } else {
                Error::TimedOut
            })
        );
        assert_eq!(line.poll(), Err(Error::Disconnected));
    }
}

fn size(tick_type: TickType, size: f64) -> TickTypes {
    TickTypes::Size(TickSize { tick_type, size })
}
fn price(tick_type: TickType, price: f64) -> TickTypes {
    TickTypes::Price(TickPrice {
        tick_type,
        price,
        ..Default::default()
    })
}
fn time(tick_type: TickType, ms: i64) -> TickTypes {
    TickTypes::String(TickString {
        tick_type,
        value: (ms / 1_000).to_string(),
    })
}

#[test]
fn delayed_interest_volume_and_exchange_clock_keep_their_times_and_units() {
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    let now = wire.now_ms();
    let trade = now - 900_000;
    wire.push(size(FuturesOpenInterest, 2_111_144.0));
    wire.push(price(DelayedLast, 6010.0));
    wire.push(time(DelayedLastTimestamp, trade));
    wire.push(price(DelayedClose, 6000.0));
    wire.push(size(DelayedVolume, 0.0));
    let q = line.poll().unwrap().unwrap().value;
    assert_eq!(q.feed, Feed::Delayed);
    assert_eq!(q.open_interest, Some(Sample::new(2_111_144, now)));
    assert_eq!(q.last.unwrap().at_ms, trade);
    assert_eq!(q.volume.unwrap().value, 0);
    assert_eq!(q.trend.points(), &[Sample::new(6010.0, trade)]);
    assert_eq!(
        q.change(&line.month, now),
        Some((Reference::PreviousClose(6000.0), 10.0 / 6000.0 * 100.0))
    );
    wire.now.fetch_add(5_000, SeqCst);
    wire.push(time(DelayedLastTimestamp, trade + 5_000));
    wire.push(price(DelayedLast, 5990.0));
    wire.push(size(DelayedVolume, 123.0));
    let q = line.poll().unwrap().unwrap().value;
    assert_eq!(q.open_interest.unwrap().at_ms, now);
    assert_eq!(q.last.unwrap().at_ms, trade + 5_000);
    assert_eq!(q.volume, Some(Sample::new(123, now + 5_000)));
    assert_eq!(q.trend.points().len(), 2);
    wire.push(TickTypes::MarketDataType(MarketDataType::Realtime));
    wire.push(price(Last, 6011.0));
    let q = line.poll().unwrap().unwrap().value;
    assert_eq!(q.feed, Feed::Live);
    assert!(!q.trade_time_known);
    assert!(q.reference.is_none() && q.open_interest.is_none() && q.trend.points().is_empty());
    assert_eq!(line.poll(), Ok(None));
}

#[test]
fn negative_market_with_size_is_real_but_sentinels_and_partial_clocks_are_not() {
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    let bid = |price, size| {
        TickTypes::PriceSize(TickPriceSize {
            price_tick_type: Bid,
            price,
            size_tick_type: BidSize,
            size,
            ..Default::default()
        })
    };
    wire.push(TickTypes::MarketDataType(MarketDataType::Frozen));
    wire.push(bid(-1.0, 3.0));
    wire.push(price(Ask, 8.0));
    wire.push(price(Last, 3.0));
    wire.push(time(LastTimestamp, wire.now_ms() + 1000));
    wire.push(size(FuturesOpenInterest, 7.5));
    wire.push(size(Volume, -1.0));
    let q = line.poll().unwrap().unwrap().value;
    assert_eq!(q.bid.unwrap().value, -1.0);
    assert!(!q.trade_time_known);
    assert!(q.open_interest.is_none() && q.volume.is_none());
    wire.push(size(BidSize, 0.0));
    wire.push(price(Ask, f64::MAX));
    let q = line.poll().unwrap().unwrap().value;
    assert!(q.bid.is_none() && q.ask.is_none());
    wire.push(price(DelayedClose, -1.0));
    let q = line.poll().unwrap().unwrap().value;
    assert!(q.bid.is_none() && q.ask.is_none() && q.reference.is_none());
    assert_eq!(q.feed, Feed::DelayedFrozen);
    wire.push(bid(-100.0, 0.0));
    wire.push(price(Ask, f64::NAN));
    wire.push(time(LastTimestamp, wire.now_ms()));
    wire.now.fetch_add(2_000, SeqCst);
    line.poll().unwrap();
    wire.now.fetch_add(2_000, SeqCst);
    wire.push(price(DelayedLast, 8.0));
    let q = line.poll().unwrap().unwrap().value;
    assert!(q.bid.is_none() && q.ask.is_none() && !q.trade_time_known);
    wire.push(bid(-7.0, 3.0));
    wire.push(size(BidSize, f64::NAN));
    assert!(line.poll().unwrap().unwrap().value.bid.is_none());

    let mut grain = future();
    grain.price_magnifier = 100;
    let wire = Arc::new(Replay::new(grain));
    let mut line = wire.line();
    for sentinel in [-1.0, -100.0] {
        wire.push(price(Close, sentinel));
        assert!(line.poll().unwrap().unwrap().value.reference.is_none());
    }
    wire.push(price(Close, -2.5));
    assert_eq!(
        line.poll()
            .unwrap()
            .unwrap()
            .value
            .reference
            .unwrap()
            .value
            .1,
        Reference::PreviousClose(-2.5)
    );
}

fn notice<T>(code: i32) -> SubscriptionItem<T> {
    SubscriptionItem::Notice(ibapi::notices::Notice {
        request_id: None,
        code,
        message: String::new(),
        error_time: None,
        advanced_order_reject_json: None,
    })
}

#[test]
fn a_silent_futures_subscription_can_retry_once_the_competing_session_wait_expires() {
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    lock(&wire.events).push_back(Ok(notice(COMPETING_SESSION)));
    assert!(matches!(
        line.poll(),
        Err(Error::Refused {
            code: COMPETING_SESSION,
            ..
        })
    ));
    wire.now
        .fetch_add(ASK_TAKEN_AGAIN.as_millis() as i64, SeqCst);
    assert_eq!(line.poll(), Err(Error::TimedOut));
    assert_eq!(wire.drops.load(SeqCst), 1);
}

#[test]
fn a_competing_session_does_not_need_another_futures_subscription_next_turn() {
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    wire.push(size(Volume, 30.));
    lock(&wire.events).push_back(Ok(notice(COMPETING_SESSION)));
    assert!(matches!(
        line.poll(),
        Err(Error::Refused {
            code: COMPETING_SESSION,
            ..
        })
    ));
    assert_eq!(wire.drops.load(SeqCst), 0);
    wire.now.fetch_add(100, SeqCst);
    assert_eq!(line.poll(), Ok(None));
    wire.push(size(Volume, 90.));
    let quote = line.poll().unwrap().unwrap().value;
    assert_eq!(quote.volume.unwrap().value, 90);
    assert_eq!(lock(&wire.grants).len(), 1);
}

#[test]
fn partial_quote_subscriptions_keep_the_permitted_futures_fields() {
    for code in [10090, 10091] {
        let wire = Arc::new(Replay::new(future()));
        let mut line = wire.line();
        wire.push(TickTypes::MarketDataType(MarketDataType::Realtime));
        lock(&wire.events).push_back(Ok(notice(code)));
        wire.push(size(Volume, 91.0));
        let quote = line.poll().unwrap().unwrap().value;
        assert_eq!(quote.volume.unwrap().value, 91);
        assert_eq!(wire.drops.load(SeqCst), 0);
    }
}

#[test]
fn advisory_frames_are_not_drains_and_a_gap_or_refusal_discards_the_batch() {
    use ibapi::subscriptions::Gap;
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    wire.push(TickTypes::MarketDataType(MarketDataType::Realtime));
    wire.push(price(Last, 18.0));
    lock(&wire.events).push_back(Ok(notice(DELAYED_DATA_NOTICE)));
    lock(&wire.events).push_back(Ok(notice(2104)));
    wire.push(size(Volume, 91.0));
    let quote = line.poll().unwrap().unwrap().value;
    assert_eq!(quote.feed, Feed::Delayed);
    assert_eq!(quote.last, None);
    assert_eq!(quote.volume.unwrap().value, 91);
    for (event, error) in [
        (
            SubscriptionItem::Gap(Gap::Reconnected),
            Error::ConnectionLost,
        ),
        (
            SubscriptionItem::Gap(Gap::Lagged { skipped: 3 }),
            Error::ConnectionLost,
        ),
        (
            notice(354),
            Error::Refused {
                code: 354,
                message: String::new(),
            },
        ),
    ] {
        let wire = Arc::new(Replay::new(future()));
        let mut line = wire.line();
        wire.push(size(Volume, 30.0));
        lock(&wire.events).push_back(Ok(notice(2104)));
        lock(&wire.events).push_back(Ok(event));
        wire.push(size(Volume, 90.0));
        assert_eq!(line.poll(), Err(error));
        assert_eq!(line.poll(), Err(Error::Disconnected));
        assert_eq!(wire.drops.load(SeqCst), 1);
        assert_eq!(lock(&wire.events).len(), 1);
    }
}

#[test]
fn expired_history_waits_for_the_matching_end_without_gaps_or_intraday_rows() {
    use ibapi::{
        market_data::historical::{Bar as IbBar, BarTimestamp, HistoricalDataFrame as Frame},
        subscriptions::{Gap, SubscriptionItem::Data},
    };
    use local_charts_market::ports::gateway::Stamp;
    let wire = Replay::new(future());
    let frame = || {
        Data(Frame::Bars(vec![IbBar {
            date: BarTimestamp::Date(time::Date::from_ordinal_date(2026, 352).unwrap()),
            close: -6.5,
            volume: Some(22.0),
            ..Default::default()
        }]))
    };
    let end = || {
        Data(Frame::End {
            start: time::OffsetDateTime::UNIX_EPOCH,
            end: time::OffsetDateTime::from_unix_timestamp(ms("2026-12-19T06:00Z") / 1000).unwrap(),
        })
    };
    let mut page = history::DailyPage::default();
    assert_eq!(page.accept(&wire, frame()), Ok(None));
    assert_eq!(page.accept(&wire, notice(2104)), Ok(None));
    let result = page.accept(&wire, end()).unwrap().unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(
        result[0].stamp,
        Stamp::Day(ms("2026-12-18T00:00Z") / 86_400_000)
    );
    assert_eq!(result[0].close, -6.5);
    assert_eq!(result[0].volume, Some(22.0));
    for event in [
        end(),
        Data(Frame::Bars(vec![IbBar::default()])),
        Data(Frame::Update(IbBar::default())),
    ] {
        let mut page = history::DailyPage::default();
        assert!(matches!(
            page.accept(&wire, event),
            Err(Error::Malformed(_))
        ));
    }
    let mut page = history::DailyPage::default();
    page.accept(&wire, frame()).unwrap();
    assert!(matches!(
        page.accept(&wire, frame()),
        Err(Error::Malformed(_))
    ));
    let mut page = history::DailyPage::default();
    page.accept(&wire, frame()).unwrap();
    assert_eq!(
        page.accept(&wire, SubscriptionItem::Gap(Gap::Reconnected)),
        Err(Error::ConnectionLost)
    );
    let mut page = history::DailyPage::default();
    page.accept(&wire, frame()).unwrap();
    assert!(matches!(
        page.accept(&wire, notice(200)),
        Err(Error::Refused { code: 200, .. })
    ));
}

#[test]
fn backlog_yields_to_other_lines_and_errors_release_the_grant() {
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    for i in 0..300 {
        wire.push(size(Volume, i as f64));
    }
    assert_eq!(line.poll(), Ok(None));
    assert_eq!(lock(&wire.events).len(), 44);
    assert_eq!(
        line.poll().unwrap().unwrap().value.volume.unwrap().value,
        299
    );
    let before = wire.now_ms();
    for i in 0..256 {
        wire.push(size(Volume, i as f64));
    }
    assert_eq!(line.poll(), Ok(None));
    wire.now.fetch_add(4000, SeqCst);
    let drained = line.poll().unwrap().unwrap();
    assert_eq!(drained.at_ms, before);
    assert_eq!(drained.value.volume.unwrap().at_ms, before);
    lock(&wire.events).push_back(Err(Error::TimedOut));
    assert_eq!(line.poll(), Err(Error::TimedOut));
    assert_eq!(wire.drops.load(SeqCst), 1);
    assert_eq!(line.poll(), Err(Error::Disconnected));
}

#[test]
fn late_replay_does_not_replace_a_newer_trade_or_turn_live_on_a_feed_switch() {
    let wire = Arc::new(Replay::new(future()));
    let mut line = wire.line();
    let now = wire.now_ms();
    wire.push(price(Last, 91.0));
    wire.push(TickTypes::MarketDataType(MarketDataType::Realtime));
    assert!(line.poll().unwrap().unwrap().value.last.is_none());
    for (v, time_ms) in [(43.0, now), (44.0, now - 5000)] {
        wire.push(price(Last, v));
        wire.push(time(LastTimestamp, time_ms));
        let q = line.poll().unwrap().unwrap().value;
        assert_eq!(q.last, Some(Sample::new(43.0, now)));
        assert!(q.trade_time_known);
        assert_eq!(q.trend.points().len(), 1);
    }
    wire.push(price(Last, 44.0));
    let q = line.poll().unwrap().unwrap().value;
    assert!(!q.trade_time_known);
    wire.push(time(LastTimestamp, now));
    let q = line.poll().unwrap().unwrap().value;
    assert_eq!(q.trend.points(), &[Sample::new(44.0, now)]);
    assert!(q.trade_time_known);
}
