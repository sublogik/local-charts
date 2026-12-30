//! A chart of a continuous future through the app's own path, over rolls, corrections, days, breaks
//! and outages at random: its candles are always those of one whole read.
use super::*;
use crate::service::chart_fixture::{Dice, Roll};
use local_charts_market::venue::candles::CandleRequest;
use std::sync::atomic::{AtomicI64, Ordering};

const MES: &str = "MES@CME.USD.CONTFUT.711280073";
/// Wednesday 2026-12-16 10:31:30 in New York.
const MIDSESSION: i64 = 1_797_435_090_000;
static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);

fn chart_reads(chart: &mut Chart, timeframe: Timeframe) -> bool {
    let (sender, receiver) = mpsc::channel();
    let market = chart.venue_symbol();
    let (before, now) = (chart.candles.clone(), crate::clock::now_ms());
    chart.fetch_began_ms = now;
    let answer = service::read_klines(&market, timeframe, 500, None);
    let stale = answer.as_ref().map_or(true, |live| live.stale);
    let answer = answer.map(|live| Fetched {
        candles: live.candles,
        bars: live.bars,
        series: Vec::new(),
        opening: None,
        borrowed: false,
        provided_ms: crate::clock::now_ms() - live.age.as_millis() as i64,
        stale: live.stale,
    });
    sender.send(answer).unwrap();
    chart.inbox = Some(receiver);
    chart.receive_fetch(timeframe);
    if stale {
        assert_eq!(chart.candles, before);
        assert!(chart.series_gap_since_ms.is_some() || chart.error.is_some());
        assert!(chart.data_as_of_ms < Some(now));
    } else {
        assert!(chart.series_gap_since_ms.is_none() && chart.error.is_none());
    }
    // The page before them, as `request_older`.
    if !stale && chart.older.untouched() {
        let end = market::history::page_end_of(chart.source, &chart.symbol, &chart.candles);
        let page = CandleRequest::between(&market, timeframe, 0, end.unwrap(), 2_000);
        let (sender, receiver) = mpsc::channel();
        sender.send(service::fetch_candles(&page)).unwrap();
        chart.older.started();
        chart.older_inbox = Some(OlderRequest {
            receiver,
            source: chart.source,
            symbol: chart.symbol.clone(),
            session: chart.shown_session,
            timeframe,
        });
        chart.receive_older(timeframe);
        assert!(chart.candles.len() > 1_000);
    }
    stale
}

#[test]
fn whatever_happens_a_chart_has_the_candles_of_one_whole_read() {
    let desk = Roll::start(MES, || NOW.load(Ordering::SeqCst));
    let mut dice = Dice(0x5eed_1234);
    for (id, timeframe) in [Timeframe::MINUTE_1, Timeframe::HOUR_1, Timeframe::DAY_1]
        .into_iter()
        .enumerate()
    {
        let mut chart = Chart::blank(id as u64, MES, DataSource::Ibkr);
        chart.data_timeframe = Some(timeframe);
        let mut story = Vec::new();
        for _ in 0..20 {
            let now = NOW.load(Ordering::SeqCst);
            let (what, takes) = dice.happens(&desk, now, timeframe.nominal_ms());
            story.push(what);
            NOW.fetch_add(takes, Ordering::SeqCst);
            desk.fake.set_now(NOW.load(Ordering::SeqCst) / 1_000);
            // Now and then the refresh fails first.
            if dice.fails() && !chart.candles.is_empty() {
                desk.fake.options().refuse_history = Some((162, "the farm is resting"));
                chart_reads(&mut chart, timeframe);
                desk.fake.options().refuse_history = None;
                NOW.fetch_add(16_000, Ordering::SeqCst);
                story.push("failed");
            }
            // A request that failed goes out again after 15 seconds, or 15 minutes in a shut market,
            // one that finds a roll leaves the rest to the next, and a socket that has just dropped
            // can take one request with it.
            let mut reads = 0;
            while chart_reads(&mut chart, timeframe) {
                reads += 1;
                assert!(reads < 5, "{story:?}: {:?}", chart.error);
                std::thread::sleep(Duration::from_secs(1));
                let now = NOW.load(Ordering::SeqCst);
                let trades = local_charts_market_core::market::bucket::Grid::Globex.trades_at(now);
                NOW.fetch_add(if trades { 16_000 } else { 960_000 }, Ordering::SeqCst);
            }
            let whole = desk.whole(timeframe, chart.candles.len());
            let at = whole.iter().zip(&chart.candles).position(|(a, b)| a != b);
            assert_eq!(at, None, "{timeframe} of {}: {story:?}", whole.len());
            assert_eq!(whole.len(), chart.candles.len());
        }
    }
}
