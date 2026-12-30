//! Figures have already passed both privacy checks. No account identifiers
//! or trading operations are exposed to these read-only rows.
use super::super::{Account, Quote};
use super::*;
use strip::ink;

pub(crate) struct Position {
    pub symbol: String,
    pub quantity: String,
    pub last: Option<Quote>,
    pub day: Option<(String, i8)>,
}

fn label(ui: &mut Ui, text: &str, color: egui::Color32) {
    ui.add(egui::Label::new(kit::text(text, kit::size::CALLOUT, kit::MEDIUM, color)).extend());
}

fn table(ui: &mut Ui, titles: &[&str], rows: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    egui::ScrollArea::horizontal()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new(ui.scope_id().with("figures"))
                .num_columns(titles.len())
                .min_col_width((width / titles.len() as f32 - 12.).max(24.))
                .spacing(vec2(10., 6.))
                .show(ui, |ui| {
                    for title in titles {
                        label(ui, title, theme::text_secondary());
                    }
                    ui.end_row();
                    rows(ui);
                });
        });
}

pub(super) fn positions(ui: &mut Ui, account: &Account) -> Option<Action> {
    let standing = if account.paper {
        tr!("Paper")
    } else {
        tr!("Live")
    };
    if account.masked_orders {
        label(ui, standing, theme::text_secondary());
        label(
            ui,
            crate::model::portfolio::format::MASK,
            theme::text_primary(),
        );
    } else {
        ui.horizontal_wrapped(|ui| {
            label(ui, standing, theme::text_secondary());
            for (name, count) in [
                (tr!("Positions"), account.positions),
                (tr!("Working orders"), account.orders),
            ] {
                if let Some(n) = count {
                    label(ui, &format!("{name} {n}"), theme::text_secondary());
                }
            }
        });
        if !account.rows.is_empty() {
            table(
                ui,
                &[tr!("Symbol"), tr!("Quantity"), tr!("Last"), tr!("Day P&L")],
                |ui| {
                    for row in &account.rows {
                        label(ui, &row.symbol, theme::text_primary());
                        label(ui, &row.quantity, theme::text_primary());
                        if let Some(q) = &row.last {
                            let price = strip::quote_price(q);
                            if q.live() {
                                label(ui, &price, theme::text_primary());
                            } else {
                                label(
                                    ui,
                                    &format!("{} · {price}", q.status()),
                                    kit::Tone::Warning.text(),
                                );
                            }
                        } else {
                            label(ui, "—", theme::text_secondary());
                        }
                        if let Some((amount, sign)) = &row.day {
                            label(ui, amount, ink(*sign));
                        } else {
                            label(ui, "—", theme::text_secondary());
                        }
                        ui.end_row();
                    }
                },
            );
        }
    }
    let (title, action) = account.destination();
    popovers::link(ui, title).then_some(action)
}
