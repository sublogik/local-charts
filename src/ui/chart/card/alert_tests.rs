//! Price alerts on a whole chart: beside the price axis' labels, its drag and its plus button.

use super::canvas_tests::{Harness, SIZE, gather};
use super::*;
use crate::model::ChartCanvas;
use crate::model::alert::Way;
use crate::model::alert::line::AlertLine;
use crate::model::chart::alert_look::{self, AlertLook};
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme;
use eframe::egui::vec2;

fn alert(id: u64, price: f64) -> AlertLine {
    AlertLine {
        id,
        price,
        paused: false,
        way: Way::Both,
        percent: false,
        editable: true,
    }
}

/// Where the axis begins on a settled chart, and the price at a height.
fn axis(harness: &Harness) -> f32 {
    SIZE.x - harness.card.axis_width
}

fn y_of(harness: &mut Harness, price: f64) -> f32 {
    let at = |harness: &mut Harness, y: f32| {
        harness.pointer = Some(Pos2::new(300.0, y));
        let Some(HoverLevel::Price(price)) = harness.frame().1.hover_level else {
            panic!("not on the plot")
        };
        price
    };
    let (a, b) = (at(harness, 200.0), at(harness, 300.0));
    200.0 + ((price - a) / (b - a)) as f32 * 100.0
}

/// A chart with one alert at the middle of its scale, and the height it is at.
fn with_alert() -> (Harness, f32) {
    let mut harness = Harness::new(ChartCanvas::default());
    harness.draw();
    harness.pointer = Some(Pos2::new(300.0, 250.0));
    let Some(HoverLevel::Price(price)) = harness.frame().1.hover_level else {
        panic!("not on the plot")
    };
    harness.card.set_alert_lines(vec![alert(1, price)]);
    harness.pointer = None;
    harness.draw();
    let y = y_of(&mut harness, price);
    harness.pointer = None;
    (harness, y)
}

fn press(harness: &mut Harness, at: Pos2) {
    harness.clock += 1.0;
    harness.pointer = Some(at);
    harness.frame();
    harness.button = Some(true);
    harness.frame();
}

fn slide(harness: &mut Harness, by: Vec2) {
    let from = harness.pointer.expect("a pointer");
    for step in 1..=4 {
        harness.clock += 0.02;
        harness.pointer = Some(from + by * step as f32 / 4.0);
        harness.frame();
    }
    harness.button = Some(false);
    harness.frame();
}

#[test]
fn a_drag_of_the_axis_beside_a_triangle_scales_and_one_on_it_moves_the_alert() {
    let (mut harness, y) = with_alert();
    let edge = axis(&harness);
    press(&mut harness, Pos2::new(edge + 5.0, y));
    slide(&mut harness, vec2(0.0, 60.0));
    assert_eq!(harness.card.take_alert_moves().len(), 1);
    assert!(harness.card.prices_fit_screen(), "the scale stays");

    for beside in [Pos2::new(edge + 24.0, y), Pos2::new(edge + 5.0, y - 40.0)] {
        let (mut harness, _) = with_alert();
        press(&mut harness, beside);
        slide(&mut harness, vec2(0.0, 60.0));
        assert!(harness.card.take_alert_moves().is_empty());
        assert!(!harness.card.prices_fit_screen(), "{beside}");
    }
}

#[test]
fn the_plus_button_still_works_at_an_alerts_level() {
    let (mut harness, y) = with_alert();
    let at = Pos2::new(axis(&harness) - 10.0, y);
    harness.crosshair = Some(CrosshairInfo {
        frozen: false,
        owner_id: 1,
        x_fraction: 0.98,
        time: None,
        level: Some(HoverLevel::Price(harness.card.alert_lines[0].price)),
    });
    harness.pointer = Some(at);
    harness.frame();
    harness.clock += 1.0;
    harness.frame();
    assert!(harness.card.plus_spot().is_some());
    harness.tap = true;
    let asked = harness.frame().1.context.expect("the plus button's menu");
    assert!(asked.button.is_some());
    // Under an open pill it stands aside.
    harness.card.set_alert_open(1, true);
    harness.pointer = Some(Pos2::new(axis(&harness) - 80.0, y));
    harness.frame();
    harness.frame();
    assert!(harness.card.plus_spot().is_none());
}

