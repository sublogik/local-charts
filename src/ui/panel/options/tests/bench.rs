//! Repeatable performance benchmarks for the Option Chain hot paths.
//!
//! Run with:
//! `cargo test -p local-charts --lib ui::panel::options::tests::bench::option_chain_perf_suite -- --ignored --nocapture`

use super::*;
use crate::host::options::OptionChainHost;
use crate::host::options::adapter::{self, SnapshotInput};
use crate::model::watchlist::quote::WatchlistQuote;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use local_charts_market::venue::options::{OptionChain as VenueChain, OptionQuote};
use local_charts_market_core::{DataSource, InstrumentId};
use local_charts_market_core::market::option_price;
use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

const BASE_DAY: i64 = 20_800;
const BENCH_NOW_MS: i64 = BASE_DAY * 86_400_000 + 54_000_000;
const STRIKES: usize = 200;

#[derive(Clone, Copy)]
enum ChainKind {
    OpenWithIv,
    OpenNoIv,
    ClosedLastOnly,
}

fn build_venue_chain(day: i64, spot: f64, kind: ChainKind, expiries: Vec<i64>) -> VenueChain {
    let years = ((day - BASE_DAY).max(1) as f64) / 365.0;
    let mut calls = Vec::with_capacity(STRIKES);
    let mut puts = Vec::with_capacity(STRIKES);
    for i in 0..STRIKES {
        let strike = 100.0 + i as f64;
        let iv = 0.28 + ((strike - spot).abs() / spot) * 0.25;
        let c_px = option_price::black_scholes(Right::Call, spot, strike, years, iv, 0.04)
            .map_or(0.05, |p| p.theoretical.max(0.05));
        let p_px = option_price::black_scholes(Right::Put, spot, strike, years, iv, 0.04)
            .map_or(0.05, |p| p.theoretical.max(0.05));
        let k_int = (strike * 1000.0).round() as u64;
        let make_quote = |right_ch: char, px: f64, itm: bool| {
            let (bid, ask, q_iv) = match kind {
                ChainKind::OpenWithIv => (
                    Some((px - 0.05).max(0.01)),
                    Some(px + 0.05),
                    Some(iv),
                ),
                ChainKind::OpenNoIv => (
                    Some((px - 0.05).max(0.01)),
                    Some(px + 0.05),
                    None,
                ),
                ChainKind::ClosedLastOnly => (None, None, None),
            };
            OptionQuote {
                symbol: format!("NVDA261218{right_ch}{k_int:08}"),
                strike,
                last: Some(px),
                close: None,
                bid,
                ask,
                volume: Some(500 + ((STRIKES - i) * 17) as u64),
                open_interest: Some(2500 + (i * 43) as u64),
                implied_volatility: q_iv,
                in_the_money: itm,
            }
        };
        calls.push(make_quote('C', c_px, strike < spot));
        puts.push(make_quote('P', p_px, strike > spot));
    }
    VenueChain {
        underlying: "NVDA".into(),
        underlying_price: Some(spot),
        expiries,
        expiry: Some(day),
        calls,
        puts,
    }
}

fn build_bench_snapshot(kind: ChainKind, num_expiries: usize) -> (Vec<i64>, HashMap<i64, (i64, VenueChain)>, Snapshot) {
    let all_expiries: Vec<i64> = (0..12).map(|k| BASE_DAY + 7 + k * 7).collect();
    let mut cached = HashMap::new();
    for &day in all_expiries.iter().take(num_expiries) {
        let vc = build_venue_chain(day, 200.15, kind, all_expiries.clone());
        cached.insert(day, (BENCH_NOW_MS, vc));
    }
    let snap = adapter::build_snapshot(SnapshotInput {
        source: DataSource::Yahoo,
        underlying: "NVDA",
        today: BASE_DAY,
        now_ms: BENCH_NOW_MS,
        revision: 1,
        generation: 1,
        spot_override: None,
        change_pct_override: Some(1.42),
        expiries: &all_expiries,
        cached_chains: &cached,
        loading: false,
        paused: false,
        error: None,
        unsupported_reason: None,
    });
    (all_expiries, cached, snap)
}

