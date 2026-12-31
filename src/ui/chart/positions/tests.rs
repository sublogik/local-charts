//! Comprehensive behavioral and offscreen visual tests for 2.1 · Positions on the chart.

use super::*;
use crate::model::alert::Way;
use crate::model::alert::line::AlertLine;
use crate::model::chart::canvas::ChartCanvas;
use crate::model::chart::position::{
    ChartPosition, ExitRole, MINUS, PRIVACY_MASK, PnlState, PositionDisplayMode, PositionExit,
    PositionOrigin, projected_pnl, resolve_display_mode,
};
use crate::model::chart::price_scale::PriceScaleMode;
use crate::model::SavedView;
use crate::model::paper::{
    PaperCurrency, PaperInstrument, PaperOrder, PaperOrderRole, PaperOrderSide, PaperOrderType,
    PaperPosition,
};
use crate::model::pine::bundled;
use crate::model::pine::instance::PineInstance;
use crate::model::{IndicatorConfig, PersistedChart, Tool};
use crate::ui::chart::canvas::CanvasStyle;
use crate::ui::chart::card::{ChartCard, PriceScale};
use crate::ui::drawing::layer::DrawingFrame;
use crate::ui::render_tests::Screen;
use crate::ui::replay::overlay::ReplayChartFrame;
use crate::ui::theme;
use eframe::egui::epaint::ClippedShape;
use eframe::egui::{self, Color32, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, pos2, vec2};
use local_charts_market_core::{DataSource, Kline, Timeframe};

const PLOT: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(680.0, 420.0));
const CARD: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(760.0, 420.0));

fn test_scale() -> PriceScale {
    // Price 90..110 mapped linearly over y 0..420 (100.0 sits at y = 210.0).
    PriceScale::linear(90.0, 110.0, 0.0, 420.0)
}

fn profitable_short_paper() -> ChartPosition {
    let entry = 100.0;
    let target = 95.0;
    let stop = 103.0;
    ChartPosition {
        id: "paper:1:ibkr:MES".into(),
        origin: PositionOrigin::Paper,
        paper_account_id: Some(1),
        instrument_key: "ibkr:MES".into(),
        signed_quantity: -2.0,
        average_entry_price: entry,
        multiplier: 5.0,
        tick_size: 0.25,
        quantity_increment: 1.0,
        currency: "USD".into(),
        unrealized_pnl: PnlState::Live(25.0),
        mark_price: Some(97.5),
        realized_pnl: Some(15.0), // partial close already booked
        exits: vec![
            PositionExit {
                id: "paper-order-10".into(),
                paper_order_id: Some(10),
                role: ExitRole::Target,
                price: target,
                quantity: 2.0,
                projected_pnl: projected_pnl(
                    crate::model::chart::position::PositionSide::Short,
                    entry,
                    target,
                    2.0,
                    5.0,
                ),
                editable: true,
                linked: true,
            },
            PositionExit {
                id: "paper-order-11".into(),
                paper_order_id: Some(11),
                role: ExitRole::Stop,
                price: stop,
                quantity: 2.0,
                projected_pnl: projected_pnl(
                    crate::model::chart::position::PositionSide::Short,
                    entry,
                    stop,
                    2.0,
                    5.0,
                ),
                editable: true,
                linked: true,
            },
        ],
    }
}

fn ibkr_read_only_position() -> ChartPosition {
    let entry = 100.0;
    ChartPosition {
        id: "ibkr:U123456:265598".into(),
        origin: PositionOrigin::Ibkr { paper: false },
        paper_account_id: None,
        instrument_key: "ibkr:AAPL".into(),
        signed_quantity: 10.0,
        average_entry_price: entry,
        multiplier: 1.0,
        tick_size: 0.01,
        quantity_increment: 1.0,
        currency: "USD".into(),
        unrealized_pnl: PnlState::Live(42.5),
        mark_price: Some(104.25),
        realized_pnl: None,
        exits: vec![
            PositionExit {
                id: "ibkr-order:100:0:1".into(),
                paper_order_id: None,
                role: ExitRole::Target,
                price: 106.0,
                quantity: 10.0,
                projected_pnl: Some(60.0),
                editable: false,
                linked: false,
            },
            PositionExit {
                id: "ibkr-order:101:0:2".into(),
                paper_order_id: None,
                role: ExitRole::Stop,
                price: 97.0,
                quantity: 10.0,
                projected_pnl: Some(-30.0),
                editable: false,
                linked: false,
            },
        ],
    }
}

