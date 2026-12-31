//! On-chart position display: Compact, Marker only, and Hidden modes, hover/focus/tap inspection,
//! vertical level connectors, distance tooltips, and safe editable-only controls.
//!
//! Strictly separate from chart drawings. Viewing, hovering, focusing, or hiding a position marker
//! never places, modifies, or cancels any order; IBKR positions remain strictly read-only.

mod layout;
mod paint;
#[cfg(test)]
mod tests;

use crate::i18n::tr;
use crate::model::PriceFormat;
use crate::model::chart::context::Target;
use crate::model::chart::position::{
    ChartPosition, ExitRole, PnlState, PositionDisplayMode, PositionExit, PositionOrigin,
    projected_pnl,
};
use crate::model::paper::ticket::rounded_to_tick;
use crate::model::paper::{PaperCurrency, PaperOrder, PaperOrderRole, PaperPosition};
use crate::ui::accessibility;
use crate::ui::chart::canvas::CanvasStyle;
use crate::ui::chart::card::PriceScale;
use crate::ui::kit::focus;
use crate::ui::paper::chart_trading::{MarkerMenu, PaperOverlayAction};
use eframe::egui::{self, CursorIcon, Id, Key, Pos2, Rect, Sense};
use layout::{DragPreview, build_layout};
use paint::{HotControl, PaintHighlight};
use std::time::Duration;

/// How long an inspected position group stays open after the pointer leaves its hover bridge.
const LINGER_SECONDS: f64 = 0.30;

/// What the position overlay reported for this frame.
#[derive(Default)]
pub(in crate::ui) struct Shown {
    /// Editable Paper actions (ClosePosition / ModifyOrder / ShiftExits / CancelOrder).
    /// Always empty for read-only IBKR positions.
    pub paper_actions: Vec<PaperOverlayAction>,
    /// Right-click context menu on a position label or marker.
    pub menu: Option<MarkerMenu>,
    /// True while the pointer is on an active position marker, label, or revealed control,
    /// suppressing overlapping plot/axis chrome such as the `+` button.
    pub has_pointer: bool,
    /// True when Escape was spent collapsing an active position inspection or drag.
    pub escape_consumed: bool,
}

/// Inputs for one chart's position overlay pass.
pub(in crate::ui) struct Input<'a> {
    pub chart_id: u64,
    pub plot: Rect,
    pub rect: Rect,
    pub scale: &'a PriceScale,
    pub style: &'a CanvasStyle,
    pub format: PriceFormat,
    pub mode: PositionDisplayMode,
    pub privacy: bool,
    pub positions: &'a [ChartPosition],
    /// Horizontal pixel span `[left, right]` of the newest visible candle so no label covers it.
    pub latest_bar_span: Option<(f32, f32)>,
    /// Rects of currently open alert pills so position labels de-conflict with adjacent alerts.
    pub open_alert_rects: &'a [Rect],
}

/// Temporary per-chart inspection state (never persisted, never included in snapshots).
#[derive(Clone, Debug)]
struct ActiveState {
    position_id: String,
    inspected_exit: Option<String>,
    pinned: bool,
    last_seen: f64,
}

/// Temporary per-chart drag state for an editable paper exit or Shift+drag exits.
#[derive(Clone, Debug)]
struct DragState {
    position_id: String,
    /// `Some(exit_id)` for dragging one exit; `None` for Shift+dragging all attached exits.
    exit_id: Option<String>,
    /// Dragged pointer y on the plot.
    y: f32,
    /// Starting y for Shift+drag delta computation.
    start_y: f32,
}

fn active_key(chart_id: u64) -> Id {
    Id::unique(("chart-position-active", chart_id))
}

fn drag_key(chart_id: u64) -> Id {
    Id::unique(("chart-position-drag", chart_id))
}

fn drag_escaped_key(chart_id: u64) -> Id {
    Id::unique(("chart-position-drag-escaped", chart_id))
}

fn dismissed_key(chart_id: u64) -> Id {
    Id::unique(("chart-position-dismissed", chart_id))
}

fn part_id(chart_id: u64, position_id: &str, part: &str) -> Id {
    Id::unique(("chart-position", chart_id, position_id)).with(part)
}

fn exit_part_id(chart_id: u64, position_id: &str, exit_id: &str, part: &str) -> Id {
    Id::unique(("chart-position-exit", chart_id, position_id, exit_id)).with(part)
}