fn run_ui_frames(
    page: &mut OptionChain,
    screen: &mut Screen,
    snap: &Snapshot,
    wctx: &WorkspaceContext<'_>,
    frames: usize,
) -> f64 {
    // Warm up 2 frames
    for _ in 0..2 {
        screen.run(vec![], |ui| {
            black_box(page.show_workspace(ui, snap, wctx));
        });
    }
    let t0 = Instant::now();
    for _ in 0..frames {
        screen.run(vec![], |ui| {
            black_box(page.show_workspace(ui, snap, wctx));
        });
    }
    t0.elapsed().as_secs_f64() * 1e6 / frames as f64
}

#[test]
#[ignore = "repeatable performance benchmark suite for Option Chain hot paths"]
fn option_chain_perf_suite() {
    let (_, _, snap_open) = build_bench_snapshot(ChainKind::OpenWithIv, 3);
    let (_, _, snap_no_iv) = build_bench_snapshot(ChainKind::OpenNoIv, 3);
    let (_, _, snap_closed) = build_bench_snapshot(ChainKind::ClosedLastOnly, 3);
    let (expiries_1, cached_1, _) = build_bench_snapshot(ChainKind::OpenWithIv, 1);
    let (expiries_3, cached_3, _) = build_bench_snapshot(ChainKind::OpenWithIv, 3);

    let wctx = WorkspaceContext {
        charts: &[],
        linked: true,
        linked_symbol: Some("NVDA"),
        manual_override: false,
    };

    let mut screen = Screen::new(vec2(1190., 640.));
    screen.run(vec![], |_| {});

    // 1a. Steady-state UI render (100 frames) — Open, Builder closed, All strikes
    let mut page = OptionChain::default();
    page.set_strikes(None);
    let us_1a = run_ui_frames(&mut page, &mut screen, &snap_open, &wctx, 100);

    // 1b. Steady-state UI render (100 frames) — Open, Builder OPEN (Iron Condor)
    let mut page_b = OptionChain::default();
    page_b.set_strikes(None);
    page_b.selection.sync(&snap_open);
    page_b.selection.builder = true;
    page_b.builder.choose(&mut page_b.selection, &snap_open, Strategy::IronCondor);
    let us_1b = run_ui_frames(&mut page_b, &mut screen, &snap_open, &wctx, 100);

    // 1c. Steady-state UI render (100 frames) — Open NO-IV fallback, Builder OPEN
    let mut page_c = OptionChain::default();
    page_c.set_strikes(None);
    page_c.selection.sync(&snap_no_iv);
    page_c.selection.builder = true;
    page_c.builder.choose(&mut page_c.selection, &snap_no_iv, Strategy::IronCondor);
    let us_1c = run_ui_frames(&mut page_c, &mut screen, &snap_no_iv, &wctx, 100);

    // 1d. Steady-state UI render (100 frames) — Closed Market (bid=0, ask=0, last>0, iv=None), Builder OPEN
    let mut page_d = OptionChain::default();
    page_d.set_strikes(None);
    page_d.selection.sync(&snap_closed);
    page_d.selection.builder = true;
    page_d.builder.choose(&mut page_d.selection, &snap_closed, Strategy::IronCondor);
    let us_1d = run_ui_frames(&mut page_d, &mut screen, &snap_closed, &wctx, 100);

    // 2a. Expiry switch (cached, open with IV) + first frame render (40 switches)
    let mut page_sw = OptionChain::default();
    page_sw.set_strikes(None);
    page_sw.selection.sync(&snap_open);
    screen.run(vec![], |ui| {
        black_box(page_sw.show_workspace(ui, &snap_open, &wctx));
    });
    let exp0 = snap_open.expiries[0].clone();
    let exp1 = snap_open.expiries[1].clone();
    let t0 = Instant::now();
    for i in 0..40 {
        page_sw.selection.select(Some(if i % 2 == 0 { exp1.clone() } else { exp0.clone() }));
        screen.run(vec![], |ui| {
            black_box(page_sw.show_workspace(ui, &snap_open, &wctx));
        });
    }
    let us_2a = t0.elapsed().as_secs_f64() * 1e6 / 40.0;

    // 2b. Expiry switch (cached, NO-IV fallback) + first frame render (20 switches)
    let mut page_sw_noiv = OptionChain::default();
    page_sw_noiv.set_strikes(None);
    page_sw_noiv.selection.sync(&snap_no_iv);
    screen.run(vec![], |ui| {
        black_box(page_sw_noiv.show_workspace(ui, &snap_no_iv, &wctx));
    });
    let nexp0 = snap_no_iv.expiries[0].clone();
    let nexp1 = snap_no_iv.expiries[1].clone();
    let t0 = Instant::now();
    for i in 0..20 {
        page_sw_noiv.selection.select(Some(if i % 2 == 0 { nexp1.clone() } else { nexp0.clone() }));
        screen.run(vec![], |ui| {
            black_box(page_sw_noiv.show_workspace(ui, &snap_no_iv, &wctx));
        });
    }
    let us_2b = t0.elapsed().as_secs_f64() * 1e6 / 20.0;

    // 2c. OptionChainHost::poll on live spot tick with 3 cached 200-strike expiries (50 ticks)
    fn bench_fetch(
        _source: DataSource,
        _underlying: &str,
        expiry: Option<i64>,
    ) -> Result<VenueChain, local_charts_market::error::ProviderError> {
        let all_expiries: Vec<i64> = (0..12).map(|k| BASE_DAY + 7 + k * 7).collect();
        let day = expiry.unwrap_or(all_expiries[0]);
        Ok(build_venue_chain(day, 200.15, ChainKind::OpenWithIv, all_expiries))
    }
    let mut host = OptionChainHost::with_fetch(bench_fetch);
    host.set_underlying_input("NVDA");
    let ctx = screen.ctx.clone();
    for k in 0..3 {
        let day = BASE_DAY + 7 + k * 7;
        host.request_expiry(day);
        crate::service::work_queue::wait_until("bench expiry load", || {
            host.poll(&ctx, None, None, BENCH_NOW_MS);
            host.snapshot().chains.len() > k as usize
        });
    }
    let book = WatchlistQuoteBook::default();
    let nvda_key = InstrumentId::new(DataSource::Yahoo, "NVDA").key();
    let t0 = Instant::now();
    for i in 0..50usize {
        let mut updates = HashMap::new();
        updates.insert(
            nvda_key.clone(),
            WatchlistQuote {
                last: Some(200.15 + (i as f64) * 0.01),
                change_percent: Some(1.42 + (i as f64) * 0.005),
                ..WatchlistQuote::default()
            },
        );
        book.apply(updates);
        host.poll(&ctx, Some(&book), None, BENCH_NOW_MS + i as i64 * 100);
        black_box(host.snapshot().revision);
    }
    let us_2c = t0.elapsed().as_secs_f64() * 1e6 / 50.0;

    // 3a. Strategy Builder adjust + payoff_summary + PoP + T+0 + Greeks (1000 ops)
    let mut basket = Basket::preset(
        Strategy::IronCondor,
        &snap_open.chains[0],
        snap_open.spot_price().unwrap(),
        None,
    )
    .unwrap();
    let spot = snap_open.spot_price().unwrap().value;
    let t0 = Instant::now();
    for i in 0..1000 {
        let delta = if i % 2 == 0 { 1 } else { -1 };
        basket.shift_strikes(&snap_open, delta);
        let (net, _) = basket.analysis_net(&snap_open).unwrap();
        let legs = basket.payoff_legs(&snap_open).unwrap();
        let sum = math::payoff_summary(&legs, net, 100.0, spot).unwrap();
        let pop = basket.pop(&snap_open, net).unwrap();
        let t0_legs = basket.t0_legs(&snap_open).unwrap();
        let mut t0_acc = 0.0;
        for step in 0..=48 {
            let x = (spot * 0.9) + (spot * 0.2) * (step as f64 / 48.0);
            t0_acc += math::payoff_t0(&t0_legs, net, 100.0, x).unwrap_or(0.0);
        }
        let d = basket.greek(&snap_open, Column::Delta);
        let g = basket.greek(&snap_open, Column::Gamma);
        let th = basket.greek(&snap_open, Column::Theta);
        let v = basket.greek(&snap_open, Column::Vega);
        black_box((sum, pop, t0_acc, d, g, th, v));
    }
    let us_3a = t0.elapsed().as_secs_f64() * 1e6 / 1000.0;

    // 3b. Calendar spread payoff_summary + PoP (50 ops)
    let cal_basket = Basket::preset(
        Strategy::Calendar,
        &snap_open.chains[0],
        snap_open.spot_price().unwrap(),
        Some(&snap_open.chains[1]),
    )
    .unwrap();
    let (cal_net, _) = cal_basket.analysis_net(&snap_open).unwrap();
    let t0 = Instant::now();
    for _ in 0..50 {
        let legs = cal_basket.payoff_legs(&snap_open).unwrap();
        let sum = math::payoff_summary(&legs, cal_net, 100.0, spot).unwrap();
        let pop = cal_basket.pop(&snap_open, cal_net).unwrap();
        black_box((sum, pop));
    }
    let us_3b = t0.elapsed().as_secs_f64() * 1e6 / 50.0;

    // 3c. Quote::figures (BS IV + Greeks) across all 400 contracts (OpenNoIv)
    let t0 = Instant::now();
    for _ in 0..5 {
        for row in &snap_no_iv.chains[0].rows {
            if let Some(c) = &row.call
                && let Some(q) = snap_no_iv.quote(c)
            {
                black_box(q.figures(snap_no_iv.spot_price()));
            }
            if let Some(p) = &row.put
                && let Some(q) = snap_no_iv.quote(p)
            {
                black_box(q.figures(snap_no_iv.spot_price()));
            }
        }
    }
    let us_3c = t0.elapsed().as_secs_f64() * 1e6 / 5.0;

    // 4a. build_snapshot (1 expiry = 400 contracts)
    let t0 = Instant::now();
    for rev in 0..50u64 {
        let s = adapter::build_snapshot(SnapshotInput {
            source: DataSource::Yahoo,
            underlying: "NVDA",
            today: BASE_DAY,
            now_ms: BENCH_NOW_MS,
            revision: rev,
            generation: 1,
            spot_override: None,
            change_pct_override: Some(1.42),
            expiries: &expiries_1,
            cached_chains: &cached_1,
            loading: false,
            paused: false,
            error: None,
            unsupported_reason: None,
        });
        black_box(s);
    }
    let us_4a = t0.elapsed().as_secs_f64() * 1e6 / 50.0;

    // 4b. build_snapshot (3 expiries = 1,200 contracts)
    let t0 = Instant::now();
    for rev in 0..20u64 {
        let s = adapter::build_snapshot(SnapshotInput {
            source: DataSource::Yahoo,
            underlying: "NVDA",
            today: BASE_DAY,
            now_ms: BENCH_NOW_MS,
            revision: rev,
            generation: 1,
            spot_override: None,
            change_pct_override: Some(1.42),
            expiries: &expiries_3,
            cached_chains: &cached_3,
            loading: false,
            paused: false,
            error: None,
            unsupported_reason: None,
        });
        black_box(s);
    }
    let us_4b = t0.elapsed().as_secs_f64() * 1e6 / 20.0;

    // 5a. Strike filter `"200"` (100 frames)
    let mut page_f1 = OptionChain::default();
    page_f1.set_strikes(None);
    page_f1.set_filter("200".into());
    let us_5a = run_ui_frames(&mut page_f1, &mut screen, &snap_open, &wctx, 100);

    // 5b. Strike filter `"135C"` (100 frames)
    let mut page_f2 = OptionChain::default();
    page_f2.set_strikes(None);
    page_f2.set_filter("135C".into());
    let us_5b = run_ui_frames(&mut page_f2, &mut screen, &snap_open, &wctx, 100);

    // 5c. 1-row scroll step per frame (100 frames, open with IV)
    let mut page_sc = OptionChain::default();
    page_sc.set_strikes(None);
    page_sc.selection.sync(&snap_open);
    screen.run(vec![], |ui| {
        black_box(page_sc.show_workspace(ui, &snap_open, &wctx));
    });
    let t0 = Instant::now();
    for i in 0..100usize {
        page_sc.selection.first = Some(50 + (i % 60));
        screen.run(vec![], |ui| {
            black_box(page_sc.show_workspace(ui, &snap_open, &wctx));
        });
    }
    let us_5c = t0.elapsed().as_secs_f64() * 1e6 / 100.0;

    // 5d. 1-row scroll step per frame (50 frames, OpenNoIv forcing BS IV/Greeks)
    let mut page_sc_noiv = OptionChain::default();
    page_sc_noiv.set_strikes(None);
    page_sc_noiv.selection.sync(&snap_no_iv);
    screen.run(vec![], |ui| {
        black_box(page_sc_noiv.show_workspace(ui, &snap_no_iv, &wctx));
    });
    let t0 = Instant::now();
    for i in 0..50usize {
        page_sc_noiv.selection.first = Some(50 + (i % 60));
        screen.run(vec![], |ui| {
            black_box(page_sc_noiv.show_workspace(ui, &snap_no_iv, &wctx));
        });
    }
    let us_5d = t0.elapsed().as_secs_f64() * 1e6 / 50.0;

    // 5e. Hover movement across rows/cells (100 frames)
    let mut page_hv = OptionChain::default();
    page_hv.set_strikes(None);
    page_hv.selection.sync(&snap_open);
    screen.run(vec![], |ui| {
        black_box(page_hv.show_workspace(ui, &snap_open, &wctx));
    });
    let t0 = Instant::now();
    for i in 0..100usize {
        let pos = pos2(300.0 + (i % 8) as f32 * 60.0, 160.0 + (i % 15) as f32 * 26.0);
        screen.run(vec![egui::Event::PointerMoved(pos)], |ui| {
            black_box(page_hv.show_workspace(ui, &snap_open, &wctx));
        });
    }
    let us_5e = t0.elapsed().as_secs_f64() * 1e6 / 100.0;

    eprintln!("\n=== OPTION CHAIN PERF BENCHMARK (200 strikes / 400 contracts) ===");
    eprintln!("1a. UI steady-state (Open, no builder):        {us_1a:10.1} us/frame");
    eprintln!("1b. UI steady-state (Open, builder IC):        {us_1b:10.1} us/frame");
    eprintln!("1c. UI steady-state (Open NO-IV, builder IC):  {us_1c:10.1} us/frame");
    eprintln!("1d. UI steady-state (Closed Last, builder IC): {us_1d:10.1} us/frame");
    eprintln!("2a. Expiry switch cached (Open w/ IV):         {us_2a:10.1} us/switch");
    eprintln!("2b. Expiry switch cached (Open NO-IV):         {us_2b:10.1} us/switch");
    eprintln!("2c. Host poll on spot tick (3 exp/1200 c.):    {us_2c:10.1} us/tick");
    eprintln!("3a. Builder IC adjust+payoff+PoP+T0+Greeks:    {us_3a:10.1} us/op");
    eprintln!("3b. Builder Calendar payoff_summary+PoP:       {us_3b:10.1} us/op");
    eprintln!("3c. Quote::figures BS IV+Greeks (400 contr.):  {us_3c:10.1} us/chain");
    eprintln!("4a. build_snapshot (1 expiry / 400 contr.):    {us_4a:10.1} us/call");
    eprintln!("4b. build_snapshot (3 expiries / 1200 contr.): {us_4b:10.1} us/call");
    eprintln!("5a. Strike filter \"200\" steady-state:          {us_5a:10.1} us/frame");
    eprintln!("5b. Strike filter \"135C\" steady-state:         {us_5b:10.1} us/frame");
    eprintln!("5c. Scroll 1 row/frame (Open w/ IV):           {us_5c:10.1} us/frame");
    eprintln!("5d. Scroll 1 row/frame (Open NO-IV):           {us_5d:10.1} us/frame");
    eprintln!("5e. Hover movement across rows/cells:          {us_5e:10.1} us/frame");
    eprintln!("=================================================================\n");
}
