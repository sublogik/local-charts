//! What an indicator draws answers the pointer, as on TradingView: a click selects it, a double
//! click opens its settings, a right-click its menu, and a middle click takes it off. Its lines
//! and marks are targets, its fills and backgrounds are not, and a drawing on top comes first.

use super::canvas_tests::{Drawn, Harness, wait_for_run};
use super::*;
use crate::model::chart::canvas::ChartCanvas;
use crate::model::chart::context::Target;
use crate::model::drawings::DrawingCommand;
use crate::model::{Anchor, BuiltIn, CursorMode, Drawing, IndicatorKey, Tool};
use crate::ui::chart::indicator_action::Action;
use crate::ui::theme;
use eframe::egui::{PointerButton, Pos2, pos2};

fn harness() -> Harness {
    let mut harness = Harness::new(ChartCanvas::default());
    harness.held_button = PointerButton::Middle;
    harness.draw();
    harness
}

fn middle_click(harness: &mut Harness, at: Pos2) -> Option<Action> {
    harness.pointer = Some(at);
    harness.frame();
    harness.frame();
    harness.tap = true;
    harness.frame().1.overlay_action
}

fn drawn(harness: &mut Harness) -> Drawn {
    harness.draw().0
}

/// The middle of the line segment of `colour` nearest three quarters across the plot, clear of the
/// legend on its left.
fn on_segment(harness: &mut Harness, colour: egui::Color32) -> Pos2 {
    let across = harness.size.x * 0.75;
    drawn(harness)
        .segments
        .iter()
        .filter(|(_, stroke)| stroke.color == colour)
        .map(|([a, b], _)| a.lerp(*b, 0.5))
        .min_by(|a, b| (a.x - across).abs().total_cmp(&(b.x - across).abs()))
        .expect("the line is drawn")
}

#[test]
fn an_average_is_taken_off_where_its_line_is_and_nowhere_else() {
    let mut harness = harness();
    harness.indicators.show_ema = true;
    let on = on_segment(&mut harness, theme::EMA);
    assert_eq!(middle_click(&mut harness, on + egui::vec2(0.0, 40.0)), None);
    assert_eq!(
        middle_click(&mut harness, on),
        Some(Action::Remove(BuiltIn::Ema))
    );
}

#[test]
fn volume_is_taken_off_at_its_bars() {
    let mut harness = harness();
    harness.indicators.show_volume = true;
    let plot = {
        harness.draw();
        harness.card.probe.expect("a plot").plot
    };
    // Every bar stands on the plot's foot.
    let bar = drawn(&mut harness)
        .rects
        .iter()
        .map(|(rect, _)| *rect)
        .find(|rect| {
            (rect.bottom() - plot.bottom()).abs() < 0.5
                && rect.center().x > plot.center().x
                && rect.height() > 8.0
        })
        .expect("a volume bar");
    assert_eq!(
        middle_click(&mut harness, pos2(bar.center().x, bar.bottom() - 3.0)),
        Some(Action::Remove(BuiltIn::Volume))
    );
}

#[test]
fn a_scripts_plot_is_a_target_on_the_chart_and_in_its_pane() {
    for source in [
        "//@version=6\nindicator(\"Over\", overlay = true)\nplot(close * 1.002, linewidth = 2)\n",
        "//@version=6\nindicator(\"Under\")\nplot(close)\n",
    ] {
        let mut harness = harness();
        let id = harness.card.add_pine_instance(None, "Script", source);
        wait_for_run(&mut harness, id);
        let across = harness.size.x * 0.75;
        // The plot is the longest path drawn.
        let paths = drawn(&mut harness).paths;
        let path = paths
            .iter()
            .max_by_key(|path| path.len())
            .expect("the plot");
        let on = path
            .windows(2)
            .map(|pair| pair[0].lerp(pair[1], 0.5))
            .min_by(|a, b| (a.x - across).abs().total_cmp(&(b.x - across).abs()))
            .expect("a segment");
        assert_eq!(
            middle_click(&mut harness, on),
            Some(Action::RemoveScript(id)),
            "{source}"
        );
    }
}

#[test]
fn a_background_is_no_target() {
    let mut harness = harness();
    let id = harness.card.add_pine_instance(
        None,
        "Shade",
        "//@version=6\nindicator(\"Shade\", overlay = true)\nbgcolor(color.red)\n",
    );
    wait_for_run(&mut harness, id);
    harness.draw();
    let plot = harness.card.probe.expect("a plot").plot;
    assert_eq!(middle_click(&mut harness, plot.center()), None);
}

