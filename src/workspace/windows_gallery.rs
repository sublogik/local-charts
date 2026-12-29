//! The public screenshots use an in-memory workspace and generated trades. No
//! provider, saved layout, local account, network client or screen capture is involved.
use super::*;
use crate::host::paper::PaperHost;
use crate::model::chart::ib_desk::{self, CandlePreset};
use crate::model::timezone::{self, ChartTimezone};
use crate::ui::render_tests::Screen;
use local_charts_market_core::Kline;
use local_charts_market_core::market::session::{SessionMode, close_ms, is_trading_day, open_ms};

const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;
const END: i64 = 1_789_392_600_000 / DAY + 4;

fn rollup(group: &[Kline]) -> Kline {
    let last = group.last().unwrap();
    Kline {
        open_time: group[0].open_time,
        close_time: last.close_time,
        open: group[0].open,
        high: group
            .iter()
            .map(|k| k.high)
            .fold(f64::NEG_INFINITY, f64::max),
        low: group.iter().map(|k| k.low).fold(f64::INFINITY, f64::min),
        close: last.close,
        volume: group.iter().map(|k| k.volume).sum(),
    }
}

// Simulate one continuous market, so all three intervals agree to the cent.
fn tape() -> [Vec<Kline>; 3] {
    let mut state = 3957u32;
    let mut noise = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state as f64 / u32::MAX as f64 - 0.5
    };
    let mut price = 88.5;
    let mut minutes = vec![];
    let mut quarters = vec![];
    let mut days = vec![];
    // Earlier sessions need only daily bars. Generate them backwards so
    // that the last close meets the first day of the intraday tape.
    let mut carry = price;
    for day in (END - 6900..END - 510).rev().filter(|d| is_trading_day(*d)) {
        let open = carry * (0.99985 + noise() * 0.031);
        days.push(Kline {
            open_time: day * DAY,
            close_time: (day + 1) * DAY - 1,
            open,
            high: carry.max(open) * 1.009,
            low: carry.min(open) * 0.991,
            close: carry,
            volume: 4_000_000. * (1. + noise()),
        });
        carry = open;
    }
    days.reverse();
    for day in (END - 510..=END).filter(|d| is_trading_day(*d)) {
        let d = (day - END) as f64;
        price += noise() * 1.3;
        let open = open_ms(day);
        let count = if day == END {
            156
        } else {
            (close_ms(day) - open) / MINUTE
        };
        let drift = 0.0007 + 0.0023 * (d / 14.5).cos() + 0.0015 * (d / 4.3).cos();
        let start = minutes.len();
        for i in 0..count {
            let t = i as f64;
            let activity = 0.6 + 1.5 * (-t / 38.0).exp() + (t / 390.0).powi(8);
            let old = price;
            let impulse = if day == END {
                match i {
                    0..=35 => 0.017,
                    36..=60 => -0.026,
                    78..=97 => 0.067,
                    111..=123 => -0.025,
                    _ => 0.012,
                }
            } else {
                0.0
            };
            let change = drift + impulse + 0.23 * activity * noise();
            price += change;
            let ts = open + i * MINUTE;
            minutes.push(Kline {
                open_time: ts,
                close_time: ts + MINUTE - 1,
                open: old,
                close: price,
                high: old.max(price) + 0.075 * activity * (noise() + 0.5),
                low: old.min(price) - 0.075 * activity * (noise() + 0.5),
                volume: ((12100.0 + 23500.0 * noise() + 115000.0 * change.abs()) * activity)
                    .round(),
            });
        }
        let session = &minutes[start..];
        quarters.extend(session.chunks(15).map(rollup));
        let mut daily = rollup(session);
        daily.open_time = day * DAY;
        daily.close_time = (day + 1) * DAY - 1;
        days.push(daily);
    }
    minutes.drain(..minutes.len() - 390);
    quarters.drain(..quarters.len() - 260);
    [minutes, quarters, days]
}

#[test]
fn windows_workspace_screenshot_uses_sample_data_only() {
    render_workspace(false);
}

#[test]
#[ignore = "Full Windows picker in context, using synthetic data"]
fn windows_futures_picker_over_workspace() {
    render_workspace(true);
}

