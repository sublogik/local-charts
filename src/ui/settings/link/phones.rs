//! The paired phones.

use super::{LinkState, note};
use crate::host::link::{LinkAction, LinkPage};
use crate::i18n::tr;
use crate::model::link::{MAX_PHONES, PhoneView};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, time_text::relative_time};
use crate::ui::settings::window::section;
use crate::ui::theme;
use eframe::egui::{self, Align, Layout, Ui};

fn seen(phone: &PhoneView, now_ms: i64) -> String {
    if phone.connected {
        return tr!("Connected").to_owned();
    }
    match phone.last_connected_ms {
        Some(at) => tr!("Last connected {when}", when = relative_time(now_ms, at)),
        None => tr!("Never connected").to_owned(),
    }
}

pub(super) fn show(
    ui: &mut Ui,
    state: &mut LinkState,
    page: &LinkPage,
    now_ms: i64,
    actions: &mut Vec<LinkAction>,
) {
    let phones = &page.view.phones;
    section(ui, tr!("Phones"), None, |ui| {
        if !phones.is_empty() {
            crate::ui::settings::window::card(ui, |ui| {
                for (index, phone) in phones.iter().enumerate() {
                    if index > 0 {
                        kit::divider(ui);
                    }
                    ui.push_id(&phone.id, |ui| one(ui, state, phone, now_ms));
                }
            });
            ui.add_space(10.0);
        }
        add(ui, page, actions);
    });
}

pub(super) fn add(ui: &mut Ui, page: &LinkPage, actions: &mut Vec<LinkAction>) {
    let full = page.view.phones.len() >= MAX_PHONES;
    let ready = page.enabled && page.view.is_listening() && !full;
    if kit::push_button(ui, Some(Icon::Plus), tr!("Add phone"), ready).clicked() {
        actions.push(LinkAction::AddPhone);
    }
    let why = if full {
        Some(tr!("Remove a phone before you add another."))
    } else if !page.enabled && !page.unreadable {
        Some(tr!("Turn the link on to add a phone."))
    } else {
        None
    };
    if let Some(why) = why {
        ui.add_space(6.0);
        note(ui, why);
    }
}

fn one(ui: &mut Ui, state: &mut LinkState, phone: &PhoneView, now_ms: i64) {
    ui.horizontal(|ui| {
        let remove = tr!("Remove");
        let button = kit::push_button_width(ui, None, remove);
        let width = ui.available_width() - button - 12.0;
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.add(
                egui::Label::new(kit::text(
                    &phone.name,
                    kit::size::SUBHEADLINE + 1.0,
                    kit::REGULAR,
                    theme::text_primary(),
                ))
                .truncate(),
            );
            note(ui, &seen(phone, now_ms));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if kit::push_button(ui, None, remove, true).clicked() {
                state.removing = Some((phone.id.clone(), phone.name.clone()));
            }
        });
    });
}
