//! Repeatable synthetic multi-chart performance benchmarks (2.1):
//! startup (layout restore), chart switching, steady-state multi-chart frame pass,
//! and memory footprint across 1-chart, 4-chart, and 10-chart layouts with
//! built-in indicators, Pine scripts, drawings, and watchlists.
//!
//! Offline and deterministic: uses synthetic `DataSource::Custom` series, an
//! in-memory SQLite store, and a headless `egui::Context` with zero network I/O.
//!
//! Run with:
//! `cargo test --lib workspace::perf_bench_tests -- --nocapture --test-threads=1`

use super::test_support::{candle, rectangle};
use super::{ChartWorkspace, PersistedChart, PersistedWorkspace};
use crate::host::paper::PaperHost;
use crate::model::drawings::market::MarketDrawings;
use crate::model::pine::instance::{PineInstance, StoredInput};
use crate::model::watchlist::{WatchlistInstrument, Watchlist};
use crate::model::{ChartAppearance, ChartSyncSettings, IndicatorConfig, SavedView};
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use eframe::egui;
use local_charts_chart_core::grid::ChartColumn;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const CANDLES_PER_CHART: usize = 500;
const DRAWINGS_PER_MARKET: u64 = 10;
const PARKED_MARKETS: usize = 2;
const WATCHLIST_COUNT: usize = 4;
const SYMBOLS_PER_WATCHLIST: usize = 40;

const OVERLAY_PINE: &str = "//@version=6\nindicator(\"Bench EMA\", overlay=true)\nlen = input.int(20, \"Length\")\nplot(ta.ema(close, len))\n";
const PANE_PINE: &str = "//@version=6\nindicator(\"Bench RSI\", overlay=false)\nlen = input.int(14, \"Length\")\nplot(ta.rsi(close, len))\n";

#[cfg(windows)]
mod metrics {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
    }

    pub(super) fn thread_cpu_ms() -> f64 {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: pseudo-handle and valid stack pointers.
        unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
        let ms = |ft: FILETIME| {
            ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as f64 / 1e4
        };
        ms(k) + ms(u)
    }

    /// `(working_set_bytes, private_bytes)` for the current process.
    pub(super) fn process_memory_bytes() -> (usize, usize) {
        let mut info = ProcessMemoryCountersEx {
            cb: size_of::<ProcessMemoryCountersEx>() as u32,
            ..Default::default()
        };
        // SAFETY: current process pseudo-handle and valid struct with cb set.
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &raw mut info,
                size_of::<ProcessMemoryCountersEx>() as u32,
            )
        };
        if ok != 0 {
            (info.working_set_size, info.private_usage)
        } else {
            (0, 0)
        }
    }
}

#[cfg(not(windows))]
mod metrics {
    pub(super) fn thread_cpu_ms() -> f64 {
        0.0
    }
    pub(super) fn process_memory_bytes() -> (usize, usize) {
        (0, 0)
    }
}

fn synthetic_candles(seed: usize, count: usize) -> Vec<Kline> {
    let base_ms = 1_797_000_000_000_i64;
    let step = Timeframe::HOUR_1.nominal_ms();
    (0..count)
        .map(|i| {
            let t = base_ms + i as i64 * step;
            let p = 100.0 + seed as f64 * 10.0 + (i as f64 * 0.17).sin() * 4.5 + i as f64 * 0.03;
            Kline {
                open_time: t,
                close_time: t + step - 1,
                open: p - 0.3,
                high: p + 1.2,
                low: p - 1.1,
                close: p,
                volume: 1_000.0 + (i % 17) as f64 * 25.0,
            }
        })
        .collect()
}

fn synthetic_indicators() -> IndicatorConfig {
    IndicatorConfig {
        show_volume: true,
        show_ema: true,
        ema_period: 20,
        show_bollinger: true,
        show_trend_flips: false,
        ..IndicatorConfig::default()
    }
}

