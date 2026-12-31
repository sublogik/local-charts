//! Pure pixel geometry for chart position labels, markers, connectors, revealed controls,
//! hover bridges, and inspection tooltips.
//!
//! All widths are measured through `price_text::widest_digits` so live price ticks never shift
//! the column edge or cause values to jump. Label rectangles are identical at rest and during
//! hover/focus/tap; revealed handles and action buttons sit outside the label in an adjacent wing.

use crate::model::PriceFormat;
use crate::model::chart::position::{
    ChartPosition, ExitRole, PnlSign, PositionDisplayMode, PositionExit, PositionSide,
    format_exit_size, format_inspection_tooltip, format_pnl, format_projected_pnl,
    format_signed_size, level_distance, projected_pnl, rounded_pnl_sign,
};
use crate::ui::chart::canvas::CanvasStyle;
use crate::ui::chart::card::PriceScale;
use crate::ui::chart::price_text::{self, PriceAxis};
use eframe::egui::{Color32, FontId, Painter, Pos2, Rect, pos2, vec2};

/// Height of every label in the aligned narrow column.
pub(super) const LABEL_HEIGHT: f32 = 22.0;
/// Minimum vertical centre-to-centre spacing between stacked labels.
const STACK_STEP: f32 = LABEL_HEIGHT + 3.0;
/// Inset between the price axis border and the narrow column.
const COLUMN_AXIS_INSET: f32 = 12.0;
/// Horizontal clearance kept around the latest visible candle so no label covers it.
const LATEST_BAR_CLEARANCE: f32 = 8.0;
/// Left direction stripe width on the live entry label.
pub(super) const STRIPE_WIDTH: f32 = 3.0;
/// Padding inside each cell of a label.
pub(super) const CELL_PAD: f32 = 6.0;
/// Horizontal space around the hairline `|` divider.
pub(super) const DIVIDER_PAD: f32 = 5.0;
/// Width of the small alert-style marker on the plot edge of the price scale.
pub(super) const MARKER_WIDTH: f32 = 10.0;
/// Height of the small alert-style marker.
pub(super) const MARKER_HEIGHT: f32 = 12.0;
/// Pointer hit square beside the price scale for a marker-only tag (plot side of `axis.inner`,
/// disjoint from alert hit squares which occupy the axis side of `axis.inner`).
const MARKER_HIT_W: f32 = 16.0;
const MARKER_HIT_H: f32 = 18.0;
/// Width of one revealed control button (Close / Cancel) or drag handle.
pub(super) const CONTROL_WIDTH: f32 = 20.0;
pub(super) const HANDLE_WIDTH: f32 = 15.0;
/// Gap between the label edge and its revealed control wing (clears the vertical connector rail).
pub(super) const WING_GAP: f32 = 8.0;
/// Tooltip height and gap above the inspected level.
pub(super) const TOOLTIP_HEIGHT: f32 = 20.0;
const TOOLTIP_GAP: f32 = 5.0;
pub(super) const TOOLTIP_PAD_X: f32 = 7.0;

pub(super) fn label_font() -> FontId {
    FontId::proportional(11.0)
}

pub(super) fn badge_font() -> FontId {
    FontId::proportional(9.5)
}

pub(super) fn tooltip_font() -> FontId {
    FontId::proportional(10.5)
}

/// Optional live drag override for one editable paper exit (or Shift+drag delta for exits).
#[derive(Clone, Debug)]
pub(super) enum DragPreview {
    Exit {
        position_id: String,
        exit_id: String,
        price: f64,
    },
    ShiftExits {
        position_id: String,
        delta: f64,
    },
}

/// One placed confirmed stop or target row inside a position group.
#[derive(Clone, Debug)]
pub(super) struct PlacedExit {
    pub exit: PositionExit,
    /// Displayed price (follows live drag preview while dragging).
    pub shown_price: f64,
    /// True price y on the scale.
    pub price_y: f32,
    /// De-overlapped resting centre y (never moves between rest and hover).
    pub y: f32,
    /// Label rect in the aligned column (identical at rest and hover).
    pub rect: Rect,
    /// Role badge text (`SL` / `TP`) and exit quantity text.
    pub badge: String,
    pub size_text: String,
    pub pnl_text: String,
    pub pnl_sign: PnlSign,
    /// Revealed only when this position is active AND `exit.editable == true`.
    pub handle_rect: Option<Rect>,
    pub cancel_rect: Option<Rect>,
    /// True while this exit is actively dragged.
    pub dragging: bool,
}

