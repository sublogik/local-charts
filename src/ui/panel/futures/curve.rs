//! Interactive flat-monochrome Forward Curve mini-chart (`egui::Painter`) for `PanelKind::Futures`.
//!
//! Plots quoted contract prices across expiries (`M1..M6+`), draws clean hairline gridlines and
//! axis labels, highlights the front month, and shows an interactive hover crosshair & tooltip
//! with price, DTE, calendar spread vs front, and annualized roll yield.

use crate::i18n::tr;
use crate::model::panel::futures::{
    FuturesContractRow, FuturesCurveSnapshot, TermStructureState, format_signed_pct,
    format_signed_spread,
};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};

const PAD_L: f32 = 14.0;
const PAD_R: f32 = 60.0;
const PAD_T: f32 = 18.0;
const PAD_B: f32 = 22.0;

/// Paints the forward curve inside `height` points of `ui`. Returns the hovered contract index,
/// if any, so the table can mirror hover state.
pub(super) fn show(
    ui: &mut Ui,
    snapshot: &FuturesCurveSnapshot,
    height: f32,
) -> Option<usize> {
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height.max(92.0)), Sense::hover());
    let painter = ui.painter_at(rect);

    // Subtle header label inside top-left of curve area
    let title = tr!("Forward curve ({root})", root = snapshot.spec.root);
    let title_g = kit::galley(
        ui,
        &title,
        size::CAPTION,
        MEDIUM,
        theme::text_secondary(),
        f32::INFINITY,
    );
    painter.galley(
        pos2(rect.left() + PAD_L, rect.top() + 4.0),
        title_g,
        Color32::PLACEHOLDER,
    );

    let quoted: Vec<&FuturesContractRow> = snapshot
        .contracts
        .iter()
        .filter(|c| c.last_price.is_some())
        .collect();

    if quoted.len() < 2 {
        let msg = tr!("Forward curve needs at least 2 quoted expiries");
        let g = kit::galley(
            ui,
            &msg,
            size::CAPTION,
            REGULAR,
            theme::text_tertiary(),
            (rect.width() - 24.0).max(40.0),
        );
        painter.galley(
            pos2(
                rect.center().x - g.size().x * 0.5,
                rect.center().y - g.size().y * 0.5 + 4.0,
            ),
            g,
            Color32::PLACEHOLDER,
        );
        return None;
    }

    let plot = Rect::from_min_max(
        pos2(rect.left() + PAD_L, rect.top() + PAD_T),
        pos2((rect.right() - PAD_R).max(rect.left() + PAD_L + 40.0), rect.bottom() - PAD_B),
    );
    if plot.width() < 32.0 || plot.height() < 32.0 {
        return None;
    }

    let mut min_p = f64::INFINITY;
    let mut max_p = f64::NEG_INFINITY;
    for c in &quoted {
        if let Some(p) = c.last_price {
            min_p = min_p.min(p);
            max_p = max_p.max(p);
        }
    }
    let span = (max_p - min_p).abs();
    let pad = if span > 1e-9 {
        span * 0.14
    } else {
        (max_p.abs() * 0.005).max(snapshot.spec.tick_size * 4.0).max(0.1)
    };
    let y_min = min_p - pad;
    let y_max = max_p + pad;
    let y_range = (y_max - y_min).max(1e-9);

    let y_of = |price: f64| -> f32 {
        let frac = ((price - y_min) / y_range).clamp(0.0, 1.0) as f32;
        plot.bottom() - frac * plot.height()
    };

    let n = quoted.len();
    let x_of = |i: usize| -> f32 {
        if n <= 1 {
            plot.center().x
        } else {
            plot.left() + (i as f32 / (n - 1) as f32) * plot.width()
        }
    };

    // Horizontal hairline grid (3 levels: top, mid, bottom) + right Y-axis labels
    let grid_stroke = Stroke::new(1.0, theme::with_alpha(theme::separator(), 0.55));
    for frac in [0.0_f32, 0.5, 1.0] {
        let y = plot.bottom() - frac * plot.height();
        painter.hline(plot.x_range(), y, grid_stroke);
        let val = y_min + f64::from(frac) * y_range;
        let lbl = snapshot.spec.format_price(val);
        let g = kit::galley(ui, &lbl, size::CAPTION, REGULAR, theme::text_tertiary(), PAD_R - 6.0);
        painter.galley(
            pos2(plot.right() + 6.0, y - g.size().y * 0.5),
            g,
            Color32::PLACEHOLDER,
        );
    }

    let pts: Vec<Pos2> = quoted
        .iter()
        .enumerate()
        .map(|(i, c)| pos2(x_of(i), y_of(c.last_price.unwrap())))
        .collect();

    // Subtle monochrome/semantic area fill under curve
    let curve_color = match snapshot.state {
        TermStructureState::Contango => theme::text_primary(),
        TermStructureState::Backwardation => theme::up(),
        TermStructureState::Flat => theme::text_secondary(),
    };
    let fill_color = theme::with_alpha(curve_color, 0.08);
    for seg in pts.windows(2) {
        let poly = vec![
            seg[0],
            seg[1],
            pos2(seg[1].x, plot.bottom()),
            pos2(seg[0].x, plot.bottom()),
        ];
        painter.add(Shape::convex_polygon(poly, fill_color, Stroke::NONE));
    }

    // Curve line
    painter.add(Shape::line(pts.clone(), Stroke::new(1.75, curve_color)));

    // Hover detection (nearest point by X)
    let hovered_local = response.hover_pos().and_then(|pos| {
        if !rect.contains(pos) {
            return None;
        }
        pts.iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.x - pos.x)
                    .abs()
                    .total_cmp(&(b.x - pos.x).abs())
            })
            .map(|(idx, _)| idx)
    });

    if let Some(hi) = hovered_local {
        let p = pts[hi];
        painter.vline(
            p.x,
            plot.y_range(),
            Stroke::new(1.0, theme::with_alpha(theme::text_secondary(), 0.6)),
        );
    }

    // Contract dots + X-axis tenor labels
    for (i, (c, &pt)) in quoted.iter().zip(&pts).enumerate() {
        let is_hovered = hovered_local == Some(i);
        let radius = if is_hovered {
            4.5
        } else if c.is_front {
            3.5
        } else {
            2.75
        };
        if is_hovered || c.is_front {
            painter.circle_filled(pt, radius + 2.0, theme::with_alpha(curve_color, 0.22));
        }
        painter.circle_filled(pt, radius, curve_color);

        let show_x = n <= 6 || i == 0 || i + 1 == n || i % 2 == 0;
        if show_x {
            let lbl_color = if is_hovered {
                theme::text_primary()
            } else {
                theme::text_tertiary()
            };
            painter.text(
                pos2(pt.x, plot.bottom() + 10.0),
                Align2::CENTER_CENTER,
                &c.tenor_label,
                egui::FontId::proportional(size::CAPTION),
                lbl_color,
            );
        }
    }

    // Floating hover tooltip box painted cleanly or via egui tooltip
    if let Some(hi) = hovered_local {
        let c = quoted[hi];
        let px = c
            .last_price
            .map(|p| snapshot.spec.format_price(p))
            .unwrap_or_else(|| "—".to_owned());
        let spr = c
            .spread_vs_front
            .map(|s| format_signed_spread(s, snapshot.spec.decimals))
            .unwrap_or_else(|| "—".to_owned());
        let ann = format_signed_pct(c.annualized_vs_front_pct);
        let tip = if c.is_front {
            tr!(
                "{code} ({tenor} · {month}) · {price} · {dte}d to expiry",
                code = c.local_symbol,
                tenor = c.tenor_label,
                month = c.month_label,
                price = px,
                dte = c.days_to_expiry
            )
        } else {
            tr!(
                "{code} ({tenor} · {month}) · {price} · {dte}d · {spread} vs M1 ({roll} ann.)",
                code = c.local_symbol,
                tenor = c.tenor_label,
                month = c.month_label,
                price = px,
                dte = c.days_to_expiry,
                spread = spr,
                roll = ann
            )
        };
        // Compact inline readout badge at top-right of curve so hover is visible in screenshots too
        let readout = format!("{} · {px}", c.local_symbol);
        let rg = kit::galley(ui, &readout, size::CAPTION, SEMIBOLD, theme::text_primary(), f32::INFINITY);
        let badge_rect = Rect::from_min_size(
            pos2((plot.right() - rg.size().x - 10.0).max(rect.left() + 80.0), rect.top() + 2.0),
            vec2(rg.size().x + 8.0, rg.size().y + 4.0),
        );
        painter.rect_filled(badge_rect, CornerRadius::same(4), theme::card_fill(false));
        painter.galley(
            pos2(badge_rect.left() + 4.0, badge_rect.top() + 2.0),
            rg,
            Color32::PLACEHOLDER,
        );
        response.on_hover_text(tip);
        return Some(c.tenor_index);
    }

    None
}
