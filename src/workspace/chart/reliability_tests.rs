//! Reliability regression and timing tests for slow futures and cached-vs-live honesty (2.0.x).
//! Covers warm starts, cold starts, closed sessions, reconnects, late history, shelved wake,
//! and stale cached fallbacks using synthetic/loopback fake TWS (zero live network calls).

use super::*;
use crate::service::chart_fixture::Roll;
use crate::service::ibkr::{ChartLink, LiveFeed, LivePrice};
use crate::workspace::test_support::{candle, empty_workspace};
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::VenueSymbol;
use std::sync::atomic::{AtomicI64, Ordering};

/// Wednesday 2026-12-16 10:31:30 New York (Globex open).
const MIDSESSION: i64 = 1_797_435_090_000;

fn forming_bar(timeframe: Timeframe, now_ms: i64, close: f64) -> Kline {
    let open = local_charts_market_core::market::bucket::Grid::Globex
        .bucket_start_ms(timeframe, now_ms);
    Kline {
        open_time: open,
        close_time: open + timeframe.nominal_ms() - 1,
        open: close - 1.0,
        high: close + 1.0,
        low: close - 2.0,
        close,
        volume: 100.0,
    }
}

#[test]
fn shelved_chart_waking_from_disk_never_presents_cached_bars_as_live() {
    const ES: &str = "ES@CME.USD.CONTFUT.711280073";
    let tf = Timeframe::MINUTE_30;
    let mut workspace = empty_workspace(1);
    workspace.shared_timeframe = tf;
    let id = workspace.fresh_id();
    let mut chart = Chart::blank(id, ES, DataSource::Ibkr);
    chart.data_timeframe = Some(tf);
    workspace.charts.push(chart);

    let bar = forming_bar(tf, MIDSESSION, 6_050.0);
    let _disk = workspace.lay_chart_to_rest(id, vec![bar]);
    assert!(workspace.charts[0].is_asleep());

    // Wake the chart from disk (warm start from sleep) before any broker reply arrives.
    workspace.charts[0].wake(tf);
    let chart = &mut workspace.charts[0];
    assert!(
        !chart.candles.is_empty(),
        "woken chart should show cached bars immediately"
    );

    // Must NOT publish cached bars as ready to alert readers or Pine cache.
    let market = chart.venue_symbol();
    let mut reader = service::chart_series::Reader::new(&market, tf);
    let now = Instant::now();
    chart.publish_series(tf, now);
    if let Some(published) = reader.chart(now) {
        assert!(
            published.snapshot.bars.is_empty(),
            "shelved disk candles must never be published as live series"
        );
    }

    // Must NOT mark as live price observation or run a live bar countdown.
    assert!(
        chart.observation().is_none(),
        "shelved disk candles must never produce a live ChartObservation"
    );
    assert!(
        chart.bar_countdown(tf, false, MIDSESSION).is_none(),
        "shelved disk candles must never tick a live bar countdown"
    );

    // Must honestly mark the card stale while waiting for fresh provider bars.
    chart.mark_stale(MIDSESSION);
    assert!(
        chart.chart.shown_stale(),
        "shelved disk candles must be marked stale until fresh bars arrive"
    );

    // A live price tick arriving before fresh history must NOT stamp cached disk bars as live.
    chart.follow_gateway(
        ES,
        tf,
        LiveFeed {
            price: Some(LivePrice {
                price: 6_055.0,
                at_ms: MIDSESSION,
            }),
            delayed: false,
            taken: false,
        },
        MIDSESSION,
    );
    assert!(
        chart.provided_ms.is_none() && chart.last_data_ms.is_none(),
        "live tick over shelved disk candles must not forge a fresh arrival timestamp"
    );
}

