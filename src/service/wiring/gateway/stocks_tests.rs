//! The kept streams of stocks and dated futures, read as a chart reads them: through the series
//! cache, every few seconds, on the fake Trader Workstation, with a clock the test moves.
use super::chart_fixture::Roll;
use crate::service::chart_series::Reload;
use crate::service::read_klines;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

/// Wednesday 2026-12-16 in New York: 10:29:50, and the close.
const HALF_PAST_TEN: i64 = 1_797_434_990_000;
const CLOSE: i64 = 1_797_454_800_000;

struct Desk {
    roll: Arc<Roll>,
    clock: &'static AtomicI64,
    symbol: &'static str,
}

impl Desk {
    /// `clock` tells the time the desk opens at. No stream says anything after its first bars.
    fn open(symbol: &'static str, clock: &'static AtomicI64, now_ms: fn() -> i64) -> Self {
        let roll = Roll::start(symbol, now_ms);
        roll.fake.options().silent_updates = true;
        roll.fake.set_now(now_ms() / 1_000);
        Self {
            roll,
            clock,
            symbol,
        }
    }

    fn pass(&self, by: Duration) {
        let ms = by.as_millis() as i64;
        let now = self.clock.fetch_add(ms, Ordering::SeqCst) + ms;
        self.roll.fake.set_now(now / 1_000);
        self.roll.pass(by);
    }

    fn read(&self, timeframe: Timeframe) -> Result<Vec<Kline>, ProviderError> {
        let market = VenueSymbol::new(DataSource::Ibkr, self.symbol);
        read_klines(&market, timeframe, 500, None).map(|answer| answer.candles)
    }

    fn sent(&self) -> usize {
        self.roll.fake.requests_of("historical").len()
    }

    /// Lets `time` pass while charts of `lengths` refresh every five seconds.
    fn watch(&self, lengths: &[Timeframe], time: Duration) {
        for _ in 0..time.as_secs() / 5 {
            self.pass(Duration::from_secs(5));
            for length in lengths {
                self.read(*length).unwrap();
            }
        }
    }
}

macro_rules! desk {
    ($symbol:literal, $from:expr) => {{
        static CLOCK: AtomicI64 = AtomicI64::new($from);
        Desk::open($symbol, &CLOCK, || CLOCK.load(Ordering::SeqCst))
    }};
}

#[test]
fn a_silent_stream_opened_again_for_the_newest_bars_keeps_the_ones_before() {
    let desk = desk!("QAAQ", HALF_PAST_TEN + 70_000);
    let half_hours = [Timeframe::MINUTE_30];
    desk.read(half_hours[0]).unwrap();
    // The chart refreshes with its last four bars, and another one opens on the same stream.
    desk.watch(&half_hours, Duration::from_secs(60));
    assert_eq!(desk.sent(), 2);
    let bars = desk.roll.latest(Timeframe::MINUTE_30, 500).unwrap();
    assert_eq!(desk.sent(), 2, "all of them are held");
    assert_eq!(bars, desk.roll.whole(Timeframe::MINUTE_30, 500));
}

#[test]
fn a_silent_stream_of_a_restated_future_is_not_joined_with_its_old_prices() {
    let desk = desk!("MESM6@CME.USD.FUT.711280073", HALF_PAST_TEN);
    let length = Timeframe::MINUTE_30;
    let newest = |count| desk.roll.latest(length, count).unwrap();
    newest(500);
    for (restated, sent) in [(1.0, 2), (1.01, 5)] {
        desk.roll.fake.options().restated = restated;
        for _ in 0..12 {
            desk.pass(Duration::from_secs(5));
            newest(4);
        }
        assert_eq!(newest(500), desk.roll.whole(length, 500), "{restated}");
        // One more was sent to compare with.
        assert_eq!(desk.sent(), sent + 1, "{restated}");
    }
}

#[test]
fn a_refused_symbol_is_asked_for_once_a_refresh() {
    let desk = desk!("QAAR", HALF_PAST_TEN);
    desk.read(Timeframe::MINUTE_5).unwrap();
    for (code, words, kind) in [
        (
            354,
            "Requested market data is not subscribed.",
            ErrorKind::NotInPlan,
        ),
        (
            200,
            "No security definition has been found.",
            ErrorKind::UnknownSymbol,
        ),
    ] {
        desk.roll.fake.options().refuse_history = Some((code, words));
        // The stream is gone, as with a link that was lost.
        desk.roll.fake.disconnect_all();
        std::thread::sleep(Duration::from_millis(200));
        let before = desk.sent();
        assert_eq!(desk.read(Timeframe::MINUTE_5).unwrap_err().kind, kind);
        assert_eq!(desk.sent() - before, 1, "{code}");
    }
}

