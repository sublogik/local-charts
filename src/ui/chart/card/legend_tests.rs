use super::canvas_tests::{Harness, wait_for_run};
use super::snapshot_tests::{input, settled};
use super::*;
use crate::model::BuiltIn;
use crate::model::chart::canvas::ChartCanvas;
use crate::model::chart::context::Target;
use crate::ui::chart::indicator_action::Action;
use eframe::egui::{self, Pos2, Shape, Vec2};

const PANE: &str = "//@version=6\nindicator(\"Oscillator\", shorttitle = \"Osc\")\n\
                    length = input.int(14, \"Length\")\nplot(close)\n";

fn with_ema() -> Harness {
    let mut harness = Harness::new(ChartCanvas::default());
    harness.indicators.show_ema = true;
    harness.draw();
    harness
}

/// Where `words` are written in a fresh frame, when they are.
fn find(harness: &mut Harness, words: &str) -> Option<Pos2> {
    let (drawn, _) = harness.draw();
    drawn
        .texts
        .iter()
        .find(|(_, text, _)| text == words)
        .map(|(at, ..)| *at)
}

fn at(harness: &mut Harness, words: &str) -> Pos2 {
    find(harness, words).unwrap_or_else(|| panic!("{words} is not written"))
}

/// A press and release at `point`, and what the chart reported for that frame.
fn tap(harness: &mut Harness, point: Pos2) -> ChartPointer {
    harness.pointer = Some(point);
    harness.frame();
    harness.frame();
    harness.tap = true;
    harness.frame().1
}

#[test]
fn a_row_names_the_indicator_its_inputs_and_the_last_value() {
    let mut harness = with_ema();
    let last = crate::model::ema(&harness.candles, harness.indicators.ema_period)
        .last()
        .copied()
        .flatten()
        .expect("a warm average");
    let value = harness.card.price_format().format(last);
    for words in ["EMA", "20 close", value.as_str()] {
        at(&mut harness, words);
    }
    use crate::model::indicators::intervals::{Intervals, Rule};
    BuiltIn::Ema.set_rule(
        &mut harness.indicators,
        Rule {
            intervals: Intervals::Only([Timeframe::HOUR_1].into()),
            link: None,
        },
    );
    harness.card.set_timeframe(Timeframe::MINUTE_5);
    at(&mut harness, "EMA");
    assert!(
        find(&mut harness, &value).is_none(),
        "the hidden row has no stale value"
    );
    harness.card.set_timeframe(Timeframe::HOUR_1);
    at(&mut harness, &value);
}

#[test]
fn a_hidden_pane_script_keeps_its_pane_and_row_and_does_not_run() {
    let mut harness = Harness::new(ChartCanvas::default());
    let id = harness.card.add_pine_instance(None, "Saved name", PANE);
    wait_for_run(&mut harness, id);
    at(&mut harness, "Osc");
    at(&mut harness, "14");

    harness.card.set_pine_visible(id, false);
    harness.draw();
    assert_eq!(harness.card.pane_count(), 1, "the pane stays");
    assert!(harness.card.pine_status(id).is_none(), "nothing runs");
    at(&mut harness, "Osc");
}

#[test]
fn folding_leaves_only_the_toggle_with_the_count() {
    let mut harness = with_ema();
    harness.indicators.show_volume = true;
    at(&mut harness, "EMA");
    let toggle = harness.card.legend_toggle.expect("a toggle").center();
    tap(&mut harness, toggle);
    assert!(harness.card.legend_collapsed());
    assert_eq!(find(&mut harness, "EMA"), None);
    at(&mut harness, "2");
}

#[test]
fn a_click_selects_and_a_second_one_asks_for_the_settings() {
    let mut harness = with_ema();
    let name = at(&mut harness, "EMA") + Vec2::new(4.0, 6.0);
    let first = tap(&mut harness, name);
    assert_eq!(
        first.overlay_action,
        Some(Action::Select(IndicatorKey::BuiltIn(BuiltIn::Ema)))
    );
    assert!(!first.clicked, "the chart under the row is not clicked");
    harness.tap = true;
    let (_, second) = harness.frame();
    assert!(matches!(
        second.overlay_action,
        Some(Action::OpenSettings(IndicatorKey::BuiltIn(BuiltIn::Ema), _))
    ));
}

