//! End-to-end offline tests for continuous futures (as-traded vs. back-adjusted) and
//! futures daily close basis (settlement vs. last trade), covering rollover math against
//! dated contracts, indicator/Pine continuity, cache isolation, persistence, undo/redo,
//! and offscreen UI rendering.

use super::*;
use crate::model::{IndicatorCache, IndicatorConfig};
use crate::service::fake_tws::{FakeFutureDay, FakeFutureLeg, FakeTws};
use crate::workspace::test_support::empty_workspace;
use local_charts_market::ports::fakes::{FixedClock, Rig};
use local_charts_market::venue::candles::{CandleRequest, CandleSource};
use local_charts_market::venues::Venues;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::futures::{
    CloseBasis, ContinuousAdjustment, ContractLeg, RollRule, stitch_continuous,
};
use local_charts_market_core::market::session::forex;
use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe, VenueSymbol};
use std::collections::HashMap;
use std::sync::Arc;

const MES_CONT: &str = "MES@CME.USD.CONTFUT.9100003";
const MES_FRONT: &str = "MESH7@CME.USD.FUT.9100003";

/// Builds three synthetic quarterly dated contracts (`MESU6`, `MESZ6`, `MESH7`) with:
/// - Steady +2.0/day underlying trend so indicator continuity is mathematically exact
/// - Roll 1 (`MESU6` → `MESZ6`): +30.0 contango gap on volume crossover
/// - Roll 2 (`MESZ6` → `MESH7`): -12.0 backwardation gap on volume crossover
/// - Distinct official settlement closes (`last_close - 3.5` on every trading day)
fn synthetic_mes_legs() -> (Vec<FakeFutureLeg>, i64) {
    // 2026-11-16 (Monday) through 2026-12-23 (Wednesday), weekdays only (28 trading days).
    let start = days_from_civil(2026, 11, 16);
    let trading_days: Vec<i64> = (0..38)
        .map(|offset| start + offset)
        .filter(|&day| forex::is_trading_day(day))
        .collect();
    assert!(trading_days.len() >= 25);

    // Underlying fair price on index i: 6000.0 + 2.0 * i
    // Leg 1 (MESU6): offset -18.0 (Roll 1 gap = +30.0 -> Leg 2 offset +12.0; Roll 2 gap = -12.0 -> Leg 3 offset 0.0)
    // Cumulative shifts: Leg 3 = 0.0, Leg 2 = -12.0, Leg 1 = +18.0.
    // Under back-adjustment, EVERY trading day i has exact close = 6000.0 + 2.0 * i (LastTrade)
    // or 5996.5 + 2.0 * i (Settlement).
    let make_day = |day: i64, idx: usize, offset: f64, volume: i64| {
        let last_close = 6000.0 + 2.0 * idx as f64 + offset;
        let settlement_close = last_close - 3.5;
        let open = last_close - 1.0;
        let high = last_close + 2.0;
        let low = settlement_close - 1.0;
        FakeFutureDay {
            day,
            open,
            high,
            low,
            last_close,
            settlement_close,
            volume,
        }
    };

    // Roll 1 crossover at idx = 7 (2026-11-25): MESZ6 volume 4200 > MESU6 volume 1500 -> roll at idx = 8.
    // Roll 2 crossover at idx = 16 (2026-12-08): MESH7 volume 5100 > MESZ6 volume 1800 -> roll at idx = 17.
    let leg1_days: Vec<FakeFutureDay> = (0..=9)
        .map(|i| {
            let vol = if i < 7 {
                5000
            } else if i == 7 {
                1500
            } else {
                300
            };
            make_day(trading_days[i], i, -18.0, vol)
        })
        .collect();
    let leg2_days: Vec<FakeFutureDay> = (5..=18)
        .map(|i| {
            let vol = if i < 7 {
                900
            } else if i < 16 {
                4200
            } else if i == 16 {
                1800
            } else {
                400
            };
            make_day(trading_days[i], i, 12.0, vol)
        })
        .collect();
    let leg3_days: Vec<FakeFutureDay> = (14..trading_days.len())
        .map(|i| {
            let vol = if i < 16 { 1100 } else { 5100 };
            make_day(trading_days[i], i, 0.0, vol)
        })
        .collect();

    let legs = vec![
        FakeFutureLeg {
            root: "MES".into(),
            local_symbol: "MESU6".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9100001,
            month: "202611".into(),
            expiry: "20261130".into(),
            days: leg1_days,
        },
        FakeFutureLeg {
            root: "MES".into(),
            local_symbol: "MESZ6".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9100002,
            month: "202612".into(),
            expiry: "20261211".into(),
            days: leg2_days,
        },
        FakeFutureLeg {
            root: "MES".into(),
            local_symbol: "MESH7".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9100003,
            month: "202703".into(),
            expiry: "20270319".into(),
            days: leg3_days,
        },
    ];
    let last_day = *trading_days.last().unwrap();
    let now_ms = (last_day + 1) * 86_400_000;
    (legs, now_ms)
}

