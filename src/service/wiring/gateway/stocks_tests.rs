//! The kept streams of stocks and dated futures, read as a chart reads them: through the series
//! cache, every few seconds, on the fake Trader Workstation, with a clock the test moves.
use super::chart_fixture::Roll;
use crate::service::read_klines;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

/// Wednesday 2026-12-16 in New York, 10:29:50.
const HALF_PAST_TEN: i64 = 1_797_434_990_000;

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