#[test]
fn stale_cached_fallback_and_offline_gap_never_publish_as_live_or_count_down() {
    const ES: &str = "ES@CME.USD.CONTFUT.711280073";
    let tf = Timeframe::MINUTE_30;
    let mut chart = Chart::blank(1, ES, DataSource::Ibkr);
    let bar = forming_bar(tf, MIDSESSION, 6_050.0);

    // Simulate a failed refresh falling back to a 5-second-old cached continuous window.
    let provided = MIDSESSION - 5_000;
    chart.fetch_began_ms = MIDSESSION;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(Fetched {
        candles: vec![bar.clone()],
        bars: Vec::new(),
        series: Vec::new(),
        opening: None,
        borrowed: false,
        provided_ms: provided,
        stale: true,
    }))
    .unwrap();
    chart.inbox = Some(rx);
    chart.receive_fetch(tf);

    assert!(chart.series_gap_since_ms.is_some());
    assert!(
        chart.observation().is_none(),
        "stale cached fallback must never publish a live ChartObservation"
    );
    assert!(
        chart.bar_countdown(tf, false, MIDSESSION).is_none(),
        "stale cached fallback must never run a live bar countdown"
    );
    chart.mark_stale(MIDSESSION);
    assert!(
        chart.chart.shown_stale(),
        "stale cached fallback must immediately mark the chart stale"
    );

    // A live tick while a gap stands must not stamp provided_ms/last_data_ms as current.
    let before_provided = chart.provided_ms;
    chart.follow_gateway(
        ES,
        tf,
        LiveFeed {
            price: Some(LivePrice {
                price: 6_060.0,
                at_ms: MIDSESSION,
            }),
            delayed: false,
            taken: false,
        },
        MIDSESSION,
    );
    assert_eq!(
        chart.provided_ms, before_provided,
        "follow_gateway must not stamp a gapped chart as freshly provided"
    );

    // Now deliver a genuinely current answer: live countdown resumes.
    chart.fetch_began_ms = MIDSESSION + 1_000;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(Fetched {
        candles: vec![bar],
        bars: Vec::new(),
        series: Vec::new(),
        opening: None,
        borrowed: false,
        provided_ms: MIDSESSION + 1_000,
        stale: false,
    }))
    .unwrap();
    chart.inbox = Some(rx);
    chart.receive_fetch(tf);
    // Align arrival stamp with the simulated MIDSESSION test clock (receive_fetch stamps wall clock).
    chart.last_data_ms = Some(MIDSESSION + 1_000);
    chart.mark_stale(MIDSESSION + 1_000);
    assert!(chart.series_gap_since_ms.is_none());
    assert!(!chart.chart.shown_stale());
    assert!(chart.bar_countdown(tf, false, MIDSESSION + 1_000).is_some());

    // Going offline opens a gap and immediately suppresses the live countdown.
    chart.observe_ibkr(
        ChartLink {
            offline: true,
            ..Default::default()
        },
        MIDSESSION + 2_000,
    );
    assert!(chart.observation().is_none());
    assert!(chart.bar_countdown(tf, false, MIDSESSION + 2_000).is_none());

    // For a source whose chart bars publish live watchlist observations (e.g. Binance),
    // verify stale/gapped/kept bars NEVER publish, while current bars DO publish.
    let mut spot = Chart::blank(2, "BTCUSDT", DataSource::Binance);
    let open = local_charts_market_core::market::bucket::bucket_start_ms(tf, MIDSESSION);
    let mut spot_bar = candle(open, 90_000.0);
    spot_bar.close_time = open + tf.nominal_ms() - 1;
    spot.fetch_began_ms = MIDSESSION;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(Fetched {
        candles: vec![spot_bar.clone()],
        bars: Vec::new(),
        series: Vec::new(),
        opening: None,
        borrowed: false,
        provided_ms: MIDSESSION - 5_000,
        stale: true,
    }))
    .unwrap();
    spot.inbox = Some(rx);
    spot.receive_fetch(tf);
    assert!(
        spot.observation().is_none(),
        "stale cached bars must never publish a live ChartObservation"
    );
    spot.fetch_began_ms = MIDSESSION + 1_000;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(Fetched {
        candles: vec![spot_bar],
        bars: Vec::new(),
        series: Vec::new(),
        opening: None,
        borrowed: false,
        provided_ms: MIDSESSION + 1_000,
        stale: false,
    }))
    .unwrap();
    spot.inbox = Some(rx);
    spot.receive_fetch(tf);
    spot.mark_stale(MIDSESSION + 1_000);
    assert!(
        spot.observation().is_some(),
        "fresh current bars must publish a live ChartObservation"
    );
}

