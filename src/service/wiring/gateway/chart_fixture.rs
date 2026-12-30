//! The same loopback Trader Workstation as fake_tests, scoped to one synthetic
//! chart symbol. No user settings, credentials or shared gateway are changed.
use super::fake_tws::FakeTws;
use super::{Connection, TwsGateway};
use local_charts_market::error::ProviderError;
use local_charts_market::ports::clock::Clock;
use local_charts_market::ports::fakes::{FixedClock, Rig};
use local_charts_market::venue::candles::{CandleRequest, CandleSource};
use local_charts_market::venues::Venues;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};

pub(crate) const SYMBOL: &str = "MESH7@CME.USD.FUT.721345679";
pub(crate) const CONTINUOUS: &str = "MES@CME.USD.CONTFUT.721345679";
/// A retry can fail without even opening a loopback socket.
pub(crate) const INTERRUPTED: &str = "MES@CME.USD.CONTFUT.721345680";
// After market close on 2025-12-31. Fixed charts avoid forming-bar refreshes.
const END: i64 = 1_767_218_400_000;
static ACTIVE: Mutex<Weak<Desk>> = Mutex::new(Weak::new());
static ROOT: Mutex<Weak<Desk>> = Mutex::new(Weak::new());

fn desk_for(symbol: &str) -> &'static Mutex<Weak<Desk>> {
    if symbol == CONTINUOUS { &ROOT } else { &ACTIVE }
}

pub(crate) struct Desk {
    symbol: &'static str,
    venues: Venues,
    fake: FakeTws,
    gateway: Arc<TwsGateway>,
    asks: Mutex<Vec<(Timeframe, usize)>>,
}

#[cfg(test)]
impl Desk {
    pub(crate) fn start(symbol: &'static str) -> Arc<Self> {
        assert!(matches!(symbol, SYMBOL | CONTINUOUS));
        let mut active = lock(desk_for(symbol));
        assert!(
            active.upgrade().is_none(),
            "only one synthetic desk at once"
        );
        let fake = FakeTws::start("127.0.0.1:0").expect("fake TWS loopback port");
        fake.set_now(END / 1_000);
        let mut context = Rig::new().context();
        context.clock = Arc::new(FixedClock::at(END));
        let mut gateway = TwsGateway::at(Connection {
            host: "127.0.0.1".to_owned(),
            port: Some(fake.port()),
            reserved_lines: 0,
        });
        gateway.patience.now_ms = || END;
        let gateway = Arc::new(gateway);
        context.gateway = gateway.clone();
        let desk = Arc::new(Self {
            symbol,
            venues: Venues::new(&context),
            fake,
            gateway,
            asks: Mutex::default(),
        });
        *active = Arc::downgrade(&desk);
        desk
    }

    pub(crate) fn chart(&self, tf: Timeframe, count: usize) -> Vec<Kline> {
        let symbol = VenueSymbol::new(DataSource::Ibkr, self.symbol);
        // FakeTws cuts intraday bars from equity hours even for its MES listing.
        // Request enough days to seed a fixed chart without timing this padding as an indicator.
        let limit = if tf == Timeframe::MINUTE_15 {
            count * 5
        } else {
            count
        };
        let bars = self
            .read(&CandleRequest::between(&symbol, tf, 0, END, limit))
            .expect("fake TWS chart data");
        assert!(
            bars.len() >= count,
            "chart {} returned {} bars",
            tf.label(),
            bars.len()
        );
        bars[bars.len() - count..].to_vec()
    }

    fn read(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        // The fake knows one MES contract. Alias only the synthetic identifier,
        // retaining the same CME future grid, venue, paging, pacing and caches.
        let contract = VenueSymbol::new(
            DataSource::Ibkr,
            if self.symbol == CONTINUOUS {
                "MES@CME.USD.CONTFUT.711280073"
            } else {
                "MESM6@CME.USD.FUT.711280073"
            },
        );
        self.venues.ibkr.fetch_candles(&CandleRequest {
            symbol: &contract,
            ..*request
        })
    }

    pub(crate) fn restart(&self) {
        self.fake.disconnect_all();
    }

    pub(crate) fn link(&self) -> super::ChartLink {
        let (status, probe) = self.gateway.chart_link(std::time::Instant::now());
        if probe {
            self.gateway.probe_link();
        }
        status
    }

