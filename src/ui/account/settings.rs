//! The account part of Settings ▸ Market Data ▸ Interactive Brokers: the switch that ends all of it,
//! what each account is, and the Flex reports.

use super::flex_form::{self, FlexForm};
use super::text::Mask;
use crate::host::account::{AccountAsk, AccountInputs};
use crate::i18n::{tr, tr_c};
use crate::trading::ibkr::standing::Standing;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, REGULAR, size};
use crate::ui::settings::card as settings_card;
use crate::ui::settings::window::{card, section};
use crate::ui::theme;
use eframe::egui::{Align, Id, Layout, Ui};

/// Draws nothing while no program was found on this computer: there is nothing to switch then.
pub fn body(ui: &mut Ui, form: &mut FlexForm, inputs: &AccountInputs) -> Option<AccountAsk> {
    if !inputs.is_found {
        return None;
    }
    let mut asked = None;
    ui.add_space(18.0);
    let mut on = inputs.is_on;
    settings_card::card(
        ui,
        Icon::Briefcase,
        tr!("Account pages"),
        Some(tr!(
            "Positions, orders, trades and balances from your IBKR account. They only read. Off: nothing is connected, and trades already kept stay."
        )),
        |ui| settings_card::switch(ui, &mut on),
    );
    if on != inputs.is_on {
        asked = Some(AccountAsk::SetOn(on));
    }
    if !inputs.is_on {
        return asked;
    }
    ui.add_space(14.0);
    if !inputs.accounts.is_empty() {
        section(ui, tr!("Your accounts"), None, |ui| {
            card(ui, |ui| {
                for (account, standing) in &inputs.accounts {
                    ui.horizontal(|ui| {
                        ui.label(kit::text(
                            Mask(inputs.hides_amounts).account(account),
                            size::BODY,
                            REGULAR,
                            theme::text_primary(),
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut chosen = *standing;
                            kit::segmented(
                                ui,
                                Id::unique(("ibkr-standing", account)),
                                &[
                                    (Some(Standing::Live), tr_c!("account standing", "Live")),
                                    (Some(Standing::Paper), tr_c!("account standing", "Paper")),
                                ],
                                &mut chosen,
                            );
                            if let Some(chosen) = chosen.filter(|_| chosen != *standing) {
                                asked = Some(AccountAsk::Confirm(account.clone(), chosen));
                            }
                        });
                    });
                }
            });
        });
        ui.add_space(14.0);
    }
    flex_form::body(ui, form, &inputs.flex).or(asked)
}
