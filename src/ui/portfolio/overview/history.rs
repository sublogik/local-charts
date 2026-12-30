//! The value curve and its period change use the same range and reporting currency.
use super::{OverviewInput, OverviewState, hero::text};
use crate::i18n::tr;
use crate::model::portfolio::statistics::{PortfolioHistoryRange, PortfolioPeriodChange};
use crate::ui::portfolio::{
    blocks::tone_or,
    charts::{self, HistoryInput},
    history_notice,
};
use crate::ui::{accessibility, kit, theme};
use eframe::egui::{self, Align, Align2, Rect, Sense, Ui, pos2, vec2};

pub(super) fn show(ui: &mut Ui, state: &mut OverviewState, input: &OverviewInput) {
    let f = input.balance.formatter;
    let total = input.balance.stats.total_value;
    let area = ui.max_rect();
    let inset = if area.width() < 500. { 12. } else { 22. };
    let width = area.width() - 2. * inset;
    let stacked = width < 515.;
    let height = if stacked { 76. } else { 50. };
    let header = area
        .with_max_y(area.top() + height)
        .shrink2(vec2(inset, 0.));
    let top = if stacked {
        header.with_max_y(header.top() + 38.)
    } else {
        header
    };
    let bottom = if stacked {
        header.with_min_y(top.bottom())
    } else {
        header
    };
    let ranges = Rect::from_center_size(
        pos2(bottom.right() - 94., bottom.center().y),
        vec2(188., 25.),
    );
    let title = kit::galley(
        ui,
        tr!("Portfolio Value"),
        kit::size::BODY + 1.,
        kit::SEMIBOLD,
        theme::text_primary(),
        top.width() * 0.46,
    );
    let x = top.left() + title.size().x;
    ui.painter().galley(
        pos2(top.left(), top.center().y - title.size().y / 2.),
        title,
        theme::text_primary(),
    );
    range_control(ui, ranges, &mut state.range);
    let gap = if stacked {
        top.with_min_x(x + 10.)
    } else {
        top.with_min_x(x + 20.).with_max_x(ranges.left() - 8.)
    };
    let badge = if stacked {
        bottom.with_max_x(ranges.left() - 4.)
    } else {
        gap
    };
    history_notice::badge(ui, badge, Align::Max, input.unpriced);
    let room = if stacked || input.unpriced.is_empty() {
        gap
    } else {
        gap.with_max_x(gap.right() - 100.)
    };
    let loading = input.balance.loading || (input.is_loading_history && input.history.is_empty());
    // A partial quote set can't be compared with a full closing balance.
    let complete = input.balance.status.complete();
    if !f.privacy && !loading && complete && room.width() > 40. {
        let ranged = state.range.filter(input.history, input.now_ms);
        if let Some(change) = PortfolioPeriodChange::new(&ranged, total, input.net_contributions) {
            let caption = tr!("P&L · {period}", period = state.range.period_name());
            let amount = f.signed_money(change.profit);
            let detail = change.percentage.map(|v| f.signed_percent(v, 2));
            let value = detail
                .as_ref()
                .map_or_else(|| amount.clone(), |pct| format!("{amount}  {pct}"));
            let color = tone_or(f.tone(Some(change.profit)), theme::text_secondary());
            let shown = if room.width() < 135. {
                detail.as_ref().unwrap_or(&amount)
            } else {
                &value
            };
            text(
                ui,
                room,
                Align2::LEFT_CENTER,
                shown,
                kit::size::CALLOUT,
                kit::MEDIUM,
                color,
            );
            ui.interact(room, ui.scope_id().with("period-change"), Sense::hover())
                .on_hover_text(format!("{caption}\n{value}"));
        }
    }
    let chart = area.with_min_y(header.bottom()).shrink2(vec2(6., 0.));
    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(chart));
    body.set_clip_rect(chart.intersect(ui.clip_rect()));
    charts::show_history(
        &mut body,
        &HistoryInput {
            snapshots: input.history,
            current_value: total,
            complete,
            currency: f.currency,
            range: state.range,
            privacy: f.privacy,
            is_loading: loading,
            loading_message: if input.balance.loading {
                tr!("Loading market data…")
            } else {
                tr!("Building history…")
            },
            now_ms: input.now_ms,
            utc_offset_secs: input.utc_offset_secs,
            unpriced: input.unpriced,
        },
        chart.height(),
    );
}

fn range_control(ui: &mut Ui, bar: Rect, selected: &mut PortfolioHistoryRange) {
    let width = bar.width() / PortfolioHistoryRange::ALL.len() as f32;
    for (index, range) in PortfolioHistoryRange::ALL.into_iter().enumerate() {
        let segment = Rect::from_min_size(
            pos2(bar.left() + index as f32 * width, bar.top()),
            vec2(width, bar.height()),
        );
        let active = *selected == range;
        let response = accessibility::selected_as(
            ui.interact(
                segment,
                ui.scope_id().with(("portfolio-range", index)),
                Sense::click(),
            ),
            egui::Role::RadioButton,
            range.title(),
            active,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            *selected = range;
        }
        if active || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(
                segment.shrink2(vec2(1., 0.)),
                5.,
                theme::ink(if active { 32 } else { 14 }),
            );
        }
        text(
            ui,
            segment,
            Align2::CENTER_CENTER,
            range.title(),
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            if active {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
    }
}