    pub(crate) fn wire_count(&self) -> usize {
        self.fake.requests_of("historical").len()
    }

    pub(crate) fn report(&self, initial: usize) {
        let wire = self.fake.requests_of("historical");
        let history = &wire[initial..];
        let unique: HashSet<_> = history.iter().map(|r| &r.detail).collect();
        let asks = lock(&self.asks);
        let limits: Vec<_> = asks
            .iter()
            .map(|(tf, n)| format!("{}×{}", tf.label(), n))
            .collect();
        eprintln!(
            "desk: price_history_calls={initial} indicator_reads={} indicator_wire_calls={} duplicate_wire_calls={} requested_limits={}",
            asks.len(),
            history.len(),
            history.len() - unique.len(),
            limits.join(",")
        );
        assert_eq!(
            history.len(),
            unique.len(),
            "the desk repeated an identical historical request"
        );
        assert!(
            history.len() < asks.len(),
            "the chart studies did not share any daily history"
        );
        assert!(
            !asks.is_empty(),
            "the measured studies never reached the fixture"
        );
    }
}

/// A synthetic continuous window that could not be refreshed. Never contacts the gateway.
pub(crate) const LEFT_OVER: &str = "MES@CME.USD.CONTFUT.721345681";

pub(crate) fn intercept(request: &CandleRequest<'_>) -> Option<Result<Vec<Kline>, ProviderError>> {
    if request.symbol.as_str() == LEFT_OVER {
        use crate::service::served::{self, Served};
        served::tell(
            (LEFT_OVER, request.timeframe),
            Served {
                age: std::time::Duration::from_secs(35),
                stale: true,
            },
        );
        // Ten minutes ending at 10:31 ET on 2026-12-16, the desk's fixture clock.
        let candles = (0..10)
            .map(|index| {
                let open_time = 1_797_435_060_000 - (9 - index) * 60_000;
                let close = 100.0 + index as f64;
                Kline {
                    open_time,
                    close_time: open_time + 59_999,
                    open: close,
                    high: close + 1.0,
                    low: close - 1.0,
                    close,
                    volume: 10.0,
                }
            })
            .collect();
        return Some(Ok(candles));
    }
    if request.symbol.source() == DataSource::Ibkr && request.symbol.as_str() == INTERRUPTED {
        return Some(Err(ProviderError::interrupted(DataSource::Ibkr)));
    }
    if request.symbol.source() != DataSource::Ibkr
        || !matches!(request.symbol.as_str(), SYMBOL | CONTINUOUS)
    {
        return None;
    }
    let desk = lock(desk_for(request.symbol.as_str())).upgrade()?;
    assert_eq!(request.symbol.as_str(), desk.symbol);
    lock(&desk.asks).push((request.timeframe, request.span.count()));
    Some(desk.read(request))
}

/// The clock of a test that moves it.
struct Moved(fn() -> i64);

impl Clock for Moved {
    fn now_ms(&self) -> i64 {
        self.0()
    }
}

/// A market, first of all a continuous future, on a loopback Trader Workstation with a clock of its own, for reads through
/// the app's whole path. One at a time for a symbol.
pub(crate) struct Roll {
    symbol: &'static str,
    /// Another market of the same program.
    beside: Option<&'static str>,
    pub(crate) fake: FakeTws,
    now_ms: fn() -> i64,
    gateway: Arc<TwsGateway>,
    venues: Venues,
}

static ROLLS: Mutex<Vec<Weak<Roll>>> = Mutex::new(Vec::new());

#[cfg(test)]
fn on_wire(fake: &FakeTws, now_ms: fn() -> i64) -> (Arc<TwsGateway>, Venues) {
    let mut gateway = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(fake.port()),
        reserved_lines: 0,
    });
    gateway.patience.now_ms = now_ms;
    let _ = gateway.meter.pace.unpaced();
    let gateway = Arc::new(gateway);
    let mut context = Rig::new().context();
    context.clock = Arc::new(Moved(now_ms));
    context.gateway = gateway.clone();
    let venues = Venues::new(&context);
    (gateway, venues)
}

impl Roll {
    pub(crate) fn start(symbol: &'static str, now_ms: fn() -> i64) -> Arc<Self> {
        Self::with(symbol, None, now_ms)
    }