#[test]
fn fake_tws_as_traded_vs_back_adjusted_and_settlement_vs_last_trade_match_dated_contracts_and_indicators()
{
    let (legs, now_ms) = synthetic_mes_legs();
    let fake = FakeTws::start("127.0.0.1:0").expect("loopback FakeTws");
    fake.set_now(now_ms / 1_000);
    fake.options().futures_legs.insert("MES".into(), legs.clone());

    static TEST_NOW_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    TEST_NOW_MS.store(now_ms, std::sync::atomic::Ordering::SeqCst);
    let gateway = crate::service::TwsGateway::at_test_clock(fake.port(), || {
        TEST_NOW_MS.load(std::sync::atomic::Ordering::SeqCst)
    });
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(now_ms));
    context.gateway = gateway;
    let venues = Venues::new(&context);

    let fetch = |symbol: &str, adj: ContinuousAdjustment, basis: CloseBasis, tf: Timeframe| {
        let market = VenueSymbol::new(DataSource::Ibkr, symbol)
            .with_continuous_adjustment(adj)
            .with_close_basis(basis);
        venues
            .ibkr
            .fetch_candles(&CandleRequest::latest(&market, tf, 30))
            .expect("fetch futures candles")
    };

    // Fetch all four continuous combinations + both dated front-contract close bases.
    let raw_last = fetch(MES_CONT, ContinuousAdjustment::AsTraded, CloseBasis::LastTrade, Timeframe::DAY_1);
    let adj_last = fetch(MES_CONT, ContinuousAdjustment::BackAdjusted, CloseBasis::LastTrade, Timeframe::DAY_1);
    let raw_settle = fetch(MES_CONT, ContinuousAdjustment::AsTraded, CloseBasis::Settlement, Timeframe::DAY_1);
    let adj_settle = fetch(MES_CONT, ContinuousAdjustment::BackAdjusted, CloseBasis::Settlement, Timeframe::DAY_1);
    let dated_last = fetch(MES_FRONT, ContinuousAdjustment::AsTraded, CloseBasis::LastTrade, Timeframe::DAY_1);
    let dated_settle = fetch(MES_FRONT, ContinuousAdjustment::AsTraded, CloseBasis::Settlement, Timeframe::DAY_1);

    // 1. Exact count and timestamps across all four continuous series.
    let n = raw_last.len();
    assert!(n >= 15);
    assert_eq!(adj_last.len(), n);
    assert_eq!(raw_settle.len(), n);
    assert_eq!(adj_settle.len(), n);
    for i in 0..n {
        assert_eq!(raw_last[i].open_time, adj_last[i].open_time);
        assert_eq!(raw_last[i].open_time, raw_settle[i].open_time);
        assert_eq!(raw_last[i].open_time, adj_settle[i].open_time);
        // Volume is strictly preserved across as-traded/back-adjusted AND last/settlement.
        assert_eq!(raw_last[i].volume, adj_last[i].volume);
        assert_eq!(raw_last[i].volume, raw_settle[i].volume);
        assert_eq!(raw_last[i].volume, adj_settle[i].volume);
        // OHLC invariants hold on every bar of every series.
        for b in [&raw_last[i], &adj_last[i], &raw_settle[i], &adj_settle[i]] {
            assert!(b.high >= b.open.max(b.close), "{b:?}");
            assert!(b.low <= b.open.min(b.close), "{b:?}");
        }
    }

    // 2. Rollover boundaries match the dated contracts exactly:
    //    - Roll 1 (idx 7 -> 8): as-traded jumps +32.0 (+30 roll + 2 trend); back-adjusted moves +2.0!
    //    - Roll 2 (idx 16 -> 17): as-traded jumps -10.0 (-12 roll + 2 trend); back-adjusted moves +2.0!
    assert!((raw_last[8].close - raw_last[7].close - 32.0).abs() < 1e-9);
    assert!((raw_last[17].close - raw_last[16].close - (-10.0)).abs() < 1e-9);
    for i in 0..n {
        let expected_last = 6000.0 + 2.0 * i as f64;
        let expected_settle = expected_last - 3.5;
        assert!(
            (adj_last[i].close - expected_last).abs() < 1e-9,
            "bar {i} back-adjusted last trade: got {}, expected {expected_last}",
            adj_last[i].close
        );
        assert!(
            (adj_settle[i].close - expected_settle).abs() < 1e-9,
            "bar {i} back-adjusted settlement: got {}, expected {expected_settle}",
            adj_settle[i].close
        );
        assert!(
            (raw_last[i].close - raw_settle[i].close - 3.5).abs() < 1e-9,
            "bar {i} settlement vs last-trade spread"
        );
    }

    // 3. Front-contract segment (idx >= 17) is unshifted and matches dated front contract MESH7!
    let front_offset = dated_last.len() - (n - 17);
    for j in 0..(n - 17) {
        assert_eq!(adj_last[17 + j], dated_last[front_offset + j]);
        assert_eq!(adj_settle[17 + j], dated_settle[front_offset + j]);
        assert_eq!(raw_last[17 + j], dated_last[front_offset + j]);
        assert_eq!(raw_settle[17 + j], dated_settle[front_offset + j]);
    }

    // 4. Weekly bars folded from daily bars also follow Settlement vs Last trade!
    let weekly_last = fetch(MES_CONT, ContinuousAdjustment::BackAdjusted, CloseBasis::LastTrade, Timeframe::WEEK_1);
    let weekly_settle = fetch(MES_CONT, ContinuousAdjustment::BackAdjusted, CloseBasis::Settlement, Timeframe::WEEK_1);
    assert!(!weekly_last.is_empty());
    assert_eq!(weekly_last.len(), weekly_settle.len());
    for (wl, ws) in weekly_last.iter().zip(&weekly_settle) {
        assert!(
            (wl.close - ws.close - 3.5).abs() < 1e-9,
            "weekly folded bars must reflect settlement vs last-trade close"
        );
    }

    // 5. Pine indicators (SMA, EMA, RSI, TR) AND built-in IndicatorCache EMA/Bollinger
    //    follow BOTH back-adjustment and settlement close basis cleanly!
    let pine_source = r#"//@version=6