/// One placed open position and its confirmed exits.
#[derive(Clone, Debug)]
pub(super) struct PlacedPosition {
    pub position: ChartPosition,
    /// Whether `average_entry_price` falls inside the visible vertical price range of `plot`.
    /// When false, no entry label, entry guide, or scale marker is painted at a clamped price.
    pub entry_visible: bool,
    /// True entry price y on the scale (valid when `entry_visible` is true).
    pub entry_price_y: f32,
    /// De-overlapped entry label centre y (`Some` iff `entry_visible`).
    pub entry_y: Option<f32>,
    /// Entry label rect in the aligned narrow column (`Some` iff `entry_visible`).
    pub entry_rect: Option<Rect>,
    /// Marker-only flag rect on the plot edge of the price scale (`Some` iff `entry_visible`).
    pub marker_rect: Option<Rect>,
    /// Marker-only hit rect on the plot edge of the price scale (`Some` iff `entry_visible`).
    pub marker_hit: Option<Rect>,
    /// Entry cell texts.
    pub size_text: String,
    pub pnl_text: String,
    pub pnl_sign: PnlSign,
    /// Confirmed stop and target rows.
    pub exits: Vec<PlacedExit>,
    /// Revealed only when active AND `entry_visible` AND `position.allows_editing()`.
    pub close_rect: Option<Rect>,
    pub shift_handle_rect: Option<Rect>,
    /// Vertical connector rail x linking stop ↔ entry ↔ target when active.
    pub connector_x: f32,
    /// Whether controls & connector sit on the left side of the column (`true`) or right (`false`).
    pub wing_on_left: bool,
}

impl PlacedPosition {
    /// Whether the pointer is inside this position's hover bridge: all labels, revealed controls,
    /// connector corridor, and (in MarkerOnly mode) the marker itself.
    pub(super) fn bridge_contains(&self, pos: Pos2, mode: PositionDisplayMode) -> bool {
        let mut union: Option<Rect> = None;
        let mut include = |rect: Rect| {
            union = Some(match union {
                Some(current) => current.union(rect),
                None => rect,
            });
        };
        if let Some(r) = self.entry_rect {
            include(r);
        }
        if mode == PositionDisplayMode::MarkerOnly
            && let Some(r) = self.marker_hit
        {
            include(r);
        }
        if let Some(r) = self.close_rect {
            include(r);
        }
        if let Some(r) = self.shift_handle_rect {
            include(r);
        }
        for exit in &self.exits {
            include(exit.rect);
            if let Some(r) = exit.handle_rect {
                include(r);
            }
            if let Some(r) = exit.cancel_rect {
                include(r);
            }
        }
        let Some(mut union) = union else {
            return false;
        };
        // Include the connector rail and a small tolerance margin so moving between levels or
        // from a label to its revealed button never drops hover.
        union = union.union(Rect::from_min_max(
            pos2(self.connector_x - 3.0, union.top()),
            pos2(self.connector_x + 3.0, union.bottom()),
        ));
        union.expand(5.0).contains(pos)
    }

