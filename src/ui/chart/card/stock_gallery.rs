//! Check the actual stock renderer, including its persisted appearance and study output.
use super::canvas_tests::{Harness, series};
use super::snapshot_tests::{input, settled};
use crate::model::chart::ib_desk;
use crate::model::chart::snapshot::{SnapshotDimensions, SnapshotScale};
use crate::model::{ChartCanvas, ChartType};
use crate::service::snapshot::{export, raster};
use eframe::egui::{Color32, ColorImage, Vec2};
use local_charts_market_core::{DataSource, Kline, Timeframe};
use std::path::Path;

fn stock(tf: Timeframe, bars: Vec<Kline>, size: Vec2, visible: usize, studies: bool) -> Harness {
    let saved = ib_desk::chart(1, "NVDA".into(), tf, visible as i64);
    // Take the same path as opening a saved chart. In particular a chart theme
    // must not replace a custom pair of colors when reading the stored row.
    let saved: crate::model::PersistedChart =
        serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
    let mut h = Harness::new(ChartCanvas::default());
    h.size = size;
    h.source = saved.source;
    h.symbol = "NVDA";
    h.candles = bars;
    h.card.set_timeframe(tf);
    h.card.set_market(h.source, h.symbol, tf);
    if tf.is_intraday() {
        h.card.set_session(saved.session);
    }
    h.card.set_appearance(saved.appearance);
    h.card.set_visible_candles(visible);
    if studies {
        let (indicators, scripts) = saved.opened_studies();
        h.indicators = indicators;
        h.card.set_pine_instances(scripts);
    }
    h
}

fn render(h: &mut Harness) -> ColorImage {
    settled(h);
    let size = h.card.snapshot_size();
    let dimensions = SnapshotDimensions::fit(size.x, size.y, SnapshotScale::X1).unwrap();
    let mut frame = input(h, false);
    frame.symbol = h.symbol;
    frame.source = h.source;
    frame.frame.restyle.hide_brand_mark = true;
    let scene = h
        .card
        .snapshot_scene(&frame, dimensions, Color32::BLACK)
        .unwrap();
    raster::rasterize(&scene).unwrap()
}

fn two_directions() -> Harness {
    let mut bars = series(80);
    for (i, bar) in bars.iter_mut().enumerate() {
        bar.high = 105.0;
        bar.low = 95.0;
        (bar.open, bar.close) = if i % 2 == 0 {
            (98.0, 102.0)
        } else {
            (102.0, 98.0)
        };
    }
    stock(Timeframe::WEEK_1, bars, Vec2::new(840.0, 480.0), 55, false)
}

#[test]
fn the_shareable_build_opens_filled_classic_candles_and_can_switch_looks() {
    use ib_desk::CandlePreset;
    let mut h = two_directions();
    let mut look = h.card.appearance();
    let canvas = look.canvas;
    CandlePreset::for_profile(false).apply(&mut look);
    let restored = serde_json::from_slice(&serde_json::to_vec(&look).unwrap()).unwrap();
    h.card.set_appearance(restored);
    assert_eq!(restored.style.chart_type, ChartType::Candles);
    assert_eq!(
        CandlePreset::matching(&restored),
        Some(CandlePreset::Classic)
    );
    let image = render(&mut h);
    for color in [
        Color32::from_rgb(8, 153, 129),
        Color32::from_rgb(242, 54, 69),
    ] {
        assert!(image.pixels.iter().filter(|c| **c == color).count() > 1000);
    }
    CandlePreset::for_profile(true).apply(h.card.appearance_mut());
    assert_eq!(
        CandlePreset::matching(&h.card.appearance()),
        Some(CandlePreset::Gray)
    );
    assert_eq!(h.card.appearance().canvas, canvas);
}

#[test]
fn stock_candles_keep_neutral_wicks_borders_and_fills_on_reopen() {
    let mut h = two_directions();
    assert_eq!(
        h.card.appearance().style.chart_type,
        ChartType::HollowCandles
    );
    let image = render(&mut h);
    let count = |c| image.pixels.iter().filter(|pixel| **pixel == c).count();
    assert!(count(Color32::BLACK) > image.pixels.len() / 2);
    assert!(count(Color32::from_rgb(120, 123, 134)) > 1000);
    assert!(count(Color32::from_rgb(149, 152, 161)) > 1000);
    assert_eq!(count(Color32::from_rgb(8, 153, 129)), 0);
    assert_eq!(count(Color32::from_rgb(242, 54, 69)), 0);
}