indicator("Futures Parity", overlay=false)
plot(ta.sma(close, 5), "SMA")
plot(ta.ema(close, 5), "EMA")
plot(ta.rsi(close, 5), "RSI")
plot(ta.tr(true), "TR")
"#;
    let run_pine = |bars: &[Kline], adj: ContinuousAdjustment, basis: CloseBasis| {
        let mut sym = ChartCard::pine_symbol_info(MES_CONT, DataSource::Ibkr);
        sym.ticker_id = crate::model::chart::session_choice::encode_all(
            &sym.ticker_id,
            local_charts_market_core::market::session::SessionMode::Regular,
            adj,
            basis,
        );
        let (out, err) = crate::host::pine::run_script_checked(pine_source, bars, &sym, &HashMap::new());
        assert!(err.is_none(), "pine error: {err:?}");
        out
    };

    let out_raw_last = run_pine(&raw_last, ContinuousAdjustment::AsTraded, CloseBasis::LastTrade);
    let out_adj_last = run_pine(&adj_last, ContinuousAdjustment::BackAdjusted, CloseBasis::LastTrade);
    let out_adj_settle = run_pine(&adj_settle, ContinuousAdjustment::BackAdjusted, CloseBasis::Settlement);

    let plot_val = |out: &local_charts_pine::compiler::program::VisualOutput, plot_idx: usize, bar_idx: usize| {
        out.plots[plot_idx].values.at(bar_idx).expect("plot value")
    };

    // On the roll bar (idx 8), back-adjusted TR has ZERO roll jump (exact bar H-L = 6.5),
    // while as-traded TR spikes > 30 due to the +30 contango roll gap!
    let tr_raw_roll = plot_val(&out_raw_last, 3, 8);
    let tr_adj_roll = plot_val(&out_adj_last, 3, 8);
    assert!(tr_raw_roll > 30.0, "as-traded TR should see roll jump: {tr_raw_roll}");
    assert!(
        (tr_adj_roll - (adj_last[8].high - adj_last[8].low)).abs() < 1e-9,
        "back-adjusted TR must have zero roll spike: {tr_adj_roll}"
    );

    // Back-adjusted SMA(5) on strictly linear +2.0/day bars equals `close - 4.0`,
    // and Settlement SMA(5) & EMA(5) shift by exactly -3.5 with ZERO lag/stale bleed!
    let last_idx = n - 1;
    let sma_last = plot_val(&out_adj_last, 0, last_idx);
    let sma_settle = plot_val(&out_adj_settle, 0, last_idx);
    let ema_last = plot_val(&out_adj_last, 1, last_idx);
    let ema_settle = plot_val(&out_adj_settle, 1, last_idx);
    let rsi_adj = plot_val(&out_adj_last, 2, last_idx);
    let rsi_raw = plot_val(&out_raw_last, 2, last_idx);

    assert!((sma_last - sma_settle - 3.5).abs() < 1e-9, "SMA follows close basis");
    assert!((ema_last - ema_settle - 3.5).abs() < 1e-9, "EMA follows close basis");
    // Strictly rising back-adjusted series has RSI = 100.0; as-traded drops below 100 due to -12 backwardation roll!
    assert!((rsi_adj - 100.0).abs() < 1e-6, "back-adjusted RSI continuous: {rsi_adj}");
    assert!(rsi_raw < 95.0, "as-traded RSI distorted by backwardation roll: {rsi_raw}");

    // Built-in IndicatorCache recomputes cleanly across BOTH raw -> back-adjusted
    // (where the newest 11 bars are identical!) AND last-trade -> settlement switches.
    let mut cache = IndicatorCache::default();
    let cfg = IndicatorConfig {
        show_ema: true,
        show_bollinger: true,
        ..Default::default()
    };
    let s_raw = cache.series(&raw_last, &cfg, || {
        Arc::new(local_charts_pine::runtime::bars::BarSnapshot::new(Arc::new(
            raw_last.clone(),
        )))
    });
    let s_last = cache.series(&adj_last, &cfg, || {
        Arc::new(local_charts_pine::runtime::bars::BarSnapshot::new(Arc::new(
            adj_last.clone(),
        )))
    });
    assert!(
        (s_raw.ema.last().unwrap().unwrap() - s_last.ema.last().unwrap().unwrap()).abs() > 0.5,
        "built-in EMA cache must recompute on as-traded -> back-adjusted switch even when front bars match"
    );
    let s_settle = cache.series(&adj_settle, &cfg, || {
        Arc::new(local_charts_pine::runtime::bars::BarSnapshot::new(Arc::new(
            adj_settle.clone(),
        )))
    });
    let ema_diff = s_last.ema.last().unwrap().unwrap() - s_settle.ema.last().unwrap().unwrap();
    assert!(
        (ema_diff - 3.5).abs() < 1e-9,
        "built-in EMA cache must recompute on close basis switch: diff={ema_diff}"
    );
    let bb_diff = s_last.bollinger.as_ref().unwrap().middle.last().unwrap().unwrap()
        - s_settle.bollinger.as_ref().unwrap().middle.last().unwrap().unwrap();
    assert!(
        (bb_diff - 3.5).abs() < 1e-9,
        "built-in Bollinger middle must recompute on close basis switch: diff={bb_diff}"
    );
}