    /// The inspected level's rect, price, and tooltip text (`None` if the inspected level is off-screen).
    pub(super) fn tooltip_for(
        &self,
        painter: &Painter,
        plot: Rect,
        format: PriceFormat,
        inspected_exit: Option<&str>,
    ) -> Option<(Rect, String)> {
        let read_only_note = (!self.position.allows_editing()).then(|| match self.position.origin {
            crate::model::chart::position::PositionOrigin::Ibkr { paper: true } => {
                crate::i18n::tr!("IBKR Paper · Read-only")
            }
            crate::model::chart::position::PositionOrigin::Ibkr { paper: false } => {
                crate::i18n::tr!("IBKR · Read-only")
            }
            crate::model::chart::position::PositionOrigin::Paper => "",
        });
        let (anchor, text) = if let Some(exit) = inspected_exit
            .and_then(|id| self.exits.iter().find(|e| e.exit.id == id))
        {
            let price_text = format.format(exit.shown_price);
            let dist = level_distance(
                self.position.side(),
                self.position.average_entry_price,
                exit.shown_price,
                self.position.tick_size,
            );
            let prefix = exit.exit.role.title();
            let text = format_inspection_tooltip(prefix, &price_text, dist, false, read_only_note);
            (exit.rect, text)
        } else {
            let entry_rect = self.entry_rect?;
            let price_text = format.format(self.position.average_entry_price);
            let stale = self.position.unrealized_pnl.is_stale();
            let dist = if stale {
                None
            } else {
                self.position.mark_price.and_then(|mark| {
                    level_distance(
                        self.position.side(),
                        self.position.average_entry_price,
                        mark,
                        self.position.tick_size,
                    )
                })
            };
            let text = format_inspection_tooltip(
                crate::i18n::tr!("Avg"),
                &price_text,
                dist,
                stale,
                read_only_note,
            );
            (entry_rect, text)
        };
        let galley = painter.layout_no_wrap(text.clone(), tooltip_font(), Color32::PLACEHOLDER);
        let size = vec2(galley.size().x + TOOLTIP_PAD_X * 2.0, TOOLTIP_HEIGHT);
        let max_left = (plot.right() - size.x - 4.0).max(plot.left() + 4.0);
        let left = (anchor.right() - size.x).clamp(plot.left() + 4.0, max_left);
        // Place cleanly above the inspected level; flip below only if too close to plot.top().
        let above_top = anchor.top() - TOOLTIP_GAP - size.y;
        let top = if above_top >= plot.top() + 4.0 {
            above_top
        } else {
            (anchor.bottom() + TOOLTIP_GAP).min(plot.bottom() - size.y - 4.0)
        };
        Some((Rect::from_min_size(pos2(left, top), size), text))
    }
}

/// The complete measured layout for all visible positions on one chart.
#[derive(Clone, Debug)]
pub(super) struct ColumnLayout {
    #[cfg(test)]
    pub column_left: f32,
    #[cfg(test)]
    pub column_right: f32,
    pub divider_x: f32,
    pub positions: Vec<PlacedPosition>,
}

/// Measures a text string using the widest digit so ticking numbers never shift column widths.
fn stable_width(painter: &Painter, text: &str, font: &FontId) -> f32 {
    let widened = price_text::widest_digits(painter, text, font);
    painter
        .layout_no_wrap(widened, font.clone(), Color32::PLACEHOLDER)
        .size()
        .x
}

/// Computes the horizontal column placement `(left, right)` that fits inside `plot`, keeps the
/// price scale clear, and avoids covering `latest_bar_span` whenever the plot has room.
pub(super) fn place_column_x(
    plot: Rect,
    column_width: f32,
    latest_bar_span: Option<(f32, f32)>,
) -> (f32, f32) {
    let width = column_width.min((plot.width() - 8.0).max(1.0));
    let min_left = plot.left() + 4.0;
    let max_right = plot.right() - 4.0;
    let clamp_right = |right: f32| {
        let r = right.clamp(min_left + width, max_right);
        (r - width, r)
    };

    // Preferred resting spot: right-aligned inside the empty right margin (quiet, near the scale).
    let (pref_left, pref_right) = clamp_right(plot.right() - COLUMN_AXIS_INSET);

    let Some((bar_left, bar_right)) = latest_bar_span else {
        return (pref_left, pref_right);
    };
    let guard_left = bar_left - LATEST_BAR_CLEARANCE;
    let guard_right = bar_right + LATEST_BAR_CLEARANCE;
    let overlaps_latest = |l: f32, r: f32| r > guard_left && l < guard_right;

    if !overlaps_latest(pref_left, pref_right) {
        return (pref_left, pref_right);
    }

    // If the right margin is too narrow (e.g. latest bar sits right next to the price axis),
    // try placing the column immediately to the left of the latest bar so it never covers it.
    let left_of_bar_right = guard_left;
    let left_of_bar_left = left_of_bar_right - width;
    if left_of_bar_left >= min_left {
        return (left_of_bar_left, left_of_bar_right);
    }

    // Otherwise try placing to the right of the latest bar if room exists.
    let right_of_bar_left = guard_right;
    let right_of_bar_right = right_of_bar_left + width;
    if right_of_bar_right <= max_right {
        return (right_of_bar_left, right_of_bar_right);
    }

    // Extremely narrow plot: keep inside the plot without touching the price scale.
    (pref_left, pref_right)
}

