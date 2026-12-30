//! The working orders at the foot of the sheet.

use degenview_brokers::Side;
use eframe::egui::{self, vec2};

use super::state::SheetState;
use crate::i18n::{tr, tr_c, tr_n};
use crate::trading::backend::TradingBackend;
use crate::trading::model::OrderRow;
use crate::ui::icons::{self, Icon};
use crate::ui::trade::tables;
use crate::ui::{kit, theme};

/// The working orders of every market, compact: the full lists are in the orders panel. Answers
/// the broker's order the user asked to cancel, for the caller to cancel as everywhere else (it
/// may have to ask first); a simulated one is cancelled here.
pub(super) fn show(
    ui: &mut egui::Ui,
    state: &mut SheetState,
    backend: &dyn TradingBackend,
) -> Option<String> {
    let rows: Vec<OrderRow> = backend
        .orders()
        .into_iter()
        .filter(|row| row.working)
        .collect();
    // A header that folds the list: open while there is something working, shut when there is not,
    // until the user says otherwise.
    let open = state.orders_open.unwrap_or(!rows.is_empty());
    let (head, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 30.0), egui::Sense::click());
    let response = crate::ui::accessibility::label(response, tr!("Open orders"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        state.orders_open = Some(!open);
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(head.left() + 9.0, head.center().y),
            vec2(16.0, 16.0),
        ),
        Icon::DocText,
        theme::text_secondary(),
    );
    let title = kit::galley(
        ui,
        tr!("Open orders"),
        kit::size::BODY,
        kit::SEMIBOLD,
        theme::text_primary(),
        f32::INFINITY,
    );
    let title_width = title.size().x;
    ui.painter().galley(
        egui::pos2(head.left() + 26.0, head.center().y - title.size().y / 2.0),
        title,
        theme::text_primary(),
    );
    let count = kit::galley(
        ui,
        &rows.len().to_string(),
        kit::size::BODY,
        kit::REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    );
    ui.painter().galley(
        egui::pos2(
            head.left() + 26.0 + title_width + 8.0,
            head.center().y - count.size().y / 2.0,
        ),
        count,
        theme::text_secondary(),
    );
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(head.right() - 8.0, head.center().y),
            vec2(12.0, 12.0),
        ),
        if open {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        },
        theme::text_secondary(),
    );
    if !open {
        return None;
    }
    ui.add_space(6.0);
    if rows.is_empty() {
        ui.label(kit::text(
            tr!("Working orders rest here until they fill or are cancelled."),
            kit::size::CAPTION + 1.0,
            kit::REGULAR,
            theme::text_tertiary(),
        ));
        return None;
    }
    let mut broker = None;
    if let Some(id) = order_rows(ui, &rows) {
        if backend.broker_commands().is_some() {
            broker = Some(id);
        } else {
            state.cancels.push(backend.cancel(&id));
        }
    }
    broker
}

/// The first of the working orders `rows`; answers the one whose cross was clicked.
fn order_rows(ui: &mut egui::Ui, rows: &[OrderRow]) -> Option<String> {
    let mut cancel = None;
    const SHOWN: usize = 6;
    for row in rows.iter().take(SHOWN) {
        // Under the order's id: a click counts only when pressed and released on the same order.
        ui.push_id(&row.id, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let color = match row.side {
                    Side::Buy => theme::up(),
                    Side::Sell => theme::down(),
                };
                ui.label(kit::text(
                    match row.side {
                        Side::Buy => tr_c!("side", "Buy"),
                        Side::Sell => tr_c!("side", "Sell"),
                    },
                    kit::size::CAPTION + 1.0,
                    kit::SEMIBOLD,
                    color,
                ));
                // The cross and the badge take their room first, so a long size and price is cut
                // short instead of running under them.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(row.can_cancel, |ui| {
                        if icons::button(
                            ui,
                            Icon::Xmark,
                            20.0,
                            theme::text_secondary(),
                            tr!("Cancel this order"),
                        )
                        .clicked()
                        {
                            cancel = Some(row.id.clone());
                        }
                    });
                    kit::status_badge(ui, row.status.label, tone(row.status.tone));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let price = row.price.map_or_else(
                            || tr!("market").to_owned(),
                            crate::model::broker::ticket::display,
                        );
                        let size = tables::size_text(row, crate::model::broker::ticket::display);
                        ui.add(
                            egui::Label::new(kit::text(
                                format!("{} {size} @ {price}", row.market),
                                kit::size::CAPTION + 1.0,
                                kit::REGULAR,
                                theme::text_primary(),
                            ))
                            .truncate(),
                        );
                    });
                });
            })
        });
        ui.add_space(6.0);
    }
    if rows.len() > SHOWN {
        ui.label(kit::text(
            tr_n!(
                rows.len() - SHOWN,
                "{count} more in the orders panel",
                "{count} more in the orders panel"
            ),
            kit::size::CAPTION + 1.0,
            kit::REGULAR,
            theme::text_tertiary(),
        ));
    }
    cancel
}

fn tone(tone: crate::trading::model::Tone) -> kit::Tone {
    use crate::trading::model::Tone;
    match tone {
        Tone::Good => kit::Tone::Good,
        Tone::Warning => kit::Tone::Warning,
        Tone::Bad => kit::Tone::Bad,
        Tone::Neutral => kit::Tone::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::trade::tables::{sample_row, tests::press_then_move};

    #[test]
    fn a_cross_cancels_only_the_order_it_was_pressed_on() {
        let named = |id: &str| OrderRow {
            id: id.to_owned(),
            ..sample_row()
        };
        let (both, second) = ([named("a"), named("b")], [named("b")]);
        let hits = |after: &[OrderRow]| {
            let mut hits = std::collections::BTreeSet::new();
            for x in (0..1200).step_by(4) {
                let at = egui::pos2(x as f32, 12.0);
                hits.extend(press_then_move(&both, after, at, |ui, rows| {
                    order_rows(ui, rows)
                }));
            }
            hits
        };
        assert_eq!(hits(&both), ["a".to_owned()].into());
        assert_eq!(hits(&second), [].into());
    }
}