/// Converts Paper trading positions and their protecting TP/SL orders into unified `ChartPosition`s,
/// returning the positions plus the indices of orders that were consumed as protective exits (so
/// non-protective working entry orders can still render as ordinary working order lines).
pub(in crate::ui) fn from_paper(
    positions: &[(PaperPosition, f64)],
    orders: &[PaperOrder],
    currency: PaperCurrency,
    quote_stale: &std::collections::HashSet<String>,
    last_prices: &std::collections::HashMap<String, f64>,
) -> (Vec<ChartPosition>, Vec<usize>) {
    let mut consumed = Vec::new();
    let mut out = Vec::with_capacity(positions.len());
    for (position, unrealized) in positions {
        let mut exits = Vec::new();
        for (idx, order) in orders.iter().enumerate() {
            if !order.protects(position.account_id, &position.instrument.key) {
                continue;
            }
            let Some(price) = order.marker_price() else {
                continue;
            };
            let role = match order.role {
                PaperOrderRole::StopLoss => ExitRole::Stop,
                PaperOrderRole::TakeProfit => ExitRole::Target,
                PaperOrderRole::Entry => continue,
            };
            consumed.push(idx);
            let qty = order.remaining_quantity();
            let side = crate::model::chart::position::PositionSide::from_signed(
                position.signed_quantity,
            );
            let multiplier = position.instrument.point_value.max(1e-9);
            let linked = order.oco_group_id.is_some()
                || order.take_profit.is_some()
                || order.stop_loss.is_some();
            exits.push(PositionExit {
                id: format!("paper-order-{}", order.id),
                paper_order_id: Some(order.id),
                role,
                price,
                quantity: qty,
                projected_pnl: projected_pnl(
                    side,
                    position.average_entry_price,
                    price,
                    qty,
                    multiplier,
                ),
                editable: true,
                linked,
            });
        }
        let stale = quote_stale.contains(&position.instrument.key);
        let pnl_state = if stale {
            PnlState::Stale(unrealized.is_finite().then_some(*unrealized))
        } else if unrealized.is_finite() {
            PnlState::Live(*unrealized)
        } else {
            PnlState::Unavailable
        };
        let mark_price = last_prices.get(&position.instrument.key).copied().or_else(|| {
            let denom = position.signed_quantity * position.instrument.point_value;
            (!stale && denom.abs() > 1e-12 && unrealized.is_finite())
                .then(|| position.average_entry_price + unrealized / denom)
        });
        out.push(ChartPosition {
            id: format!("paper:{}:{}", position.account_id, position.instrument.key),
            origin: PositionOrigin::Paper,
            paper_account_id: Some(position.account_id),
            instrument_key: position.instrument.key.clone(),
            signed_quantity: position.signed_quantity,
            average_entry_price: position.average_entry_price,
            multiplier: position.instrument.point_value.max(1e-9),
            tick_size: position.instrument.tick_size,
            quantity_increment: position.instrument.quantity_increment,
            currency: currency.code().to_owned(),
            unrealized_pnl: pnl_state,
            mark_price,
            realized_pnl: (position.realized_gross_pnl != 0.0)
                .then_some(position.realized_gross_pnl),
            exits,
        });
    }
    (out, consumed)
}

/// Paints positions strictly at rest (used by snapshots and while a drawing tool is placing).
pub(in crate::ui) fn paint_resting(painter: &egui::Painter, input: &Input<'_>) {
    if input.mode == PositionDisplayMode::Hidden || input.positions.is_empty() {
        return;
    }
    let Some(layout) = build_layout(
        painter,
        input.plot,
        input.rect,
        input.scale,
        input.style,
        input.positions,
        input.privacy,
        input.latest_bar_span,
        input.open_alert_rects,
        None,
    ) else {
        return;
    };
    paint::paint_resting(
        painter,
        input.plot,
        input.rect,
        input.style,
        &layout,
        input.mode,
        input.privacy,
    );
}