#[test]
fn futures_adjustment_and_close_basis_persist_undo_and_stay_dormant_where_unsupported() {
    let ctx = egui::Context::default();
    let mut workspace = empty_workspace(1);
    let cont_id = workspace
        .add_chart_for(&InstrumentId::new(DataSource::Ibkr, MES_CONT), &ctx)
        .chart_id;
    let dated_id = workspace
        .add_chart_for(&InstrumentId::new(DataSource::Ibkr, MES_FRONT), &ctx)
        .chart_id;
    let stock_id = workspace
        .add_chart_for(&InstrumentId::new(DataSource::Ibkr, "AAPL"), &ctx)
        .chart_id;
    workspace.reload_for_timeframe(Timeframe::DAY_1, &ctx);

    // Eligibility checks:
    assert_eq!(
        workspace.charts[0].continuous_adjustment_offered(),
        Some(ContinuousAdjustment::AsTraded)
    );
    assert_eq!(
        workspace.charts[0].close_basis_offered(Timeframe::DAY_1),
        Some(CloseBasis::LastTrade)
    );
    assert_eq!(workspace.charts[1].continuous_adjustment_offered(), None);
    assert_eq!(
        workspace.charts[1].close_basis_offered(Timeframe::DAY_1),
        Some(CloseBasis::LastTrade)
    );
    assert_eq!(workspace.charts[2].continuous_adjustment_offered(), None);
    assert_eq!(workspace.charts[2].close_basis_offered(Timeframe::DAY_1), None);

    // Default JSON omits both fields so legacy layouts stay byte-identical.
    let default_json = serde_json::to_value(workspace.charts[0].persisted()).unwrap();
    assert!(default_json.get("continuous_adjustment").is_none());
    assert!(default_json.get("close_basis").is_none());

    // Switching updates VenueSymbol, layout fingerprint, and persists cleanly.
    let snap0 = workspace.layout_snapshot();
    assert!(workspace.set_continuous_adjustment(
        cont_id,
        ContinuousAdjustment::BackAdjusted,
        &ctx
    ));
    let snap1 = workspace.layout_snapshot();
    assert_ne!(snap0, snap1);
    assert_eq!(
        workspace.charts[0].venue_symbol().continuous_adjustment(),
        ContinuousAdjustment::BackAdjusted
    );
    assert!(workspace.set_close_basis(cont_id, CloseBasis::Settlement, &ctx));
    assert_eq!(
        workspace.charts[0].venue_symbol().close_basis(),
        CloseBasis::Settlement
    );
    assert!(workspace.set_close_basis(dated_id, CloseBasis::Settlement, &ctx));
    assert!(!workspace.set_continuous_adjustment(
        dated_id,
        ContinuousAdjustment::BackAdjusted,
        &ctx
    ));
    assert!(!workspace.set_close_basis(stock_id, CloseBasis::Settlement, &ctx));

    let saved = serde_json::to_value(workspace.charts[0].persisted()).unwrap();
    assert_eq!(saved["continuous_adjustment"], "back_adjusted");
    assert_eq!(saved["close_basis"], "settlement");
    let restored = Chart::from_session(serde_json::from_value(saved).unwrap(), Timeframe::DAY_1);
    assert_eq!(
        restored.continuous_adjustment,
        ContinuousAdjustment::BackAdjusted
    );
    assert_eq!(restored.close_basis, CloseBasis::Settlement);
    assert_eq!(
        restored.venue_symbol().continuous_adjustment(),
        ContinuousAdjustment::BackAdjusted
    );
    assert_eq!(restored.venue_symbol().close_basis(), CloseBasis::Settlement);

    // Switching to intraday makes Settlement dormant while preserving preference for 1D+.
    workspace.pick_timeframe(Timeframe::HOUR_1, &ctx);
    assert_eq!(workspace.charts[0].close_basis_offered(Timeframe::HOUR_1), None);
    assert_eq!(
        workspace.charts[0].venue_symbol().close_basis(),
        CloseBasis::LastTrade
    );
    assert_eq!(
        workspace.charts[0].venue_symbol().continuous_adjustment(),
        ContinuousAdjustment::BackAdjusted
    );
    workspace.pick_timeframe(Timeframe::DAY_1, &ctx);
    assert_eq!(
        workspace.charts[0].venue_symbol().close_basis(),
        CloseBasis::Settlement
    );

    // Undo reverts settlement -> last trade, then back-adjusted -> as-traded.
    workspace.undo(&ctx); // undo dated_id settlement
    assert_eq!(workspace.charts[1].close_basis, CloseBasis::LastTrade);
    workspace.undo(&ctx); // undo cont_id settlement
    assert_eq!(workspace.charts[0].close_basis, CloseBasis::LastTrade);
    assert_eq!(
        workspace.charts[0].venue_symbol().close_basis(),
        CloseBasis::LastTrade
    );
    workspace.undo(&ctx); // undo cont_id back-adjusted
    assert_eq!(
        workspace.charts[0].continuous_adjustment,
        ContinuousAdjustment::AsTraded
    );
    assert_eq!(
        workspace.charts[0].venue_symbol().continuous_adjustment(),
        ContinuousAdjustment::AsTraded
    );
}

#[test]
fn pine_request_security_and_ticker_helpers_preserve_futures_adjustment_and_close_basis() {
    use crate::store::scripts::registry::LibraryRegistry;
    use local_charts_pine::compiler;
    use local_charts_pine::runtime::session::Session;
    use local_charts_pine::runtime::support::{SecurityDataProvider, SecurityKey};
    use local_charts_pine::syntax::token::Limits;
    use std::sync::Mutex;

    let (legs, now_ms) = synthetic_mes_legs();
    let fake = FakeTws::start("127.0.0.1:0").expect("loopback FakeTws");
    fake.set_now(now_ms / 1_000);
    fake.options().futures_legs.insert("MES".into(), legs);

    static PINE_NOW_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    PINE_NOW_MS.store(now_ms, std::sync::atomic::Ordering::SeqCst);
    let gateway = crate::service::TwsGateway::at_test_clock(fake.port(), || {
        PINE_NOW_MS.load(std::sync::atomic::Ordering::SeqCst)
    });
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(now_ms));
    context.gateway = gateway;
    let venues = Arc::new(Venues::new(&context));

    struct RecordingProvider {
        venues: Arc<Venues>,
        asked: Arc<Mutex<Vec<(String, f64)>>>,
    }

    impl SecurityDataProvider for RecordingProvider {
        fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
            self.asked
                .lock()
                .unwrap()
                .push((key.symbol.clone(), key.interval));
            let (base, _session, adj, basis) =
                crate::model::chart::session_choice::split_all(&key.symbol);
            let sym = base.strip_prefix("IBKR:").unwrap_or(base);
            let tf = if key.interval >= 7.0 * 86_400.0 {
                Timeframe::WEEK_1
            } else {
                Timeframe::DAY_1
            };
            let market = VenueSymbol::new(DataSource::Ibkr, sym)
                .with_continuous_adjustment(adj)
                .with_close_basis(basis);
            self.venues
                .ibkr
                .fetch_candles(&CandleRequest::latest(&market, tf, 40))
                .ok()
        }
    }

    let script = r#"//@version=6
