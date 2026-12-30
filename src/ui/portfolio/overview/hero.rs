//! The balance strip shared by Overview and Holdings. It is the same valuation as
//! Statistics, including realised results from positions already closed.
use super::{PriceStatus, asset_count_text};
use crate::i18n::tr;
use crate::model::portfolio::format::PortfolioValueFormatter;
use crate::model::portfolio::statistics::PortfolioStatistics;
use crate::ui::kit;
use crate::ui::portfolio::blocks::tone_or;
use crate::ui::theme;
use eframe::egui::{self, Align2, Color32, Rect, Sense, Ui, pos2, vec2};

#[derive(Clone, Copy)]
pub(crate) struct Balance<'a> {
    pub stats: &'a PortfolioStatistics,
    pub formatter: PortfolioValueFormatter,
    pub caption: &'a str,
    pub status: PriceStatus,
    pub loading: bool,
}

pub(crate) fn text(
    ui: &Ui,
    area: Rect,
    anchor: Align2,
    label: &str,
    size: f32,
    weight: f32,
    ink: Color32,
) {
    if area.width() <= 0. {
        return;
    }
    let words = kit::galley_fitted(ui, label, size, weight, ink, area.width());
    let at = anchor.align_size_within_rect(words.size(), area);
    ui.painter().galley(at.min, words, ink);
}

fn layout(ctx: &egui::Context, width: f32) -> (usize, f32) {
    let short = ctx.content_rect().height() < 490.;
    let columns = if width >= 955. {
        6
    } else if width >= 480. {
        3
    } else {
        2
    };
    let height = match columns {
        2 | 3 if short => 47.,
        6 => 94.,
        3 => 68.,
        _ => 56.,
    };
    (columns, height)
}

impl Balance<'_> {
    pub(crate) fn height(&self, ui: &Ui) -> f32 {
        let (columns, height) = layout(ui.ctx(), ui.available_width());
        height * (6 / columns) as f32
    }

    pub(crate) fn show(&self, ui: &mut Ui) {
        let stats = self.stats;
        let f = self.formatter;
        let ink = theme::text_primary();
        let quiet = theme::text_secondary();
        let width = ui.available_width();
        let (columns, height) = layout(ui.ctx(), width);
        let rows = 6 / columns;
        let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * height), Sense::hover());
        ui.painter().rect_filled(area, 0., theme::floating());
        ui.painter().hline(
            area.x_range(),
            area.bottom() - 0.5,
            egui::Stroke::new(1., theme::separator()),
        );
        let inset = if width >= 950. { 22. } else { 12. };
        let inner = area.shrink2(vec2(inset, 0.));
        let mut day = stats
            .day_change
            .map_or_else(|| "—".into(), |change| f.signed_money(change.amount));
        if !f.privacy
            && let Some(change) = stats.day_change.and_then(|day| day.percentage)
        {
            day.push_str("  ");
            day.push_str(&f.signed_percent(change, 2));
        }
        let count = asset_count_text(stats.asset_count);
        let headline = if self.loading {
            self.caption.to_owned()
        } else {
            format!("{} · {}", self.caption, count)
        };
        let amount = if self.loading {
            tr!("Loading portfolio value…").to_owned()
        } else {
            f.money(stats.total_value)
        };
        let cells = [
            (headline.as_str(), amount, None),
            (tr!("24h"), day, stats.day_change.map(|d| d.amount)),
            (tr!("Cost Basis"), f.money(stats.cost_basis), None),
            (
                tr!("Unrealized"),
                f.signed_money(stats.unrealized_pnl),
                Some(stats.unrealized_pnl),
            ),
            (
                tr!("Realized"),
                f.signed_money(stats.realized_pnl),
                Some(stats.realized_pnl),
            ),
            (
                tr!("All-time P&L"),
                f.signed_money(stats.total_pnl()),
                Some(stats.total_pnl()),
            ),
        ];
        let mut x = inner.left();
        for (index, (title, amount, tone)) in cells.into_iter().enumerate() {
            let col = index % columns;
            let row = index / columns;
            if col == 0 {
                x = inner.left();
            }
            let fraction = if columns == 6 {
                [0.218, 0.162, 0.152, 0.15, 0.15, 0.168][col]
            } else {
                1. / columns as f32
            };
            let cell_width = inner.width() * fraction;
            let left = x + if col == 0 { 0. } else { 10. };
            let cell = Rect::from_min_size(
                pos2(left, area.top() + row as f32 * height),
                vec2(x + cell_width - left, height),
            );
            x += cell_width;
            let first = index == 0;
            let anchor = if col == 0 {
                Align2::LEFT_CENTER
            } else {
                Align2::RIGHT_CENTER
            };
            let mut label = cell.with_max_y(cell.center().y + if columns == 6 { 4. } else { 0. });
            if first && !self.loading {
                ui.painter().circle_filled(
                    pos2(cell.left() + 3., label.center().y),
                    3.,
                    self.status.color(),
                );
                label.min.x += 10.;
            }
            let message = kit::galley(
                ui,
                title,
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                quiet,
                label.width(),
            );
            ui.painter().galley(
                anchor.align_size_within_rect(message.size(), label).min,
                message,
                quiet,
            );
            let number = cell.with_min_y(cell.center().y - if columns == 6 { 20. } else { 4. });
            let size = if self.loading {
                kit::size::CALLOUT
            } else if first {
                if columns == 6 { 29. } else { 20. }
            } else if columns == 6 {
                16.
            } else {
                14.
            };
            // Cost basis and realized P&L are known from the ledger even when
            // there is no current quote. Don't turn missing prices into zeros.
            let unavailable = !self.status.has_prices() && !matches!(index, 2 | 4);
            let shown = if (self.loading && !first) || unavailable {
                "—"
            } else {
                &amount
            };
            let ink = if self.loading || unavailable {
                quiet
            } else {
                tone_or(f.tone(tone), ink)
            };
            text(ui, number, anchor, shown, size, kit::SEMIBOLD, ink);
            let mut tip = format!("{title}\n{shown}");
            if !self.loading
                && !unavailable
                && !f.privacy
                && index == 3
                && let Some(percent) = stats.unrealized_percent
            {
                tip.push_str("  ");
                tip.push_str(&f.signed_percent(percent, 2));
            }
            ui.interact(cell, ui.scope_id().with(("balance", index)), Sense::hover())
                .on_hover_text(tip);
        }
    }
}
