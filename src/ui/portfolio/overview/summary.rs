//! Performance leaders stay below the positions table so the first screen
//! concentrates on the balance, history and holdings.
use super::{OverviewAction, OverviewInput, hero::text};
use crate::i18n::tr;
use crate::ui::portfolio::{blocks::tone_or, table};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align2, Rect, Sense, Ui, pos2, vec2};

pub(super) fn performers(ui: &mut Ui, input: &OverviewInput, actions: &mut Vec<OverviewAction>) {
    let f = input.balance.formatter;
    let stats = input.balance.stats;
    let width = ui.available_width();
    let stacked = width < 700.;
    let (both, _) = ui.allocate_exact_size(
        vec2(width, if stacked { 144. } else { 78. }),
        Sense::hover(),
    );
    let primary = theme::text_primary();
    let quiet = theme::text_secondary();
    for (index, (title, result)) in [
        (tr!("Best Performer"), stats.best.as_ref()),
        (tr!("Worst Performer"), stats.worst.as_ref()),
    ]
    .into_iter()
    .enumerate()
    {
        let size = if stacked {
            vec2(width, both.height() / 2.)
        } else {
            vec2(width / 2., both.height())
        };
        let area = Rect::from_min_size(
            both.min
                + if index == 0 {
                    egui::Vec2::ZERO
                } else if stacked {
                    vec2(0., size.y)
                } else {
                    vec2(size.x, 0.)
                },
            size,
        );
        ui.painter().hline(
            area.x_range(),
            area.top(),
            egui::Stroke::new(1., theme::separator()),
        );
        if index == 1 && !stacked {
            ui.painter().vline(
                area.left(),
                area.y_range(),
                egui::Stroke::new(1., theme::separator()),
            );
        }
        let area = area.shrink2(vec2(16., 8.));
        let label = area.with_max_y(area.top() + 17.);
        text(
            ui,
            label,
            Align2::LEFT_CENTER,
            title,
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            quiet,
        );
        let line = area.with_min_y(label.bottom() + 3.);
        let Some(result) = result else {
            text(
                ui,
                line,
                Align2::LEFT_CENTER,
                tr!("No priced holdings yet"),
                kit::size::CALLOUT,
                kit::MEDIUM,
                quiet,
            );
            continue;
        };
        let asset = &result.asset;
        let ticker = asset.display_ticker();
        let name = (input.subtitle)(asset);
        let row = ui.interact(
            line,
            ui.scope_id().with(("performer", index)),
            Sense::click(),
        );
        if crate::ui::accessibility::label(row, format!("{title} · {ticker}"))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(&name)
            .clicked()
        {
            actions.push(OverviewAction::Select(asset.key.clone()));
        }
        table::paint_asset_icon(
            ui,
            Rect::from_center_size(
                pos2(line.left() + 13., line.center().y),
                egui::Vec2::splat(26.),
            ),
            asset,
        );
        let info = line
            .with_min_x(line.left() + 35.)
            .with_max_x(line.center().x);
        text(
            ui,
            info.with_max_y(info.center().y),
            Align2::LEFT_CENTER,
            &ticker,
            kit::size::BODY,
            kit::SEMIBOLD,
            primary,
        );
        let subtitle = kit::galley(
            ui,
            &name,
            kit::size::CAPTION,
            kit::REGULAR,
            quiet,
            info.width(),
        );
        ui.painter()
            .galley(pos2(info.left(), info.center().y), subtitle, quiet);
        let amount = line.with_min_x(line.center().x + 8.);
        let color = tone_or(f.tone(Some(result.total_pnl)), primary);
        text(
            ui,
            amount.with_max_y(amount.center().y),
            Align2::RIGHT_CENTER,
            &f.signed_money(result.total_pnl),
            kit::size::BODY,
            kit::SEMIBOLD,
            color,
        );
        if !f.privacy
            && let Some(percent) = result.pnl_percent
        {
            text(
                ui,
                amount.with_min_y(amount.center().y),
                Align2::RIGHT_CENTER,
                &f.signed_percent(percent, 2),
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                color,
            );
        }
    }
}
