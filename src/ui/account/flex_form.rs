//! The query number and token of the Flex Web Service, for Settings and the Setup Assistant, and
//! the words for what became of a report.

use crate::host::account::{AccountAsk, FlexProblem, FlexView, is_query_id};
use crate::i18n::tr;
use crate::model::custom::Secret;
use crate::trading::ibkr::flex::Refusal;
use crate::ui::kit::loading::LoadingIndicator;
use crate::ui::kit::{self, Autosave, REGULAR, Step, field, size};
use crate::ui::settings::window::{card, section, status_message};
use crate::ui::theme;
use eframe::egui::{self, Ui};

#[derive(Default)]
pub struct FlexForm {
    loaded: bool,
    seen: String,
    query: String,
    /// What is typed; empty leaves the saved token as it is.
    token: Secret,
    autosave: Autosave,
}

pub fn problem(problem: FlexProblem) -> String {
    match problem {
        FlexProblem::Refused(why) => refusal(why),
        FlexProblem::Network => tr!("Interactive Brokers could not be reached.").to_owned(),
        FlexProblem::NoToken => tr!("Add your Flex token first.").to_owned(),
        FlexProblem::TokenNotKept => {
            tr!("The system's password storage did not keep the token. Enter it again.").to_owned()
        }
        FlexProblem::NoExecutions => tr!(
            "The report has no single trades. In the query's Trades section, select Executions."
        )
        .to_owned(),
        FlexProblem::File => tr!("The file could not be read.").to_owned(),
        FlexProblem::Store => tr!("The trades could not be saved.").to_owned(),
    }
}

fn refusal(why: Refusal) -> String {
    match why {
        Refusal::NotYet => {
            tr!("IBKR is still making the report. It is asked for again later.").to_owned()
        }
        Refusal::TooMany => tr!("IBKR takes no more requests for now.").to_owned(),
        Refusal::TokenExpired => {
            tr!("The Flex token has expired. Make a new one in Client Portal.").to_owned()
        }
        Refusal::TokenInvalid => tr!("IBKR does not know this Flex token.").to_owned(),
        Refusal::WrongAddress => {
            tr!("The Flex token only works from another internet address.").to_owned()
        }
        Refusal::QueryInvalid => tr!("IBKR does not know this query number.").to_owned(),
        Refusal::Inactive => {
            tr!("Flex Web Service is switched off for this account. Turn it on in Client Portal.")
                .to_owned()
        }
        Refusal::Unreadable => {
            tr!("This is no Flex report. The query's format has to be XML.").to_owned()
        }
        Refusal::Other(code) => tr!("IBKR refused the report (code {code}).", code = code),
    }
}

/// The steps in Client Portal, the two fields and what came of the last report.
pub fn body(ui: &mut Ui, form: &mut FlexForm, flex: &FlexView) -> Option<AccountAsk> {
    if !form.loaded || form.seen != flex.settings.query_id {
        form.loaded = true;
        form.seen.clone_from(&flex.settings.query_id);
        form.query.clone_from(&flex.settings.query_id);
    }
    let mut asked = None;
    section(ui, tr!("Past trades with Flex reports"), None, |ui| {
        kit::steps_bare(
            ui,
            &[
                Step::new(tr!(
                    "In Client Portal, open Performance & Reports ▸ Flex Queries and make an Activity Flex Query."
                ))
                .detail(tr!(
                    "Section Trades with Executions and all fields, format XML, date format yyyyMMdd, and every account you want."
                )),
                Step::new(tr!(
                    "On the same page, turn on Flex Web Service and make a token."
                ))
                .detail(tr!(
                    "Choose how long it lasts, up to a year. A new token ends the old one."
                )),
                Step::new(tr!("Enter the query's number and the token here.")),
            ],
            None,
        );
        ui.add_space(12.0);
        card(ui, |ui| {
            ui.vertical(|ui| {
                let query = field(
                    ui,
                    "ibkr-flex-query",
                    tr!("Query number"),
                    None,
                    "123456",
                    &mut form.query,
                    false,
                );
                form.autosave.watch(&query, false);
                ui.add_space(12.0);
                let token = field(
                    ui,
                    "ibkr-flex-token",
                    tr!("Token"),
                    Some(tr!(
                        "Kept in the system's password storage. Leave empty to keep the saved one."
                    )),
                    "",
                    &mut form.token.0,
                    true,
                );
                // A secret waits for the field to be left: a pause must not save half a token.
                form.autosave.watch(&token, true);
            });
        });
        let typed = form.query.trim();
        if !typed.is_empty() && !is_query_id(typed) {
            ui.add_space(8.0);
            status_message(ui, tr!("A query number has digits only."), true);
        } else if form.autosave.due(ui.ctx())
            && (typed != flex.settings.query_id || !form.token.0.trim().is_empty())
        {
            form.seen = typed.to_owned();
            asked = Some(AccountAsk::SetFlex(
                typed.to_owned(),
                std::mem::take(&mut form.token),
            ));
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            let ready = flex.settings.is_ready() && !flex.is_running;
            if kit::push_button(ui, None, tr!("Fetch Now"), ready).clicked() {
                asked = Some(AccountAsk::FetchFlex);
            }
            let open = kit::push_button(ui, None, tr!("Open a Report File…"), !flex.is_running);
            if open.clicked() {
                asked = Some(AccountAsk::ImportFlex);
            }
            let has_any = flex.settings.has_token || !flex.settings.query_id.is_empty();
            if has_any
                && kit::push_button(ui, None, tr!("Forget Token"), !flex.is_running).clicked()
            {
                form.query.clear();
                form.token = Secret::default();
                asked = Some(AccountAsk::ForgetFlex);
            }
            if flex.is_running {
                ui.add(LoadingIndicator::new().size(14.0));
            }
        });
        outcome(ui, flex);
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(kit::text(
                tr!(
                    "The token can only read reports. Local Charts sends it to Interactive Brokers alone, once each morning and when you ask."
                ),
                size::SUBHEADLINE,
                REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
    });
    asked
}

fn outcome(ui: &mut Ui, flex: &FlexView) {
    if flex.is_running {
        return;
    }
    if let Some(why) = flex.problem {
        ui.add_space(8.0);
        status_message(ui, &problem(why), true);
    } else if let Some(imported) = flex.imported {
        ui.add_space(8.0);
        let text = tr!(
            "The report was read: {new} new trades, {completed} completed.",
            new = imported.new,
            completed = imported.completed
        );
        status_message(ui, &text, false);
        if imported.unknown_accounts > 0 {
            let text = tr!(
                "It has accounts you have not called live or paper yet. Answer that on an account page and fetch it again."
            );
            status_message(ui, text, true);
        }
        if imported.unreadable > 0 {
            let text = tr!(
                "{count} trades could not be read. Check that the query's date format is yyyyMMdd and all fields are selected.",
                count = imported.unreadable
            );
            status_message(ui, &text, true);
        }
    } else if let Some(at) = flex.settings.fetched_ms {
        ui.add_space(8.0);
        let when = kit::time_text::compact_text(at);
        status_message(ui, &tr!("Last report {time}", time = when), false);
    }
}
