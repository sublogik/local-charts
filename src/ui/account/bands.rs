//! The bands under the bar: what keeps the page from being the whole truth, and what the person can
//! do about it.

use super::Look;
use super::text::Mask;
use crate::host::account::AccountHost;
use crate::i18n::tr;
use crate::trading::ibkr::gap::Difference;
use crate::trading::ibkr::snapshot::{LostReason, State};
use crate::trading::ibkr::standing::Standing;
use crate::ui::kit::{self, REGULAR, size};
use crate::ui::theme;
use eframe::egui::{self, Ui};

/// A band of wrapped words with buttons after them; the number of the one that was clicked.
pub fn band(ui: &mut Ui, text: &str, is_bad: bool, buttons: &[&str]) -> Option<usize> {
    let tint = if is_bad {
        kit::RED
    } else {
        theme::text_secondary()
    };
    let mut clicked = None;
    egui::Frame::new()
        .fill(theme::with_alpha(tint, 0.1))
        .inner_margin(egui::Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            let ink = if is_bad { tint } else { theme::text_primary() };
            ui.add(egui::Label::new(kit::text(text, size::CALLOUT, REGULAR, ink)).wrap());
            if !buttons.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for (at, label) in buttons.iter().enumerate() {
                        if kit::push_button(ui, None, label, true).clicked() {
                            clicked = Some(at);
                        }
                    }
                });
            }
        });
    clicked
}

/// Why there is no connection, in a sentence.
pub fn lost(reason: LostReason) -> &'static str {
    match reason {
        LostReason::NotRunning => {
            tr!("Trader Workstation or IB Gateway is not running, or nobody is signed in to it.")
        }
        LostReason::NotAllowed => tr!(
            "The program does not let Local Charts in. In its API settings, turn on socket clients and accept this computer."
        ),
        LostReason::LinkDown => {
            tr!("The program has lost its own connection to Interactive Brokers.")
        }
        LostReason::IdTaken => {
            tr!("Another copy of Local Charts already reads this account.")
        }
        LostReason::Broken => tr!("The connection to the program broke."),
        LostReason::Silent => tr!("The program has stopped answering."),
        LostReason::Moved => {
            tr!("The program now listens at another address, which can be another account.")
        }
        LostReason::NoAccounts => tr!("The program names no account."),
    }
}

/// The state of the connection, the question whose account it is, and what changed unseen.
pub fn show(ui: &mut Ui, host: &AccountHost, look: &Look, now_ms: i64) {
    let view = look.view;
    if let State::Lost(reason) = view.state {
        let mut text = tr!("Connection lost. {reason}", reason = lost(reason));
        if let Some(at) = view.snapshot.confirmed_ms {
            text.push(' ');
            text.push_str(&tr!("Last confirmed {time}.", time = super::clock(at)));
        }
        let label = if reason == LostReason::Moved {
            tr!("Follow It")
        } else {
            tr!("Try Again")
        };
        if band(ui, &text, true, &[label]).is_some() {
            if reason == LostReason::Moved {
                host.follow();
            } else {
                host.look_again();
            }
        }
    } else if view.snapshot.in_doubt(now_ms) {
        let text = tr!("The program has not answered for some seconds. What is shown may be old.");
        band(ui, text, true, &[]);
    }
    ask_standing(ui, host, look);
    if view.snapshot.orders_refused && view.state.is_confirmed() {
        band(
            ui,
            tr!("The program does not hand over its orders, so which ones are open is not known."),
            true,
            &[],
        );
    }
    if view.state.is_confirmed() {
        for (account, gaps) in &view.gaps {
            if !gaps.is_empty() {
                ask_gap(ui, host, look, account, gaps);
            }
        }
    }
}

fn ask_standing(ui: &mut Ui, host: &AccountHost, look: &Look) {
    let mut waiting = look.view.unconfirmed();
    let Some(account) = waiting.next() else {
        return;
    };
    if look.mask.0 {
        let text =
            tr!("Is this account live or paper? Show the amounts to see its number and answer.");
        if band(ui, text, false, &[tr!("Show Amounts")]).is_some() {
            super::set_hidden(host, false);
        }
        return;
    }
    let mut text = tr!(
        "Is {account} your live account or a paper account? IBKR does not say, so check the program you signed in to. Local Charts keeps the two apart.",
        account = account.number()
    );
    if account.looks_like_paper() {
        text.push(' ');
        text.push_str(tr!(
            "Numbers that start with DU are usually paper accounts."
        ));
    }
    // Neither answer is ahead of the other.
    let answers = [tr!("Live Account"), tr!("Paper Account")];
    match band(ui, &text, false, &answers) {
        Some(0) => host.confirm(account, Standing::Live),
        Some(_) => host.confirm(account, Standing::Paper),
        None => {}
    }
}

/// How many differences are written out; more would push the page away.
const NAMED: usize = 4;

fn difference(difference: &Difference, mask: Mask) -> String {
    match difference {
        Difference::Position {
            name,
            expected,
            found,
        } => tr!(
            "{name}: {expected} by the known trades, {found} at IBKR",
            name = name,
            expected = mask.quantity(*expected),
            found = mask.quantity(*found)
        ),
        Difference::Order { name } => {
            tr!("{name}: an open order is gone", name = name)
        }
    }
}

fn ask_gap(
    ui: &mut Ui,
    host: &AccountHost,
    look: &Look,
    account: &crate::trading::ibkr::standing::AccountId,
    gaps: &[Difference],
) {
    let mut text = tr!(
        "{account} changed while Local Charts was not connected, and no known trade explains it.",
        account = look.mask.account(account)
    );
    for gap in gaps.iter().take(NAMED) {
        text.push('\n');
        text.push_str(&difference(gap, look.mask));
    }
    if gaps.len() > NAMED {
        text.push('\n');
        text.push_str(&tr!("and {count} more", count = gaps.len() - NAMED));
    }
    let can_fetch = look.view.flex.settings.is_ready() && !look.view.flex.is_running;
    let mut labels = vec![tr!("IBKR Is Right")];
    if can_fetch {
        labels.push(tr!("Fetch Flex Report"));
    }
    match band(ui, &text, true, &labels) {
        Some(0) => host.settle(account),
        Some(_) => host.fetch_flex(),
        None => {}
    }
}