fn synthetic_scripts(chart_index: usize) -> Vec<PineInstance> {
    let mut overlay = PineInstance::new(
        1,
        Some(format!("bench-overlay-{chart_index}")),
        "Bench EMA",
        OVERLAY_PINE,
    );
    overlay.inputs = HashMap::from([
        ("len".into(), StoredInput::Int(20 + chart_index as i64)),
        ("offset".into(), StoredInput::Int(0)),
    ]);
    overlay.style_overrides = HashMap::from([
        ("plot.0.color".into(), "#22aa88".into()),
        ("plot.0.linewidth".into(), "2".into()),
    ]);

    let mut pane = PineInstance::new(
        2,
        Some(format!("bench-pane-{chart_index}")),
        "Bench RSI",
        PANE_PINE,
    );
    pane.inputs = HashMap::from([("len".into(), StoredInput::Int(14))]);
    pane.style_overrides = HashMap::from([("plot.0.color".into(), "#aa8822".into())]);
    vec![overlay, pane]
}

fn synthetic_drawings(symbol: &str, chart_index: usize) -> MarketDrawings {
    let mut all = MarketDrawings::default();
    let base_id = (chart_index as u64 + 1) * 1_000;
    let active_key = InstrumentId::new(DataSource::Custom, symbol).key();
    let active: Vec<_> = (0..DRAWINGS_PER_MARKET)
        .map(|i| rectangle(base_id + i + 1, 1_797_000_000_000 + i as i64 * 3_600_000))
        .collect();
    all.put(&active_key, active);
    for m in 0..PARKED_MARKETS {
        let parked_sym = format!("BENCH_ALT_{chart_index}_{m}");
        let parked_key = InstrumentId::new(DataSource::Custom, &parked_sym).key();
        let rows: Vec<_> = (0..DRAWINGS_PER_MARKET)
            .map(|i| {
                rectangle(
                    base_id + 100 + m as u64 * 50 + i + 1,
                    1_797_000_000_000 + i as i64 * 3_600_000,
                )
            })
            .collect();
        all.put(&parked_key, rows);
    }
    all
}

fn build_watchlist_store(store: SharedStore) -> Arc<Mutex<WatchlistStore>> {
    let ws = Arc::new(Mutex::new(WatchlistStore::new(store)));
    {
        let mut wl = lock(&ws);
        let fav = wl.favorites();
        for s in 0..SYMBOLS_PER_WATCHLIST {
            let sym = format!("BENCH_SYM_{s}");
            let _ = wl.add_to_list(
                fav,
                WatchlistInstrument::from_market(DataSource::Custom, &sym, &sym),
            );
        }
        for l in 1..WATCHLIST_COUNT {
            let mut list = Watchlist::new(format!("Bench List {l}"));
            for s in 0..SYMBOLS_PER_WATCHLIST {
                let sym = format!("BENCH_LIST_{l}_SYM_{s}");
                let _ = list.add(
                    WatchlistInstrument::from_market(DataSource::Custom, &sym, &sym),
                    None,
                );
            }
            let _ = wl.add_lists(vec![list]);
        }
    }
    ws
}