/// Spreads a sorted list of target y coordinates minimally so no two labels overlap and none
/// fall outside `[top, bottom]`, while also steering clear of any `blocked_bands` (e.g. open alert pills).
fn deoverlap_y(
    targets: &[f32],
    top: f32,
    bottom: f32,
    blocked_bands: &[(f32, f32)],
) -> Vec<f32> {
    if targets.is_empty() {
        return Vec::new();
    }
    let low = top + LABEL_HEIGHT * 0.5 + 2.0;
    let high = (bottom - LABEL_HEIGHT * 0.5 - 2.0).max(low);
    let steps = targets.len().saturating_sub(1) as f32;
    let step = if steps > 0.0 {
        STACK_STEP.min((high - low).max(0.0) / steps)
    } else {
        STACK_STEP
    };

    // First nudge any target that lands directly inside an open alert pill's y-band.
    let mut adjusted: Vec<f32> = targets
        .iter()
        .map(|&y| {
            let mut y = y.clamp(low, high);
            for &(band_top, band_bottom) in blocked_bands {
                let half = LABEL_HEIGHT * 0.5 + 2.0;
                if y + half > band_top && y - half < band_bottom {
                    let below = band_bottom + half;
                    let above = band_top - half;
                    y = if below <= high {
                        below
                    } else if above >= low {
                        above
                    } else {
                        y
                    };
                }
            }
            y
        })
        .collect();

    // Standard pool-adjacent-violators pass on sorted targets so labels stay as close as possible
    // to their true prices without overlapping one another.
    let mut order: Vec<usize> = (0..adjusted.len()).collect();
    order.sort_by(|&a, &b| adjusted[a].total_cmp(&adjusted[b]));

    let mut runs: Vec<(f32, usize)> = Vec::new();
    for (rank, &idx) in order.iter().enumerate() {
        let mut run = (adjusted[idx] - step * rank as f32, 1usize);
        while let Some(&(sum, count)) = runs.last() {
            if sum / count as f32 <= run.0 / run.1 as f32 {
                break;
            }
            run = (run.0 + sum, run.1 + count);
            runs.pop();
        }
        runs.push(run);
    }
    let last_offset = (high - step * steps).max(low);
    let resolved: Vec<f32> = runs
        .iter()
        .flat_map(|&(sum, count)| std::iter::repeat_n(sum / count as f32, count))
        .enumerate()
        .map(|(rank, offset)| offset.clamp(low, last_offset) + step * rank as f32)
        .collect();
    for (rank, &idx) in order.iter().enumerate() {
        adjusted[idx] = resolved[rank];
    }
    adjusted
}