fn texts_from(shapes: &[ClippedShape]) -> Vec<(Pos2, String, Color32)> {
    fn walk(shape: &Shape, out: &mut Vec<(Pos2, String, Color32)>) {
        match shape {
            Shape::Text(t) => {
                let color = t
                    .galley
                    .job
                    .sections
                    .first()
                    .map_or(t.override_text_color.unwrap_or(Color32::WHITE), |s| {
                        if s.format.color == Color32::PLACEHOLDER {
                            t.override_text_color.unwrap_or(Color32::WHITE)
                        } else {
                            s.format.color
                        }
                    });
                out.push((t.pos, t.galley.text().to_owned(), color));
            }
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for cs in shapes {
        if cs.clip_rect.width() > 0.0 && cs.clip_rect.height() > 0.0 {
            walk(&cs.shape, &mut out);
        }
    }
    out
}

fn segments_from(shapes: &[ClippedShape]) -> Vec<([Pos2; 2], egui::Stroke)> {
    fn walk(shape: &Shape, out: &mut Vec<([Pos2; 2], egui::Stroke)>) {
        match shape {
            Shape::LineSegment { points, stroke } => out.push((*points, *stroke)),
            Shape::Path(p) if !p.closed && p.points.len() == 2 => {
                if let egui::epaint::ColorMode::Solid(c) = p.stroke.color {
                    out.push(([p.points[0], p.points[1]], egui::Stroke::new(p.stroke.width, c)));
                }
            }
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for cs in shapes {
        if cs.clip_rect.width() > 0.0 && cs.clip_rect.height() > 0.0 {
            walk(&cs.shape, &mut out);
        }
    }
    out
}

fn click_events(pos: Pos2) -> Vec<Vec<Event>> {
    vec![
        vec![Event::PointerMoved(pos)],
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    ]
}

fn escape_event() -> Vec<Event> {
    vec![
        Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn compact_at_rest_aligns_stop_entry_target_in_one_narrow_column_and_hides_controls() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let pos = profitable_short_paper();
    let positions = vec![pos.clone()];

    let mut measured = None;
    let output = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        measured = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((480.0, 492.0)),
            &[],
            None,
        );
        let shown = show(
            ui,
            &Input {
                chart_id: 1,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((480.0, 492.0)),
                open_alert_rects: &[],
            },
        );
        assert!(shown.paper_actions.is_empty(), "resting view never mutates orders");
    });

    let layout = measured.expect("column layout");
    let placed = &layout.positions[0];
    let entry_rect = placed.entry_rect.expect("visible entry rect");
    // All labels (entry, target, stop) share one narrow column with identical left and right edges.
    for exit in &placed.exits {
        assert_eq!(exit.rect.left(), entry_rect.left());
        assert_eq!(exit.rect.right(), entry_rect.right());
    }
    // Never covers the latest bar or crosses into the price scale.
    assert!(entry_rect.left() > 492.0, "stays clear of latest bar");
    assert!(entry_rect.right() < PLOT.right(), "stays clear of price scale");

    let texts = texts_from(&output.shapes);
    // Direction (−2) is down-tinted, unrealized profit (+25.00 USD) is up-tinted independently.
    let size_hit = texts.iter().find(|(_, t, _)| t == &format!("{MINUS}2")).expect("signed short size");
    let pnl_hit = texts.iter().find(|(_, t, _)| t == "+25.00 USD").expect("positive P&L");
    assert_eq!(size_hit.2, theme::down(), "short size uses direction tint");
    assert_eq!(pnl_hit.2, theme::up(), "profitable short P&L uses profit tint independently");
    // Projected target (+50.00 USD) and stop (−30.00 USD) are shown with SL/TP badges.
    assert!(texts.iter().any(|(_, t, _)| t == "TP"));
    assert!(texts.iter().any(|(_, t, _)| t == "SL"));
    assert!(texts.iter().any(|(_, t, _)| t == "+50.00 USD"));
    assert!(texts.iter().any(|(_, t, _)| t == &format!("{MINUS}30.00 USD")));
    // No distance tooltip at rest.
    assert!(
        !texts.iter().any(|(_, t, _)| t.contains("ticks") || t.contains('%')),
        "tooltips are hidden at rest: {texts:?}"
    );
    // No vertical connector at rest.
    let segs = segments_from(&output.shapes);
    let vertical_connectors = segs
        .iter()
        .filter(|([a, b], _)| (a.x - b.x).abs() < 0.5 && (a.x - placed.connector_x).abs() < 1.0 && (b.y - a.y).abs() > 20.0)
        .count();
    assert_eq!(vertical_connectors, 0, "connector hidden at rest");
}

#[test]
fn ticking_pnl_never_jumps_label_width_or_divider_position() {
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());

    let mut measure = |pnl: f64| {
        let mut pos = profitable_short_paper();
        pos.unrealized_pnl = PnlState::Live(pnl);
        let mut res = None;
        let _ = screen.run(vec![], |ui| {
            res = build_layout(
                ui.painter(),
                PLOT,
                CARD,
                &scale,
                &style,
                std::slice::from_ref(&pos),
                false,
                Some((420.0, 432.0)),
                &[],
                None,
            );
        });
        let l = res.unwrap();
        (l.column_left, l.divider_x, l.column_right, l.positions[0].entry_rect)
    };

    let a = measure(21.11);
    let b = measure(28.88);
    let c = measure(99.00);
    assert_eq!(a, b, "1 vs 8 digits must not shift label geometry");
    assert_eq!(a, c, "same-magnitude P&L ticks must not jump");
}

#[test]
fn column_moves_left_of_latest_bar_when_right_margin_is_tight() {
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let pos = profitable_short_paper();
    // Latest candle sits right next to the price axis (x = 660..672 inside plot 0..680).
    let latest = Some((660.0, 672.0));
    let mut layout = None;
    let _ = screen.run(vec![], |ui| {
        layout = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            std::slice::from_ref(&pos),
            false,
            latest,
            &[],
            None,
        );
    });
    let layout = layout.expect("layout");
    let rect = layout.positions[0].entry_rect.expect("visible entry rect");
    assert!(
        rect.right() <= 660.0 - 8.0 + 0.1,
        "column moved left of latest bar so no label covers it: {rect:?}"
    );
}