#[test]
fn a_drawing_on_top_goes_first() {
    let mut harness = harness();
    harness.indicators.show_ema = true;
    let on = on_segment(&mut harness, theme::EMA);
    let probe = harness.card.probe.expect("a plot");
    let share = f64::from((probe.plot.bottom() - on.y) / probe.plot.height());
    let price = probe.minimum + share * (probe.maximum - probe.minimum);
    let line = Drawing::build(
        Tool::HorizontalLine,
        7,
        &[Anchor {
            time_ms: harness.candles[0].open_time,
            price,
        }],
        Tool::HorizontalLine.default_style(),
    )
    .expect("a line");
    harness.drawings = vec![line];
    assert_eq!(middle_click(&mut harness, on), None);
    assert_eq!(harness.commands, [DrawingCommand::Remove(7)]);
}

#[test]
fn demonstration_takes_nothing_off() {
    let mut harness = harness();
    harness.indicators.show_ema = true;
    let on = on_segment(&mut harness, theme::EMA);
    harness.card.set_cursor_mode(CursorMode::Demonstration);
    assert_eq!(middle_click(&mut harness, on), None);
}

#[test]
fn bollinger_is_taken_off_at_its_bands_but_not_inside_them() {
    let mut harness = harness();
    harness.indicators.show_bollinger = true;
    let rail = theme::with_alpha_byte(theme::BOLLINGER, 180);
    let on = on_segment(&mut harness, rail);
    // At the same bar: the other band, and half way from one to the middle line.
    let other = drawn(&mut harness)
        .segments
        .iter()
        .filter(|(_, stroke)| stroke.color == rail)
        .map(|([a, b], _)| a.lerp(*b, 0.5))
        .filter(|at| (at.x - on.x).abs() < 0.5)
        .max_by(|a, b| (a.y - on.y).abs().total_cmp(&(b.y - on.y).abs()))
        .expect("the other band");
    let inside = on.lerp(other, 0.25);
    assert!((inside.y - on.y).abs() > 8.0, "bands {on:?} and {other:?}");
    assert_eq!(middle_click(&mut harness, inside), None);
    assert_eq!(
        middle_click(&mut harness, on),
        Some(Action::Remove(BuiltIn::Bollinger))
    );
}

/// Where two indicators meet, the one painted on top goes: the built-ins are over a script unless
/// it, or the user, puts it in front of the chart.
#[test]
fn the_indicator_painted_on_top_goes() {
    for (declaration, script_on_top) in [("", false), (", behind_chart = false", true)] {
        let mut harness = harness();
        harness.indicators.show_ema = true;
        let source = format!(
            "//@version=6\nindicator(\"Same\", overlay = true{declaration})\nplot(ta.ema(close, 20))\n"
        );
        let id = harness.card.add_pine_instance(None, "Same", &source);
        wait_for_run(&mut harness, id);
        let on = on_segment(&mut harness, theme::EMA);
        let expected = if script_on_top {
            Action::RemoveScript(id)
        } else {
            Action::Remove(BuiltIn::Ema)
        };
        assert_eq!(
            middle_click(&mut harness, on),
            Some(expected),
            "{declaration}"
        );
    }
}

#[test]
fn the_fill_between_two_plots_is_no_target() {
    let mut harness = harness();
    let id = harness.card.add_pine_instance(
        None,
        "Band",
        "//@version=6\nindicator(\"Band\", overlay = true)\nupper = plot(high + 60)\n\
         lower = plot(high + 30)\nfill(upper, lower)\n",
    );
    wait_for_run(&mut harness, id);
    harness.draw();
    let across = harness.size.x * 0.75;
    let paths = drawn(&mut harness).paths;
    let mut lines: Vec<_> = paths.iter().filter(|path| path.len() > 20).collect();
    lines.sort_by_key(|path| std::cmp::Reverse(path.len()));
    let near = |path: &[Pos2]| {
        *path
            .iter()
            .min_by(|a, b| (a.x - across).abs().total_cmp(&(b.x - across).abs()))
            .expect("points")
    };
    let (first, second) = (near(lines[0]), near(lines[1]));
    assert_eq!(middle_click(&mut harness, first.lerp(second, 0.5)), None);
    assert_eq!(
        middle_click(&mut harness, first),
        Some(Action::RemoveScript(id))
    );
}