#[test]
fn vrvp_has_a_selectable_legend_row_and_dedicated_settings_when_hidden_too() {
    let mut harness = Harness::new(ChartCanvas::default());
    BuiltIn::Vrvp.set_applied(&mut harness.indicators, true);
    BuiltIn::Vrvp.toggle_visible(&mut harness.indicators);
    let name = at(&mut harness, "VRVP") + Vec2::new(4.0, 6.0);
    let first = tap(&mut harness, name);
    assert_eq!(
        first.overlay_action,
        Some(Action::Select(IndicatorKey::BuiltIn(BuiltIn::Vrvp)))
    );
    harness.tap = true;
    let (_, second) = harness.frame();
    assert!(matches!(
        second.overlay_action,
        Some(Action::OpenSettings(
            IndicatorKey::BuiltIn(BuiltIn::Vrvp),
            _
        ))
    ));
}

#[test]
fn a_drag_begun_on_a_row_does_not_pan_the_chart() {
    let mut harness = with_ema();
    let name = at(&mut harness, "EMA") + Vec2::new(4.0, 6.0);
    let before = format!("{:?}", harness.card.viewport);
    harness.pointer = Some(name);
    harness.frame();
    harness.button = Some(true);
    harness.frame();
    harness.pointer = Some(name + Vec2::new(160.0, 40.0));
    harness.frame();
    harness.button = Some(false);
    harness.draw();
    assert_eq!(format!("{:?}", harness.card.viewport), before);
}

#[test]
fn a_right_click_on_a_row_opens_the_menu_of_its_indicator() {
    let mut harness = with_ema();
    let name = at(&mut harness, "EMA") + Vec2::new(4.0, 6.0);
    harness.held_button = egui::PointerButton::Secondary;
    tap(&mut harness, name);
    let (_, pointer) = harness.frame();
    assert_eq!(
        pointer.context.map(|request| request.target),
        Some(Target::Indicator {
            key: IndicatorKey::BuiltIn(BuiltIn::Ema)
        })
    );
}

#[test]
fn a_secondary_click_on_chart_values_or_a_hidden_title_opens_status_settings() {
    let mut harness = Harness::new(ChartCanvas::default());
    harness.card.set_top_inset(HEADER_HEIGHT);
    harness.held_button = egui::PointerButton::Secondary;
    harness.draw();
    let plot = harness.card.probe.expect("plot").plot;
    let heading = plot.left_top() + Vec2::new(42., 9.);
    let values = heading + Vec2::new(0., HEADER_HEIGHT);
    let assert_status = |pointer: ChartPointer| {
        let request = pointer.context.expect("status context");
        assert_eq!(request.target, Target::StatusLine);
        assert_eq!((request.price, request.time_ms), (None, None));
    };
    assert_status(tap(&mut harness, values));
    let canvas = &mut harness.card.appearance_mut().canvas;
    canvas.ohlc_readout = false;
    canvas.status_line.symbol_title = false;
    canvas.status_line.logo = false;
    canvas.status_line.interval = false;
    canvas.status_line.exchange = false;
    canvas.status_line.market_session = false;
    canvas.status_line.bar_change = false;
    assert_status(tap(&mut harness, heading));
    assert_eq!(
        tap(&mut harness, values).context.map(|r| r.target),
        Some(Target::Background)
    );
    harness.tool = crate::model::Tool::TrendLine;
    assert!(tap(&mut harness, heading).context.is_none());
}