#[test]
fn a_right_click_on_the_triangle_is_the_alerts_not_the_axis() {
    use crate::model::chart::context::Target;
    let (mut harness, y) = with_alert();
    harness.held_button = egui::PointerButton::Secondary;
    harness.pointer = Some(Pos2::new(axis(&harness) + 5.0, y));
    harness.frame();
    harness.tap = true;
    let mut asked = harness.frame().1.context;
    asked = asked.or(harness.frame().1.context);
    assert_eq!(
        asked.map(|request| request.target),
        Some(Target::Alert { id: 1 })
    );
}

#[test]
fn the_line_across_the_plot_follows_the_switch_and_the_triangle_stays() {
    let (mut harness, y) = with_alert();
    let edge = axis(&harness);
    let mut look = |lines| {
        alert_look::set_active(AlertLook {
            color: Some([1, 200, 3, 255]),
        });
        harness.card.appearance_mut().canvas.alert_lines = lines;
        harness.clock += 1.0;
        harness.frame();
        let drawn = gather(&harness.frame().0);
        let ink = Color32::from_rgb(1, 200, 3);
        let dashes = drawn
            .segments
            .iter()
            .filter(|(_, stroke)| stroke.color == ink)
            .count();
        let triangle = drawn.paths.iter().any(|path| {
            path.len() == 3
                && path
                    .iter()
                    .all(|at| at.x >= edge && at.x < edge + 8.0 && (at.y - y).abs() < 7.0)
        });
        (dashes > 20, triangle)
    };
    assert_eq!(look(true), (true, true));
    assert_eq!(look(false), (false, true));
    alert_look::set_active(AlertLook::DEFAULT);
}