indicator("Futures Security Parity", overlay=false)
d_close = request.security(syminfo.tickerid, "D", close)
w_close = request.security(syminfo.tickerid, "W", close)
w_mod = request.security(ticker.modify(syminfo.tickerid, session.regular), "W", close)
w_inh = request.security(ticker.inherit(syminfo.tickerid, "IBKR:MES@CME.USD.CONTFUT.9100003"), "W", close)
front_inh = request.security(ticker.inherit(syminfo.tickerid, "IBKR:MESH7@CME.USD.FUT.9100003"), "D", close)
plot(d_close, "D")
plot(w_close, "W")
plot(w_mod, "W_MOD")
plot(w_inh, "W_INH")
plot(front_inh, "FRONT_INH")
"#;

    let run = |adj: ContinuousAdjustment, basis: CloseBasis| {
        let market = VenueSymbol::new(DataSource::Ibkr, MES_CONT)
            .with_continuous_adjustment(adj)
            .with_close_basis(basis);
        let bars = venues
            .ibkr
            .fetch_candles(&CandleRequest::latest(&market, Timeframe::DAY_1, 40))
            .expect("daily chart bars");
        let mut sym = ChartCard::pine_symbol_info(MES_CONT, DataSource::Ibkr);
        sym.ticker_id = crate::model::chart::session_choice::encode_all(
            &sym.ticker_id,
            local_charts_market_core::market::session::SessionMode::Regular,
            adj,
            basis,
        );
        let asked = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            venues: Arc::clone(&venues),
            asked: Arc::clone(&asked),
        };
        let program = compiler::compile(script, Limits::default(), &LibraryRegistry);
        assert!(program.is_valid(), "{:?}", program.diagnostics);
        let mut session = Session::new(
            program,
            HashMap::new(),
            Limits::default(),
            None,
            sym,
            Some(Box::new(provider)),
            None,
        );
        session.load_history(&bars, None, None).expect("pine run");
        let out = session.output();
        let calls = asked.lock().unwrap().clone();
        (bars, out, calls)
    };

    let (bars_last, out_last, _) = run(ContinuousAdjustment::BackAdjusted, CloseBasis::LastTrade);
    let (bars_settle, out_settle, calls_settle) =
        run(ContinuousAdjustment::BackAdjusted, CloseBasis::Settlement);
    let last_idx = bars_settle.len() - 1;

    // 1. Every security call on a BackAdjusted + Settlement chart (`D`, `W`, `ticker.modify`,
    //    `ticker.inherit` on both same-symbol and foreign front-contract symbol) MUST preserve
    //    `@back-adjusted+settlement` (never stripping to plain AsTraded + LastTrade!).
    assert!(!calls_settle.is_empty());
    for (sym, _) in &calls_settle {
        assert!(
            sym.ends_with("@back-adjusted+settlement"),
            "futures tags were stripped from request.security / ticker.* call: {sym}"
        );
    }
    assert!(
        calls_settle
            .iter()
            .any(|(sym, _)| sym == "IBKR:MESH7@CME.USD.FUT.9100003@back-adjusted+settlement"),
        "ticker.inherit should carry futures tags onto another symbol: {calls_settle:?}"
    );
    let d_settle = out_settle.plots[0].values.at(last_idx).unwrap();
    assert!((d_settle - bars_settle[last_idx].close).abs() < 1e-9);
    assert!((bars_last[last_idx].close - d_settle - 3.5).abs() < 1e-9);

    let w_last = out_last.plots[1].values.at(last_idx).unwrap();
    let w_settle = out_settle.plots[1].values.at(last_idx).unwrap();
    let w_mod = out_settle.plots[2].values.at(last_idx).unwrap();
    let w_inh = out_settle.plots[3].values.at(last_idx).unwrap();
    let front_last = out_last.plots[4].values.at(last_idx).unwrap();
    let front_settle = out_settle.plots[4].values.at(last_idx).unwrap();
    assert!((w_last - w_settle - 3.5).abs() < 1e-9);
    assert!((w_settle - w_mod).abs() < 1e-9);
    assert!((w_settle - w_inh).abs() < 1e-9);
    assert!((front_last - front_settle - 3.5).abs() < 1e-9);
}