/// Draws interactive chart positions and handles hover, keyboard focus, tap/pin, Escape collapse,
/// click-outside collapse, right-click menu, and editable-only paper controls.
pub(in crate::ui) fn show(ui: &mut egui::Ui, input: &Input<'_>) -> Shown {
    let mut shown = Shown::default();
    if input.mode == PositionDisplayMode::Hidden || input.positions.is_empty() {
        clear_state(ui.ctx(), input.chart_id);
        return shown;
    }

    let now = ui.input(|i| i.time);
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let primary_clicked = ui.input(|i| i.pointer.primary_clicked());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let esc_pressed = ui.input(|i| i.key_pressed(Key::Escape));
    let shift_held = ui.input(|i| i.modifiers.shift);

    // Resolve any ongoing drag preview from the previous frame.
    let mut drag_state = ui
        .ctx()
        .data(|d| d.get_temp::<DragState>(drag_key(input.chart_id)));
    let mut drag_escaped = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(drag_escaped_key(input.chart_id)))
        .unwrap_or(false);
    if drag_state.is_some() && esc_pressed {
        focus::take_escape(ui.ctx());
        ui.ctx().data_mut(|d| d.remove::<DragState>(drag_key(input.chart_id)));
        drag_state = None;
        drag_escaped = true;
        shown.escape_consumed = true;
    }

    let drag_preview = drag_state.as_ref().and_then(|drag| {
        let pos = input.positions.iter().find(|p| p.id == drag.position_id)?;
        if !pos.allows_editing() {
            return None;
        }
        let clamped_y = drag.y.clamp(input.plot.top() + 2.0, input.plot.bottom() - 2.0);
        if let Some(exit_id) = &drag.exit_id {
            let raw = input.scale.price(clamped_y);
            let snapped = snap_price(raw, pos.tick_size)?;
            Some(DragPreview::Exit {
                position_id: drag.position_id.clone(),
                exit_id: exit_id.clone(),
                price: snapped,
            })
        } else {
            let delta = input.scale.price(clamped_y) - input.scale.price(drag.start_y);
            delta.is_finite().then(|| DragPreview::ShiftExits {
                position_id: drag.position_id.clone(),
                delta,
            })
        }
    });

    let Some(layout) = build_layout(
        ui.painter(),
        input.plot,
        input.rect,
        input.scale,
        input.style,
        input.positions,
        input.privacy,
        input.latest_bar_span,
        input.open_alert_rects,
        drag_preview.as_ref(),
    ) else {
        clear_state(ui.ctx(), input.chart_id);
        return shown;
    };

    // Load prior active inspection state; drop if its position is no longer present.
    let mut active = ui
        .ctx()
        .data(|d| d.get_temp::<ActiveState>(active_key(input.chart_id)))
        .filter(|state| layout.positions.iter().any(|p| p.position.id == state.position_id));

    // Track stationary-pointer dismissal after Escape so hovering without moving doesn't re-open.
    let mut dismissed_at = ui
        .ctx()
        .data(|d| d.get_temp::<Pos2>(dismissed_key(input.chart_id)));
    if primary_clicked
        || dismissed_at.is_some_and(|at| pointer_pos.is_none_or(|p| p.distance(at) > 2.0))
    {
        dismissed_at = None;
    }

    // Check keyboard focus across all position widgets (Tab navigation activates inspection).
    let mut focused_id = ui.memory(|m| m.focused());
    let focused_is_ours =
        focused_id.is_some_and(|fid| position_owns_id(input.chart_id, &layout.positions, fid));

    // Escape collapses an open inspection/pin/focus without touching orders or shifting the chart.
    let mut collapsed_by_escape = false;
    if (active.is_some() || focused_is_ours) && esc_pressed && !shown.escape_consumed {
        focus::take_escape(ui.ctx());
        if focused_is_ours
            && let Some(fid) = focused_id
        {
            ui.memory_mut(|m| m.surrender_focus(fid));
            focused_id = None;
        }
        active = None;
        collapsed_by_escape = true;
        dismissed_at = pointer_pos;
        shown.escape_consumed = true;
    }

    let suppress_hover = collapsed_by_escape || dismissed_at.is_some();

    let mut focus_rect = None;
    let mut keyboard_active: Option<(String, Option<String>)> = None;

    // Register interactive hit areas.
    let mut next_active = active.clone();
    let mut hot_control: Option<(HotControlKey, bool)> = None;
    let mut interacted_inside_active = false;

    for pos in &layout.positions {
        let pid = &pos.position.id;
        let is_active = active.as_ref().is_some_and(|a| a.position_id == *pid);

        // In MarkerOnly mode, register the small marker beside the scale (only when entry is in view).
        if input.mode == PositionDisplayMode::MarkerOnly
            && let (Some(marker_hit), Some(marker_rect)) = (pos.marker_hit, pos.marker_rect)
        {
            let id = part_id(input.chart_id, pid, "marker");
            let resp = accessibility::label(
                ui.interact(marker_hit, id, Sense::click()),
                marker_accessibility_label(pos, input.format, input.privacy),
            );
            if resp.has_focus() && !collapsed_by_escape {
                keyboard_active = Some((pid.clone(), None));
                focus_rect = Some(marker_rect);
                dismissed_at = None;
            }
            if resp.hovered() && !suppress_hover {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                next_active = Some(ActiveState {
                    position_id: pid.clone(),
                    inspected_exit: None,
                    pinned: active.as_ref().is_some_and(|a| a.position_id == *pid && a.pinned),
                    last_seen: now,
                });
                shown.has_pointer = true;
                interacted_inside_active = true;
            }
            if resp.clicked() && !collapsed_by_escape {
                let was_pinned = active.as_ref().is_some_and(|a| a.position_id == *pid && a.pinned);
                next_active = if was_pinned {
                    None
                } else {
                    Some(ActiveState {
                        position_id: pid.clone(),
                        inspected_exit: None,
                        pinned: true,
                        last_seen: now,
                    })
                };
                interacted_inside_active = true;
            }
            if resp.secondary_clicked()
                && let Some(at) = resp.interact_pointer_pos()
            {
                shown.menu = Some(position_menu(&pos.position, at));
                ui.ctx().request_repaint();
            }
        }

        // Register full entry & exit labels when in Compact mode OR when MarkerOnly is active.
        let labels_interactive = input.mode == PositionDisplayMode::Compact || is_active;
        if !labels_interactive {
            continue;
        }

        // 1. Entry label interaction (still rect!, only when entry price is in view).
        if let Some(entry_rect) = pos.entry_rect {
            let entry_id = part_id(input.chart_id, pid, "entry");
            let entry_sense = if pos.position.has_editable_exits() && shift_held {
                Sense::click_and_drag()
            } else {
                Sense::click()
            };
            let entry_resp = accessibility::label(
                ui.interact(entry_rect.intersect(input.plot), entry_id, entry_sense),
                entry_accessibility_label(pos, input.format, input.privacy),
            );
            if entry_resp.has_focus() && !collapsed_by_escape {
                keyboard_active = Some((pid.clone(), None));
                focus_rect = Some(entry_rect);
                dismissed_at = None;
            }
            if entry_resp.hovered() && !suppress_hover {
                ui.ctx().set_cursor_icon(if pos.position.has_editable_exits() && shift_held {
                    CursorIcon::Grab
                } else {
                    CursorIcon::PointingHand
                });
                next_active = Some(ActiveState {
                    position_id: pid.clone(),
                    inspected_exit: None,
                    pinned: active.as_ref().is_some_and(|a| a.position_id == *pid && a.pinned),
                    last_seen: now,
                });
                shown.has_pointer = true;
                interacted_inside_active = true;
            }
            if entry_resp.clicked() && !collapsed_by_escape {
                let same_pinned = active
                    .as_ref()
                    .is_some_and(|a| a.position_id == *pid && a.inspected_exit.is_none() && a.pinned);
                next_active = if same_pinned {
                    None
                } else {
                    Some(ActiveState {
                        position_id: pid.clone(),
                        inspected_exit: None,
                        pinned: true,
                        last_seen: now,
                    })
                };
                interacted_inside_active = true;
            }
            if entry_resp.secondary_clicked()
                && let Some(at) = entry_resp.interact_pointer_pos()
            {
                shown.menu = Some(position_menu(&pos.position, at));
                ui.ctx().request_repaint();
            }
            // Shift+drag on entry shifts attached editable paper exits.
            if pos.position.has_editable_exits() && shift_held {
                handle_shift_drag(
                    ui,
                    input,
                    &entry_resp,
                    pos,
                    drag_escaped,
                    &mut drag_state,
                    &mut shown.paper_actions,
                );
            }
        }

        // 2. Confirmed stop & target labels interaction (still rects!).
        for exit in &pos.exits {
            let eid = &exit.exit.id;
            let editable = pos.position.allows_editing() && exit.exit.editable;
            let exit_id = exit_part_id(input.chart_id, pid, eid, "label");
            let exit_sense = if editable {
                Sense::click_and_drag()
            } else {
                Sense::click()
            };
            let exit_resp = accessibility::label(
                ui.interact(exit.rect.intersect(input.plot), exit_id, exit_sense),
                exit_accessibility_label(exit, input.format, input.privacy),
            );
            if exit_resp.has_focus() && !collapsed_by_escape {
                keyboard_active = Some((pid.clone(), Some(eid.clone())));
                focus_rect = Some(exit.rect);
                dismissed_at = None;
            }
            if (exit_resp.hovered() && !suppress_hover) || (exit_resp.dragged() && !drag_escaped) {
                ui.ctx().set_cursor_icon(if editable {
                    CursorIcon::Grab
                } else {
                    CursorIcon::PointingHand
                });
                next_active = Some(ActiveState {
                    position_id: pid.clone(),
                    inspected_exit: Some(eid.clone()),
                    pinned: active.as_ref().is_some_and(|a| a.position_id == *pid && a.pinned),
                    last_seen: now,
                });
                shown.has_pointer = true;
                interacted_inside_active = true;
            }
            if exit_resp.clicked() && !collapsed_by_escape {
                let same_pinned = active.as_ref().is_some_and(|a| {
                    a.position_id == *pid
                        && a.inspected_exit.as_deref() == Some(eid.as_str())
                        && a.pinned
                });
                next_active = if same_pinned {
                    None
                } else {
                    Some(ActiveState {
                        position_id: pid.clone(),
                        inspected_exit: Some(eid.clone()),
                        pinned: true,
                        last_seen: now,
                    })
                };
                interacted_inside_active = true;
            }
            if exit_resp.secondary_clicked()
                && let Some(at) = exit_resp.interact_pointer_pos()
            {
                shown.menu = Some(if let Some(order_id) = exit.exit.paper_order_id {
                    MarkerMenu {
                        target: Target::Order { id: order_id },
                        at,
                    }
                } else {
                    position_menu(&pos.position, at)
                });
                ui.ctx().request_repaint();
            }
            if editable {
                handle_exit_drag(
                    ui,
                    input,
                    &exit_resp,
                    pos,
                    exit,
                    shift_held,
                    drag_escaped,
                    &mut drag_state,
                    &mut shown.paper_actions,
                );
            }
        }

        // 3. Revealed controls ONLY when this position is active AND editing is supported.
        if is_active && pos.position.allows_editing() {
            if let Some(close_rect) = pos.close_rect {
                let close_id = part_id(input.chart_id, pid, "close");
                let close_resp = accessibility::label(
                    ui.interact(close_rect.intersect(input.plot), close_id, Sense::click()),
                    tr!("Close position"),
                )
                .on_hover_text(tr!("Close position"));
                if close_resp.has_focus() && !collapsed_by_escape {
                    keyboard_active = Some((pid.clone(), None));
                    focus_rect = Some(close_rect);
                    dismissed_at = None;
                }
                if close_resp.hovered() && !suppress_hover {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    hot_control = Some((HotControlKey::CloseEntry(pid.clone()), true));
                    shown.has_pointer = true;
                    interacted_inside_active = true;
                }
                if close_resp.clicked()
                    && let Some(account_id) = pos.position.paper_account_id
                {
                    shown.paper_actions.push(PaperOverlayAction::ClosePosition {
                        account_id,
                        instrument_key: pos.position.instrument_key.clone(),
                    });
                    interacted_inside_active = true;
                }
            }
            if let Some(handle_rect) = pos.shift_handle_rect {
                let handle_id = part_id(input.chart_id, pid, "shift-handle");
                let handle_resp = accessibility::label(
                    ui.interact(
                        handle_rect.intersect(input.plot),
                        handle_id,
                        Sense::click_and_drag(),
                    ),
                    tr!("Shift+drag to move attached exits. The entry price stays fixed."),
                )
                .on_hover_text(tr!("Shift+drag to move attached exits. The entry price stays fixed."));
                if handle_resp.has_focus() && !collapsed_by_escape {
                    keyboard_active = Some((pid.clone(), None));
                    focus_rect = Some(handle_rect);
                    dismissed_at = None;
                }
                if (handle_resp.hovered() && !suppress_hover)
                    || (handle_resp.dragged() && !drag_escaped)
                {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                    hot_control = Some((HotControlKey::ShiftHandle(pid.clone()), true));
                    shown.has_pointer = true;
                    interacted_inside_active = true;
                }
                handle_shift_drag(
                    ui,
                    input,
                    &handle_resp,
                    pos,
                    drag_escaped,
                    &mut drag_state,
                    &mut shown.paper_actions,
                );
            }
            for exit in &pos.exits {
                let eid = &exit.exit.id;
                if let Some(handle_rect) = exit.handle_rect {
                    let handle_id = exit_part_id(input.chart_id, pid, eid, "handle");
                    let handle_resp = accessibility::label(
                        ui.interact(
                            handle_rect.intersect(input.plot),
                            handle_id,
                            Sense::click_and_drag(),
                        ),
                        tr!("Drag to modify; release to commit"),
                    )
                    .on_hover_text(tr!("Drag to modify; release to commit"));
                    if handle_resp.has_focus() && !collapsed_by_escape {
                        keyboard_active = Some((pid.clone(), Some(eid.clone())));
                        focus_rect = Some(handle_rect);
                        dismissed_at = None;
                    }
                    if (handle_resp.hovered() && !suppress_hover)
                        || (handle_resp.dragged() && !drag_escaped)
                    {
                        ui.ctx().set_cursor_icon(CursorIcon::Grab);
                        hot_control =
                            Some((HotControlKey::DragHandle(pid.clone(), eid.clone()), true));
                        next_active = Some(ActiveState {
                            position_id: pid.clone(),
                            inspected_exit: Some(eid.clone()),
                            pinned: active.as_ref().is_some_and(|a| a.position_id == *pid && a.pinned),
                            last_seen: now,
                        });
                        shown.has_pointer = true;
                        interacted_inside_active = true;
                    }
                    handle_exit_drag(
                        ui,
                        input,
                        &handle_resp,
                        pos,
                        exit,
                        shift_held,
                        drag_escaped,
                        &mut drag_state,
                        &mut shown.paper_actions,
                    );
                }
                if let Some(cancel_rect) = exit.cancel_rect {
                    let cancel_id = exit_part_id(input.chart_id, pid, eid, "cancel");
                    let cancel_resp = accessibility::label(
                        ui.interact(cancel_rect.intersect(input.plot), cancel_id, Sense::click()),
                        tr!("Cancel order"),
                    )
                    .on_hover_text(tr!("Cancel order"));
                    if cancel_resp.has_focus() && !collapsed_by_escape {
                        keyboard_active = Some((pid.clone(), Some(eid.clone())));
                        focus_rect = Some(cancel_rect);
                        dismissed_at = None;
                    }
                    if cancel_resp.hovered() && !suppress_hover {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        hot_control =
                            Some((HotControlKey::CancelExit(pid.clone(), eid.clone()), true));
                        next_active = Some(ActiveState {
                            position_id: pid.clone(),
                            inspected_exit: Some(eid.clone()),
                            pinned: active.as_ref().is_some_and(|a| a.position_id == *pid && a.pinned),
                            last_seen: now,
                        });
                        shown.has_pointer = true;
                        interacted_inside_active = true;
                    }
                    if cancel_resp.clicked()
                        && let Some(order_id) = exit.exit.paper_order_id
                    {
                        shown
                            .paper_actions
                            .push(PaperOverlayAction::CancelOrder(order_id));
                        interacted_inside_active = true;
                    }
                }
            }
        }
    }

    // Release the Escape drag-cancellation latch once the primary mouse button is no longer held.
    if drag_escaped && !primary_down {
        drag_escaped = false;
    }

    // Keyboard focus promotes its position to active (unless collapsed by Escape this frame).
    if !collapsed_by_escape
        && let Some((pid, eid)) = keyboard_active
    {
        next_active = Some(ActiveState {
            position_id: pid,
            inspected_exit: eid,
            pinned: next_active.as_ref().is_some_and(|a| a.pinned),
            last_seen: now,
        });
    }

    // Hover bridge + linger: keep the active group open while the pointer travels toward a
    // revealed control or between levels of the same group, and collapse cleanly on exit.
    if let Some(ref mut state) = next_active {
        let on_bridge = !suppress_hover
            && pointer_pos.is_some_and(|at| {
                layout
                    .positions
                    .iter()
                    .find(|p| p.position.id == state.position_id)
                    .is_some_and(|p| p.bridge_contains(at, input.mode))
            });
        if on_bridge || drag_state.is_some() {
            state.last_seen = now;
            shown.has_pointer = true;
        }
        // Tapping/clicking elsewhere collapses an open pin or inspection immediately.
        if primary_clicked && !interacted_inside_active && !on_bridge {
            next_active = None;
        } else {
            let focused_on_us = focus_rect.is_some() && focused_id.is_some();
            if !state.pinned && !focused_on_us && drag_state.is_none() && !on_bridge {
                let elapsed = now - state.last_seen;
                if elapsed >= LINGER_SECONDS {
                    next_active = None;
                } else {
                    let left = (LINGER_SECONDS - elapsed).max(0.02);
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f64(left));
                }
            }
        }
    }

    // Persist transient active, drag, escape-latch, and dismissal states in egui memory.
    ui.ctx().data_mut(|d| {
        match &next_active {
            Some(state) => {
                d.insert_temp(active_key(input.chart_id), state.clone());
            }
            None => d.remove::<ActiveState>(active_key(input.chart_id)),
        }
        match &drag_state {
            Some(state) => {
                d.insert_temp(drag_key(input.chart_id), state.clone());
            }
            None => d.remove::<DragState>(drag_key(input.chart_id)),
        }
        if drag_escaped {
            d.insert_temp(drag_escaped_key(input.chart_id), true);
        } else {
            d.remove::<bool>(drag_escaped_key(input.chart_id));
        }
        match dismissed_at {
            Some(at) => {
                d.insert_temp(dismissed_key(input.chart_id), at);
            }
            None => d.remove::<Pos2>(dismissed_key(input.chart_id)),
        }
    });

    let hot_ref = hot_control.as_ref().map(|(key, _)| key.as_ref());
    let highlight = PaintHighlight {
        active_position: next_active.as_ref().map(|a| a.position_id.as_str()),
        inspected_exit: next_active.as_ref().and_then(|a| a.inspected_exit.as_deref()),
        hot_control: hot_ref,
        focus_rect,
    };

    paint::paint_interactive(
        ui.painter(),
        input.plot,
        input.rect,
        input.style,
        input.format,
        &layout,
        input.mode,
        input.privacy,
        highlight,
    );

    shown
}