/// A card at 100% and 150%, dark and light, with an indicator's label by the alert:
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib gallery_of_the_alerts -- --ignored`.
#[test]
#[ignore = "writes pictures; run by hand"]
fn gallery_of_the_alerts_on_the_axis() {
    if gallery_dir().is_none() {
        return;
    }
    let candles = super::canvas_tests::series(300);
    let last = candles.last().expect("candles").close;
    let _restore = theme::RestoreDefaultTheme;
    let mut canvas = ChartCanvas::default();
    canvas.indicator_price_values = true;
    for (theme_name, light) in [("dark", false), ("light", true)] {
        for scale in [1.0, 1.5] {
            for state in [
                "rest", "hover", "pinned", "dragged", "paused", "close", "nolines", "color",
            ] {
                let size = vec2(620.0, 480.0);
                let mut screen = Screen::new(size);
                screen.ctx.set_pixels_per_point(scale);
                if light {
                    screen.ctx.set_theme(egui::ThemePreference::Light);
                }
                alert_look::set_active(AlertLook {
                    color: (state == "color").then_some([255, 149, 0, 255]),
                });
                let mut card = ChartCard::default();
                card.appearance_mut().canvas = canvas.clone();
                card.appearance_mut().canvas.alert_lines = state != "nolines";
                card.set_timeframe(Timeframe::HOUR_1);
                let indicators = IndicatorConfig {
                    show_volume: true,
                    show_ema: true,
                    show_bollinger: true,
                    ..IndicatorConfig::default()
                };
                let run = |screen: &mut Screen, card: &mut ChartCard, events| {
                    let mut hover = None;
                    let output = screen.run(events, |ui| {
                        theme::sync(ui.ctx());
                        let mut drawing =
                            DrawingFrame::new(&[], crate::model::Tool::Cursor, None, 1)
                                .with_view(Timeframe::HOUR_1, false);
                        let mut replay = ReplayChartFrame {
                            selecting: false,
                            active: false,
                            picked_ms: None,
                            picked_range: None,
                        };
                        hover = card
                            .body(
                                ui,
                                "BTCUSDT",
                                &candles,
                                None,
                                None,
                                PriceScaleMode::Regular,
                                DataSource::Binance,
                                &indicators,
                                None,
                                1,
                                &mut drawing,
                                &mut replay,
                            )
                            .hover_level;
                    });
                    (output, hover)
                };
                for _ in 0..3 {
                    run(&mut screen, &mut card, Vec::new());
                }
                let mut price_at = |y: f32| {
                    let at = egui::Event::PointerMoved(Pos2::new(300.0, y));
                    match run(&mut screen, &mut card, vec![at]).1 {
                        Some(HoverLevel::Price(price)) => price,
                        _ => last,
                    }
                };
                let (free, near) = (price_at(150.0), price_at(153.0));
                let beside = price_at(300.0);
                let mut lines = vec![alert(1, free), alert(3, beside)];
                if state == "paused" {
                    lines[0].paused = true;
                    lines[0].way = Way::Down;
                }
                if state == "close" {
                    lines.push(alert(2, near));
                }
                card.set_alert_lines(lines);
                if state == "pinned" {
                    card.set_alert_open(1, true);
                    card.set_alert_open(3, true);
                }
                let mark = Pos2::new(size.x - card.axis_width + 5.0, 150.0);
                let pointed = !matches!(state, "rest" | "pinned");
                let to = if pointed {
                    mark
                } else {
                    Pos2::new(200.0, 420.0)
                };
                let mut output = None;
                for _ in 0..8 {
                    output = Some(run(
                        &mut screen,
                        &mut card,
                        vec![egui::Event::PointerMoved(to)],
                    ));
                }
                if state == "dragged" {
                    run(
                        &mut screen,
                        &mut card,
                        vec![egui::Event::PointerButton {
                            pos: mark,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        }],
                    );
                    for step in 1..=4 {
                        output = Some(run(
                            &mut screen,
                            &mut card,
                            vec![egui::Event::PointerMoved(
                                mark + vec2(0.0, 15.0 * step as f32),
                            )],
                        ));
                    }
                }
                let name = format!("alert-axis-{state}-{theme_name}-{}", (scale * 100.0) as u32);
                screen.save(&name, output.expect("a frame").0);
            }
        }
    }
    alert_look::set_active(AlertLook::DEFAULT);
}

/// The alerts' menu and the colour picker behind it, as the gallery above.
#[test]
#[ignore = "writes pictures; run by hand"]
fn gallery_of_the_alerts_menu() {
    use crate::model::chart::context::{ChartContext, Facts, Target, menu};
    if gallery_dir().is_none() {
        return;
    }
    let entries = menu(
        &ChartContext {
            chart_id: 1,
            symbol: "BTCUSDT".into(),
            title: "BTCUSDT".into(),
            source: DataSource::Binance,
            time_ms: None,
            price: None,
            target: Target::Alert { id: 1 },
        },
        &Facts {
            alert: Some(crate::model::alert::AlertState::Active),
            has_other_charts: true,
            ..Default::default()
        },
    );
    let mut screen = Screen::new(vec2(560.0, 420.0));
    let mut state = crate::ui::chart::context_menu::MenuState::default();
    let mut look = AlertLook {
        color: Some([255, 149, 0, 255]),
    };
    let mut last = None;
    for _ in 0..4 {
        last = Some(screen.run(Vec::new(), |ui| {
            theme::sync(ui.ctx());
            crate::ui::chart::context_menu::show(
                ui.ctx(),
                egui::Id::unique("alerts-menu"),
                Pos2::new(10.0, 10.0),
                &entries,
                &mut state,
                ui.ctx().content_rect(),
                None,
            );
            let anchor = Rect::from_min_size(Pos2::new(400.0, 20.0), Vec2::ZERO);
            crate::ui::alerts_color_popover(ui.ctx(), anchor, &mut look);
        }));
    }
    screen.save("alert-axis-menu", last.expect("a frame"));
}