#[test]
fn hover_keeps_labels_still_reveals_connector_tooltip_and_editable_controls_and_escape_restores_rest() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let positions = vec![profitable_short_paper()];

    let mut rest_layout = None;
    let _ = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        rest_layout = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        show(
            ui,
            &Input {
                chart_id: 7,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let rest = rest_layout.unwrap();
    let target = &rest.positions[0].exits[0];
    let target_center = target.rect.center();

    // Hover the target label.
    let mut hover_layout = None;
    let hover_out = screen.run(vec![Event::PointerMoved(target_center)], |ui| {
        theme::sync(ui.ctx());
        hover_layout = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        let shown = show(
            ui,
            &Input {
                chart_id: 7,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
        assert!(shown.paper_actions.is_empty(), "hovering never mutates orders");
        assert!(shown.has_pointer);
    });
    let hovered = hover_layout.unwrap();
    // Labels stay 100% still.
    assert_eq!(hovered.positions[0].entry_rect, rest.positions[0].entry_rect);
    assert_eq!(hovered.positions[0].exits[0].rect, rest.positions[0].exits[0].rect);

    // Distance tooltip in % and ticks appears above the target.
    let texts = texts_from(&hover_out.shapes);
    assert!(
        texts
            .iter()
            .any(|(_, t, _)| t.contains("+5.00%") && t.contains("+20 ticks")),
        "expected distance tooltip with % and ticks: {texts:?}"
    );
    // Vertical connector appears linking stop, entry and target.
    let segs = segments_from(&hover_out.shapes);
    let connectors = segs
        .iter()
        .filter(|([a, b], _)| {
            (a.x - b.x).abs() < 0.5
                && (a.x - rest.positions[0].connector_x).abs() < 1.0
                && (b.y - a.y).abs() > 20.0
        })
        .count();
    assert!(connectors >= 1, "vertical connector shown on hover");

    // Moving pointer into the revealed cancel button keeps the group open (hover bridge!).
    let cancel_rect = hovered.positions[0].exits[0].cancel_rect.expect("paper cancel button");
    let move_to_btn = screen.run(vec![Event::PointerMoved(cancel_rect.center())], |ui| {
        theme::sync(ui.ctx());
        let shown = show(
            ui,
            &Input {
                chart_id: 7,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
        assert!(shown.has_pointer, "bridge keeps group open on control");
    });
    assert!(
        texts_from(&move_to_btn.shapes)
            .iter()
            .any(|(_, t, _)| t.contains("+5.00%")),
        "group stays open while pointer moves to revealed control"
    );

    // Escape collapses back to quiet resting view and consumes Escape.
    let mut esc_consumed = false;
    let esc_out = screen.run(
        [vec![Event::PointerMoved(pos2(20.0, 20.0))], escape_event()].concat(),
        |ui| {
            theme::sync(ui.ctx());
            let shown = show(
                ui,
                &Input {
                    chart_id: 7,
                    plot: PLOT,
                    rect: CARD,
                    scale: &scale,
                    style: &style,
                    format: PriceFormat::AUTO,
                    mode: PositionDisplayMode::Compact,
                    privacy: false,
                    positions: &positions,
                    latest_bar_span: Some((400.0, 412.0)),
                    open_alert_rects: &[],
                },
            );
            esc_consumed = shown.escape_consumed;
            assert!(shown.paper_actions.is_empty());
        },
    );
    assert!(esc_consumed);
    assert!(
        !texts_from(&esc_out.shapes)
            .iter()
            .any(|(_, t, _)| t.contains("ticks")),
        "Escape restores quiet resting view without tooltips"
    );
}

#[test]
fn ibkr_read_only_reveals_zero_handles_zero_buttons_and_never_emits_order_actions() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let positions = vec![ibkr_read_only_position()];

    let mut measured = None;
    let _ = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        measured = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        show(
            ui,
            &Input {
                chart_id: 9,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let layout = measured.unwrap();
    let pos = &layout.positions[0];
    assert!(pos.close_rect.is_none(), "IBKR must never have close button");
    assert!(pos.shift_handle_rect.is_none(), "IBKR must never have shift handle");
    for exit in &pos.exits {
        assert!(exit.handle_rect.is_none(), "IBKR exits must never have drag handle");
        assert!(exit.cancel_rect.is_none(), "IBKR exits must never have cancel button");
    }

    // Hovering and clicking IBKR levels reveals inspection tooltip but emits ZERO actions.
    for events in click_events(pos.exits[0].rect.center()) {
        let out = screen.run(events, |ui| {
            theme::sync(ui.ctx());
            let shown = show(
                ui,
                &Input {
                    chart_id: 9,
                    plot: PLOT,
                    rect: CARD,
                    scale: &scale,
                    style: &style,
                    format: PriceFormat::AUTO,
                    mode: PositionDisplayMode::Compact,
                    privacy: false,
                    positions: &positions,
                    latest_bar_span: Some((400.0, 412.0)),
                    open_alert_rects: &[],
                },
            );
            assert!(shown.paper_actions.is_empty(), "IBKR never emits order actions");
        });
        let texts = texts_from(&out.shapes);
        assert!(
            texts
                .iter()
                .any(|(_, t, _)| t.contains("IBKR") && t.contains("+6.00%")),
            "IBKR tooltip shows distance and read-only indicator: {texts:?}"
        );
    }
}

#[test]
fn marker_only_hides_line_and_pnl_at_rest_reveals_on_tap_and_collapses_on_outside_tap_or_escape() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let positions = vec![profitable_short_paper()];

    let mut measured = None;
    let rest = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        measured = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        show(
            ui,
            &Input {
                chart_id: 12,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    // No permanent P&L text or dotted line across the chart at rest.
    assert!(
        texts_from(&rest.shapes).is_empty(),
        "marker-only shows no permanent P&L label at rest"
    );
    assert!(
        segments_from(&rest.shapes).is_empty(),
        "marker-only draws no dotted line across chart at rest"
    );

    let marker_center = measured.as_ref().unwrap().positions[0]
        .marker_hit
        .expect("visible marker hit")
        .center();
    // Tap marker to pin details open.
    let mut tapped_out = None;
    for events in click_events(marker_center) {
        tapped_out = Some(screen.run(events, |ui| {
            theme::sync(ui.ctx());
            show(
                ui,
                &Input {
                    chart_id: 12,
                    plot: PLOT,
                    rect: CARD,
                    scale: &scale,
                    style: &style,
                    format: PriceFormat::AUTO,
                    mode: PositionDisplayMode::MarkerOnly,
                    privacy: false,
                    positions: &positions,
                    latest_bar_span: Some((400.0, 412.0)),
                    open_alert_rects: &[],
                },
            );
        }));
    }
    let revealed_texts = texts_from(&tapped_out.unwrap().shapes);
    assert!(
        revealed_texts.iter().any(|(_, t, _)| t == "+25.00 USD"),
        "tapping marker reveals full P&L details: {revealed_texts:?}"
    );

    // Tap elsewhere on the plot to collapse.
    let mut collapsed = None;
    for events in click_events(pos2(40.0, 40.0)) {
        collapsed = Some(screen.run(events, |ui| {
            theme::sync(ui.ctx());
            show(
                ui,
                &Input {
                    chart_id: 12,
                    plot: PLOT,
                    rect: CARD,
                    scale: &scale,
                    style: &style,
                    format: PriceFormat::AUTO,
                    mode: PositionDisplayMode::MarkerOnly,
                    privacy: false,
                    positions: &positions,
                    latest_bar_span: Some((400.0, 412.0)),
                    open_alert_rects: &[],
                },
            );
        }));
    }
    assert!(
        texts_from(&collapsed.unwrap().shapes).is_empty(),
        "tapping elsewhere collapses marker-only details"
    );
}

#[test]
fn adjacent_alert_at_same_price_never_overlaps_marker_or_compact_label() {
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let pos = profitable_short_paper();
    let entry_y = scale.y(pos.average_entry_price);

    // Open alert pill occupying the exact entry_y inside the plot.
    let open_alert = Rect::from_min_size(pos2(PLOT.right() - 220.0, entry_y - 11.0), vec2(186.0, 22.0));
    let mut layout = None;
    let _ = screen.run(vec![], |ui| {
        layout = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            std::slice::from_ref(&pos),
            false,
            Some((360.0, 372.0)),
            &[open_alert],
            None,
        );
    });
    let placed = &layout.unwrap().positions[0];
    let entry_rect = placed.entry_rect.expect("visible entry rect");
    let marker_rect = placed.marker_rect.expect("visible marker rect");
    // Compact label nudged vertically clear of the open alert pill.
    assert!(
        !entry_rect.intersects(open_alert),
        "compact label {:?} must not overlap open alert {:?}",
        entry_rect,
        open_alert
    );
    // Marker-only tag sits strictly on the plot side of axis.inner, disjoint from alert triangles
    // which occupy [axis.inner + 0.5, axis.inner + 6.5].
    let alert_triangle_rect =
        Rect::from_min_max(pos2(PLOT.right() + 0.5, entry_y - 5.0), pos2(PLOT.right() + 6.5, entry_y + 5.0));
    assert!(
        !marker_rect.intersects(alert_triangle_rect),
        "position marker {:?} must not overlap alert triangle {:?}",
        marker_rect,
        alert_triangle_rect
    );
}

#[test]
fn privacy_mode_and_stale_quote_hide_sensitive_and_stale_live_figures() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());

    // Privacy mode: masks size and money P&L, neutral colours.
    let pos = profitable_short_paper();
    let priv_out = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        show(
            ui,
            &Input {
                chart_id: 21,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: true,
                positions: &[pos.clone()],
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let priv_texts = texts_from(&priv_out.shapes);
    assert!(priv_texts.iter().any(|(_, t, _)| t == PRIVACY_MASK));
    assert!(
        !priv_texts.iter().any(|(_, t, _)| t.contains("25.00") || t.contains("50.00") || t.contains("30.00")),
        "privacy mode must leak zero dollar amounts: {priv_texts:?}"
    );
    assert!(
        priv_texts.iter().all(|(_, _, c)| *c != theme::up() && *c != theme::down()),
        "privacy mode must not leak gain/loss via up/down colours"
    );

    // Stale quote: shows Stale instead of live green/red P&L.
    let mut stale_pos = profitable_short_paper();
    stale_pos.unrealized_pnl = PnlState::Stale(Some(25.0));
    let stale_out = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        show(
            ui,
            &Input {
                chart_id: 22,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: std::slice::from_ref(&stale_pos),
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let stale_texts = texts_from(&stale_out.shapes);
    assert!(stale_texts.iter().any(|(_, t, _)| t == "Stale"));
    assert!(
        !stale_texts.iter().any(|(_, t, _)| t.contains("+25.00")),
        "stale quote must not show stale P&L as live"
    );
}

#[test]
fn layout_persistence_round_trips_per_chart_mode_and_entry_guide_and_linked_grid_focus() {
    let mut canvas_a = ChartCanvas::default();
    canvas_a.position_display = Some(PositionDisplayMode::Hidden);
    canvas_a.position_entry_guide = false;
    let mut canvas_b = ChartCanvas::default();
    canvas_b.position_display = Some(PositionDisplayMode::MarkerOnly);
    let canvas_c = ChartCanvas::default(); // None = linked-grid automatic

    let make_chart = |id, canvas| PersistedChart {
        id,
        symbol: "AAPL".into(),
        source: DataSource::Ibkr,
        timeframe: None,
        log_scale: false,
        scale_mode: None,
        scale_inverted: false,
        y_zoom: 1.0,
        indicators: IndicatorConfig::default(),
        appearance: crate::model::ChartAppearance {
            canvas,
            ..Default::default()
        },
        drawings: Default::default(),
        pine_instances: Vec::new(),
        candle_count: 200,
        viewport: Default::default(),
        title: None,
        pm_series: Vec::new(),
        image_url: None,
        card: None,
        overlays: Default::default(),
        session: Default::default(),
        dividend_adjusted: false,
        extended_days: false,
        continuous_adjustment: Default::default(),
        close_basis: Default::default(),
        legend_collapsed: false,
    };

    let saved = SavedView {
        id: 1,
        name: "Positions grid".into(),
        timeframe: Timeframe::HOUR_1,
        created_at_ms: 1_000,
        charts: vec![
            make_chart(1, canvas_a),
            make_chart(2, canvas_b),
            make_chart(3, canvas_c),
        ],
        columns: None,
        candle_count: 200,
        last_opened_at_ms: None,
        autosave: None,
        sync: Default::default(),
        panels: None,
    };
    let json = serde_json::to_string(&saved).expect("serialize");
    let decoded: SavedView = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded.charts[0].appearance.canvas.position_display, Some(PositionDisplayMode::Hidden));
    assert!(!decoded.charts[0].appearance.canvas.position_entry_guide);
    assert_eq!(decoded.charts[1].appearance.canvas.position_display, Some(PositionDisplayMode::MarkerOnly));
    assert_eq!(decoded.charts[2].appearance.canvas.position_display, None);

    // Linked grid focus transitions: explicit choices stay put, unset follows focus.
    assert_eq!(resolve_display_mode(decoded.charts[0].appearance.canvas.position_display, true, true), PositionDisplayMode::Hidden);
    assert_eq!(resolve_display_mode(decoded.charts[1].appearance.canvas.position_display, true, true), PositionDisplayMode::MarkerOnly);
    assert_eq!(resolve_display_mode(decoded.charts[2].appearance.canvas.position_display, true, true), PositionDisplayMode::Compact);
    assert_eq!(resolve_display_mode(decoded.charts[2].appearance.canvas.position_display, true, false), PositionDisplayMode::MarkerOnly);
}

#[test]
fn escape_during_paper_exit_drag_and_shift_drag_cancels_without_mutating_orders() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let positions = vec![profitable_short_paper()];

    let mut layout = None;
    let _ = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        layout = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        show(
            ui,
            &Input {
                chart_id: 31,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let layout = layout.unwrap();
    let target_start = layout.positions[0].exits[0].rect.center();
    let target_moved = pos2(target_start.x, target_start.y - 40.0);

    // 1. Start dragging Paper exit -> move -> press Escape while holding -> move -> release.
    let drag_steps = [
        vec![Event::PointerMoved(target_start)],
        vec![Event::PointerButton {
            pos: target_start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
        vec![Event::PointerMoved(target_moved)],
        escape_event(),
        vec![Event::PointerMoved(pos2(target_start.x, target_start.y - 60.0))],
        vec![Event::PointerButton {
            pos: pos2(target_start.x, target_start.y - 60.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    ];
    let mut esc_consumed = false;
    for events in drag_steps {
        let _ = screen.run(events, |ui| {
            theme::sync(ui.ctx());
            let shown = show(
                ui,
                &Input {
                    chart_id: 31,
                    plot: PLOT,
                    rect: CARD,
                    scale: &scale,
                    style: &style,
                    format: PriceFormat::AUTO,
                    mode: PositionDisplayMode::Compact,
                    privacy: false,
                    positions: &positions,
                    latest_bar_span: Some((400.0, 412.0)),
                    open_alert_rects: &[],
                },
            );
            if shown.escape_consumed {
                esc_consumed = true;
            }
            assert!(
                shown.paper_actions.is_empty(),
                "Escape-cancelled exit drag must emit zero paper actions: {:?}",
                shown.paper_actions
            );
        });
    }
    assert!(esc_consumed, "Escape must be consumed while cancelling an active exit drag");

    // 2. Same for Shift+drag on the entry label.
    let entry_start = layout.positions[0].entry_rect.expect("entry rect").center();
    let entry_moved = pos2(entry_start.x, entry_start.y - 30.0);
    let shift_steps = [
        vec![Event::PointerMoved(entry_start)],
        vec![Event::PointerButton {
            pos: entry_start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::SHIFT,
        }],
        vec![Event::PointerMoved(entry_moved)],
        escape_event(),
        vec![Event::PointerButton {
            pos: entry_moved,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::SHIFT,
        }],
    ];
    for events in shift_steps {
        let _ = screen.run(events, |ui| {
            theme::sync(ui.ctx());
            let shown = show(
                ui,
                &Input {
                    chart_id: 31,
                    plot: PLOT,
                    rect: CARD,
                    scale: &scale,
                    style: &style,
                    format: PriceFormat::AUTO,
                    mode: PositionDisplayMode::Compact,
                    privacy: false,
                    positions: &positions,
                    latest_bar_span: Some((400.0, 412.0)),
                    open_alert_rects: &[],
                },
            );
            assert!(
                shown.paper_actions.is_empty(),
                "Escape-cancelled Shift+drag must emit zero paper actions: {:?}",
                shown.paper_actions
            );
        });
    }
}

#[test]
fn escape_collapses_while_keyboard_focused_and_while_pointer_stays_stationary() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let scale = test_scale();
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let positions = vec![profitable_short_paper()];

    let mut layout = None;
    let _ = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        layout = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let marker_id = part_id(32, &positions[0].id, "marker");
    let marker_center = layout.unwrap().positions[0].marker_hit.unwrap().center();

    // (a) Keyboard focus (Tab) reveals details, and Escape collapses + surrenders focus.
    let focused_out = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        ui.memory_mut(|m| m.request_focus(marker_id));
        show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    assert!(
        texts_from(&focused_out.shapes)
            .iter()
            .any(|(_, t, _)| t == "+25.00 USD"),
        "keyboard focus reveals marker-only details"
    );

    let mut esc_consumed = false;
    let mut still_focused = true;
    let esc_focus_out = screen.run(escape_event(), |ui| {
        theme::sync(ui.ctx());
        let shown = show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
        esc_consumed = shown.escape_consumed;
        still_focused = ui.memory(|m| m.has_focus(marker_id));
    });
    assert!(esc_consumed);
    assert!(!still_focused, "Escape must surrender keyboard focus");
    assert!(
        texts_from(&esc_focus_out.shapes).is_empty(),
        "Escape collapses keyboard-focused marker immediately"
    );
    // Next frame stays collapsed too.
    let after_focus_esc = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    assert!(
        texts_from(&after_focus_esc.shapes).is_empty(),
        "stays collapsed after keyboard Escape"
    );

    // (b) Stationary hover/tap -> Escape collapses even while pointer stays over the marker.
    let hovered_out = screen.run(vec![Event::PointerMoved(marker_center)], |ui| {
        theme::sync(ui.ctx());
        show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    assert!(
        texts_from(&hovered_out.shapes)
            .iter()
            .any(|(_, t, _)| t == "+25.00 USD"),
        "hovering marker reveals details"
    );

    let esc_hover_out = screen.run(escape_event(), |ui| {
        theme::sync(ui.ctx());
        let shown = show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
        assert!(shown.escape_consumed);
    });
    assert!(
        texts_from(&esc_hover_out.shapes).is_empty(),
        "Escape collapses hovered marker even while cursor does not move"
    );
    // Next frame with stationary cursor still stays collapsed.
    let still_stationary = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        show(
            ui,
            &Input {
                chart_id: 32,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    assert!(
        texts_from(&still_stationary.shapes).is_empty(),
        "stationary pointer must not re-open dismissed marker"
    );
}

#[test]
fn offscreen_entry_never_paints_clamped_entry_label_guide_or_marker_while_visible_exit_renders() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    // Viewport covers 110..130; entry at 100 is off-screen below, TP at 120 is visible in middle.
    let scale = PriceScale::linear(110.0, 130.0, 0.0, 420.0);
    let style = CanvasStyle::resolve(&ChartCanvas::default());
    let mut pos = ibkr_read_only_position();
    pos.average_entry_price = 100.0;
    pos.exits = vec![PositionExit {
        id: "tp-120".into(),
        paper_order_id: None,
        role: ExitRole::Target,
        price: 120.0,
        quantity: 10.0,
        projected_pnl: Some(200.0),
        editable: false,
        linked: false,
    }];
    let positions = vec![pos];

    let mut measured = None;
    let compact_out = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        measured = build_layout(
            ui.painter(),
            PLOT,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((400.0, 412.0)),
            &[],
            None,
        );
        show(
            ui,
            &Input {
                chart_id: 33,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    let placed = &measured.expect("layout for visible TP").positions[0];
    assert!(!placed.entry_visible, "entry 100 is outside 110..130");
    assert!(placed.entry_rect.is_none(), "off-screen entry must have no label rect");
    assert!(placed.marker_rect.is_none(), "off-screen entry must have no marker rect");
    assert_eq!(placed.exits.len(), 1);
    assert!(
        (placed.exits[0].y - scale.y(120.0)).abs() < 1.0,
        "visible TP sits at its true price"
    );

    let compact_texts = texts_from(&compact_out.shapes);
    assert!(compact_texts.iter().any(|(_, t, _)| t == "TP"));
    assert!(compact_texts.iter().any(|(_, t, _)| t == "+200.00 USD"));
    assert!(
        !compact_texts.iter().any(|(_, t, _)| t == "+42.50 USD" || t == "+10"),
        "off-screen entry label must not be painted at a clamped price: {compact_texts:?}"
    );
    // No dashed horizontal entry guide clamped at plot.bottom().
    let bottom_guides = segments_from(&compact_out.shapes)
        .into_iter()
        .filter(|([a, b], _)| (a.y - b.y).abs() < 0.5 && (a.y - PLOT.bottom()).abs() < 5.0)
        .count();
    assert_eq!(bottom_guides, 0, "no clamped entry guide at viewport edge");

    // In MarkerOnly mode, an off-screen entry paints zero marker shapes.
    let marker_out = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        show(
            ui,
            &Input {
                chart_id: 34,
                plot: PLOT,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::MarkerOnly,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((400.0, 412.0)),
                open_alert_rects: &[],
            },
        );
    });
    assert!(
        marker_out.shapes.is_empty(),
        "marker-only must not paint a clamped marker when entry is off-screen"
    );
}

#[test]
fn left_axis_draws_entry_guide_on_both_sides_of_column() {
    let _restore = theme::RestoreDefaultTheme;
    let mut screen = Screen::new(CARD.size());
    let left_plot = Rect::from_min_max(pos2(80.0, 0.0), pos2(760.0, 420.0));
    let scale = test_scale();
    let mut canvas = ChartCanvas::default();
    canvas.scale_left = true;
    let style = CanvasStyle::resolve(&canvas);
    let positions = vec![profitable_short_paper()];

    let mut measured = None;
    let out = screen.run(vec![], |ui| {
        theme::sync(ui.ctx());
        measured = build_layout(
            ui.painter(),
            left_plot,
            CARD,
            &scale,
            &style,
            &positions,
            false,
            Some((660.0, 672.0)),
            &[],
            None,
        );
        paint_resting(
            ui.painter(),
            &Input {
                chart_id: 35,
                plot: left_plot,
                rect: CARD,
                scale: &scale,
                style: &style,
                format: PriceFormat::AUTO,
                mode: PositionDisplayMode::Compact,
                privacy: false,
                positions: &positions,
                latest_bar_span: Some((660.0, 672.0)),
                open_alert_rects: &[],
            },
        );
    });
    let entry_rect = measured.unwrap().positions[0].entry_rect.unwrap();
    let entry_y = scale.y(positions[0].average_entry_price);
    let segs = segments_from(&out.shapes);
    let left_side = segs
        .iter()
        .any(|([a, b], _)| (a.y - entry_y).abs() < 1.0 && (b.y - entry_y).abs() < 1.0 && b.x <= entry_rect.left());
    let right_side = segs
        .iter()
        .any(|([a, b], _)| (a.y - entry_y).abs() < 1.0 && (b.y - entry_y).abs() < 1.0 && a.x >= entry_rect.right());
    assert!(left_side, "entry guide painted left of column on left-axis chart");
    assert!(right_side, "entry guide painted right of column on left-axis chart");
}

// MARK: Offscreen PNG capture for visual inspection

fn demo_candles(count: usize) -> Vec<Kline> {
    let hour = 3_600_000_i64;
    (0..count)
        .map(|i| {
            let t = i as f64;
            let wave = (t * 0.22).sin() * 6.5 + (t * 0.08).cos() * 4.0;
            let close = 212.0 + wave - (t * 0.03);
            let open = close + ((t * 0.7).sin() * 1.4);
            let high = open.max(close) + 1.6 + (t * 0.3).sin().abs();
            let low = open.min(close) - 1.5 - (t * 0.5).cos().abs();
            Kline {
                open_time: i as i64 * hour,
                close_time: (i as i64 + 1) * hour - 1,
                open,
                high,
                low,
                close,
                volume: 420.0 + ((t * 0.31).sin().abs() * 900.0),
            }
        })
        .collect()
}

fn paper_demo_card(mode: PositionDisplayMode, entry_guide: bool, privacy: bool, stale: bool) -> (ChartCard, Vec<Kline>) {
    let candles = demo_candles(180);
    let last = candles.last().unwrap().close;
    let entry = (last + 4.5).round();
    let target = (entry - 8.0).round();
    let stop = (entry + 5.0).round();

    let mut card = ChartCard::default();
    card.set_timeframe(Timeframe::HOUR_1);
    card.appearance_mut().canvas.position_display = Some(mode);
    card.appearance_mut().canvas.position_entry_guide = entry_guide;
    card.set_privacy_mode(privacy);

    let mut instrument = PaperInstrument::chart("MES", "MES", DataSource::Ibkr);
    instrument.tick_size = 0.25;
    instrument.quantity_increment = 1.0;
    instrument.point_value = 5.0;
    instrument.contract_multiplier = 5.0;

    let pos = PaperPosition {
        account_id: 1,
        instrument: instrument.clone(),
        signed_quantity: -2.0,
        average_entry_price: entry,
        realized_gross_pnl: 0.0,
        commissions: 0.0,
        opened_at: 0,
        updated_at: 0,
    };
    let tp = PaperOrder {
        id: 101,
        account_id: 1,
        instrument: instrument.clone(),
        side: PaperOrderSide::Buy,
        kind: PaperOrderType::Limit,
        original_quantity: 2.0,
        filled_quantity: 0.0,
        average_fill_price: None,
        limit_price: Some(target),
        stop_price: None,
        time_in_force: Default::default(),
        status: crate::model::paper::PaperOrderStatus::Working,
        role: PaperOrderRole::TakeProfit,
        parent_order_id: Some(100),
        take_profit: None,
        stop_loss: None,
        oco_group_id: Some(50),
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: 0,
        updated_at: 0,
    };
    let sl = PaperOrder {
        id: 102,
        account_id: 1,
        instrument: instrument.clone(),
        side: PaperOrderSide::Buy,
        kind: PaperOrderType::Stop,
        original_quantity: 2.0,
        filled_quantity: 0.0,
        average_fill_price: None,
        limit_price: None,
        stop_price: Some(stop),
        time_in_force: Default::default(),
        status: crate::model::paper::PaperOrderStatus::Working,
        role: PaperOrderRole::StopLoss,
        parent_order_id: Some(100),
        take_profit: None,
        stop_loss: None,
        oco_group_id: Some(50),
        stop_triggered: false,
        reserved_margin: 0.0,
        rejection_reason: None,
        created_at: 0,
        updated_at: 0,
    };
    let pnl = (entry - last) * 2.0 * 5.0;
    card.paper.show_markers = true;
    card.paper.currency = PaperCurrency::Usd;
    card.paper.positions = vec![(pos, pnl)];
    card.paper.orders = vec![tp, sl];
    card.paper.last_prices.insert(instrument.key.clone(), last);
    if stale {
        card.paper.quote_stale.insert(instrument.key);
    }
    // Adjacent alert at the exact entry price to verify zero collision.
    card.set_alert_lines(vec![AlertLine {
        id: 77,
        price: entry,
        paused: false,
        way: Way::Both,
        percent: false,
        editable: true,
    }]);
    (card, candles)
}

fn run_card_frame(
    screen: &mut Screen,
    card: &mut ChartCard,
    candles: &[Kline],
    indicators: &IndicatorConfig,
    events: Vec<Event>,
) -> egui::FullOutput {
    screen.run(events, |ui| {
        theme::sync(ui.ctx());
        let mut drawing = DrawingFrame::new(&[], Tool::Cursor, None, 1)
            .with_view(Timeframe::HOUR_1, false);
        let mut replay = ReplayChartFrame {
            selecting: false,
            active: false,
            picked_ms: None,
            picked_range: None,
        };
        let _ = card.body(
            ui,
            "MES",
            candles,
            None,
            None,
            PriceScaleMode::Regular,
            DataSource::Ibkr,
            indicators,
            None,
            1,
            &mut drawing,
            &mut replay,
        );
    })
}

/// Captures offscreen PNGs of every key state for visual inspection:
/// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --locked -j 2 --lib capture_positions_screenshots -- --ignored`
#[test]
#[ignore = "writes offscreen visual review PNGs"]
fn capture_positions_screenshots() {
    if crate::ui::render_tests::gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    let plain_indicators = IndicatorConfig {
        show_volume: true,
        show_ema: true,
        ..IndicatorConfig::default()
    };

    // 1–4: Single chart, Dark & Light, Compact At Rest vs Hover on Target (matching views!)
    for (theme_name, light) in [("dark", false), ("light", true)] {
        let size = vec2(960.0, 560.0);
        let mut screen = Screen::new(size);
        screen.ctx.set_pixels_per_point(1.5);
        screen.ctx.set_theme(if light {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        });
        let (mut card, candles) = paper_demo_card(PositionDisplayMode::Compact, true, false, false);
        let mut rest_out = None;
        for _ in 0..4 {
            rest_out = Some(run_card_frame(&mut screen, &mut card, &candles, &plain_indicators, vec![]));
        }
        let rest_out = rest_out.unwrap();
        // Find the target ("TP") label center from the rendered shapes so hover lands dead-on.
        let target_pos = texts_from(&rest_out.shapes)
            .into_iter()
            .find(|(_, t, _)| t == "TP")
            .map(|(p, _, _)| p + vec2(30.0, 4.0))
            .unwrap_or(pos2(760.0, 340.0));
        screen.save(&format!("01-{theme_name}-compact-rest"), rest_out);

        let _ = run_card_frame(
            &mut screen,
            &mut card,
            &candles,
            &plain_indicators,
            vec![Event::PointerMoved(target_pos)],
        );
        let hover_out = run_card_frame(
            &mut screen,
            &mut card,
            &candles,
            &plain_indicators,
            vec![Event::PointerMoved(target_pos)],
        );
        screen.save(&format!("02-{theme_name}-compact-hover-target"), hover_out);
    }

    // 5–6: Marker only — At rest vs Revealed on hover/tap (IBKR read-only, adjacent alert!)
    {
        let size = vec2(960.0, 560.0);
        let mut screen = Screen::new(size);
        screen.ctx.set_pixels_per_point(1.5);
        screen.ctx.set_theme(egui::ThemePreference::Dark);
        let candles = demo_candles(180);
        let last = candles.last().unwrap().close;
        let entry = (last + 4.5).round();
        let mut card = ChartCard::default();
        card.set_timeframe(Timeframe::HOUR_1);
        card.appearance_mut().canvas.position_display = Some(PositionDisplayMode::MarkerOnly);
        card.set_broker_positions(vec![ChartPosition {
            id: "ibkr:U999:100".into(),
            origin: PositionOrigin::Ibkr { paper: false },
            paper_account_id: None,
            instrument_key: "ibkr:MES".into(),
            signed_quantity: -2.0,
            average_entry_price: entry,
            multiplier: 5.0,
            tick_size: 0.25,
            quantity_increment: 1.0,
            currency: "USD".into(),
            unrealized_pnl: PnlState::Live((entry - last) * 10.0),
            mark_price: Some(last),
            realized_pnl: None,
            exits: vec![
                PositionExit {
                    id: "ibkr-tp".into(),
                    paper_order_id: None,
                    role: ExitRole::Target,
                    price: (entry - 8.0).round(),
                    quantity: 2.0,
                    projected_pnl: Some(80.0),
                    editable: false,
                    linked: false,
                },
                PositionExit {
                    id: "ibkr-sl".into(),
                    paper_order_id: None,
                    role: ExitRole::Stop,
                    price: (entry + 5.0).round(),
                    quantity: 2.0,
                    projected_pnl: Some(-50.0),
                    editable: false,
                    linked: false,
                },
            ],
        }]);
        card.set_alert_lines(vec![AlertLine {
            id: 88,
            price: entry,
            paused: false,
            way: Way::Both,
            percent: false,
            editable: true,
        }]);
        let mut rest_out = None;
        for _ in 0..4 {
            rest_out = Some(run_card_frame(&mut screen, &mut card, &candles, &plain_indicators, vec![]));
        }
        screen.save("03-dark-marker-only-rest", rest_out.unwrap());

        // Hover the marker on the plot edge of the price axis.
        let marker_x = size.x - card.axis_width() - 5.0;
        // Locate y from the alert/entry approximate middle or probe scale.
        let marker_y = size.y * 0.44;
        let _ = run_card_frame(
            &mut screen,
            &mut card,
            &candles,
            &plain_indicators,
            vec![Event::PointerMoved(pos2(marker_x, marker_y))],
        );
        // Also scan vertical band if exact y differs slightly so we definitely land on the marker.
        let mut best_y = marker_y;
        for step in 0..20 {
            let y = 120.0 + step as f32 * 16.0;
            let out = run_card_frame(
                &mut screen,
                &mut card,
                &candles,
                &plain_indicators,
                vec![Event::PointerMoved(pos2(marker_x, y))],
            );
            if texts_from(&out.shapes).iter().any(|(_, t, _)| t.contains("USD")) {
                best_y = y;
                break;
            }
        }
        let hover_out = run_card_frame(
            &mut screen,
            &mut card,
            &candles,
            &plain_indicators,
            vec![Event::PointerMoved(pos2(marker_x, best_y))],
        );
        screen.save("04-dark-marker-only-hover-ibkr", hover_out);
    }

    // 7–8: 3-pane layout with VRVP volume profile, EMA, Bollinger, RSI pane, MACD pane (Dark & Light)
    for (theme_name, light) in [("dark", false), ("light", true)] {
        let size = vec2(1020.0, 680.0);
        let mut screen = Screen::new(size);
        screen.ctx.set_pixels_per_point(1.5);
        screen.ctx.set_theme(if light {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        });
        let (mut card, candles) = paper_demo_card(PositionDisplayMode::Compact, true, false, false);
        let mut scripts = Vec::new();
        for (idx, slug) in ["rsi", "macd"].into_iter().enumerate() {
            if let Some(item) = bundled::find(slug) {
                scripts.push(PineInstance::new(
                    (idx + 1) as u64,
                    Some(bundled::script_id(item)),
                    item.name.text(),
                    item.source,
                ));
            }
        }
        card.set_pine_instances(scripts);
        let busy_indicators = IndicatorConfig {
            show_volume: true,
            show_ema: true,
            show_bollinger: true,
            visible_volume_profile: true,
            ..IndicatorConfig::default()
        };
        let mut out = None;
        for _ in 0..8 {
            out = Some(run_card_frame(&mut screen, &mut card, &candles, &busy_indicators, vec![]));
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        screen.save(&format!("05-{theme_name}-3pane-indicators-vrvp"), out.unwrap());
    }

    // 9: Stale quote + Privacy mode visuals (Dark)
    for (label, privacy, stale) in [("06-dark-stale-quote", false, true), ("07-dark-privacy-mode", true, false)] {
        let size = vec2(960.0, 560.0);
        let mut screen = Screen::new(size);
        screen.ctx.set_pixels_per_point(1.5);
        screen.ctx.set_theme(egui::ThemePreference::Dark);
        let (mut card, candles) = paper_demo_card(PositionDisplayMode::Compact, true, privacy, stale);
        let mut out = None;
        for _ in 0..4 {
            out = Some(run_card_frame(&mut screen, &mut card, &candles, &plain_indicators, vec![]));
        }
        screen.save(label, out.unwrap());
    }
}