fn build_persisted_workspace(chart_count: usize) -> (PersistedWorkspace, SavedView) {
    let mut charts = Vec::with_capacity(chart_count);
    let mut columns = Vec::new();
    let cols = match chart_count {
        1 => 1,
        4 => 2,
        _ => 5,
    };
    let rows_per_col = chart_count.div_ceil(cols);
    for c in 0..cols {
        let mut col_charts = Vec::new();
        for r in 0..rows_per_col {
            let idx = c * rows_per_col + r;
            if idx >= chart_count {
                break;
            }
            let id = idx as u64 + 1;
            let symbol = format!("BENCH_SYM_{idx}");
            charts.push(PersistedChart {
                id,
                symbol: symbol.clone(),
                source: DataSource::Custom,
                timeframe: None,
                log_scale: false,
                scale_mode: None,
                scale_inverted: false,
                session: Default::default(),
                dividend_adjusted: false,
                extended_days: false,
                continuous_adjustment: Default::default(),
                close_basis: Default::default(),
                y_zoom: 1.0,
                indicators: synthetic_indicators(),
                appearance: ChartAppearance::default(),
                drawings: synthetic_drawings(&symbol, idx),
                pine_instances: synthetic_scripts(idx),
                candle_count: 120,
                viewport: Default::default(),
                title: None,
                pm_series: Vec::new(),
                image_url: None,
                card: None,
                overlays: Default::default(),
                legend_collapsed: false,
            });
            col_charts.push(id);
        }
        columns.push(ChartColumn::new(100 + c as u64, col_charts));
    }
    let view = SavedView {
        id: 42,
        name: format!("Bench-{chart_count}"),
        timeframe: Timeframe::HOUR_1,
        created_at_ms: 1_797_000_000_000,
        charts: charts.clone(),
        columns: Some(columns.clone()),
        candle_count: 120,
        last_opened_at_ms: Some(1_797_000_000_000),
        autosave: Some(true),
        sync: ChartSyncSettings::default(),
        panels: None,
    };
    let persisted = PersistedWorkspace {
        id: 1,
        timeframe: Timeframe::HOUR_1,
        watchlist_visible: false,
        watchlist_shows_detail: false,
        watchlist_selected_list: None,
        charts,
        columns,
        focused: Some(1),
        next_id: 200,
        sync: ChartSyncSettings::default(),
        active_view: Some(42),
        custom_title: None,
        link: None,
        unsaved: None,
        shared: Default::default(),
        start_blank: false,
        panels: None,
    };
    (persisted, view)
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn seed_workspace(
    chart_count: usize,
    ctx: &egui::Context,
) -> (
    ChartWorkspace,
    PersistedWorkspace,
    SharedStore,
    Arc<Mutex<WatchlistStore>>,
    WatchlistQuoteBook,
) {
    let store: SharedStore = Arc::new(Mutex::new(
        crate::store::Store::open_in_memory().expect("in-memory store"),
    ));
    let (persisted, view) = build_persisted_workspace(chart_count);
    lock(&store).put_layout(view).expect("put layout");
    let watchlist = build_watchlist_store(store.clone());
    let book = WatchlistQuoteBook::default();
    let mut ws = ChartWorkspace::restored(
        persisted.clone(),
        watchlist.clone(),
        book.clone(),
        WatchlistQuoteCoordinator::offline(book.clone()),
        store.clone(),
        ctx,
    );
    for (idx, chart) in ws.charts.iter_mut().enumerate() {
        chart.candles = synthetic_candles(idx, CANDLES_PER_CHART).into();
        chart.note_arrival(Timeframe::HOUR_1, 1_797_000_000_000);
    }
    ws.set_baseline();
    (ws, persisted, store, watchlist, book)
}

#[test]
fn multi_chart_startup_switching_frame_and_memory_benchmark() {
    let ctx = egui::Context::default();
    // Warm up egui font/context initialization once outside timed loops.
    ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.label("warmup");
    })
    .textures_delta
    .clear();

    for chart_count in [1_usize, 4, 10] {
        // 1. STARTUP (restoring a saved multi-chart layout from persisted state)
        let (mut ws, persisted, store, watchlist, book) = seed_workspace(chart_count, &ctx);
        let mut startup_wall = Vec::new();
        let mut startup_cpu = Vec::new();
        let startup_iters = if chart_count == 10 { 25 } else { 40 };
        for _ in 0..startup_iters {
            let cpu0 = metrics::thread_cpu_ms();
            let t0 = Instant::now();
            let restored = ChartWorkspace::restored(
                persisted.clone(),
                watchlist.clone(),
                book.clone(),
                WatchlistQuoteCoordinator::offline(book.clone()),
                store.clone(),
                &ctx,
            );
            let dt = t0.elapsed().as_secs_f64() * 1_000.0;
            let dcpu = metrics::thread_cpu_ms() - cpu0;
            assert_eq!(restored.charts.len(), chart_count);
            startup_wall.push(dt);
            startup_cpu.push(dcpu);
        }

        // 2. CHART SWITCHING (switching symbols on focused chart + dirty/shared follow)
        let switch_targets: Vec<WatchlistInstrument> = (0..6)
            .map(|i| {
                let sym = if i % 2 == 0 {
                    format!("BENCH_ALT_0_{}", (i / 2) % PARKED_MARKETS)
                } else {
                    format!("BENCH_SYM_{}", i % chart_count)
                };
                WatchlistInstrument::from_market(DataSource::Custom, &sym, &sym)
            })
            .collect();
        let mut switch_wall = Vec::new();
        let mut switch_cpu = Vec::new();
        let switch_rounds = 40;
        for r in 0..switch_rounds {
            let target = &switch_targets[r % switch_targets.len()];
            let cpu0 = metrics::thread_cpu_ms();
            let t0 = Instant::now();
            ws.switch_chart(1, target, &ctx);
            ws.follow_shared_drawings();
            let _ = ws.is_dirty();
            let dt = t0.elapsed().as_secs_f64() * 1_000.0;
            let dcpu = metrics::thread_cpu_ms() - cpu0;
            switch_wall.push(dt);
            switch_cpu.push(dcpu);
        }
        // Reset focused chart candles & clean baseline before steady-state frame measurement.
        ws.charts[0].candles = synthetic_candles(0, CANDLES_PER_CHART).into();
        ws.charts[0].note_arrival(Timeframe::HOUR_1, 1_797_000_000_000);
        ws.set_baseline();

        // 3. STEADY-STATE FRAME PASS (show_toolbar + tick_autosave + render_grid)
        let mut paper = PaperHost::load(store.clone());
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 960.0),
            )),
            ..Default::default()
        };
        // Two warmup frames so egui caches layouts/glyphs.
        for _ in 0..2 {
            ctx.run_ui(raw.clone(), |ui| {
                let _ = ws.show_toolbar(ui, &ctx);
                ws.tick_autosave(&ctx, Instant::now());
                let rect = ui.available_rect_before_wrap();
                ws.render_grid(ui, &mut paper, rect);
            })
            .textures_delta
            .clear();
        }
        let mut frame_wall = Vec::new();
        let mut frame_cpu = Vec::new();
        let mut dirty_wall = Vec::new();
        let frame_iters = 30;
        for _ in 0..frame_iters {
            // Measure pure dirty + follow_shared_drawings overhead (100 calls)
            let d0 = Instant::now();
            for _ in 0..100 {
                ws.follow_shared_drawings();
                let _ = ws.is_dirty();
            }
            dirty_wall.push(d0.elapsed().as_secs_f64() * 1_000.0 / 100.0);

            let cpu0 = metrics::thread_cpu_ms();
            let t0 = Instant::now();
            ctx.run_ui(raw.clone(), |ui| {
                let _ = ws.show_toolbar(ui, &ctx);
                ws.tick_autosave(&ctx, Instant::now());
                let rect = ui.available_rect_before_wrap();
                ws.render_grid(ui, &mut paper, rect);
            })
            .textures_delta
            .clear();
            let dt = t0.elapsed().as_secs_f64() * 1_000.0;
            let dcpu = metrics::thread_cpu_ms() - cpu0;
            frame_wall.push(dt);
            frame_cpu.push(dcpu);
        }

        // 4. MEMORY FOOTPRINT (delta holding 4 live copies of the workspace + process metrics)
        let (ws_before, priv_before) = metrics::process_memory_bytes();
        let mut held = Vec::with_capacity(4);
        for copy in 0..4 {
            let (w, ..) = seed_workspace(chart_count, &ctx);
            assert_eq!(w.charts.len(), chart_count, "copy {copy}");
            held.push(w);
        }
        let (ws_after, priv_after) = metrics::process_memory_bytes();
        let candle_bytes: usize = held
            .iter()
            .flat_map(|w| &w.charts)
            .map(|c| c.candles.len() * size_of::<Kline>())
            .sum();
        let ws_delta_kb = ws_after.saturating_sub(ws_before) as f64 / 1024.0 / 4.0;
        let priv_delta_kb = priv_after.saturating_sub(priv_before) as f64 / 1024.0 / 4.0;
        drop(held);

        // Make sure unused `candle` helper isn't flagged.
        let _ = candle(0, 1.0);

        eprintln!(
            "PERF_BENCH charts={chart_count:2} | startup_med={:.3}ms (cpu={:.3}ms) | switch_med={:.3}ms (cpu={:.3}ms) | dirty_follow={:.4}ms | frame_med={:.3}ms (cpu={:.3}ms) | mem_per_ws_ws={:.1}KB priv={:.1}KB candles={:.1}KB",
            median(startup_wall),
            median(startup_cpu),
            median(switch_wall),
            median(switch_cpu),
            median(dirty_wall),
            median(frame_wall),
            median(frame_cpu),
            ws_delta_kb,
            priv_delta_kb,
            candle_bytes as f64 / 1024.0 / 4.0,
        );
    }
}