fn png(dir: &Path, name: &str, image: &ColorImage) {
    std::fs::write(
        dir.join(format!("{name}.png")),
        export::encode_png(image).unwrap(),
    )
    .unwrap();
}

/// Run separately, with an isolated profile. No quote/account/order requests and no
/// uploads. The optional cutoff (Unix ms) lets reviewers pick a full intraday session.
#[test]
#[ignore = "local-only screenshots, requires paper IB Gateway on 4002 and DEGENVIEW_GALLERY_DIR"]
fn stock_charts_with_gateway_history() {
    use crate::model::timezone::{self, ChartTimezone};
    use crate::service::ibkr;
    use local_charts_market::venue::candles::CandleRequest;
    use local_charts_market_core::VenueSymbol;
    use local_charts_market_core::market::session::SessionMode;
    use std::time::{Duration, Instant};
    let dir = std::env::var_os("DEGENVIEW_GALLERY_DIR").expect("choose a local gallery");
    let dir = Path::new(&dir);
    let cutoff = std::env::var("LOCAL_CHARTS_PREVIEW_CUTOFF_MS")
        .ok()
        .map(|ms| ms.parse::<i64>().unwrap());
    timezone::set_active_timezone(ChartTimezone::NewYork);
    ibkr::apply(ibkr::Connection {
        host: "127.0.0.1".into(),
        port: Some(4002),
        reserved_lines: 0,
    });
    let mut desk = ColorImage::filled([2442, 1182], Color32::from_gray(48));
    for ((tf, visible), name, x, y, height, count) in [
        (ib_desk::THREE_PANES[0], "nvda-1m", 0, 0, 590, 1440),
        (ib_desk::THREE_PANES[1], "nvda-15m", 0, 592, 590, 480),
        (ib_desk::THREE_PANES[2], "nvda-weekly", 1222, 0, 1182, 265),
    ] {
        let hours = if tf.is_intraday() {
            SessionMode::Hours24
        } else {
            SessionMode::Regular
        };
        let stock_symbol = VenueSymbol::new(DataSource::Ibkr, "NVDA").in_session(hours);
        let req = match cutoff.filter(|_| tf.is_intraday()) {
            Some(end) => {
                let days = if tf == Timeframe::MINUTE_1 { 1 } else { 8 };
                CandleRequest::between(&stock_symbol, tf, end - days * 86_400_000, end, count)
            }
            None => CandleRequest::latest(&stock_symbol, tf, count),
        };
        let bars = crate::service::fetch_candles(&req).expect("NVDA history");
        eprintln!(
            "{tf} {} bars, through {}",
            bars.len(),
            bars.last().unwrap().open_time
        );
        assert!(bars.len() >= visible as usize);
        assert!(bars.iter().any(|bar| bar.close > bar.open));
        assert!(bars.iter().any(|bar| bar.close < bar.open));
        let mut h = stock(
            tf,
            bars,
            Vec2::new(1220.0, height as f32),
            visible as usize,
            true,
        );
        crate::ui::theme::install(&h.ctx, crate::ui::theme::AppTheme::Dark);
        let deadline = Instant::now() + Duration::from_secs(100);
        loop {
            h.frame();
            if h.card.pine_instances().iter().all(|script| {
                h.card.pine_status(script.id).is_some_and(|run| {
                    assert!(run.error.is_none(), "{} failed", script.name);
                    !script.name.starts_with("SMA ")
                        || (run.output.plots.len() == 4
                            && run
                                .output
                                .plots
                                .iter()
                                .all(|p| p.values.iter().next_back().flatten().is_some()))
                })
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "{tf} studies still missing");
            std::thread::sleep(Duration::from_millis(30));
        }
        let pane = render(&mut h);
        assert_eq!(pane.size, [1220, height]);
        png(dir, name, &pane);
        for (i, row) in pane.pixels.chunks_exact(1220).enumerate() {
            let start = (y + i) * desk.size[0] + x;
            desk.pixels[start..start + 1220].copy_from_slice(row);
        }
        if tf == Timeframe::MINUTE_1 {
            h.card.set_visible_candles(112);
            png(dir, "nvda-detail", &render(&mut h));
        }
    }
    png(dir, "nvda-desk", &desk);
    eprintln!("Local Charts activity {:?}", ibkr::activity());
}