/// One click of `button` at `at`, from rest and long after the last: what it asked for and the
/// menu it opened.
fn click(
    harness: &mut Harness,
    at: Pos2,
    button: PointerButton,
) -> (Option<Action>, Option<Target>) {
    harness.held_button = button;
    harness.clock += 5.0;
    harness.pointer = Some(at);
    harness.frame();
    harness.frame();
    harness.tap = true;
    let mut pointer = harness.frame().1;
    (
        pointer.overlay_action.take(),
        pointer.context.take().map(|request| request.target),
    )
}

/// What the second click of a double click asks for.
fn double_click(harness: &mut Harness, at: Pos2) -> Option<Action> {
    click(harness, at, PointerButton::Primary);
    harness.clock += 0.08;
    harness.tap = true;
    harness.frame().1.overlay_action
}

/// The indicator whose settings a double click at `at` opens.
fn opened(harness: &mut Harness, at: Pos2) -> Option<IndicatorKey> {
    match double_click(harness, at) {
        Some(Action::OpenSettings(key, anchor)) => {
            assert_eq!(anchor.min, at, "beside the click");
            Some(key)
        }
        _ => None,
    }
}

fn menu_at(harness: &mut Harness, at: Pos2) -> Option<IndicatorKey> {
    match click(harness, at, PointerButton::Secondary).1 {
        Some(Target::Indicator { key }) => Some(key),
        _ => None,
    }
}

/// Every gesture on something `key` drew.
fn answers(harness: &mut Harness, at: Pos2, key: IndicatorKey) {
    let selected = click(harness, at, PointerButton::Primary).0;
    assert_eq!(selected, Some(Action::Select(key)), "click");
    assert_eq!(opened(harness, at), Some(key), "double click");
    assert_eq!(menu_at(harness, at), Some(key), "right-click");
    let removed = match key {
        IndicatorKey::BuiltIn(kind) => Action::Remove(kind),
        IndicatorKey::Script(id) => Action::RemoveScript(id),
    };
    let middle = click(harness, at, PointerButton::Middle).0;
    assert_eq!(middle, Some(removed), "middle click");
}

fn script(harness: &mut Harness, source: &str) -> u64 {
    let id = harness.card.add_pine_instance(None, "Script", source);
    wait_for_run(harness, id);
    harness.draw();
    id
}

#[test]
fn built_ins_answer_every_gesture_where_they_are_drawn() {
    let mut harness = harness();
    harness.indicators.show_ema = true;
    let on = on_segment(&mut harness, theme::EMA);
    answers(&mut harness, on, IndicatorKey::BuiltIn(BuiltIn::Ema));

    harness.indicators.show_ema = false;
    harness.indicators.show_volume = true;
    harness.draw();
    let plot = harness.card.probe.expect("a plot").plot;
    let foot = pos2(plot.left() + plot.width() * 0.75, plot.bottom() - 2.0);
    let bar = drawn(&mut harness)
        .rects
        .iter()
        .map(|(rect, _)| *rect)
        .filter(|rect| (rect.bottom() - plot.bottom()).abs() < 0.5 && rect.width() < 40.0)
        .min_by(|a, b| {
            let away = |rect: &Rect| (rect.center().x - foot.x).abs();
            away(a).total_cmp(&away(b))
        })
        .expect("a volume bar");
    let on = pos2(bar.center().x, foot.y);
    answers(&mut harness, on, IndicatorKey::BuiltIn(BuiltIn::Volume));
}

#[test]
fn the_volume_profile_answers_on_its_rows() {
    let mut harness = harness();
    BuiltIn::Vrvp.set_applied(&mut harness.indicators, true);
    harness.indicators.profile.right = true;
    harness.draw();
    let plot = harness.card.probe.expect("a plot").plot;
    // Its rows end at the plot's right edge, where no candle reaches this far down or up.
    let row = drawn(&mut harness)
        .rects
        .iter()
        .map(|(rect, _)| *rect)
        .filter(|rect| {
            plot.contains(rect.center())
                && (rect.right() - plot.right()).abs() < 1.5
                && rect.height() < plot.height() * 0.2
        })
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .expect("a row of the profile");
    let on = pos2(row.right() - 3.0, row.center().y);
    use crate::model::indicators::intervals::{Intervals, Rule};
    BuiltIn::Vrvp.set_rule(
        &mut harness.indicators,
        Rule {
            intervals: Intervals::Only([Timeframe::HOUR_1].into()),
            link: None,
        },
    );
    harness.card.set_timeframe(Timeframe::MINUTE_15);
    assert_eq!(
        middle_click(&mut harness, on),
        None,
        "an excluded profile must not intercept a click"
    );
    harness.card.set_timeframe(Timeframe::HOUR_1);
    answers(&mut harness, on, IndicatorKey::BuiltIn(BuiltIn::Vrvp));
}