#[test]
fn a_stream_behind_a_page_does_not_have_the_page_read_again_at_every_refresh() {
    let desk = desk!("QAAS", HALF_PAST_TEN);
    desk.read(Timeframe::MINUTE_30).unwrap();
    // A bar begins that the silent stream does not have. An hourly chart opens with pages.
    desk.pass(Duration::from_secs(20));
    let opened = desk.read(Timeframe::HOUR_1).unwrap();
    let before = desk.sent();
    desk.watch(&[Timeframe::HOUR_1], Duration::from_secs(30));
    assert_eq!(desk.sent(), before);
    let hours = desk.read(Timeframe::HOUR_1).unwrap();
    assert_eq!(
        hours.last().unwrap().open_time,
        opened.last().unwrap().open_time
    );
    assert_eq!(hours.len(), 500);
    // The page does not count as a word of the stream, which is opened again when it is due.
    desk.watch(&[Timeframe::HOUR_1], Duration::from_secs(10));
    assert_eq!(desk.sent(), before + 1);
    assert_eq!(
        desk.read(Timeframe::HOUR_1).unwrap(),
        desk.roll.whole(Timeframe::HOUR_1, 500)
    );
}

#[test]
fn a_stream_that_went_quiet_before_the_close_is_opened_once_more_after_it() {
    for silent in [true, false] {
        let desk = if silent {
            desk!("QAAT", CLOSE - 30_000)
        } else {
            desk!("QAAP", CLOSE - 30_000)
        };
        desk.roll.fake.options().silent_updates = silent;
        let days = [Timeframe::MINUTE_5];
        desk.read(days[0]).unwrap();
        desk.watch(&days, Duration::from_secs(25));
        if !silent {
            // What was sent last before the close.
            std::thread::sleep(Duration::from_millis(700));
        }
        desk.watch(&days, Duration::from_secs(20 * 60));
        assert_eq!(desk.sent(), 2, "silent: {silent}");
        assert_eq!(
            desk.read(days[0]).unwrap(),
            desk.roll.whole(days[0], 500),
            "silent: {silent}"
        );
        let sent = desk.sent();
        // The night, as a chart of a shut market refreshes.
        while desk.clock.load(Ordering::SeqCst) < CLOSE + 17 * 3_600_000 {
            desk.pass(Duration::from_secs(20));
            desk.read(days[0]).unwrap();
        }
        assert_eq!(desk.sent(), sent, "silent: {silent}");
    }
}

#[test]
fn a_catch_up_after_the_close_that_fails_is_not_repeated_all_night() {
    let desk = desk!("QAAO", CLOSE - 30_000);
    let bars = desk.read(Timeframe::MINUTE_5).unwrap();
    desk.roll.fake.options().refuse_history = Some((162, "HMDS query returned no data"));
    desk.watch(&[Timeframe::MINUTE_5], Duration::from_secs(2 * 3_600));
    assert_eq!(desk.sent(), 2);
    assert_eq!(desk.read(Timeframe::MINUTE_5).unwrap(), bars);
}

#[test]
fn a_manual_reload_of_a_formula_opens_the_stream_of_its_stock_again() {
    let desk = desk!("QAAN", HALF_PAST_TEN);
    let formula = VenueSymbol::new(DataSource::Formula, "IBKR:QAAN*2");
    let read = |reload| read_klines(&formula, Timeframe::MINUTE_5, 500, reload).unwrap();
    read(None);
    desk.pass(Duration::from_secs(30));
    let old = read(None).candles;
    let before = desk.sent();
    let since = Instant::now();
    let new = read(Some(Reload::Manual(since))).candles;
    assert_eq!(desk.sent(), before + 1);
    assert!(new.last().unwrap().open_time > old.last().unwrap().open_time);
    // Not at the next refresh.
    read(None);
    assert_eq!(desk.sent(), before + 1);
}