/// Builds the full measured column layout for all visible positions on `plot`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_layout(
    painter: &Painter,
    plot: Rect,
    rect: Rect,
    scale: &PriceScale,
    style: &CanvasStyle,
    positions: &[ChartPosition],
    privacy: bool,
    latest_bar_span: Option<(f32, f32)>,
    open_alert_rects: &[Rect],
    drag: Option<&DragPreview>,
) -> Option<ColumnLayout> {
    if positions.is_empty() || plot.width() < 40.0 || plot.height() < LABEL_HEIGHT {
        return None;
    }
    let font = label_font();
    let badge = badge_font();
    let axis = PriceAxis::new(plot, rect);

    // Prepare every visible position and its visible confirmed exits, measuring uniform left/right
    // cell widths with widest-digit stability so all labels share one narrow column.
    struct DraftExit {
        exit: PositionExit,
        shown_price: f64,
        price_y: f32,
        badge: String,
        size_text: String,
        pnl_text: String,
        pnl_sign: PnlSign,
        dragging: bool,
    }
    struct DraftPos {
        position: ChartPosition,
        entry_visible: bool,
        entry_price_y: f32,
        size_text: String,
        pnl_text: String,
        pnl_sign: PnlSign,
        exits: Vec<DraftExit>,
    }

    let mut drafts = Vec::new();
    let mut left_col_w = 0.0f32;
    let mut right_col_w = 0.0f32;

    for pos in positions {
        let entry_y = scale.y(pos.average_entry_price);
        let entry_visible = entry_y.is_finite() && plot.y_range().contains(entry_y);

        let size_text = format_signed_size(pos.signed_quantity, pos.quantity_increment, privacy);
        let pnl_text = format_pnl(pos.unrealized_pnl, &pos.currency, privacy);
        let pnl_sign = pos.unrealized_pnl.sign(&pos.currency, privacy);

        let mut exit_drafts = Vec::new();
        for exit in &pos.exits {
            let (shown_price, dragging) = match drag {
                Some(DragPreview::Exit {
                    position_id,
                    exit_id,
                    price,
                }) if *position_id == pos.id && *exit_id == exit.id => (*price, true),
                Some(DragPreview::ShiftExits { position_id, delta })
                    if *position_id == pos.id && exit.editable =>
                {
                    ((exit.price + *delta).max(pos.tick_size.max(1e-8)), true)
                }
                _ => (exit.price, false),
            };
            let exit_y = scale.y(shown_price);
            if !exit_y.is_finite() || !plot.y_range().contains(exit_y) {
                continue;
            }
            let proj = if dragging {
                projected_pnl(
                    pos.side(),
                    pos.average_entry_price,
                    shown_price,
                    exit.quantity,
                    pos.multiplier,
                )
            } else {
                exit.projected_pnl.or_else(|| {
                    projected_pnl(
                        pos.side(),
                        pos.average_entry_price,
                        shown_price,
                        exit.quantity,
                        pos.multiplier,
                    )
                })
            };
            let exit_badge = exit.role.badge().to_owned();
            let exit_size = format_exit_size(exit.quantity, pos.quantity_increment, privacy);
            let exit_pnl_text = format_projected_pnl(proj, &pos.currency, privacy);
            let exit_pnl_sign = if privacy {
                PnlSign::Masked
            } else {
                proj.map_or(PnlSign::Unavailable, |v| rounded_pnl_sign(v, &pos.currency))
            };
            let badge_w = stable_width(painter, &exit_badge, &badge);
            let size_w = stable_width(painter, &exit_size, &font);
            left_col_w = left_col_w.max(badge_w + 4.0 + size_w);
            right_col_w = right_col_w.max(stable_width(painter, &exit_pnl_text, &font));
            exit_drafts.push(DraftExit {
                exit: exit.clone(),
                shown_price,
                price_y: exit_y,
                badge: exit_badge,
                size_text: exit_size,
                pnl_text: exit_pnl_text,
                pnl_sign: exit_pnl_sign,
                dragging,
            });
        }

        if !entry_visible && exit_drafts.is_empty() {
            continue;
        }
        if entry_visible {
            left_col_w = left_col_w.max(stable_width(painter, &size_text, &font));
            right_col_w = right_col_w.max(stable_width(painter, &pnl_text, &font));
        }
        drafts.push(DraftPos {
            position: pos.clone(),
            entry_visible,
            entry_price_y: entry_y,
            size_text,
            pnl_text,
            pnl_sign,
            exits: exit_drafts,
        });
    }

    if drafts.is_empty() {
        return None;
    }

    let left_section_w = STRIPE_WIDTH + CELL_PAD + left_col_w + DIVIDER_PAD;
    let right_section_w = DIVIDER_PAD + right_col_w + CELL_PAD;
    let column_width = (left_section_w + 1.0 + right_section_w).ceil();
    let (column_left, column_right) = place_column_x(plot, column_width, latest_bar_span);
    let divider_x = (column_left + left_section_w).min(column_right - 8.0);

    // Collect every visible label's desired y so we can de-overlap across the column AND open alert pills.
    let mut target_ys: Vec<f32> = Vec::new();
    for draft in &drafts {
        if draft.entry_visible {
            target_ys.push(draft.entry_price_y);
        }
        for exit in &draft.exits {
            target_ys.push(exit.price_y);
        }
    }
    let blocked_bands: Vec<(f32, f32)> = open_alert_rects
        .iter()
        .filter(|alert| alert.right() > column_left - 4.0 && alert.left() < column_right + 4.0)
        .map(|alert| (alert.top(), alert.bottom()))
        .collect();
    let resolved_ys = deoverlap_y(&target_ys, plot.top(), plot.bottom(), &blocked_bands);

    // Decide whether revealed handles/buttons & the vertical connector sit on the left or right
    // of the column: prefer the plot side away from the price axis so controls never touch the scale.
    let wing_needed = HANDLE_WIDTH + CONTROL_WIDTH + WING_GAP * 2.0 + 4.0;
    let wing_on_left = if style.scale_left {
        column_right + wing_needed > plot.right() && column_left - wing_needed >= plot.left()
    } else {
        column_left - wing_needed >= plot.left() || column_right + wing_needed > plot.right()
    };
    let connector_x = if wing_on_left {
        (column_left - 4.0).max(plot.left() + 2.0)
    } else {
        (column_right + 4.0).min(plot.right() - 2.0)
    };

    let make_wing = |label_rect: Rect, has_handle: bool, has_button: bool| -> (Option<Rect>, Option<Rect>) {
        if !has_handle && !has_button {
            return (None, None);
        }
        let y_min = label_rect.top();
        let h = label_rect.height();
        if wing_on_left {
            let mut cursor = label_rect.left() - WING_GAP;
            let handle = has_handle.then(|| {
                let r = Rect::from_min_size(pos2(cursor - HANDLE_WIDTH, y_min), vec2(HANDLE_WIDTH, h));
                cursor = r.left() - 2.0;
                r
            });
            let button = has_button.then(|| {
                Rect::from_min_size(pos2(cursor - CONTROL_WIDTH, y_min), vec2(CONTROL_WIDTH, h))
            });
            (handle, button)
        } else {
            let mut cursor = label_rect.right() + WING_GAP;
            let handle = has_handle.then(|| {
                let r = Rect::from_min_size(pos2(cursor, y_min), vec2(HANDLE_WIDTH, h));
                cursor = r.right() + 2.0;
                r
            });
            let button = has_button.then(|| {
                Rect::from_min_size(pos2(cursor, y_min), vec2(CONTROL_WIDTH, h))
            });
            (handle, button)
        }
    };

    let mut cursor = 0usize;
    let mut placed_positions = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let (entry_y, entry_rect, marker_rect, marker_hit) = if draft.entry_visible {
            let ey = resolved_ys[cursor];
            cursor += 1;
            let erect = Rect::from_min_size(
                pos2(column_left, ey - LABEL_HEIGHT * 0.5),
                vec2(column_right - column_left, LABEL_HEIGHT),
            );
            // Marker-only tag sits on the plot edge of `axis.inner` (strictly disjoint from alert
            // triangles which occupy the axis side of `axis.inner`).
            let marker_y = draft.entry_price_y.clamp(
                plot.top() + MARKER_HEIGHT * 0.5 + 1.0,
                plot.bottom() - MARKER_HEIGHT * 0.5 - 1.0,
            );
            let (mrect, mhit) = if axis.on_left() {
                (
                    Rect::from_min_size(
                        pos2(axis.inner + 0.5, marker_y - MARKER_HEIGHT * 0.5),
                        vec2(MARKER_WIDTH, MARKER_HEIGHT),
                    ),
                    Rect::from_min_size(
                        pos2(axis.inner, marker_y - MARKER_HIT_H * 0.5),
                        vec2(MARKER_HIT_W, MARKER_HIT_H),
                    )
                    .intersect(plot),
                )
            } else {
                (
                    Rect::from_min_size(
                        pos2(axis.inner - 0.5 - MARKER_WIDTH, marker_y - MARKER_HEIGHT * 0.5),
                        vec2(MARKER_WIDTH, MARKER_HEIGHT),
                    ),
                    Rect::from_min_size(
                        pos2(axis.inner - MARKER_HIT_W, marker_y - MARKER_HIT_H * 0.5),
                        vec2(MARKER_HIT_W, MARKER_HIT_H),
                    )
                    .intersect(plot),
                )
            };
            (Some(ey), Some(erect), Some(mrect), Some(mhit))
        } else {
            (None, None, None, None)
        };

        let mut placed_exits = Vec::with_capacity(draft.exits.len());
        for ex in draft.exits {
            let y = resolved_ys[cursor];
            cursor += 1;
            let exit_rect = Rect::from_min_size(
                pos2(column_left, y - LABEL_HEIGHT * 0.5),
                vec2(column_right - column_left, LABEL_HEIGHT),
            );
            let editable = draft.position.allows_editing() && ex.exit.editable;
            let (handle_rect, cancel_rect) = make_wing(exit_rect, editable, editable);
            placed_exits.push(PlacedExit {
                exit: ex.exit,
                shown_price: ex.shown_price,
                price_y: ex.price_y,
                y,
                rect: exit_rect,
                badge: ex.badge,
                size_text: ex.size_text,
                pnl_text: ex.pnl_text,
                pnl_sign: ex.pnl_sign,
                handle_rect,
                cancel_rect,
                dragging: ex.dragging,
            });
        }

        let editable = draft.position.allows_editing();
        let has_shift = editable && placed_exits.iter().any(|e| e.exit.editable);
        let (shift_handle_rect, close_rect) = match entry_rect {
            Some(erect) => make_wing(erect, has_shift, editable),
            None => (None, None),
        };

        placed_positions.push(PlacedPosition {
            position: draft.position,
            entry_visible: draft.entry_visible,
            entry_price_y: draft.entry_price_y,
            entry_y,
            entry_rect,
            marker_rect,
            marker_hit,
            size_text: draft.size_text,
            pnl_text: draft.pnl_text,
            pnl_sign: draft.pnl_sign,
            exits: placed_exits,
            close_rect,
            shift_handle_rect,
            connector_x,
            wing_on_left,
        });
    }

    Some(ColumnLayout {
        #[cfg(test)]
        column_left,
        #[cfg(test)]
        column_right,
        divider_x,
        positions: placed_positions,
    })
}

