//! The networks the link may be used on, each with a switch.

use super::note;
use crate::host::link::{LinkAction, LinkPage, NetworkRow};
use crate::i18n::tr;
use crate::model::link::{Blocked, Route};
use crate::ui::settings::card;
use crate::ui::settings::window::section;
use crate::ui::{kit, theme};
use eframe::egui::{self, Align, Layout, Ui};

/// Room kept for the switch.
const SWITCH: f32 = 52.0;

fn about(row: &NetworkRow) -> &'static str {
    match (row.blocked, row.here, row.route) {
        (Some(Blocked::Public), ..) => tr!(
            "Windows marks this network as public. If it is your own, change it to private in Windows Settings."
        ),
        (Some(Blocked::Unknown), ..) => {
            tr!("Windows does not say whether this network is private.")
        }
        (None, false, _) => tr!("Not connected now"),
        (None, true, Route::Lan) => tr!("For phones on the same network"),
        (None, true, Route::Tailscale) => tr!("For your phone when you are away"),
    }
}

pub(super) fn show(ui: &mut Ui, page: &LinkPage, actions: &mut Vec<LinkAction>) {
    section(
        ui,
        tr!("Networks"),
        Some(tr!(
            "Phones can connect only through the networks you pick."
        )),
        |ui| {
            crate::ui::settings::window::card(ui, |ui| {
                let Some(rows) = &page.networks else {
                    note(ui, tr!("Looking for networks…"));
                    return;
                };
                if rows.is_empty() {
                    note(
                        ui,
                        tr!("No network found. Connect to your home network or Tailscale."),
                    );
                }
                for (index, row) in rows.iter().enumerate() {
                    if index > 0 {
                        kit::divider(ui);
                    }
                    ui.push_id(&row.network.id, |ui| one(ui, row, actions));
                }
            });
        },
    );
}

fn one(ui: &mut Ui, row: &NetworkRow, actions: &mut Vec<LinkAction>) {
    ui.horizontal(|ui| {
        let width = ui.available_width() - SWITCH;
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.add(
                egui::Label::new(kit::text(
                    &row.network.name,
                    kit::size::SUBHEADLINE + 1.0,
                    kit::REGULAR,
                    theme::text_primary(),
                ))
                .truncate(),
            );
            note(ui, about(row));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // One that was picked while it was private can still be put away.
            let mut on = row.on;
            let usable = row.blocked.is_none() || row.on;
            if card::switch_enabled(ui, &mut on, usable) {
                actions.push(LinkAction::Network(row.network.clone(), on));
            }
        });
    });
    // On a line of its own, where the narrowest page still has room for it.
    if row.blocked == Some(Blocked::Public)
        && kit::push_button(ui, None, tr!("Open Settings"), true).clicked()
    {
        crate::platform::open_network_settings();
    }
}