#[test]
fn zero_alloc_snapshot_match_and_watchlist_membership_cache_stay_exact() {
    let ctx = egui::Context::default();
    let (mut ws, _, _, watchlist, _) = seed_workspace(4, &ctx);
    let baseline = ws.layout_snapshot();
    assert!(!ws.is_dirty());
    assert_eq!(ws.matches_snapshot(&baseline), ws.layout_snapshot() == baseline);

    // Pane layout change is NOT a layout change.
    ws.charts[0].chart.update_pine_instances(|instance| {
        instance.pane.collapsed = !instance.pane.collapsed;
        true
    });
    assert_eq!(ws.matches_snapshot(&baseline), ws.layout_snapshot() == baseline);
    assert!(!ws.is_dirty());

    // Saved script source/name refresh is NOT a layout change.
    ws.charts[0].chart.update_pine_instances(|instance| {
        if instance.saved_script_id().is_some() {
            instance.name = "Renamed in library".into();
            instance.source = "//@version=6\nindicator(\"Updated\")\nplot(close)\n".into();
            true
        } else {
            false
        }
    });
    assert_eq!(ws.matches_snapshot(&baseline), ws.layout_snapshot() == baseline);
    assert!(!ws.is_dirty());

    // Indicator toggle IS a layout change.
    ws.charts[0].indicators.show_ema = !ws.charts[0].indicators.show_ema;
    assert_eq!(ws.matches_snapshot(&baseline), ws.layout_snapshot() == baseline);
    assert!(ws.is_dirty());
    ws.charts[0].indicators.show_ema = !ws.charts[0].indicators.show_ema;
    assert!(!ws.is_dirty());

    // Scale inversion IS a layout change.
    ws.charts[1].scale_inverted = true;
    assert_eq!(ws.matches_snapshot(&baseline), ws.layout_snapshot() == baseline);
    assert!(ws.is_dirty());
    ws.charts[1].scale_inverted = false;
    assert!(!ws.is_dirty());

    // WatchlistStore membership cache invalidates cleanly on add/rename/remove.
    let mut wl = lock(&watchlist);
    let fav = wl.favorites();
    let snap1 = wl.membership_snapshot();
    let snap2 = wl.membership_snapshot();
    assert!(Arc::ptr_eq(&snap1, &snap2), "unchanged store reuses Arc snapshot");
    let extra = InstrumentId::new(DataSource::Custom, "CACHE_CHECK_SYM");
    assert!(!snap1.favorites.contains(&extra.key()));
    wl.add_to_list(
        fav,
        WatchlistInstrument::from_market(DataSource::Custom, "CACHE_CHECK_SYM", "CACHE_CHECK_SYM"),
    )
    .expect("add");
    let snap3 = wl.membership_snapshot();
    assert!(!Arc::ptr_eq(&snap1, &snap3));
    assert!(snap3.favorites.contains(&extra.key()));
    wl.remove_from_list(fav, &extra).expect("remove");
    let snap4 = wl.membership_snapshot();
    assert!(!snap4.favorites.contains(&extra.key()));
}

