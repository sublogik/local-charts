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
    render_workspace(false, false);
}

#[test]
#[ignore = "Full Windows picker in context, using synthetic data"]
fn windows_futures_picker_over_workspace() {
    render_workspace(true, false);
}

#[test]
#[ignore = "Windows workspace with a generated watchlist"]
fn windows_workspace_with_watchlist_uses_sample_data_only() {
    render_workspace(false, true);
}

fn offline_workspace() -> ChartWorkspace {
    let store = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
    let book = WatchlistQuoteBook::default();
    ChartWorkspace::empty(
        1,
        Timeframe::MINUTE_1,
        Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
        book.clone(),
        WatchlistQuoteCoordinator::offline(book),
        store,
    )
}

// Feed the production sidebar directly so it cannot schedule a company,
// quote or history request. DEMO shares its last close and history with
// the three charts. All remaining rows are fabricated examples.
fn sample_watchlist(days: &[Kline]) -> impl FnMut(&mut egui::Ui) + use<> {
    use crate::model::watchlist::{
        Watchlist,
        quote::{Freshness, WatchlistQuote},
    };
    use crate::ui::watchlist::{
        sidebar::{self, WatchlistSidebarInput},
        values::{Extra, History},
    };
    use local_charts_market_core::market::trend::Trend;

    let now = crate::clock::now_ms();
    let today = crate::model::chart::events::new_york(now).0;
    let last_bar = days.last().unwrap();
    let change = last_bar.close - days[days.len() - 2].close;
    let names = [
        ("DEMO", "Sample", last_bar.close, change),
        ("ALDR", "Alder Systems", 128.03, 6.37),
        ("TILA", "Tilia Networks", 114.39, -1.80),
        ("LYNX", "Lynx Robotics", 48.13, 4.12),
        ("KMET", "Komet Solar", 44.99, -0.42),
        ("BRCH", "Birch Semiconductors", 136.83, 2.18),
        ("ORBN", "Orbit North", 71.24, -1.16),
        ("WLDG", "Wildgrove", 15.36, 0.20),
        ("FLNT", "Flint Materials", 48.72, -1.14),
        ("VYNE", "Vyne Analytics", 82.94, 3.69),
        ("ABRG", "Arbor Grid", 161.20, -5.42),
    ];
    let mut list = Watchlist::new("Favorites");
    let mut quotes = HashMap::new();
    let mut trends = HashMap::new();
    let mut section = None;
    for (i, (symbol, name, last, change)) in names.into_iter().enumerate() {
        if i == 0 || i == 5 {
            section = Some(
                list.add_section(if i == 0 { "Core" } else { "On watch" }, None)
                    .unwrap()
                    .id,
            );
        }
        let item = WatchlistInstrument::from_market(
            DataSource::Ibkr,
            &format!("{symbol} — {name}"),
            symbol,
        );
        let key = item.instrument.key();
        quotes.insert(
            key.clone(),
            WatchlistQuote {
                last: Some(last),
                change: Some(change),
                change_percent: Some(100.0 * change / (last - change)),
                volume: Some(if i == 0 {
                    last_bar.volume
                } else {
                    1_200_000. + 135_000. * i as f64
                }),
                timestamp_ms: Some(now),
                freshness: Freshness::Live,
                ..Default::default()
            },
        );
        let trace = days[days.len() - 22..]
            .iter()
            .enumerate()
            .map(|(j, bar)| {
                if i == 0 {
                    bar.close as f32
                } else {
                    let t = (21 - j) as f64;
                    (last - change * (t / 12. + 0.35 * (t * (0.4 + i as f64 / 12.)).sin())) as f32
                }
            })
            .collect();
        trends.insert(key, Trend::Ready(trace));
        list.add(item, section).unwrap();
    }
    let focus = list.instruments().next().unwrap().instrument.clone();
    let history = HashMap::from([(
        focus.key(),
        History {
            bars: days.into(),
            fetched_ms: now,
        },
    )]);
    let mut state = WatchlistSidebarState::default();
    move |ui| {
        sidebar::show(
            ui,
            &mut state,
            &WatchlistSidebarInput {
                lists: std::slice::from_ref(&list),
                flags: &Default::default(),
                quote: &|id| quotes.get(&id.key()).cloned(),
                trends: &trends,
                focused_market: Some(&focus),
                load_failed: false,
                error: None,
                import_report: None,
                fundamentals: &|_| None,
                volume: &|_| None,
                today,
                extra: Extra {
                    now_ms: Some(now),
                    history: Some(&history),
                    ..Default::default()
                },
            },
        );
    }
}

fn render_workspace(contracts: bool, watchlist: bool) {
    if crate::ui::render_tests::gallery_dir().is_none() {
        return;
    }
    let series = tape();
    let _clock = crate::clock::stopped::Stopped::new(series[0].last().unwrap().close_time - 21_000);
    let mut sidebar = watchlist.then(|| sample_watchlist(&series[2]));
    let mut workspace = offline_workspace();
    let mut paper = PaperHost::load(workspace.store.clone());
    let mut picker = contracts.then(SymbolPicker::sample_expiries);
    let mut screen = Screen::new(if contracts {
        egui::vec2(2560., 1392.)
    } else if watchlist {
        egui::vec2(1934., 954.)
    } else {
        egui::vec2(1616., 954.)
    });
    egui_extras::install_image_loaders(&screen.ctx);
    screen
        .ctx
        .data_mut(|d| d.insert_temp(egui::Id::unique("windows-edition-preview"), true));
    screen
        .ctx
        .set_pixels_per_point(if contracts { 1. } else { 1.5 });
    let views = [
        (Timeframe::MINUTE_1, 124),
        (Timeframe::MINUTE_15, 112),
        (Timeframe::DAY_1, 127),
    ];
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
        chart.candles = bars.into();
        chart.provided_ms = Some(crate::clock::now_ms());
        chart.loading = false;
        workspace.charts.push(chart);
    }
    let ids: Vec<_> = workspace.charts.iter().map(|chart| chart.id).collect();
    workspace.columns = ids
        .chunks(2)
        .map(|pair| ChartColumn::new(workspace.fresh_id(), pair.to_vec()))
        .collect();
    workspace.focused = Some(ids[0]);
    workspace.watchlist_pane.set_visible(watchlist);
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
                let mut actions = Vec::new();
                workspace.show_chart_status(ui, &mut actions);
                egui::Panel::left("tool_rail")
                    .exact_size(tool_sidebar::WIDTH)
                    .resizable(false)
                    .frame(egui::Frame::new().fill(ui::theme::chrome()))
                    .show(ui, |ui| workspace.show_tool_rail(ui));
                workspace.show_quick_access(ui, &mut actions);
                if let Some(draw) = &mut sidebar {
                    egui::Panel::right("watchlist")
                        .exact_size(318.)
                        .frame(egui::Frame::new().fill(ui::theme::chrome()))
                        .show(ui, draw);
                }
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
                                    .all(|s| s.values.iter().next_back().flatten().is_some()))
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
                } else if watchlist {
                    assert!(Screen::words(&output).iter().any(|s| s.contains("ALDR")));
                    screen.save("windows-charts-watchlist", output);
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