#[test]
fn a_pane_line_opens_its_settings_and_the_pane_stays_as_it_is() {
    let mut harness = harness();
    let id = script(
        &mut harness,
        "//@version=6\nindicator(\"Under\")\nplot(close)\n",
    );
    let across = harness.size.x * 0.75;
    let paths = drawn(&mut harness).paths;
    let path = paths.iter().max_by_key(|path| path.len()).expect("a plot");
    let on = *path
        .iter()
        .min_by(|a, b| (a.x - across).abs().total_cmp(&(b.x - across).abs()))
        .expect("a point");
    answers(&mut harness, on, IndicatorKey::Script(id));
    assert_eq!(harness.card.pane_focus, PaneFocus::Normal);
    // The hand says so beforehand, as on the price chart, and keeps saying so at rest.
    let line = Some(Source::Indicator(IndicatorKey::Script(id)));
    let mut resting = |at: Pos2| {
        harness.pointer = Some(at);
        (0..3).for_each(|_| drop(harness.frame()));
        (harness.card.raised, harness.cursor)
    };
    assert_eq!(resting(on), (line, egui::CursorIcon::PointingHand));
    let beside = resting(on + egui::vec2(0.0, 14.0));
    assert_eq!(beside.0, None);
    assert_ne!(beside.1, egui::CursorIcon::PointingHand);
}

#[test]
fn columns_labels_and_boxes_answer_where_they_are_painted() {
    let paint = egui::Color32::from_rgb(1, 2, 3);
    let mut columns = harness();
    let id = script(
        &mut columns,
        "//@version=6\nindicator(\"Hist\")\nplot(close, style = plot.style_columns, color = color.rgb(1, 2, 3))\n",
    );
    let across = columns.size.x * 0.75;
    // A column is four corners of the one mesh they share.
    let column = drawn(&mut columns)
        .meshes
        .iter()
        .flat_map(|mesh| mesh.vertices.as_chunks::<4>().0.to_vec())
        .filter(|corners| corners.iter().all(|corner| corner.color == paint))
        .map(|corners| corners[0].pos.lerp(corners[3].pos, 0.5))
        .min_by(|a, b| (a.x - across).abs().total_cmp(&(b.x - across).abs()))
        .expect("a column");
    answers(&mut columns, column, IndicatorKey::Script(id));

    let mut label = harness();
    let id = script(
        &mut label,
        "//@version=6\nindicator(\"Tag\", overlay = true)\nif barstate.islast\n    label.new(bar_index - 30, high + 25, \"Marker\")\n",
    );
    let (at, ..) = drawn(&mut label)
        .texts
        .iter()
        .find(|(_, text, _)| text == "Marker")
        .cloned()
        .expect("the label");
    answers(&mut label, at, IndicatorKey::Script(id));

    let mut boxed = harness();
    let id = script(
        &mut boxed,
        "//@version=6\nindicator(\"Box\", overlay = true)\nif barstate.islast\n    box.new(bar_index - 40, high + 30, bar_index - 10, high + 12, border_color = color.red, bgcolor = color.rgb(1, 2, 3))\n",
    );
    let area = drawn(&mut boxed)
        .rects
        .iter()
        .find(|(_, fill)| *fill == paint)
        .map(|(rect, _)| *rect)
        .expect("the box");
    let border = pos2(area.center().x, area.top());
    answers(&mut boxed, border, IndicatorKey::Script(id));
    let inside = area.center();
    assert_eq!(opened(&mut boxed, inside), None);
    assert_eq!(menu_at(&mut boxed, inside), None);
}

/// A filled shape with no outline has nothing painted but its fill, so its edge is the target.
#[test]
fn a_filled_polyline_without_an_outline_answers_at_its_edge() {
    let paint = egui::Color32::from_rgb(1, 2, 3);
    let mut harness = harness();
    let id = script(
        &mut harness,
        "//@version=6\nindicator(\"Shape\", overlay = true)\nif barstate.islast\n    polyline.new(array.from(chart.point.from_index(bar_index - 40, high + 30), chart.point.from_index(bar_index - 10, high + 30), chart.point.from_index(bar_index - 10, high + 12), chart.point.from_index(bar_index - 40, high + 12)), closed = true, line_color = color(na), fill_color = color.rgb(1, 2, 3))\n",
    );
    let area = drawn(&mut harness)
        .meshes
        .iter()
        .find(|mesh| mesh.vertices.iter().any(|vertex| vertex.color == paint))
        .map(|mesh| mesh.calc_bounds())
        .expect("the shape");
    let edge = pos2(area.center().x, area.top());
    answers(&mut harness, edge, IndicatorKey::Script(id));
    assert_eq!(opened(&mut harness, area.center()), None);
}

