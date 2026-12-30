//! The Statistics hero: the total P&L, how it splits between realized and unrealized, and the
//! last day's move.

use crate::i18n::tr;
use crate::model::portfolio::format::PortfolioValueFormatter;
use crate::model::portfolio::statistics::PortfolioStatistics;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD};
use crate::ui::portfolio::blocks::{caption_color, tone_or};
use crate::ui::portfolio::overview::hero::text;
use crate::ui::theme;
use eframe::egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
/// How the profit divides between what is banked and what is still open, as shares of the two
/// magnitudes. `None` when there is neither.
pub fn composition_shares(unrealized: f64, realized: f64) -> Option<[f32; 2]> {
    let total = unrealized.abs() + realized.abs();
    (total.is_finite() && total > 0.0).then(|| {
        [
            (unrealized.abs() / total) as f32,
            (realized.abs() / total) as f32,
        ]
    })
}

/// Shares of the priced assets that are in profit, at a loss and level, summing to one. All
/// zero when nothing is priced.
pub fn win_shares(winners: usize, losers: usize, priced: usize) -> [f32; 3] {
    if priced == 0 {
        return [0.0; 3];
    }
    let share = |count: usize| count as f32 / priced as f32;
    let level = priced.saturating_sub(winners + losers);
    [share(winners), share(losers), share(level)]
}

/// All four numbers are the same statistics shown in the other sections.
/// On compact windows give the breakdown its own row, so neither of its
/// amounts disappears when a translation needs more space.
pub(super) fn statistics_hero(ui: &mut Ui, input: &super::StatisticsInput) {
    let f = input.formatter;
    let stats = input.stats;
    let available = input.status.has_prices();
    let width = ui.available_width();
    let narrow = width < 685.;
    let (area, _) = ui.allocate_exact_size(
        vec2(width, if narrow { 186. } else { 111. }),
        Sense::hover(),
    );
    ui.painter().rect_filled(area, 0., theme::floating());
    ui.painter().hline(
        area.x_range(),
        area.bottom() - 0.5,
        Stroke::new(1., theme::separator()),
    );
    let inset = if narrow { 12. } else { 22. };
    let inner = area.shrink2(vec2(inset, 13.));
    let first = inner.with_max_y(inner.top() + 80.);
    let left = first.with_max_x(first.left() + first.width() * if narrow { 0.54 } else { 0.335 });
    let right = first.with_min_x(first.right() - first.width() * if narrow { 0.42 } else { 0.25 });
    let room = if narrow {
        inner.with_min_y(first.bottom() + 6.)
    } else {
        first
            .with_min_x(left.right() + 14.)
            .with_max_x(right.left() - 14.)
    };
    let muted = caption_color();
    let ink = theme::text_primary();
    let total = stats.total_pnl();
    let tint = tone_or(f.tone(available.then_some(total)), ink);
    let title = format!("{} {}", tr!("Total P&L"), tr!("· All time"));
    text(
        ui,
        left,
        Align2::LEFT_TOP,
        &title,
        kit::size::SUBHEADLINE,
        MEDIUM,
        muted,
    );
    text(
        ui,
        left,
        Align2::LEFT_CENTER,
        &if available {
            f.signed_money(total)
        } else {
            "—".to_owned()
        },
        if narrow { 22. } else { 29. },
        SEMIBOLD,
        tint,
    );
    let basis = if !input.status.complete() {
        input.caption.to_owned()
    } else if stats.cost_basis > 0. {
        format!(
            "{}  {}",
            f.signed_percent(total / stats.cost_basis, 2),
            tr!("on cost basis")
        )
    } else {
        tr!("No cost basis yet").to_owned()
    };
    text(
        ui,
        left,
        Align2::LEFT_BOTTOM,
        &basis,
        kit::size::SUBHEADLINE,
        REGULAR,
        muted,
    );
    let day = stats.day_change;
    let tint = tone_or(f.tone(day.map(|v| v.amount)), ink);
    let amount = day.map_or("—".to_owned(), |v| f.signed_money(v.amount));
    let percent = day
        .and_then(|v| v.percentage)
        .map_or("—".to_owned(), |p| f.signed_percent(p, 2));
    text(
        ui,
        right,
        Align2::RIGHT_TOP,
        tr!("24h"),
        kit::size::SUBHEADLINE,
        MEDIUM,
        muted,
    );
    text(
        ui,
        right,
        Align2::RIGHT_CENTER,
        &amount,
        20.,
        SEMIBOLD,
        tint,
    );
    text(
        ui,
        right,
        Align2::RIGHT_BOTTOM,
        &percent,
        kit::size::SUBHEADLINE,
        MEDIUM,
        tint,
    );
    composition(ui, f, room, stats, available);
}

fn composition(
    ui: &Ui,
    f: PortfolioValueFormatter,
    room: Rect,
    stats: &PortfolioStatistics,
    available: bool,
) {
    let muted = caption_color();
    text(
        ui,
        room,
        Align2::LEFT_TOP,
        tr!("Breakdown"),
        kit::size::SUBHEADLINE,
        MEDIUM,
        muted,
    );
    let open = stats.unrealized_pnl;
    let banked = stats.realized_pnl;
    let bar = Rect::from_min_size(pos2(room.left(), room.top() + 23.), vec2(room.width(), 7.));
    let tint = |amount: f64, alpha: f32| {
        tone_or(f.tone(Some(amount)), theme::ink(78)).gamma_multiply(alpha)
    };
    if available && let Some([open_share, banked_share]) = composition_shares(open, banked) {
        let gap = if open_share > 0. && banked_share > 0. {
            2.
        } else {
            0.
        };
        let x = bar.left() + (bar.width() - gap) * open_share;
        ui.painter()
            .rect_filled(bar.with_max_x(x), 1., tint(open, 1.));
        ui.painter()
            .rect_filled(bar.with_min_x(x + gap), 1., tint(banked, 0.6));
    } else {
        ui.painter().rect_filled(bar, 1., theme::ink(20));
    }
    for (i, (label, amount)) in [(tr!("Unrealized"), open), (tr!("Realized"), banked)]
        .into_iter()
        .enumerate()
    {
        let y = room.top() + 45. + i as f32 * 22.;
        let row = Rect::from_center_size(pos2(room.center().x, y), vec2(room.width(), 20.));
        ui.painter().rect_filled(
            Rect::from_center_size(pos2(row.left() + 4., y), vec2(8., 8.)),
            1.,
            tint(amount, if i == 0 { 1. } else { 0.6 }),
        );
        text(
            ui,
            row.with_min_x(row.left() + 14.)
                .with_max_x(row.center().x - 4.),
            Align2::LEFT_CENTER,
            label,
            kit::size::SUBHEADLINE,
            REGULAR,
            muted,
        );
        text(
            ui,
            row.with_min_x(row.center().x + 4.),
            Align2::RIGHT_CENTER,
            &if !available && i == 0 {
                "—".into()
            } else {
                f.signed_money(amount)
            },
            kit::size::SUBHEADLINE,
            MEDIUM,
            tone_or(f.tone(Some(amount)), theme::text_primary()),
        );
    }
}
