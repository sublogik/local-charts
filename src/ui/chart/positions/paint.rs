//! Painting for chart position labels, markers, connectors, revealed controls, and tooltips.
//!
//! Flat style throughout: faint fills, 1px hairlines, bare icons, theme tokens only, never blue.
//! Live and snapshot frames share the resting painters so pictures match the quiet live chart.

use super::layout::{
    CELL_PAD, ColumnLayout, DIVIDER_PAD, PlacedExit, PlacedPosition, STRIPE_WIDTH, badge_font,
    direction_color, exit_role_color, label_font, pnl_color, tooltip_font,
};
use crate::model::PriceFormat;
use crate::model::chart::position::{PnlSign, PositionDisplayMode};
use crate::ui::chart::canvas::{self, CanvasStyle};
use crate::ui::chart::price_text::PriceAxis;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use eframe::egui::{
    Align2, Color32, CornerRadius, Painter, Rect, Shape, Stroke, StrokeKind, Vec2, pos2,
    vec2,
};

const LABEL_RADIUS: f32 = 4.0;
const CONTROL_RADIUS: f32 = 4.0;
const TOOLTIP_RADIUS: f32 = 4.0;

/// What is hovered/highlighted during an interactive frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PaintHighlight<'a> {
    /// Active position id (hovered, focused, or tapped). `None` = completely at rest.
    pub active_position: Option<&'a str>,
    /// Inspected exit id (`None` means entry is inspected when `active_position.is_some()`).
    pub inspected_exit: Option<&'a str>,
    /// Hovered close/cancel button key (`None` = none hovered).
    pub hot_control: Option<HotControl<'a>>,
    /// Keyboard-focused rect, if any, for focus ring painting.
    pub focus_rect: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HotControl<'a> {
    CloseEntry(&'a str),
    ShiftHandle(&'a str),
    CancelExit(&'a str, &'a str),
    DragHandle(&'a str, &'a str),
}

/// Paints the quiet at-rest view (shared by snapshots, drawing placement, and idle live frames).
pub(super) fn paint_resting(
    painter: &Painter,
    plot: Rect,
    rect: Rect,
    style: &CanvasStyle,
    layout: &ColumnLayout,
    mode: PositionDisplayMode,
    privacy: bool,
) {
    if mode == PositionDisplayMode::Hidden {
        return;
    }
    let clipped = painter.with_clip_rect(plot);
    let axis = PriceAxis::new(plot, rect);
    let backdrop = style.fill.foot();

    for pos in &layout.positions {
        match mode {
            PositionDisplayMode::Hidden => {}
            PositionDisplayMode::MarkerOnly => {
                if pos.entry_visible {
                    paint_marker_only(&clipped, axis, pos, backdrop, privacy, false);
                }
            }
            PositionDisplayMode::Compact => {
                if pos.entry_visible {
                    if style.position_entry_guide {
                        paint_entry_guide(&clipped, plot, pos, privacy, false);
                    }
                    paint_entry_label(&clipped, layout, pos, backdrop, privacy, 1.0, false);
                }
                for exit in &pos.exits {
                    paint_exit_label(&clipped, layout, exit, backdrop, privacy, 1.0, false);
                }
            }
        }
    }
}

/// Paints the interactive frame: resting items plus active group highlight, vertical connector,
/// revealed handles/actions (only where editable), and distance tooltip above the inspected level.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_interactive(
    painter: &Painter,
    plot: Rect,
    rect: Rect,
    style: &CanvasStyle,
    format: PriceFormat,
    layout: &ColumnLayout,
    mode: PositionDisplayMode,
    privacy: bool,
    highlight: PaintHighlight<'_>,
) {
    if mode == PositionDisplayMode::Hidden {
        return;
    }
    let clipped = painter.with_clip_rect(plot);
    let axis = PriceAxis::new(plot, rect);
    let backdrop = style.fill.foot();
    let has_active = highlight.active_position.is_some();

    // Pass 1: non-active positions (dimmed softly when another position is selected).
    for pos in &layout.positions {
        let is_active = highlight.active_position == Some(pos.position.id.as_str());
        if is_active {
            continue;
        }
        let opacity = if has_active { 0.42 } else { 1.0 };
        match mode {
            PositionDisplayMode::Hidden => {}
            PositionDisplayMode::MarkerOnly => {
                if pos.entry_visible {
                    paint_marker_only(&clipped, axis, pos, backdrop, privacy, false);
                }
            }
            PositionDisplayMode::Compact => {
                if pos.entry_visible {
                    if style.position_entry_guide {
                        paint_entry_guide(&clipped, plot, pos, privacy, false);
                    }
                    paint_entry_label(&clipped, layout, pos, backdrop, privacy, opacity, false);
                }
                for exit in &pos.exits {
                    paint_exit_label(&clipped, layout, exit, backdrop, privacy, opacity, false);
                }
            }
        }
    }

    // Pass 2: active (hovered/focused/tapped) position on top with connector, controls, tooltip.
    if let Some(active_id) = highlight.active_position
        && let Some(pos) = layout.positions.iter().find(|p| p.position.id == active_id)
    {
        if mode == PositionDisplayMode::MarkerOnly && pos.entry_visible {
            paint_marker_only(&clipped, axis, pos, backdrop, privacy, true);
        }
        // Subtle illuminated entry guide on hover/focus (only when entry is in view).
        if pos.entry_visible {
            paint_entry_guide(&clipped, plot, pos, privacy, true);
        }
        // Subtle dashed horizontal guide for any actively dragged exit level.
        for exit in &pos.exits {
            if exit.dragging {
                let color = exit_role_color(exit.exit.role, privacy).gamma_multiply(0.65);
                paint_dashed_h(&clipped, plot, plot.left(), plot.right(), exit.price_y, color, 4.0, 3.0);
            }
        }
        // Vertical connector linking visible levels of this position only.
        paint_connector(&clipped, pos, privacy);
        // Labels stay completely still at their exact resting rects.
        if pos.entry_visible {
            paint_entry_label(&clipped, layout, pos, backdrop, privacy, 1.0, true);
        }
        for exit in &pos.exits {
            paint_exit_label(&clipped, layout, exit, backdrop, privacy, 1.0, true);
        }
        // Revealed handles and action buttons ONLY where editing is supported.
        if pos.position.allows_editing() {
            if let Some(r) = pos.shift_handle_rect {
                let hot = highlight.hot_control == Some(HotControl::ShiftHandle(&pos.position.id));
                paint_handle(&clipped, r, backdrop, hot);
            }
            if let Some(r) = pos.close_rect {
                let hot = highlight.hot_control == Some(HotControl::CloseEntry(&pos.position.id));
                paint_action_button(&clipped, r, backdrop, hot);
            }
            for exit in &pos.exits {
                if let Some(r) = exit.handle_rect {
                    let hot = highlight.hot_control
                        == Some(HotControl::DragHandle(&pos.position.id, &exit.exit.id));
                    paint_handle(&clipped, r, backdrop, hot || exit.dragging);
                }
                if let Some(r) = exit.cancel_rect {
                    let hot = highlight.hot_control
                        == Some(HotControl::CancelExit(&pos.position.id, &exit.exit.id));
                    paint_action_button(&clipped, r, backdrop, hot);
                }
            }
        }
        // Keyboard focus ring when navigated via Tab.
        if let Some(focus) = highlight.focus_rect {
            clipped.rect_stroke(
                focus.expand(1.5),
                LABEL_RADIUS + 1.0,
                Stroke::new(1.5, theme::text_primary().gamma_multiply(0.8)),
                StrokeKind::Outside,
            );
        }
        // Compact distance tooltip above the inspected level (% and ticks from entry).
        if let Some((tip_rect, tip_text)) =
            pos.tooltip_for(&clipped, plot, format, highlight.inspected_exit)
        {
            paint_tooltip(&clipped, tip_rect, &tip_text);
        }
    }
}