#[test]
fn cached_continuous_page_reports_provider_age_and_cannot_clear_a_newer_gap() {
    const ZQR: &str = "ZQR@CME.USD.CONTFUT.9200011";
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let desk = Roll::start(ZQR, || NOW.load(Ordering::SeqCst));
    desk.fake.set_now(MIDSESSION / 1_000);
    let market = VenueSymbol::new(DataSource::Ibkr, ZQR);
    let tf = Timeframe::MINUTE_5;

    let (first, served_first) =
        service::served::collect(|| service::fetch_candles(&CandleRequest::latest(&market, tf, 100)));
    assert!(first.is_ok());
    assert!(!served_first.stale);
    assert_eq!(served_first.age, Duration::ZERO);

    // 20s later: within FRESH (30s) window, served from continuous memory cache.
    NOW.store(MIDSESSION + 20_000, Ordering::SeqCst);
    desk.fake.set_now((MIDSESSION + 20_000) / 1_000);
    let (second, served_second) =
        service::served::collect(|| service::fetch_candles(&CandleRequest::latest(&market, tf, 100)));
    assert!(second.is_ok());
    assert!(!served_second.stale);
    assert!(
        served_second.age >= Duration::from_secs(20),
        "cached continuous page must report true provider age, got {:?}",
        served_second.age
    );

    // A cached answer whose provided_ms predates an open-session gap must not clear the gap.
    let mut chart = Chart::blank(1, ZQR, DataSource::Ibkr);
    chart.series_gap_since_ms = Some(MIDSESSION + 10_000);
    chart.fetch_began_ms = MIDSESSION + 20_000;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(Fetched {
        candles: vec![candle(MIDSESSION - 60_000, 6_000.0)],
        bars: Vec::new(),
        series: Vec::new(),
        opening: None,
        borrowed: false,
        provided_ms: MIDSESSION,
        stale: false,
    }))
    .unwrap();
    chart.inbox = Some(rx);
    chart.receive_fetch(tf);
    assert_eq!(
        chart.series_gap_since_ms,
        Some(MIDSESSION + 10_000),
        "cached answer predating the gap must never clear series_gap_since_ms"
    );
}

#[test]
fn slow_future_cold_start_records_first_visible_bar_and_current_full_history_separately() {
    use crate::service::work_queue::wait_until;
    use crate::workspace::chart::timing::FirstVisibleKind;

    const ZQC: &str = "ZQC@CME.USD.CONTFUT.9200012";
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let desk = Roll::start(ZQC, || NOW.load(Ordering::SeqCst));
    desk.fake.set_now(MIDSESSION / 1_000);
    desk.fake.options().history_latency = Duration::from_millis(80);

    let tf = Timeframe::HOUR_1;
    let ctx = egui::Context::default();
    let mut chart = Chart::blank(1, ZQC, DataSource::Ibkr);
    chart.fetch(tf, &ctx);

    // Cold start has no preview and no cached bars before the first wire reply arrives.
    assert!(chart.candles.is_empty());
    assert!(chart.timing.first_visible_bar().is_none());
    assert!(chart.timing.current_data().is_none());
    assert!(chart.observation().is_none());

    // First wire reply: fast 150-bar opening slice.
    wait_until("slow future cold first visible bars", || {
        chart.receive_fetch(tf);
        chart.inbox.is_none()
    });
    assert!(chart.error.is_none(), "{:?}", chart.error);
    assert_eq!(chart.partial, Some(Opening::Newest));
    assert_eq!(chart.candles.len(), 150);
    let first_visible = chart
        .timing
        .first_visible_bar()
        .expect("first visible bar recorded");
    let current = chart
        .timing
        .current_data()
        .expect("current opening slice recorded");
    assert_eq!(
        chart.timing.first_visible_kind(),
        Some(FirstVisibleKind::OpeningSlice)
    );
    assert!(
        chart.timing.full_history().is_none(),
        "full 500-bar history has not arrived yet"
    );

    // Late full 500-bar history arrives behind the opening slice.
    assert!(chart.refresh_due());
    chart.fetch(tf, &ctx);
    wait_until("slow future cold full history", || {
        chart.receive_fetch(tf);
        chart.inbox.is_none()
    });
    assert!(chart.error.is_none(), "{:?}", chart.error);
    assert!(chart.partial.is_none());
    assert_eq!(chart.candles.len(), 500);
    let full = chart
        .timing
        .full_history()
        .expect("full history timing recorded");
    assert!(full >= first_visible && full >= current);
    assert!(!chart.chart.shown_stale());
    eprintln!(
        "SLOW_FUTURE cold_start | first_visible={:.1}ms ({:?}) | current={:.1}ms | full_history={:.1}ms | wire_reqs={}",
        first_visible.as_secs_f64() * 1_000.0,
        chart.timing.first_visible_kind(),
        current.as_secs_f64() * 1_000.0,
        full.as_secs_f64() * 1_000.0,
        desk.fake.requests_of("historical").len(),
    );
}