enum HotControlKey {
    CloseEntry(String),
    ShiftHandle(String),
    CancelExit(String, String),
    DragHandle(String, String),
}

impl HotControlKey {
    fn as_ref(&self) -> HotControl<'_> {
        match self {
            Self::CloseEntry(p) => HotControl::CloseEntry(p),
            Self::ShiftHandle(p) => HotControl::ShiftHandle(p),
            Self::CancelExit(p, e) => HotControl::CancelExit(p, e),
            Self::DragHandle(p, e) => HotControl::DragHandle(p, e),
        }
    }
}

fn position_owns_id(chart_id: u64, positions: &[layout::PlacedPosition], id: Id) -> bool {
    positions.iter().any(|pos| {
        let pid = &pos.position.id;
        id == part_id(chart_id, pid, "marker")
            || id == part_id(chart_id, pid, "entry")
            || id == part_id(chart_id, pid, "close")
            || id == part_id(chart_id, pid, "shift-handle")
            || pos.exits.iter().any(|e| {
                let eid = &e.exit.id;
                id == exit_part_id(chart_id, pid, eid, "label")
                    || id == exit_part_id(chart_id, pid, eid, "handle")
                    || id == exit_part_id(chart_id, pid, eid, "cancel")
            })
    })
}

fn clear_state(ctx: &egui::Context, chart_id: u64) {
    ctx.data_mut(|d| {
        d.remove::<ActiveState>(active_key(chart_id));
        d.remove::<DragState>(drag_key(chart_id));
        d.remove::<bool>(drag_escaped_key(chart_id));
        d.remove::<Pos2>(dismissed_key(chart_id));
    });
}