/// Subtle horizontal entry guide across the plot (only when the entry price is in view).
fn paint_entry_guide(
    painter: &Painter,
    plot: Rect,
    pos: &PlacedPosition,
    privacy: bool,
    active: bool,
) {
    let Some(entry_rect) = pos.entry_rect else {
        return;
    };
    let dir = direction_color(pos.position.side(), privacy);
    let alpha = if active { 0.45 } else { 0.24 };
    let color = dir.gamma_multiply(alpha);
    let y = pos.entry_price_y;
    let (dash, gap) = if active { (4.0, 3.0) } else { (2.0, 4.0) };
    // Run across the plot without striking through the label itself (works on both right & left scales).
    if entry_rect.left() > plot.left() + 2.0 {
        paint_dashed_h(painter, plot, plot.left(), entry_rect.left() - 2.0, y, color, dash, gap);
    }
    if plot.right() > entry_rect.right() + 2.0 {
        paint_dashed_h(painter, plot, entry_rect.right() + 2.0, plot.right(), y, color, dash, gap);
    }
}

fn paint_dashed_h(
    painter: &Painter,
    plot: Rect,
    from_x: f32,
    to_x: f32,
    y: f32,
    color: Color32,
    dash: f32,
    gap: f32,
) {
    painter.extend(canvas::dashed(
        &[pos2(from_x, y), pos2(to_x, y)],
        plot,
        Stroke::new(1.0, color),
        dash,
        gap,
    ));
}