#[test]
#[ignore = "the status menu over a chart with synthetic candles"]
fn gallery_of_status_line_menu() {
    use crate::model::chart::context::{ChartContext, Facts, menu};
    use crate::ui::chart::context_menu;
    use crate::ui::render_tests::{Screen, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    let mut screen = Screen::new(egui::vec2(800., 530.));
    screen.ctx.data_mut(|data| {
        data.insert_temp(egui::Id::unique("windows-edition-preview"), true);
    });
    let (source, symbol) = (DataSource::Ibkr, "DEMO");
    let mut card = ChartCard::default();
    card.set_timeframe(Timeframe::MINUTE_5);
    card.set_top_inset(HEADER_HEIGHT);
    card.appearance_mut().canvas.status_line.title_format =
        crate::model::chart::canvas::TitleFormat::SymbolAndName;
    card.set_listing(Some(StockListing {
        company: "Example Corp.".into(),
        exchange: Some("NASDAQ".into()),
    }));
    let mut last: f64 = 127.;
    let mut seed = 241u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(seed) / f64::from(u32::MAX)
    };
    let candles: Vec<Kline> = (0..140)
        .map(|index| {
            let open = last;
            let open_time = 1_787_220_000_000 + index * 300_000;
            last += random() * 1.35 - 0.64 + (index as f64 * 0.145).cos() * 0.14;
            Kline {
                open_time,
                close_time: open_time + 299_999,
                open,
                high: open.max(last) + random() * 0.42,
                low: open.min(last) - random() * 0.42,
                close: last,
                volume: (12_000. + random() * 35_000.).round(),
            }
        })
        .collect();
    for actions in [false, true] {
        let entries = menu(
            &ChartContext {
                chart_id: 1,
                source,
                symbol: symbol.to_owned(),
                title: symbol.to_owned(),
                time_ms: None,
                price: Some(last),
                target: if actions {
                    Target::SymbolActions
                } else {
                    Target::StatusLine
                },
            },
            &Facts {
                canvas: card.appearance().canvas,
                can_remove: true,
                financials: true,
                has_other_charts: true,
                ..Facts::default()
            },
        );
        let mut state = context_menu::MenuState::default();
        let mut output = None;
        let mut title_row = egui::Pos2::ZERO;
        for frame in 0..12 {
            let mut events = vec![];
            if actions {
                events.push(egui::Event::PointerMoved(egui::pos2(78., 15.)));
            } else if frame == 5 {
                let drawn = output.take().expect("the first menu");
                title_row = Screen::rect_of(&drawn, "Title format")
                    .expect("title menu")
                    .center();
                screen.save("chart-status-line", drawn);
                events.push(egui::Event::PointerMoved(title_row));
            } else if frame == 6 || frame == 7 {
                events.push(egui::Event::PointerButton {
                    pos: title_row,
                    button: egui::PointerButton::Primary,
                    pressed: frame == 6,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            output = Some(screen.run(events, |ui| {
                let top = ui.available_rect_before_wrap().min + egui::vec2(3., 2.);
                let header =
                    Rect::from_min_size(top, egui::vec2(ui.available_width() - 6., HEADER_HEIGHT));
                let mut drawing = DrawingFrame::new(&[], crate::model::Tool::Cursor, None, 1);
                let mut replay = ReplayChartFrame {
                    selecting: false,
                    active: false,
                    picked_ms: None,
                    picked_range: None,
                };
                card.body(
                    ui,
                    symbol,
                    &candles,
                    None,
                    None,
                    PriceScaleMode::Regular,
                    source,
                    &IndicatorConfig::default(),
                    None,
                    1,
                    &mut drawing,
                    &mut replay,
                );
                let mut title = ui.new_child(egui::UiBuilder::new().max_rect(header));
                card.header(
                    &mut title,
                    symbol,
                    source,
                    &candles,
                    false,
                    false,
                    &[],
                    &mut ChartCardAction::default(),
                    1,
                );
                let _ = context_menu::show(
                    ui.ctx(),
                    egui::Id::unique("status-preview"),
                    top + egui::vec2(127., 52.),
                    &entries,
                    &mut state,
                    ui.ctx().content_rect(),
                    None,
                );
            }));
        }
        let output = output.expect("menu drawn");
        if actions {
            assert!(
                Screen::words(&output)
                    .iter()
                    .any(|word| word == "Symbol info…")
            );
            screen.save("chart-symbol-actions", output);
            continue;
        }
        assert!(
            Screen::words(&output)
                .iter()
                .any(|text| text == "Symbol and name")
        );
        screen.save("chart-title-format", output);
    }
}

#[test]
fn the_status_line_switches_take_names_inputs_and_values_out_of_the_rows() {
    use crate::model::chart::canvas::StatusItem;
    let mut harness = with_ema();
    let toggle = |harness: &mut Harness, item| {
        let mut appearance = harness.card.appearance();
        appearance.canvas.toggle(item);
        harness.card.set_appearance(appearance);
    };
    toggle(&mut harness, StatusItem::Inputs);
    assert_eq!(find(&mut harness, "20 close"), None);
    at(&mut harness, "EMA");
    toggle(&mut harness, StatusItem::Inputs);
    // Without the names there is nothing for the inputs to follow.
    toggle(&mut harness, StatusItem::Titles);
    assert_eq!(find(&mut harness, "EMA"), None);
    assert_eq!(find(&mut harness, "20 close"), None);
}

#[test]
fn a_picture_starts_its_rows_at_the_top_of_the_plot() {
    let mut harness = with_ema();
    // The live chart has a header over the plot's top; a picture has none.
    harness.card.set_top_inset(45.0);
    let (_, rect) = settled(&mut harness);
    let screen = crate::ui::render_tests::Screen::new(rect.size());
    let mut output = screen.ctx.run_ui(Default::default(), |ui| {
        harness
            .card
            .paint_snapshot(ui.painter(), rect, &input(&harness, false))
            .expect("a picture");
    });
    output.textures_delta.clear();
    let row = output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.job.text == "EMA" => Some(text.pos),
            _ => None,
        })
        .expect("the row is in the picture");
    // The values line, then the first row: no gap the height of a header.
    assert!(row.y - rect.top() < 45.0, "{row:?} in {rect:?}");
}

#[test]
fn the_volume_is_written_once() {
    let mut harness = with_ema();
    let written = |harness: &mut Harness| {
        let (drawn, _) = harness.draw();
        drawn
            .texts
            .iter()
            .filter(|(_, text, _)| text.starts_with("Vol"))
            .count()
    };
    assert_eq!(written(&mut harness), 1, "on the values line");
    use crate::model::chart::canvas::StatusItem;
    harness
        .card
        .appearance_mut()
        .canvas
        .toggle(StatusItem::Volume);
    assert_eq!(
        written(&mut harness),
        0,
        "the volume switch is independent of OHLC"
    );
    harness
        .card
        .appearance_mut()
        .canvas
        .toggle(StatusItem::Volume);
    harness
        .card
        .appearance_mut()
        .canvas
        .toggle(StatusItem::ChartValues);
    assert_eq!(written(&mut harness), 1, "volume can remain without OHLC");
    harness
        .card
        .appearance_mut()
        .canvas
        .toggle(StatusItem::ChartValues);
    harness.indicators.show_volume = true;
    assert_eq!(written(&mut harness), 1, "in its own row");
}

#[test]
fn a_market_that_states_no_volume_reads_none_in_the_volume_row() {
    let mut harness = Harness::new(ChartCanvas::default());
    harness.indicators.show_volume = true;
    let last = harness.candles.last().expect("candles").volume;
    let value = crate::model::watchlist::quote::compact_number(last);
    at(&mut harness, &value);

    // The legend gets volume directly from the candle, even when there
    // are no computed indicator series. Keep the separate readout off.
    use crate::model::chart::canvas::StatusItem;
    use crate::model::indicators::intervals::{Intervals, Rule};
    harness
        .card
        .appearance_mut()
        .canvas
        .toggle(StatusItem::Volume);
    BuiltIn::Volume.set_rule(
        &mut harness.indicators,
        Rule {
            intervals: Intervals::Only([Timeframe::HOUR_1].into()),
            link: None,
        },
    );
    harness.card.set_timeframe(Timeframe::MINUTE_5);
    at(&mut harness, "Vol");
    assert_eq!(find(&mut harness, &value), None);
    harness.card.set_timeframe(Timeframe::HOUR_1);
    at(&mut harness, &value);
    harness.card.set_market_volume(false);
    at(&mut harness, "Vol");
    assert_eq!(find(&mut harness, &value), None, "the row stays, unread");
}

#[test]
fn the_settings_are_asked_for_at_the_gear_that_was_pressed() {
    let mut harness = Harness::new(ChartCanvas::default());
    let id = harness.card.add_pine_instance(None, "Saved name", PANE);
    wait_for_run(&mut harness, id);
    let name = at(&mut harness, "Osc") + Vec2::new(4.0, 6.0);
    harness.pointer = Some(name);
    harness.draw();
    let pill = harness
        .card
        .legend_rects()
        .iter()
        .copied()
        .find(|rect| rect.contains(name))
        .expect("the row under the pointer");
    // Eye, gear, bin and menu, 28 points each: the gear is the third from the right.
    let gear = pill.right_center() - Vec2::new(28.0 * 2.5, 0.0);
    let asked = tap(&mut harness, gear).overlay_action;
    let Some(Action::ConfigureScript(asked, anchor)) = asked else {
        panic!("{asked:?}");
    };
    assert_eq!(asked, id);
    assert!(
        anchor.contains(gear) && anchor.width() <= 28.0,
        "{anchor:?}"
    );
}

#[test]
fn a_separate_study_can_fold_without_a_price_overlay_and_counts_toward_the_total() {
    let mut harness = Harness::new(ChartCanvas::default());
    let id = harness.card.add_pine_instance(None, "Saved name", PANE);
    wait_for_run(&mut harness, id);
    // A pane-only chart obeys the same saved collapse setting as the rest of its grid.
    harness.card.set_legend_collapsed(true);
    assert_eq!(find(&mut harness, "Osc"), None);
    assert!(harness.card.legend_toggle.is_some());
    assert_eq!(find(&mut harness, "1"), None);

    harness.indicators.show_ema = true;
    assert_eq!(
        find(&mut harness, "Osc"),
        None,
        "folding hides the pane's row"
    );
    at(&mut harness, "2");
    harness.indicators.show_volume = true;
    at(&mut harness, "3");
}

#[test]
fn removing_the_last_price_row_leaves_a_way_to_expand_the_pane_or_open_the_menu() {
    let mut harness = with_ema();
    let id = harness.card.add_pine_instance(None, "Saved name", PANE);
    wait_for_run(&mut harness, id);
    let toggle = harness.card.legend_toggle.expect("a toggle").center();
    tap(&mut harness, toggle);
    assert_eq!(find(&mut harness, "Osc"), None);

    harness.indicators.show_ema = false;
    assert_eq!(find(&mut harness, "Osc"), None);
    let more = harness
        .card
        .legend_rects()
        .last()
        .expect("legend actions")
        .center();
    let click = tap(&mut harness, more);
    assert!(!click.clicked);
    assert_eq!(
        harness.frame().1.context.map(|request| request.target),
        Some(Target::Legends)
    );
    assert!(harness.card.legend_collapsed());
    let toggle = harness
        .card
        .legend_toggle
        .expect("pane-only toggle")
        .center();
    tap(&mut harness, toggle);
    at(&mut harness, "Osc");
    harness.card.remove_pine_instance(id);
    harness.draw();
    assert!(harness.card.legend_toggle.is_none());
}

#[test]
fn the_chart_under_the_legend_sees_no_pointer() {
    let mut harness = with_ema();
    let name = at(&mut harness, "EMA") + Vec2::new(4.0, 6.0);
    harness.pointer = Some(name);
    harness.draw();
    let pill = harness.card.legend_rects()[0];
    // Across the row's name and buttons, and along the pill's edges.
    for y in [pill.top() + 0.5, name.y, pill.bottom() - 0.5] {
        let mut x = pill.left() + 1.0;
        while x < pill.right() {
            harness.pointer = Some(Pos2::new(x, y));
            harness.frame();
            let (_, pointer) = harness.frame();
            assert!(pointer.on_control, "on the pill at {x},{y}");
            assert!(pointer.crosshair(1).is_none(), "at {x},{y}");
            x += 3.0;
        }
    }
}

/// Presses at `from`, drags to `to` and lets go there; what the chart reported with the pointer at
/// `to` and the button still down.
fn drag(harness: &mut Harness, from: Pos2, to: Pos2) -> ChartPointer {
    harness.pointer = Some(from);
    harness.frame();
    harness.button = Some(true);
    harness.frame();
    for step in 1..=6 {
        harness.pointer = Some(from + (to - from) * (step as f32 / 6.0));
        harness.frame();
    }
    let held = harness.frame().1;
    harness.button = Some(false);
    harness.frame();
    harness.frame();
    held
}

#[test]
fn a_drawing_dragged_over_the_legend_is_finished() {
    let mut harness = with_ema();
    let row = at(&mut harness, "EMA");
    let plot = row + Vec2::new(200.0, 160.0);
    harness.tool = crate::model::Tool::TrendLine;
    // Let go on a row.
    let held = drag(&mut harness, plot, row);
    assert_eq!(harness.commands.len(), 1, "the line ends on the row");
    assert!(!held.on_control, "the chart still has the pointer");
    assert!(held.crosshair(1).is_some());

    // Across a row and out again, which draws another.
    harness.pointer = Some(plot);
    harness.frame();
    harness.button = Some(true);
    harness.frame();
    for at in [row, row + Vec2::new(120.0, 90.0)] {
        harness.pointer = Some(at);
        harness.frame();
        harness.frame();
    }
    harness.button = Some(false);
    harness.frame();
    assert_eq!(harness.commands.len(), 2);

    // Placed by clicks: the second one lands on the row, and the row does not answer it.
    tap(&mut harness, plot);
    harness.pointer = Some(row);
    for _ in 0..3 {
        assert!(!harness.frame().1.on_control);
    }
    harness.tap = true;
    let clicked = harness.frame().1;
    assert_eq!(
        harness.commands.len(),
        3,
        "the line ends where it was clicked"
    );
    assert!(clicked.overlay_action.is_none());
    harness.draw();

    // A press on a row is the row's, wherever it is let go.
    let held = drag(&mut harness, row, plot);
    assert!(held.on_control);
    assert_eq!(harness.commands.len(), 3, "nothing is drawn from a row");
}

#[test]
fn the_chart_under_the_plot_buttons_sees_no_pointer() {
    let mut harness = with_ema();
    let id = harness.card.add_pine_instance(None, "Saved name", PANE);
    wait_for_run(&mut harness, id);
    harness.draw();
    let chart = egui::Rect::from_min_size(Pos2::ZERO, harness.size);
    let mut pressed = 0;
    // The navigation group shows with the pointer anywhere on the chart, a pane's buttons with
    // it in the pane.
    for over in [chart.center(), chart.center_bottom() - Vec2::new(0.0, 60.0)] {
        harness.pointer = Some(over);
        for _ in 0..20 {
            // The buttons fade in, which takes time.
            harness.clock += 0.1;
            harness.frame();
        }
        for button in harness.card.plot_controls.clone() {
            harness.pointer = Some(button.center());
            harness.frame();
            let (_, pointer) = harness.frame();
            assert!(pointer.on_control, "on {button:?}");
            assert!(pointer.crosshair(1).is_none(), "on {button:?}");
            pressed += 1;
        }
    }
    assert!(pressed >= 3, "the group and the pane's buttons: {pressed}");
}