fn snap_price(price: f64, tick_size: f64) -> Option<f64> {
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    if tick_size.is_finite() && tick_size > 0.0 {
        let mut dummy = crate::model::paper::PaperInstrument::chart(
            "",
            "",
            local_charts_market_core::DataSource::Binance,
        );
        dummy.tick_size = tick_size;
        let snapped = rounded_to_tick(price, &dummy);
        (snapped.is_finite() && snapped > 0.0).then_some(snapped)
    } else {
        Some(price)
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_exit_drag(
    ui: &egui::Ui,
    input: &Input<'_>,
    resp: &egui::Response,
    pos: &layout::PlacedPosition,
    exit: &layout::PlacedExit,
    together: bool,
    drag_escaped: bool,
    drag_state: &mut Option<DragState>,
    actions: &mut Vec<PaperOverlayAction>,
) {
    let Some(order_id) = exit.exit.paper_order_id else {
        return;
    };
    if drag_escaped {
        return;
    }
    if resp.dragged() {
        if let Some(at) = resp.interact_pointer_pos() {
            *drag_state = Some(DragState {
                position_id: pos.position.id.clone(),
                exit_id: Some(exit.exit.id.clone()),
                y: at.y,
                start_y: exit.price_y,
            });
            ui.ctx().request_repaint();
        }
    } else if resp.drag_stopped() {
        let was_ours = drag_state.as_ref().is_some_and(|d| {
            d.position_id == pos.position.id && d.exit_id.as_deref() == Some(exit.exit.id.as_str())
        });
        if was_ours {
            *drag_state = None;
            if let Some(at) = resp.interact_pointer_pos() {
                let y = at.y.clamp(input.plot.top() + 2.0, input.plot.bottom() - 2.0);
                if let Some(price) = snap_price(input.scale.price(y), pos.position.tick_size)
                    && (price - exit.exit.price).abs() > 1e-12
                {
                    actions.push(PaperOverlayAction::ModifyOrder {
                        order_id,
                        price,
                        together,
                    });
                }
            }
        }
    }
}

fn handle_shift_drag(
    ui: &egui::Ui,
    input: &Input<'_>,
    resp: &egui::Response,
    pos: &layout::PlacedPosition,
    drag_escaped: bool,
    drag_state: &mut Option<DragState>,
    actions: &mut Vec<PaperOverlayAction>,
) {
    let Some(account_id) = pos.position.paper_account_id else {
        return;
    };
    if drag_escaped {
        return;
    }
    if resp.dragged() {
        if let Some(at) = resp.interact_pointer_pos() {
            let start_y = drag_state
                .as_ref()
                .filter(|d| d.position_id == pos.position.id && d.exit_id.is_none())
                .map_or(at.y, |d| d.start_y);
            *drag_state = Some(DragState {
                position_id: pos.position.id.clone(),
                exit_id: None,
                y: at.y,
                start_y,
            });
            ui.ctx().request_repaint();
        }
    } else if resp.drag_stopped() {
        let ours = drag_state
            .as_ref()
            .filter(|d| d.position_id == pos.position.id && d.exit_id.is_none())
            .cloned();
        if let Some(drag) = ours {
            *drag_state = None;
            if let Some(at) = resp.interact_pointer_pos() {
                let y = at.y.clamp(input.plot.top() + 2.0, input.plot.bottom() - 2.0);
                let delta = input.scale.price(y) - input.scale.price(drag.start_y);
                if delta.is_finite() && delta.abs() > 1e-12 {
                    actions.push(PaperOverlayAction::ShiftExits {
                        account_id,
                        instrument_key: pos.position.instrument_key.clone(),
                        delta,
                    });
                }
            }
        }
    }
}

fn position_menu(position: &ChartPosition, at: Pos2) -> MarkerMenu {
    let target = if position.allows_editing() {
        Target::Position {
            key: position.instrument_key.clone(),
        }
    } else {
        Target::ReadOnlyPosition {
            id: position.id.clone(),
        }
    };
    MarkerMenu { target, at }
}

fn entry_accessibility_label(
    pos: &layout::PlacedPosition,
    format: PriceFormat,
    privacy: bool,
) -> String {
    let price = format.format(pos.position.average_entry_price);
    if privacy {
        tr!("Position at {price}", price = price)
    } else {
        tr!(
            "Position {size} at {price}, {pnl}",
            size = pos.size_text,
            price = price,
            pnl = pos.pnl_text
        )
    }
}

fn exit_accessibility_label(
    exit: &layout::PlacedExit,
    format: PriceFormat,
    privacy: bool,
) -> String {
    let price = format.format(exit.shown_price);
    let role = exit.exit.role.title();
    if privacy {
        tr!("{role} at {price}", role = role, price = price)
    } else {
        tr!(
            "{role} {size} at {price}, {pnl}",
            role = role,
            size = exit.size_text,
            price = price,
            pnl = exit.pnl_text
        )
    }
}

fn marker_accessibility_label(
    pos: &layout::PlacedPosition,
    format: PriceFormat,
    privacy: bool,
) -> String {
    let price = format.format(pos.position.average_entry_price);
    if privacy {
        tr!("Position marker at {price}", price = price)
    } else {
        tr!(
            "Position marker {size} at {price}",
            size = pos.size_text,
            price = price
        )
    }
}