/// Small alert-style notched pointer on the plot edge of the price scale (Marker only mode).
fn paint_marker_only(
    painter: &Painter,
    axis: PriceAxis,
    pos: &PlacedPosition,
    backdrop: Color32,
    privacy: bool,
    active: bool,
) {
    let Some(r) = pos.marker_rect else {
        return;
    };
    let dir = direction_color(pos.position.side(), privacy);
    let fill_alpha = if active { 0.92 } else { 0.78 };
    let fill = backdrop.blend(dir.gamma_multiply(fill_alpha));
    let cy = r.center().y;
    let tip = 4.0;
    let pts = if axis.on_left() {
        // Points left toward the left-side price axis.
        vec![
            pos2(r.left(), cy),
            pos2(r.left() + tip, r.top()),
            pos2(r.right(), r.top()),
            pos2(r.right(), r.bottom()),
            pos2(r.left() + tip, r.bottom()),
        ]
    } else {
        // Points right toward the right-side price axis (disjoint from alert triangles on axis side).
        vec![
            pos2(r.right(), cy),
            pos2(r.right() - tip, r.top()),
            pos2(r.left(), r.top()),
            pos2(r.left(), r.bottom()),
            pos2(r.right() - tip, r.bottom()),
        ]
    };
    painter.add(Shape::convex_polygon(
        pts,
        fill,
        Stroke::new(
            if active { 1.25 } else { 0.75 },
            if active {
                theme::text_primary().gamma_multiply(0.85)
            } else {
                dir.gamma_multiply(0.95)
            },
        ),
    ));
    // Subtle inner status dot indicating profit/loss independently of direction (e.g. green dot
    // inside a red short marker makes a profitable short visible even in Marker only mode).
    if !privacy && matches!(pos.pnl_sign, PnlSign::Profit | PnlSign::Loss | PnlSign::Stale) {
        let dot_color = match pos.pnl_sign {
            PnlSign::Profit => theme::up(),
            PnlSign::Loss => theme::down(),
            PnlSign::Stale => theme::REPLAY,
            _ => theme::text_secondary(),
        };
        let dot_x = if axis.on_left() {
            r.right() - 3.2
        } else {
            r.left() + 3.2
        };
        painter.circle_filled(pos2(dot_x, cy), 2.2, backdrop);
        painter.circle_filled(pos2(dot_x, cy), 1.6, dot_color);
    }
}