#[test]
fn slow_future_warm_start_separates_cached_preview_from_current_data_without_presenting_as_live() {
    use crate::service::ibkr::preview::Preview;
    use crate::service::work_queue::wait_until;
    use crate::workspace::chart::timing::FirstVisibleKind;

    const ZQW: &str = "ZQW@CME.USD.CONTFUT.9200013";
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let desk = Roll::start(ZQW, || NOW.load(Ordering::SeqCst));
    desk.fake.set_now(MIDSESSION / 1_000);
    desk.fake.options().history_latency = Duration::from_millis(120);

    let tf = Timeframe::HOUR_1;
    let ctx = egui::Context::default();
    let mut chart = Chart::blank(1, ZQW, DataSource::Ibkr);
    chart.show_session_of(tf);
    let (preview, complete_preview) = Preview::pending_sample(&chart.venue_symbol(), tf);
    chart.chart.opening_preview = Some(preview);

    // Start slow fetch while passive preview finishes immediately from disk.
    chart.fetch(tf, &ctx);
    assert!(complete_preview());
    chart.receive_fetch(tf);

    // First visible bar is recorded from the passive preview, while current_data is STILL None!
    let first_visible = chart
        .timing
        .first_visible_bar()
        .expect("preview records first visible bar");
    assert_eq!(
        chart.timing.first_visible_kind(),
        Some(FirstVisibleKind::Preview)
    );
    assert!(
        chart.timing.current_data().is_none(),
        "passive preview must never count as current data"
    );
    assert!(chart.candles.is_empty());
    assert!(chart.observation().is_none());
    assert!(chart.bar_countdown(tf, false, MIDSESSION).is_none());

    // Wait for current provider bars to arrive from the slow fake TWS.
    wait_until("slow future warm start current data", || {
        chart.receive_fetch(tf);
        chart.inbox.is_none()
    });
    assert!(chart.error.is_none(), "{:?}", chart.error);
    assert!(chart.chart.opening_preview.is_none());
    let current = chart
        .timing
        .current_data()
        .expect("current data arrived after preview");
    assert!(
        current >= first_visible,
        "current data ({current:?}) must be recorded separately after preview ({first_visible:?})"
    );
    assert!(
        current >= Duration::from_millis(80),
        "slow provider latency must be reflected in current_data, got {current:?}"
    );
    eprintln!(
        "SLOW_FUTURE warm_start_preview | first_visible={:.1}ms ({:?}) | current={:.1}ms",
        first_visible.as_secs_f64() * 1_000.0,
        chart.timing.first_visible_kind(),
        current.as_secs_f64() * 1_000.0,
    );
}