/// The heading and the values line are strips across the whole plot. An indicator that runs
/// through them is still what a right-click on it is for, as a double click is.
#[test]
fn an_indicator_behind_the_heading_answers_a_right_click() {
    let mut harness = harness();
    harness.card.set_top_inset(36.0);
    let id = script(
        &mut harness,
        "//@version=6\nindicator(\"Mark\", overlay = true)\nif barstate.islast\n    line.new(bar_index - 30, low, bar_index - 30, high, extend = extend.both, color = color.rgb(1, 2, 3))\n",
    );
    let plot = harness.card.probe.expect("a plot").plot;
    let line = drawn(&mut harness)
        .segments
        .iter()
        .find(|(_, stroke)| stroke.color == egui::Color32::from_rgb(1, 2, 3))
        .map(|([from, _], _)| *from)
        .expect("the line");
    let key = Some(IndicatorKey::Script(id));
    for down in [20.0, 45.0] {
        let at = pos2(line.x, plot.top() + down);
        assert_eq!(opened(&mut harness, at), key, "{down}");
        assert_eq!(menu_at(&mut harness, at), key, "{down}");
        let beside = at + egui::vec2(40.0, 0.0);
        let menu = click(&mut harness, beside, PointerButton::Secondary).1;
        assert_eq!(menu, Some(Target::StatusLine), "{down}");
    }
}

/// A table lies over the bars, so it takes only the gestures that ask for something: a click or a
/// drag there is the chart's.
#[test]
fn a_table_opens_its_settings_and_menu_but_is_not_selected_or_taken_off() {
    let mut harness = harness();
    let id = script(
        &mut harness,
        "//@version=6\nindicator(\"Table\", overlay = true)\nvar t = table.new(position.middle_right, 1, 1, bgcolor = color.gray)\nif barstate.islast\n    table.cell(t, 0, 0, \"Trend up\")\n",
    );
    let (at, ..) = drawn(&mut harness)
        .texts
        .iter()
        .find(|(_, text, _)| text == "Trend up")
        .cloned()
        .expect("the cell");
    let key = IndicatorKey::Script(id);
    assert_eq!(opened(&mut harness, at), Some(key));
    assert_eq!(menu_at(&mut harness, at), Some(key));
    assert_eq!(click(&mut harness, at, PointerButton::Primary).0, None);
    assert_eq!(click(&mut harness, at, PointerButton::Middle).0, None);
}

#[test]
fn nothing_answers_while_the_pointer_is_for_something_else() {
    type Setup = fn(&mut Harness);
    let cases: [(&str, Setup); 7] = [
        ("an armed tool", |h| h.tool = Tool::TrendLine),
        ("the ruler", |h| h.tool = Tool::Ruler),
        ("Zoom In", |h| h.card.set_zoom_armed(true)),
        ("Select portion", |h| h.card.set_snapshot_select(true)),
        ("a pick", |h| h.picking = true),
        ("the Eraser", |h| h.card.set_cursor_mode(CursorMode::Eraser)),
        ("Demonstration", |h| {
            h.card.set_cursor_mode(CursorMode::Demonstration);
        }),
    ];
    for (name, set_up) in cases {
        let mut harness = harness();
        harness.indicators.show_ema = true;
        let on = on_segment(&mut harness, theme::EMA);
        set_up(&mut harness);
        assert_eq!(opened(&mut harness, on), None, "{name}");
    }
}

#[test]
fn a_drawing_on_an_indicator_takes_the_double_click() {
    let mut harness = harness();
    harness.indicators.show_ema = true;
    let on = on_segment(&mut harness, theme::EMA);
    let probe = harness.card.probe.expect("a plot");
    let share = f64::from((probe.plot.bottom() - on.y) / probe.plot.height());
    let price = probe.minimum + share * (probe.maximum - probe.minimum);
    let anchor = Anchor {
        time_ms: harness.candles[0].open_time,
        price,
    };
    let style = Tool::HorizontalLine.default_style();
    harness.drawings =
        vec![Drawing::build(Tool::HorizontalLine, 7, &[anchor], style).expect("a line")];
    assert_eq!(opened(&mut harness, on), None);
    assert_eq!(menu_at(&mut harness, on), None);
}