/// Live entry label: `[stripe | signed size] | [unrealized P&L + currency]`.
#[allow(clippy::too_many_arguments)]
fn paint_entry_label(
    painter: &Painter,
    layout: &ColumnLayout,
    pos: &PlacedPosition,
    backdrop: Color32,
    privacy: bool,
    opacity: f32,
    active: bool,
) {
    let Some(rect) = pos.entry_rect else {
        return;
    };
    let dir = direction_color(pos.position.side(), privacy).gamma_multiply(opacity);
    let pnl_ink = pnl_color(pos.pnl_sign, false).gamma_multiply(opacity);
    let surface = backdrop.blend(theme::card_fill(active).gamma_multiply(if active { 0.98 } else { 0.94 }));
    let border = if active {
        theme::text_primary().gamma_multiply(0.45)
    } else {
        theme::card_border(false).gamma_multiply(0.9 * opacity)
    };

    // Opaque flat plate so candles/grid behind do not bleed through numbers.
    painter.rect_filled(rect, LABEL_RADIUS, backdrop.gamma_multiply(opacity));
    painter.rect_filled(rect, LABEL_RADIUS, surface);

    // Independent left direction tint + 3px accent stripe on the size half only.
    let left_half = Rect::from_min_max(rect.min, pos2(layout.divider_x, rect.bottom()));
    painter.rect_filled(
        left_half,
        CornerRadius {
            nw: LABEL_RADIUS as u8,
            sw: LABEL_RADIUS as u8,
            ne: 0,
            se: 0,
        },
        dir.gamma_multiply(if privacy { 0.08 } else { 0.14 }),
    );
    let stripe = Rect::from_min_size(rect.min, vec2(STRIPE_WIDTH, rect.height()));
    painter.rect_filled(
        stripe,
        CornerRadius {
            nw: LABEL_RADIUS as u8,
            sw: LABEL_RADIUS as u8,
            ne: 0,
            se: 0,
        },
        dir.gamma_multiply(0.9),
    );

    // Crisp 1px outer hairline border.
    painter.rect_stroke(rect, LABEL_RADIUS, Stroke::new(1.0, border), StrokeKind::Inside);

    // Hairline vertical divider `|` between signed size and P&L.
    painter.vline(
        layout.divider_x,
        (rect.top() + 4.0)..=(rect.bottom() - 4.0),
        Stroke::new(1.0, theme::ink(55).gamma_multiply(opacity)),
    );

    // Signed size right-aligned inside the stable left cell.
    let font = label_font();
    let size_color = if privacy {
        theme::text_secondary().gamma_multiply(opacity)
    } else {
        dir
    };
    painter.text(
        pos2(layout.divider_x - DIVIDER_PAD, rect.center().y),
        Align2::RIGHT_CENTER,
        &pos.size_text,
        font.clone(),
        size_color,
    );

    // Unrealized P&L right-aligned inside the stable right cell.
    painter.text(
        pos2(rect.right() - CELL_PAD, rect.center().y),
        Align2::RIGHT_CENTER,
        &pos.pnl_text,
        font,
        pnl_ink,
    );
}

/// Confirmed stop or target label: aligned in the exact same column and divider_x, visually
/// distinct from live P&L (quieter outlined/projected plate, SL/TP role badge, muted P&L tint).
#[allow(clippy::too_many_arguments)]
fn paint_exit_label(
    painter: &Painter,
    layout: &ColumnLayout,
    exit: &PlacedExit,
    backdrop: Color32,
    privacy: bool,
    opacity: f32,
    active: bool,
) {
    let rect = exit.rect;
    let role_ink = exit_role_color(exit.exit.role, privacy).gamma_multiply(opacity);
    let pnl_ink = pnl_color(exit.pnl_sign, true).gamma_multiply(opacity);
    let border_alpha = if active || exit.dragging { 0.72 } else { 0.42 };
    let border_color = if privacy {
        theme::card_border(active).gamma_multiply(opacity)
    } else {
        role_ink.gamma_multiply(border_alpha)
    };

    // Quieter outlined plate (distinct from the live entry pill's solid direction stripe & fill).
    painter.rect_filled(rect, LABEL_RADIUS, backdrop.gamma_multiply(0.92 * opacity));
    painter.rect_filled(
        rect,
        LABEL_RADIUS,
        role_ink.gamma_multiply(if active { 0.09 } else { 0.05 }),
    );
    painter.rect_stroke(
        rect,
        LABEL_RADIUS,
        Stroke::new(1.0, border_color),
        StrokeKind::Inside,
    );

    // Hairline vertical divider `|` aligned with the entry label's divider.
    painter.vline(
        layout.divider_x,
        (rect.top() + 5.0)..=(rect.bottom() - 5.0),
        Stroke::new(1.0, theme::ink(40).gamma_multiply(opacity)),
    );

    // Role badge (`SL` / `TP`) on left of cell + exit quantity right-aligned to divider.
    painter.text(
        pos2(rect.left() + CELL_PAD, rect.center().y),
        Align2::LEFT_CENTER,
        &exit.badge,
        badge_font(),
        role_ink.gamma_multiply(0.85),
    );
    painter.text(
        pos2(layout.divider_x - DIVIDER_PAD, rect.center().y),
        Align2::RIGHT_CENTER,
        &exit.size_text,
        label_font(),
        theme::text_secondary().gamma_multiply(opacity),
    );

    // Projected gain/loss right-aligned inside the stable right cell.
    painter.text(
        pos2(rect.right() - CELL_PAD, rect.center().y),
        Align2::RIGHT_CENTER,
        &exit.pnl_text,
        label_font(),
        pnl_ink,
    );
}