#[test]
fn slow_future_closed_session_is_honest_about_age_and_never_counts_down_or_publishes_live() {
    use crate::service::work_queue::wait_until;

    // Globex daily break: Wednesday 2026-12-16 17:15 New York.
    const DAILY_BREAK: i64 = MIDSESSION + 6 * 3_600_000 + 43 * 60_000 + 30_000;
    const ZQS: &str = "ZQS@CME.USD.CONTFUT.9200014";
    static NOW: AtomicI64 = AtomicI64::new(DAILY_BREAK);
    let desk = Roll::start(ZQS, || NOW.load(Ordering::SeqCst));
    desk.fake.set_now(DAILY_BREAK / 1_000);
    desk.fake.options().history_latency = Duration::from_millis(60);

    let tf = Timeframe::MINUTE_5;
    let ctx = egui::Context::default();
    let mut chart = Chart::blank(1, ZQS, DataSource::Ibkr);
    chart.fetch(tf, &ctx);
    wait_until("closed session initial fetch", || {
        chart.receive_fetch(tf);
        chart.inbox.is_none()
    });
    assert!(chart.error.is_none(), "{:?}", chart.error);
    assert!(!chart.candles.is_empty());

    // During a closed session, the chart must NEVER show a ticking live countdown
    // or publish a live present observation to the watchlist.
    assert!(
        chart.bar_countdown(tf, false, DAILY_BREAK).is_none(),
        "closed session must never run a live bar countdown"
    );
    let present = chart
        .observation()
        .filter(|obs| obs.is_present((&chart.symbol, chart.source), DAILY_BREAK));
    assert!(
        present.is_none(),
        "closed session price must never be presented as live"
    );

    // 5 minutes later (still in daily break): a warm read hits the complete shut-session cache.
    NOW.store(DAILY_BREAK + 5 * 60_000, Ordering::SeqCst);
    desk.fake.set_now((DAILY_BREAK + 5 * 60_000) / 1_000);
    let (_, served) = service::served::collect(|| {
        service::fetch_candles(&CandleRequest::latest(&chart.venue_symbol(), tf, 500))
    });
    assert!(!served.stale);
    assert!(
        served.age >= Duration::from_secs(300),
        "closed session cached window must report true age, got {:?}",
        served.age
    );
    eprintln!(
        "SLOW_FUTURE closed_session | first_visible={:.1}ms | current={:.1}ms | cached_age={:.0}s | countdown=None | live_obs=None",
        chart
            .timing
            .first_visible_bar()
            .unwrap()
            .as_secs_f64()
            * 1_000.0,
        chart.timing.current_data().unwrap().as_secs_f64() * 1_000.0,
        served.age.as_secs_f64(),
    );
}

#[test]
fn slow_future_reconnect_and_late_history_never_claim_live_until_post_reconnect_answer() {
    use crate::service::work_queue::wait_until;

    const ZQN: &str = "ZQN@CME.USD.CONTFUT.9200015";
    static NOW: AtomicI64 = AtomicI64::new(MIDSESSION);
    let desk = Roll::start(ZQN, || NOW.load(Ordering::SeqCst));
    desk.fake.set_now(MIDSESSION / 1_000);
    desk.fake.options().history_latency = Duration::from_millis(90);

    let tf = Timeframe::MINUTE_5;
    let ctx = egui::Context::default();
    let mut chart = Chart::blank(1, ZQN, DataSource::Ibkr);
    chart.fetch(tf, &ctx);
    wait_until("initial live bars before disconnect", || {
        chart.receive_fetch(tf);
        chart.inbox.is_none()
    });
    assert!(chart.error.is_none());
    assert!(!chart.candles.is_empty());

    // Simulate connection drop and reconnect with a slow post-reconnect history response.
    let drop_ms = MIDSESSION + 20_000;
    NOW.store(drop_ms, Ordering::SeqCst);
    desk.fake.set_now(drop_ms / 1_000);
    chart.observe_ibkr(
        ChartLink {
            offline: true,
            ..Default::default()
        },
        drop_ms,
    );
    assert!(chart.series_gap_since_ms.is_some());
    assert!(chart.observation().is_none());
    assert!(chart.bar_countdown(tf, false, drop_ms).is_none());

    // Link restores; chart restarts load timing and requests fresh post-reconnect data.
    let restore_ms = MIDSESSION + 25_000;
    NOW.store(restore_ms, Ordering::SeqCst);
    desk.fake.set_now(restore_ms / 1_000);
    desk.fake.disconnect_all();
    chart.last_fetch = Instant::now() - Duration::from_secs(1);
    chart.observe_ibkr(
        ChartLink {
            offline: false,
            restored: Some(Instant::now()),
            up: Some(Instant::now()),
        },
        restore_ms,
    );
    assert!(chart.timing.current_data().is_none());
    assert!(chart.provided_ms.is_none());
    assert!(chart.observation().is_none());
    assert!(chart.bar_countdown(tf, false, restore_ms).is_none());

    // A late older-timeframe page arriving during reconnect must be dropped silently.
    let (old_tx, old_rx) = mpsc::channel();
    old_tx
        .send(Ok(vec![candle(MIDSESSION - 3_600_000, 1.0)]))
        .unwrap();
    chart.older_inbox = Some(OlderRequest {
        receiver: old_rx,
        source: DataSource::Ibkr,
        symbol: ZQN.into(),
        session: chart.shown_session,
        timeframe: Timeframe::HOUR_1,
    });
    let count_before = chart.candles.len();
    chart.receive_older(tf);
    assert_eq!(chart.candles.len(), count_before);

    // Fetch fresh post-reconnect history and verify current_data timing & gap closure.
    assert!(chart.refresh_due());
    chart.fetch(tf, &ctx);
    wait_until("post-reconnect slow future history", || {
        chart.receive_fetch(tf);
        chart.inbox.is_none()
    });
    assert!(chart.error.is_none(), "{:?}", chart.error);
    assert!(chart.series_gap_since_ms.is_none());
    let reconnect_current = chart
        .timing
        .current_data()
        .expect("post-reconnect current data recorded");
    assert!(reconnect_current >= Duration::from_millis(60));
    eprintln!(
        "SLOW_FUTURE reconnect | current_after_restore={:.1}ms | gap_cleared=true",
        reconnect_current.as_secs_f64() * 1_000.0,
    );
}

