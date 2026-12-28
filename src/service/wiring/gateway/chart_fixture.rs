//! The same loopback Trader Workstation as fake_tests, scoped to one synthetic
//! chart symbol. No user settings, credentials or shared gateway are changed.
use super::fake_tws::FakeTws;
use super::{Connection, TwsGateway};
use local_charts_market::error::ProviderError;
use local_charts_market::ports::fakes::{FixedClock, Rig};
use local_charts_market::venue::candles::{CandleRequest, CandleSource};
use local_charts_market::venues::Venues;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};

pub(crate) const SYMBOL: &str = "MESH7@CME.USD.FUT.721345679";
pub(crate) const CONTINUOUS: &str = "MES@CME.USD.CONTFUT.721345679";
// After market close on 2025-12-31. Fixed charts avoid forming-bar refreshes.
const END: i64 = 1_767_218_400_000;
static ACTIVE: Mutex<Weak<Desk>> = Mutex::new(Weak::new());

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
        let mut active = lock(&ACTIVE);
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

pub(crate) fn intercept(request: &CandleRequest<'_>) -> Option<Result<Vec<Kline>, ProviderError>> {
    if request.symbol.source() != DataSource::Ibkr
        || !matches!(request.symbol.as_str(), SYMBOL | CONTINUOUS)
    {
        return None;
    }
    let desk = lock(&ACTIVE).upgrade()?;
    assert_eq!(request.symbol.as_str(), desk.symbol);
    lock(&desk.asks).push((request.timeframe, request.span.count()));
    Some(desk.read(request))
}