    pub(crate) fn with(
        symbol: &'static str,
        beside: Option<&'static str>,
        now_ms: fn() -> i64,
    ) -> Arc<Self> {
        let fake = FakeTws::start("127.0.0.1:0").unwrap();
        fake.options().on_globex = true;
        let (gateway, venues) = on_wire(&fake, now_ms);
        let desk = Arc::new(Self {
            symbol,
            beside,
            fake,
            now_ms,
            gateway,
            venues,
        });
        lock(&ROLLS).push(Arc::downgrade(&desk));
        desk
    }

    /// The newest `count` candles without the series cache, over the connection of the charts.
    pub(crate) fn latest(
        &self,
        timeframe: Timeframe,
        count: usize,
    ) -> Result<Vec<Kline>, ProviderError> {
        let symbol = VenueSymbol::new(DataSource::Ibkr, self.symbol);
        let request = CandleRequest::latest(&symbol, timeframe, count);
        self.venues.ibkr.fetch_candles(&request)
    }

    /// Lets `by` pass for the kept streams, whose silence is not told by the clock, and for the
    /// pause after a refusal.
    pub(crate) fn pass(&self, by: std::time::Duration) {
        self.gateway.meter.pass(by);
        for live in lock(&self.gateway.live).values() {
            live.age(by);
            live.silence(by);
        }
    }

    fn of(symbol: &str) -> Option<Arc<Self>> {
        let rolls = lock(&ROLLS);
        let mut rolls = rolls.iter().filter_map(Weak::upgrade);
        rolls.find(|desk| desk.symbol == symbol || desk.beside == Some(symbol))
    }

    /// The newest `count` candles as the program has them now, from a connection of its own.
    pub(crate) fn whole(&self, timeframe: Timeframe, count: usize) -> Vec<Kline> {
        let symbol = VenueSymbol::new(DataSource::Ibkr, self.symbol);
        let request = CandleRequest::latest(&symbol, timeframe, count);
        let (_, venues) = on_wire(&self.fake, self.now_ms);
        venues.ibkr.fetch_candles(&request).unwrap()
    }
}

pub(super) fn roll_gateway(symbol: &str) -> Option<Arc<TwsGateway>> {
    Roll::of(symbol).map(|desk| desk.gateway.clone())
}

/// This desk serves its own series independently of the shared IBKR router.
pub(crate) fn roll_port(symbol: &str) -> Option<u16> {
    Roll::of(symbol).map(|desk| desk.fake.port())
}

pub(crate) fn roll_read(request: &CandleRequest<'_>) -> Option<Result<Vec<Kline>, ProviderError>> {
    let desk = Roll::of(request.symbol.as_str())?;
    Some(desk.venues.ibkr.fetch_candles(request))
}

/// A manual reload of a market that a [`Roll`] serves. `false` where none does.
pub(crate) fn roll_expire(symbol: &str, length: Timeframe, since: std::time::Instant) -> bool {
    let Some(desk) = Roll::of(symbol) else {
        return false;
    };
    desk.gateway.expire_bars(symbol, length, since);
    true
}

/// A small generator, so that a failure can be run again.
pub(crate) struct Dice(pub(crate) u64);

impl Dice {
    fn below(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    /// Whether the next refresh fails.
    pub(crate) fn fails(&mut self) -> bool {
        self.below(4) == 0
    }

    /// What happens to the program before the next read, and how long it takes: long enough for a
    /// read of a shut market.
    pub(crate) fn happens(&mut self, desk: &Roll, now: i64, length: i64) -> (&'static str, i64) {
        match self.below(9) {
            0 => {
                desk.fake.options().restated *= if self.below(2) == 0 { 1.01 } else { 0.98 };
                ("roll", 960_000)
            }
            1 => {
                let back = self.below(7) as i64 + 1;
                let from = (now - back * length) / 1_000;
                let bars = (self.below(3) as i64 + 1) * length / 1_000;
                desk.fake
                    .options()
                    .corrected
                    .push((from, from + bars, 1.003));
                ("correction", 960_000)
            }
            2 => {
                desk.fake.disconnect_all();
                ("drop", 40_000)
            }
            3 => ("break", 95 * 60_000),
            4 => ("day", 24 * 60 * 60_000),
            5 => ("outage", 7 * 60 * 60_000),
            6 => ("long outage", 4 * 24 * 60 * 60_000),
            _ => ("time", 35_000 + self.below(20 * 60_000) as i64),
        }
    }
}