/// Vertical connector linking the selected position's visible levels (hover/focus only).
fn paint_connector(painter: &Painter, pos: &PlacedPosition, privacy: bool) {
    let visible_levels = usize::from(pos.entry_y.is_some()) + pos.exits.len();
    if visible_levels < 2 {
        return;
    }
    let Some(anchor_rect) = pos
        .entry_rect
        .or_else(|| pos.exits.first().map(|e| e.rect))
    else {
        return;
    };
    let dir = direction_color(pos.position.side(), privacy);
    let rail_color = dir.gamma_multiply(0.55);
    let stroke = Stroke::new(1.5, rail_color);

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    if let Some(ey) = pos.entry_y {
        min_y = min_y.min(ey);
        max_y = max_y.max(ey);
    }
    for exit in &pos.exits {
        min_y = min_y.min(exit.y);
        max_y = max_y.max(exit.y);
    }

    let x = pos.connector_x;
    let edge_x = if pos.wing_on_left {
        anchor_rect.left()
    } else {
        anchor_rect.right()
    };

    painter.line_segment([pos2(x, min_y), pos2(x, max_y)], stroke);
    // Horizontal ticks from the rail into visible entry and each visible exit level.
    if let Some(ey) = pos.entry_y {
        painter.line_segment([pos2(x, ey), pos2(edge_x, ey)], stroke);
    }
    for exit in &pos.exits {
        let tick_color = exit_role_color(exit.exit.role, privacy).gamma_multiply(0.7);
        painter.line_segment(
            [pos2(x, exit.y), pos2(edge_x, exit.y)],
            Stroke::new(1.5, tick_color),
        );
    }
}

/// Subtle grip handle revealed beside editable levels on hover/focus.
fn paint_handle(painter: &Painter, rect: Rect, backdrop: Color32, hot: bool) {
    let fill = backdrop.blend(theme::card_fill(hot));
    let border = if hot {
        theme::text_primary().gamma_multiply(0.5)
    } else {
        theme::card_border(false)
    };
    painter.rect_filled(rect, CONTROL_RADIUS, backdrop);
    painter.rect_filled(rect, CONTROL_RADIUS, fill);
    painter.rect_stroke(rect, CONTROL_RADIUS, Stroke::new(1.0, border), StrokeKind::Inside);

    // 6-dot drag grip (2 columns × 3 rows), bare neutral ink.
    let dot_color = if hot {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let c = rect.center();
    for dx in [-2.0, 2.0] {
        for dy in [-4.0, 0.0, 4.0] {
            painter.circle_filled(pos2(c.x + dx, c.y + dy), 1.0, dot_color);
        }
    }
}

/// Bare flat `×` close/cancel button revealed beside editable levels on hover/focus.
fn paint_action_button(painter: &Painter, rect: Rect, backdrop: Color32, hot: bool) {
    let fill = if hot {
        backdrop.blend(theme::down().gamma_multiply(0.18))
    } else {
        backdrop.blend(theme::card_fill(false))
    };
    let border = if hot {
        theme::down().gamma_multiply(0.65)
    } else {
        theme::card_border(false)
    };
    painter.rect_filled(rect, CONTROL_RADIUS, backdrop);
    painter.rect_filled(rect, CONTROL_RADIUS, fill);
    painter.rect_stroke(rect, CONTROL_RADIUS, Stroke::new(1.0, border), StrokeKind::Inside);
    icons::paint(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(11.0)),
        Icon::Xmark,
        if hot {
            theme::down()
        } else {
            theme::text_secondary()
        },
    );
}

/// Compact floating distance tooltip above the inspected level (% and ticks from entry).
fn paint_tooltip(painter: &Painter, rect: Rect, text: &str) {
    painter.rect_filled(rect, TOOLTIP_RADIUS, theme::floating());
    painter.rect_stroke(
        rect,
        TOOLTIP_RADIUS,
        Stroke::new(1.0, theme::card_border(false)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        tooltip_font(),
        theme::text_primary(),
    );
}