fn render_workspace(contracts: bool) {
    if crate::ui::render_tests::gallery_dir().is_none() {
        return;
    }
    let mut workspace = test_support::empty_workspace(1);
    let mut paper = PaperHost::load(workspace.store.clone());
    let mut picker = contracts.then(SymbolPicker::sample_expiries);
    let mut screen = Screen::new(if contracts {
        egui::vec2(2560., 1392.)
    } else {
        egui::vec2(1616., 954.)
    });
    screen
        .ctx
        .data_mut(|d| d.insert_temp(egui::Id::unique("windows-edition-preview"), true));
    screen
        .ctx
        .set_pixels_per_point(if contracts { 1. } else { 1.5 });
    egui_extras::install_image_loaders(&screen.ctx);
    let views = [
        (Timeframe::MINUTE_1, 124),
        (Timeframe::MINUTE_15, 112),
        (Timeframe::DAY_1, 127),
    ];
    let series = tape();
    for bars in &series {
        assert_eq!(bars.last().unwrap().close, series[0].last().unwrap().close);
    }
    workspace.shared_timeframe = Timeframe::MINUTE_1;
    workspace.sync.symbol = true;
    workspace.sync.timeframe = false;
    workspace.sync.horizontal_position = false;
    workspace.sync.horizontal_zoom = false;
    for ((tf, count), bars) in views.into_iter().zip(series) {
        let id = workspace.fresh_id();
        let mut saved = ib_desk::stock_chart(
            id,
            DataSource::Ibkr,
            "DEMO",
            tf,
            count,
            CandlePreset::Classic,
        );
        saved.session = SessionMode::Regular;
        saved.legend_collapsed = tf.is_intraday();
        let mut chart = Chart::from_session(saved, tf);
        chart.candles = bars;
        chart.loading = false;
        workspace.charts.push(chart);
    }
    let ids: Vec<_> = workspace.charts.iter().map(|chart| chart.id).collect();
    workspace.columns = ids
        .chunks(2)
        .map(|pair| ChartColumn::new(workspace.fresh_id(), pair.to_vec()))
        .collect();
    workspace.focused = Some(ids[0]);
    workspace.watchlist_pane.set_visible(false);
    timezone::with_timezone(ChartTimezone::NewYork, || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
        for pass in 0.. {
            let output = screen.run(vec![], |ui| {
                let window = ui.max_rect();
                let ctx = ui.ctx().clone();
                egui::Panel::top("workspace_toolbar")
                    .exact_size(ui::kit::bar::HEIGHT)
                    .frame(egui::Frame::new().fill(ui::theme::chrome()))
                    .show(ui, |ui| workspace.show_toolbar(ui, &ctx));
                egui::Panel::left("tool_rail")
                    .exact_size(tool_sidebar::WIDTH)
                    .resizable(false)
                    .frame(egui::Frame::new().fill(ui::theme::chrome()))
                    .show(ui, |ui| workspace.show_tool_rail(ui));
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(ui::theme::background()))
                    .show(ui, |ui| workspace.render_grid(ui, &mut paper, window));
                if let Some(picker) = &mut picker {
                    // No quote coordinator or subscription on a gallery screen.
                    picker.show(
                        &ctx,
                        &crate::ui::chart::symbol_picker::Env {
                            replacing: Some("DEMO"),
                            quote: None,
                            on_tab: &[],
                            overlaid: &[],
                            can_overlay: true,
                            cards_on_tab: &[],
                            in_list: &[],
                        },
                    );
                }
            });
            let ready = workspace.charts.iter().all(|c| {
                c.chart.pine_instances().iter().all(|script| {
                    c.chart.pine_status(script.id).is_some_and(|run| {
                        assert!(run.error.is_none(), "{} failed", script.name);
                        c.own_timeframe != Some(Timeframe::DAY_1)
                            || !script.name.starts_with("SMA ")
                            || (run.output.plots.len() == 4
                                && run
                                    .output
                                    .plots
                                    .iter()
                                    .all(|s| s.values.last().copied().flatten().is_some()))
                    })
                })
            });
            if pass >= 5 && ready {
                // The name in the corner is off unless asked for.
                assert!(!Screen::words(&output).iter().any(|s| s == "Local Charts"));
                assert!(!Screen::words(&output).iter().any(|s| s == "DegenView"));
                assert!(
                    Screen::words(&output)
                        .iter()
                        .any(|text| text.contains("DEMO"))
                );
                if contracts {
                    assert!(Screen::words(&output).iter().any(|s| s == "MESH7"));
                    screen.save("windows-futures-workspace", output);
                } else {
                    screen.save("windows-charts", output);
                }
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "sample studies took too long"
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    });
}