#[test]
fn quarterly_spaced_short_and_long_lookbacks_never_stitch_disjoint_islands() {
    // Realistic quarterly spacing (~90 calendar days apart):
    // MESM6 exp 2026-06-19, MESU6 exp 2026-09-18, MESZ6 exp 2026-12-18, MESH7 exp 2027-03-19.
    let start = days_from_civil(2026, 5, 1);
    let end = days_from_civil(2026, 12, 23);
    let all_days: Vec<i64> = (start..=end)
        .filter(|&d| forex::is_trading_day(d))
        .collect();

    let exp_m6 = days_from_civil(2026, 6, 19);
    let exp_u6 = days_from_civil(2026, 9, 18);
    let exp_z6 = days_from_civil(2026, 12, 18);
    let roll_m6_u6 = days_from_civil(2026, 6, 15);
    let roll_u6_z6 = days_from_civil(2026, 9, 14);
    let roll_z6_h7 = days_from_civil(2026, 12, 14);

    // Underlying fair price = 5000.0 + 1.0 * day_idx.
    // Offsets: M6 = -50.0, U6 = -25.0 (+25 gap), Z6 = -40.0 (-15 gap), H7 = 0.0 (+40 gap).
    let build_leg = |first_day: i64, last_day: i64, offset: f64, peak_start: i64, peak_end: i64| {
        all_days
            .iter()
            .enumerate()
            .filter(|&(_, &day)| day >= first_day && day <= last_day)
            .map(|(idx, &day)| {
                let last_close = 5000.0 + idx as f64 + offset;
                let vol = if day >= peak_start && day < peak_end {
                    5000
                } else {
                    1200
                };
                FakeFutureDay {
                    day,
                    open: last_close - 0.5,
                    high: last_close + 1.0,
                    low: last_close - 1.5,
                    last_close,
                    settlement_close: last_close - 2.0,
                    volume: vol,
                }
            })
            .collect()
    };

    let legs = vec![
        FakeFutureLeg {
            root: "NQ".into(),
            local_symbol: "NQM6".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9200001,
            month: "202606".into(),
            expiry: "20260619".into(),
            days: build_leg(start, exp_m6, -50.0, start, roll_m6_u6),
        },
        FakeFutureLeg {
            root: "NQ".into(),
            local_symbol: "NQU6".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9200002,
            month: "202609".into(),
            expiry: "20260918".into(),
            days: build_leg(exp_m6 - 20, exp_u6, -25.0, roll_m6_u6, roll_u6_z6),
        },
        FakeFutureLeg {
            root: "NQ".into(),
            local_symbol: "NQZ6".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9200003,
            month: "202612".into(),
            expiry: "20261218".into(),
            days: build_leg(exp_u6 - 20, exp_z6, -40.0, roll_u6_z6, roll_z6_h7),
        },
        FakeFutureLeg {
            root: "NQ".into(),
            local_symbol: "NQH7".into(),
            exchange: "CME".into(),
            currency: "USD".into(),
            con_id: 9200004,
            month: "202703".into(),
            expiry: "20270319".into(),
            days: build_leg(exp_z6 - 20, end, 0.0, roll_z6_h7, end + 1),
        },
    ];

    let now_ms = (end + 1) * 86_400_000;
    let fake = FakeTws::start("127.0.0.1:0").expect("loopback FakeTws");
    fake.set_now(now_ms / 1_000);
    fake.options().futures_legs.insert("NQ".into(), legs);

    static Q_NOW_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    Q_NOW_MS.store(now_ms, std::sync::atomic::Ordering::SeqCst);
    let gateway = crate::service::TwsGateway::at_test_clock(fake.port(), || {
        Q_NOW_MS.load(std::sync::atomic::Ordering::SeqCst)
    });
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(now_ms));
    context.gateway = gateway;
    let venues = Venues::new(&context);

    let market = VenueSymbol::new(DataSource::Ibkr, "NQ@CME.USD.CONTFUT.9200004")
        .with_continuous_adjustment(ContinuousAdjustment::BackAdjusted);

    // 1. Short 20-bar daily lookback: must NOT fetch June/September contracts or stitch disjoint islands.
    let short_bars = venues
        .ibkr
        .fetch_candles(&CandleRequest::latest(&market, Timeframe::DAY_1, 20))
        .expect("short quarterly back-adjusted fetch");
    assert_eq!(short_bars.len(), 20);
    assert!(
        fake.requests_of("historical").len() <= 2,
        "short lookback should touch only intersecting legs, not distant expired quarters: {:?}",
        fake.requests_of("historical")
    );
    for pair in short_bars.windows(2) {
        let gap_days = (pair[1].open_time - pair[0].open_time) / 86_400_000;
        assert!(gap_days <= 3, "disjoint gap detected: {gap_days} days");
        assert!(
            (pair[1].close - pair[0].close - 1.0).abs() < 1e-9,
            "roll continuity broken: {} -> {}",
            pair[0].close,
            pair[1].close
        );
    }

    // 2. Long 100-bar daily lookback spanning 2 quarterly rolls (U6 -> Z6 -> H7, 90 days apart):
    //    per-leg bridge durations must overlap cleanly with zero multi-week gaps!
    let long_bars = venues
        .ibkr
        .fetch_candles(&CandleRequest::latest(&market, Timeframe::DAY_1, 100))
        .expect("long quarterly back-adjusted fetch");
    assert_eq!(long_bars.len(), 100);
    for pair in long_bars.windows(2) {
        let gap_days = (pair[1].open_time - pair[0].open_time) / 86_400_000;
        assert!(gap_days <= 3, "disjoint gap detected in 100-bar fetch: {gap_days} days");
        assert!(
            (pair[1].close - pair[0].close - 1.0).abs() < 1e-9,
            "quarterly back-adjusted continuity broken: {} -> {}",
            pair[0].close,
            pair[1].close
        );
    }
}