/// Direction colour for long/short, kept neutral in privacy mode so no information leaks.
pub(super) fn direction_color(side: PositionSide, privacy: bool) -> Color32 {
    if privacy {
        return crate::ui::theme::text_secondary();
    }
    match side {
        PositionSide::Long => crate::ui::theme::up(),
        PositionSide::Short => crate::ui::theme::down(),
    }
}

/// Independent P&L colour (profit green, loss red, flat/masked neutral, stale amber).
pub(super) fn pnl_color(sign: PnlSign, projected: bool) -> Color32 {
    let base = match sign {
        PnlSign::Profit => crate::ui::theme::up(),
        PnlSign::Loss => crate::ui::theme::down(),
        PnlSign::Stale => crate::ui::theme::REPLAY,
        PnlSign::Flat | PnlSign::Unavailable | PnlSign::Masked => crate::ui::theme::text_secondary(),
    };
    if projected && matches!(sign, PnlSign::Profit | PnlSign::Loss) {
        base.gamma_multiply(0.84)
    } else {
        base
    }
}

/// Role border/badge colour for Stop vs Target.
pub(super) fn exit_role_color(role: ExitRole, privacy: bool) -> Color32 {
    if privacy {
        return crate::ui::theme::text_secondary();
    }
    match role {
        ExitRole::Stop => crate::ui::theme::down(),
        ExitRole::Target => crate::ui::theme::up(),
    }
}