#[test]
fn countdown_and_observation_resume_immediately_while_ui_marks_calm_down() {
    const ES: &str = "ES@CME.USD.CONTFUT.711280073";
    let tf = Timeframe::MINUTE_30;
    let bar = forming_bar(tf, MIDSESSION, 6_050.0);

    // 1. Live IBKR chart: `feed.taken` clears after 100ms. UI mark stays shown during calm-down,
    //    but countdown and observation (when `said_open`) must resume immediately.
    let mut chart = Chart::blank(1, ES, DataSource::Ibkr);
    chart.candles = vec![bar.clone()].into();
    chart.data_timeframe = Some(tf);
    chart.last_data_ms = Some(MIDSESSION);
    chart.provided_ms = Some(MIDSESSION);
    chart.said_open = true;

    let t0 = Instant::now();
    chart.show_feed_marks(ES, false, true, t0);
    assert!(chart.chart.shows_taken());
    assert!(chart.feed_taken());
    assert!(chart.bar_countdown(tf, false, MIDSESSION).is_none());
    assert!(chart.observation().is_none());

    // Competing session ends 100ms later: UI mark stays on for calm-down, real state is clear.
    let t1 = t0 + Duration::from_millis(100);
    chart.show_feed_marks(ES, false, false, t1);
    assert!(
        chart.chart.shows_taken(),
        "UI mark remains shown during calm-down"
    );
    assert!(
        !chart.feed_taken(),
        "real feed_taken state clears immediately"
    );
    assert!(
        chart.bar_countdown(tf, false, MIDSESSION).is_some(),
        "countdown must resume immediately when feed.taken clears"
    );
    assert!(
        chart.observation().is_some(),
        "observation must resume immediately when feed.taken clears"
    );

    // 2. Post-disconnect recovery: `marks.stale` turns on after >=2s outage, then fresh bars
    //    clear `series_gap_since_ms` and `stale_answer`. While `marks.stale` is still calming
    //    down (`shown_stale() == true`), `observation()` must resume immediately.
    chart.series_gap_since_ms = Some(MIDSESSION - 5_000);
    let t2 = t1 + Duration::from_secs(1);
    assert!(!chart.shows_gap(t2));
    let t3 = t2 + Duration::from_secs(3);
    assert!(chart.shows_gap(t3), "UI stale mark engaged after outage");
    chart.chart.set_stale(true);
    assert!(chart.observation().is_none());

    // Fresh bars arrive and close the gap.
    chart.series_gap_since_ms = None;
    chart.stale_answer = false;
    chart.own_series_stale = false;
    let t4 = t3 + Duration::from_millis(100);
    assert!(
        chart.shows_gap(t4),
        "UI stale mark remains shown during calm-down"
    );
    chart.chart.set_stale(true);
    assert!(
        chart.observation().is_some(),
        "observation must not be held back by UI stale-mark calm-down"
    );
}