#[test]
fn back_adjusted_tail_refresh_reads_winning_front_contract_during_pre_expiry_roll_window() {
    // `now` = Thursday 2026-12-10 14:00 UTC: AFTER volume rolled from MESZ6 to MESH7 (Dec 8),
    // BEFORE MESZ6 expires (2026-12-11).
    let (legs, _) = synthetic_mes_legs();
    let pre_expiry_now = days_from_civil(2026, 12, 10) * 86_400_000 + 14 * 3_600_000;
    let fake = FakeTws::start("127.0.0.1:0").expect("loopback FakeTws");
    fake.set_now(pre_expiry_now / 1_000);
    fake.options().futures_legs.insert("MES".into(), legs);

    static TAIL_NOW_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    TAIL_NOW_MS.store(pre_expiry_now, std::sync::atomic::Ordering::SeqCst);
    let gateway = crate::service::TwsGateway::at_test_clock(fake.port(), || {
        TAIL_NOW_MS.load(std::sync::atomic::Ordering::SeqCst)
    });
    let mut context = Rig::new().context();
    context.clock = Arc::new(FixedClock::at(pre_expiry_now));
    context.gateway = gateway;
    let venues = Venues::new(&context);

    let market = VenueSymbol::new(DataSource::Ibkr, MES_CONT)
        .with_continuous_adjustment(ContinuousAdjustment::BackAdjusted);
    let initial = venues
        .ibkr
        .fetch_candles(&CandleRequest::latest(&market, Timeframe::DAY_1, 30))
        .expect("initial pre-expiry back-adjusted read");
    assert!(initial.len() >= 18);
    let before_reqs = fake.requests_of("historical").len();

    // Advance clock 60 seconds (past FRESH = 30s) so `continuous.rs` triggers `Read::Tail`.
    let later = pre_expiry_now + 60_000;
    TAIL_NOW_MS.store(later, std::sync::atomic::Ordering::SeqCst);
    fake.set_now(later / 1_000);

    let refreshed = venues
        .ibkr
        .fetch_candles(&CandleRequest::latest(&market, Timeframe::DAY_1, 30))
        .expect("pre-expiry tail refresh");
    let after_reqs = fake.requests_of("historical").len();

    // Tail refresh must succeed with a SINGLE front-contract request (MESH7, NOT MESZ6),
    // joining cleanly with zero stale fallback re-stitch!
    assert_eq!(
        after_reqs - before_reqs,
        1,
        "pre-expiry tail refresh should join in 1 request without re-stitching: {:?}",
        &fake.requests_of("historical")[before_reqs..]
    );
    assert_eq!(refreshed, initial);
}

