//! An alert on a continuous future without a chart, over the same as a chart is.
use super::*;
use crate::service::chart_fixture::{Dice, Roll};
use local_charts_market_core::lock::lock;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

const MNQ: &str = "MNQ@CME.USD.CONTFUT.711280074";
/// Wednesday 2026-12-16 10:31:30 in New York.
const MIDSESSION: i64 = 1_797_435_090_000;
static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);

/// The app's reads, made when the test says so.
#[derive(Default)]
struct Direct(Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl Backend for Direct {
    fn submit(&self, _: &MarketKey, job: Box<dyn FnOnce() + Send>) {
        lock(&self.0).push(job);
    }
    fn fetch(&self, key: &MarketKey, count: u32) -> Result<LiveCandles, ProviderError> {
        service::read_klines(&key.market, key.timeframe, count, None)
    }
    fn page(&self, key: &MarketKey, end: i64) -> Result<Vec<Kline>, ProviderError> {
        service::chart_series::older(&key.market, key.timeframe, end, 2_000)
    }
    fn pages_back(&self, _: &MarketKey) -> bool {
        true
    }
    fn connect(
        &self,
        _: Listing,
        _: Timeframe,
        _: Vec<VenueSymbol>,
        _: Option<Notify>,
    ) -> Option<LiveFeed> {
        None
    }
}

#[test]
fn whatever_happens_an_alert_reads_the_candles_of_one_whole_read() {
    let desk = Roll::start(MNQ, || NOW.load(Ordering::SeqCst));
    let timeframe = Timeframe::MINUTE_5;
    let key = MarketKey::new(&format!("IBKR:{MNQ}"), timeframe).unwrap();
    let backend = Arc::new(Direct::default());
    let mut market = AlertMarket::with_backend(backend.clone());
    let mut dice = Dice(0xa1e27);
    let mut at = Instant::now();
    // Its refresh, and the pages it asks for after it.
    let read = |market: &mut AlertMarket, at: &mut Instant| {
        *at += Duration::from_secs(600);
        for _ in 0..12 {
            market.sync([key.clone()], *at, None);
            let jobs = std::mem::take(&mut *lock(&backend.0));
            if jobs.is_empty() {
                break;
            }
            jobs.into_iter().for_each(|job| job());
        }
        market.series[&key].snapshot.clone()
    };
    let mut story = Vec::new();
    for _ in 0..25 {
        let now = NOW.load(Ordering::SeqCst);
        let (what, takes) = dice.happens(&desk, now, timeframe.nominal_ms());
        story.push(what);
        NOW.fetch_add(takes, Ordering::SeqCst);
        desk.fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
        if dice.fails() && story.len() > 1 {
            let before = market.series[&key].snapshot.clone();
            desk.fake.options().refuse_history = Some((162, "the farm is resting"));
            let began = crate::clock::now_ms();
            let held = read(&mut market, &mut at);
            desk.fake.options().refuse_history = None;
            NOW.fetch_add(16_000, Ordering::SeqCst);
            story.push("failed");
            // The oldest of a full series can go.
            assert!(before.bars.ends_with(&held.bars), "{story:?}");
            assert!(held.error.is_some(), "{story:?}");
            assert!(held.freshness.as_of_ms < Some(began), "{story:?}");
        }
        let mut snapshot = read(&mut market, &mut at);
        // As for a chart.
        for _ in 0..4 {
            if snapshot.error.is_some() {
                std::thread::sleep(Duration::from_secs(1));
                NOW.fetch_add(16_000, Ordering::SeqCst);
                snapshot = read(&mut market, &mut at);
            }
        }
        let whole = desk.whole(timeframe, snapshot.bars.len());
        let differs = whole.iter().zip(&*snapshot.bars).position(|(a, b)| a != b);
        let differing = differs.map(|at| (at, &whole[at], &snapshot.bars[at]));
        assert!(
            differing.is_none(),
            "{differing:?} of {}: {story:?}",
            whole.len()
        );
        assert_eq!(whole.len(), snapshot.bars.len());
        assert!(
            snapshot.error.is_none() && !snapshot.freshness.gap,
            "{story:?}"
        );
    }
}
