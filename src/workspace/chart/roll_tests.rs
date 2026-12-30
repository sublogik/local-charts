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
            let at = whole
                .iter()
                .zip(chart.candles.iter())
                .position(|(a, b)| a != b);
            assert_eq!(at, None, "{timeframe} of {}: {story:?}", whole.len());
            assert_eq!(whole.len(), chart.candles.len());
        }
    }
}

#[test]
fn an_interrupted_hourly_opening_still_reads_the_short_window_on_reload() {
    use crate::service::chart_series::Reload;
    use crate::service::work_queue::wait_until;

    const ZQI: &str = "ZQI@CME.USD.CONTFUT.9200008";
    let tf = Timeframe::HOUR_1;
    let ctx = egui::Context::default();
    for manual in [false, true] {
        let desk = Roll::start(ZQI, || MIDSESSION);
        desk.fake.set_now(MIDSESSION / 1_000);
        let mut chart = Chart::blank(1, ZQI, DataSource::Ibkr);
        let (answer, inbox) = mpsc::channel();
        chart.inbox = Some(inbox);
        chart.last_fetch = Instant::now() - Duration::from_secs(1);
        answer
            .send(Err(ProviderError::interrupted(DataSource::Ibkr)))
            .unwrap();
        chart.receive_fetch(tf);
        assert_eq!(chart.error.as_ref().unwrap().kind, ErrorKind::Interrupted);
        assert!(chart.candles.is_empty());
        if manual {
            chart.retry_asked();
            chart.reload = Some(Reload::Manual(Instant::now()));
        } else {
            chart.observe_ibkr(
                service::ibkr::ChartLink {
                    restored: Some(Instant::now()),
                    ..Default::default()
                },
                crate::clock::now_ms(),
            );
        }
        let read = |chart: &mut Chart| {
            assert!(chart.refresh_due());
            chart.fetch(tf, &ctx);
            wait_until("continuous history after an interruption", || {
                chart.receive_fetch(tf);
                chart.inbox.is_none()
            });
            assert!(chart.error.is_none(), "{:?}", chart.error);
        };

        read(&mut chart);
        assert_eq!(desk.fake.requests_of("historical").len(), 1);
        assert_eq!(chart.candles.len(), 150, "manual={manual}");
        assert_eq!(chart.partial, Some(Opening::Newest));
        let shown = chart.candles.clone();
        read(&mut chart);
        assert_eq!(desk.fake.requests_of("historical").len(), 2);
        assert_eq!(chart.candles.len(), 500);
        assert!(chart.candles.ends_with(&shown));
        assert!(chart.partial.is_none());
    }
}

#[test]
fn hourly_history_shows_the_newest_bars_first_even_during_the_break_and_weekend() {
    use crate::service::work_queue::wait_until;

    // No other test may read this market: they find their program by its name.
    const ZQH: &str = "ZQH@CME.USD.CONTFUT.9200007";
    const CLOSE: i64 = MIDSESSION + 6 * 3_600_000 + 28 * 60_000 + 30_000;
    static CLOCK: AtomicI64 = AtomicI64::new(MIDSESSION);
    let tf = Timeframe::HOUR_1;
    let ctx = egui::Context::default();
    let receive = |chart: &mut Chart| {
        wait_until("hourly continuous history", || {
            chart.receive_fetch(tf);
            chart.inbox.is_none()
        });
    };

    // Wednesday's daily break, Saturday morning, and an ordinary trading hour.
    for at in [CLOSE + 15 * 60_000, MIDSESSION + 3 * 86_400_000, MIDSESSION] {
        CLOCK.store(at, Ordering::SeqCst);
        let desk = Roll::start(ZQH, || CLOCK.load(Ordering::SeqCst));
        desk.fake.set_now(at / 1_000);
        let mut chart = Chart::blank(1, ZQH, DataSource::Ibkr);
        chart.fetch(tf, &ctx);
        receive(&mut chart);
        assert!(chart.error.is_none(), "{at}: {:?}", chart.error);
        assert_eq!(chart.partial, Some(Opening::Newest), "{at}");
        assert_eq!(chart.candles.len(), 150);
        assert_eq!(desk.fake.requests_of("historical").len(), 1);
        let shown = chart.candles.clone();
        assert_eq!(shown, desk.whole(tf, 150));
        assert_eq!(shown.last().unwrap().close_time < at, at != MIDSESSION);
        assert!(chart.refresh_due(), "the older bars are due immediately");

        // A failure of the larger window must not take away the first screen.
        desk.fake.options().refuse_history = Some((162, "HMDS query returned no data"));
        chart.fetch(tf, &ctx);
        assert_eq!(chart.candles, shown);
        assert!(chart.awaited_for().is_none());
        receive(&mut chart);
        assert_eq!(desk.fake.requests_of("refused").len(), 1);
        assert!(chart.error.is_some());
        assert_eq!(chart.candles, shown);
        assert_eq!(chart.partial, Some(Opening::Newest));

        // A restored link bypasses the shared error without a wall-clock sleep.
        desk.fake.options().refuse_history = None;
        CLOCK.store(at + 16_000, Ordering::SeqCst);
        desk.fake.set_now(at / 1_000 + 16);
        chart.observe_ibkr(
            service::ibkr::ChartLink {
                restored: Some(Instant::now()),
                ..Default::default()
            },
            crate::clock::now_ms(),
        );
        assert!(chart.refresh_due());
        chart.fetch(tf, &ctx);
        receive(&mut chart);
        assert!(chart.error.is_none(), "{at}: {:?}", chart.error);
        assert!(chart.partial.is_none());
        assert_eq!(chart.candles.len(), 500);
        assert_eq!(chart.candles, desk.whole(tf, 500));

        // The next chart of the market finds the window: nothing is sent for either of its reads.
        let sent = desk.fake.requests_of("historical").len();
        let mut second = Chart::blank(2, ZQH, DataSource::Ibkr);
        for _ in 0..2 {
            second.fetch(tf, &ctx);
            receive(&mut second);
        }
        assert_eq!(second.candles, chart.candles);
        assert!(second.partial.is_none());
        assert_eq!(desk.fake.requests_of("historical").len(), sent);
    }
}