#[test]
#[ignore = "writes offscreen verification PNGs to DEGENVIEW_GALLERY_DIR"]
fn gallery_of_futures_continuous_and_settlement() {
    use crate::model::bottom_bar::{Bar, Kind};
    use crate::model::chart::context::{ChartContext, Facts, Target, menu};
    use crate::model::chart::price_scale::PriceScaleMode;
    use crate::ui::chart::context_menu::{self, MenuState};
    use crate::ui::chart::session_menu::SessionButton;
    use crate::ui::render_tests::{Clicker, Screen, gallery_dir};
    use crate::ui::theme::{self, AppTheme};
    use crate::ui::workspace::bottom_bar::{self, Focus, Snapshot};
    use local_charts_market_core::market::session::{SessionMode, clock::Hours};

    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;

    // 1. Bottom bar futures popover (dark & light) with Continuous contract + Daily close choices.
    let now_ms = days_from_civil(2026, 12, 22) * 86_400_000 + 16 * 3_600_000;
    let instrument = InstrumentId::new(DataSource::Ibkr, MES_CONT);
    let hours = Hours::for_market(DataSource::Ibkr, MES_CONT).unwrap();
    let snapshot = Snapshot {
        now: now_ms,
        focus: Some(Focus {
            instrument: instrument.clone(),
            grid: Grid::Globex,
            session: SessionButton {
                shown: SessionMode::Regular,
                offered: &[],
                own: &[],
                source: DataSource::Ibkr,
                multiple: false,
                dividends: false,
            },
            timeline: Some((hours, Arc::new(hours.timeline(now_ms)))),
            adjustment: None,
            continuous_adjustment: Some(ContinuousAdjustment::BackAdjusted),
            close_basis: Some(CloseBasis::Settlement),
            events: false,
            mode: PriceScaleMode::Regular,
            auto: true,
            inverted: false,
            chart_only: false,
            reference: None,
            countdown: None,
            range: None,
            newest: Some(now_ms - 60_000),
        }),
        ..Snapshot::default()
    };
    let mut bar = Bar::default();
    bar.blocks
        .retain(|b| b.kind == Kind::Session || b.kind == Kind::Clock || b.kind == Kind::Scale);

    for (suffix, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut clicker = Clicker::new(egui::vec2(520.0, 520.0));
        theme::apply(&clicker.context(), app_theme);
        let mut state = bottom_bar::State::default();
        let mut draw = |ui: &mut egui::Ui| {
            state.reserve_keys(ui);
            egui::Panel::bottom(egui::Id::unique("bb"))
                .exact_size(bar.height as f32)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::chrome()))
                .show(ui, |ui| {
                    bottom_bar::show(ui, &mut state, &bar, &snapshot);
                });
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::background()))
                .show(ui, |_| {});
        };
        for _ in 0..2 {
            clicker.frame(vec![], &mut draw);
        }
        clicker.click_text("RTH", &mut draw);
        clicker.frame(vec![egui::Event::PointerGone], &mut draw);
        let words = clicker.words();
        assert!(
            words.iter().any(|w| w.eq_ignore_ascii_case("Continuous contract"))
                && words.iter().any(|w| w.eq_ignore_ascii_case("Daily close")),
            "opened futures popover should show both sections: {words:?}"
        );
        clicker.save(&format!("futures-popover-{suffix}"), &mut draw);
    }

    // 2. Side-by-side rollover comparison: As-traded + Last trade (left) vs Back-adjusted + Settlement (right).
    let (legs, _) = synthetic_mes_legs();
    let make_core_legs = |settlement: bool| -> Vec<ContractLeg> {
        legs.iter()
            .map(|leg| ContractLeg {
                symbol: leg.local_symbol.clone(),
                expiry: leg.expiry.parse().unwrap_or(0),
                bars: leg
                    .days
                    .iter()
                    .map(|d| {
                        let close = if settlement {
                            d.settlement_close
                        } else {
                            d.last_close
                        };
                        Kline {
                            open_time: d.day * 86_400_000,
                            close_time: (d.day + 1) * 86_400_000 - 1,
                            open: d.open,
                            high: d.high.max(close),
                            low: d.low.min(close),
                            close,
                            volume: d.volume as f64,
                        }
                    })
                    .collect(),
            })
            .collect()
    };
    let raw_bars = stitch_continuous(
        &make_core_legs(false),
        RollRule::Volume,
        ContinuousAdjustment::AsTraded,
    )
    .bars;
    let adj_bars = stitch_continuous(
        &make_core_legs(true),
        RollRule::Volume,
        ContinuousAdjustment::BackAdjusted,
    )
    .bars;
    let indicators = IndicatorConfig {
        show_ema: true,
        ema_period: 5,
        show_volume: true,
        ..Default::default()
    };

    for (suffix, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut screen = Screen::new(egui::vec2(1120.0, 440.0));
        theme::apply(&screen.ctx, app_theme);
        let mut left = ChartCard::default();
        left.set_market(DataSource::Ibkr, MES_CONT, Timeframe::DAY_1);
        left.set_futures_view(ContinuousAdjustment::AsTraded, CloseBasis::LastTrade);
        left.set_top_inset(left.header_height());
        let mut right = ChartCard::default();
        right.set_market(DataSource::Ibkr, MES_CONT, Timeframe::DAY_1);
        right.set_futures_view(ContinuousAdjustment::BackAdjusted, CloseBasis::Settlement);
        right.set_top_inset(right.header_height());

        let mut output = None;
        for _ in 0..4 {
            output = Some(screen.run(vec![], |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::background()))
                    .show(ui, |ui| {
                        let full = ui.available_rect_before_wrap();
                        let mid = full.center().x;
                        let left_rect =
                            egui::Rect::from_min_max(full.min, egui::pos2(mid - 1.0, full.max.y));
                        let right_rect = egui::Rect::from_min_max(
                            egui::pos2(mid + 1.0, full.min.y),
                            full.max,
                        );
                        ui.painter()
                            .vline(mid, full.y_range(), egui::Stroke::new(1.0, theme::border()));

                        let mut draw_card = |rect: egui::Rect,
                                             card: &mut ChartCard,
                                             bars: &[Kline],
                                             id: u64,
                                             salt: &str| {
                            ui.scope_builder(
                                egui::UiBuilder::new().max_rect(rect).id_salt(salt),
                                |child| {
                                    child.set_clip_rect(rect);
                                    let mut drawing = crate::ui::DrawingFrame::new(
                                        &[],
                                        crate::model::Tool::Cursor,
                                        None,
                                        1,
                                    );
                                    let mut replay = crate::ui::ReplayChartFrame::default();
                                    card.body(
                                        child,
                                        MES_CONT,
                                        bars,
                                        None,
                                        None,
                                        PriceScaleMode::Regular,
                                        DataSource::Ibkr,
                                        &indicators,
                                        None,
                                        id,
                                        &mut drawing,
                                        &mut replay,
                                    );
                                },
                            );
                            let header_rect = egui::Rect::from_min_size(
                                rect.min,
                                egui::vec2(rect.width(), card.header_height()),
                            );
                            ui.scope_builder(
                                egui::UiBuilder::new()
                                    .max_rect(header_rect)
                                    .id_salt((salt, "hdr")),
                                |header_ui| {
                                    header_ui.set_clip_rect(header_rect);
                                    let mut action = crate::ui::ChartCardAction::default();
                                    card.header(
                                        header_ui,
                                        MES_CONT,
                                        DataSource::Ibkr,
                                        bars,
                                        false,
                                        false,
                                        &[],
                                        &mut action,
                                        id,
                                    );
                                },
                            );
                        };
                        draw_card(left_rect, &mut left, &raw_bars, 1, "left-chart");
                        draw_card(right_rect, &mut right, &adj_bars, 2, "right-chart");
                    });
            }));
        }
        screen.save(
            &format!("futures-rollover-comparison-{suffix}"),
            output.unwrap(),
        );
    }

    // 3. Context menu with Continuous contract & Daily close submenus (hovering Continuous contract to open submenu).
    let mut clicker = Clicker::new(egui::vec2(620.0, 760.0));
    theme::apply(&clicker.context(), AppTheme::Dark);
    let context = ChartContext {
        chart_id: 1,
        symbol: MES_CONT.into(),
        title: "MES".into(),
        source: DataSource::Ibkr,
        time_ms: Some(now_ms),
        price: Some(6025.0),
        target: Target::Background,
    };
    let facts = Facts {
        continuous_adjustment: Some(ContinuousAdjustment::BackAdjusted),
        close_basis: Some(CloseBasis::Settlement),
        ..Facts::default()
    };
    let entries = menu(&context, &facts);
    let mut menu_state = MenuState::default();
    let anchor = egui::pos2(24.0, 24.0);
    let mut draw_menu = |ui: &mut egui::Ui| {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::background()))
            .show(ui, |ui| {
                let _ = context_menu::show(
                    ui.ctx(),
                    egui::Id::unique("futures-ctx-menu"),
                    anchor,
                    &entries,
                    &mut menu_state,
                    ui.max_rect(),
                    None,
                );
            });
    };
    for _ in 0..3 {
        clicker.frame(vec![], &mut draw_menu);
    }
    if let Some(rect) = clicker.rects_of("Continuous contract").first().copied() {
        let pos = rect.center();
        clicker.frame(vec![egui::Event::PointerMoved(pos)], &mut draw_menu);
        clicker.frame(vec![egui::Event::PointerMoved(pos)], &mut draw_menu);
    }
    clicker.save("futures-context-menu-dark", &mut draw_menu);
}
