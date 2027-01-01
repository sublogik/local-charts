//! Settings ▸ Phone (Windows only): the switch, the networks the link is served on, the paired phones
//! and the pairing sheet.
//!
//! A pure view of [`LinkPage`]: it returns [`LinkAction`]s, which `host::link` carries out.

mod networks;
mod pair_sheet;
mod phones;
#[cfg(test)]
pub(in crate::ui) mod tests;

use crate::host::link::{LinkAction, LinkPage};
use crate::i18n::tr;
use crate::model::link::{AddressState, GatewayStatus, ServerState};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, Tone};
use crate::ui::settings::card;
use crate::ui::settings::window::{reveal, section, status_message};
use crate::ui::theme;
use eframe::egui::{self, Id, Ui};
use std::time::{Duration, Instant};

/// How often the page is drawn again: the link changes on threads of its own.
const REFRESH: Duration = Duration::from_millis(500);
/// How long a copy button says so.
const COPIED_FOR: Duration = Duration::from_millis(1600);

#[derive(Default)]
pub struct LinkState {
    /// The phone "Remove" was pressed for: its id and name.
    removing: Option<(String, String)>,
    renewing: bool,
    sheet: pair_sheet::SheetState,
    copied_command: Option<Instant>,
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(kit::text(
            text,
            kit::size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// A button that says "Copied" for a moment after `copied`.
fn copy_button(ui: &mut Ui, label: &str, copied: &mut Option<Instant>) -> bool {
    if copied.is_some_and(|at| at.elapsed() >= COPIED_FOR) {
        *copied = None;
    }
    let (icon, label) = match copied {
        Some(_) => (Icon::Check, tr!("Copied")),
        None => (Icon::CopyDoc, label),
    };
    kit::push_button(ui, Some(icon), label, true).clicked()
}

/// The whole page.
pub fn body(
    ui: &mut Ui,
    state: &mut LinkState,
    page: &LinkPage,
    now_ms: i64,
    actions: &mut Vec<LinkAction>,
) {
    let show_trouble = page.enabled && page.view.is_listening() && page.view.phones.is_empty();
    let show_identity = page.enabled || page.unreadable || !page.view.phones.is_empty();
    // With the link off, lead to its switch. Searching cannot enable the link.
    if page.elsewhere || !show_trouble {
        reveal(ui, tr!("If your phone cannot connect"));
    }
    if page.elsewhere || !show_identity {
        reveal(ui, tr!("Identity"));
    }
    if page.elsewhere {
        reveal(ui, tr!("Networks"));
        reveal(ui, tr!("Phones"));
    }
    setup(ui, state, page, now_ms, actions);
    if page.elsewhere {
        return;
    }
    if show_trouble {
        trouble(ui, state, page.view.port);
    }
    if show_identity {
        identity(ui, state);
    }
}

/// What it takes to use a phone: the switch, the networks, the phones and the sheet that pairs one. The
/// Setup Assistant's step draws this too.
pub(in crate::ui) fn setup(
    ui: &mut Ui,
    state: &mut LinkState,
    page: &LinkPage,
    now_ms: i64,
    actions: &mut Vec<LinkAction>,
) {
    ui.ctx().request_repaint_after(REFRESH);
    section(ui, tr!("Phone link"), None, |ui| {
        let mut on = page.enabled;
        // The first time, it is the networks shown below that are switched on with it.
        let ready = !page.elsewhere && (page.enabled || page.networks.is_some());
        card::card(
            ui,
            Icon::Phone,
            tr!("Let my phone read charts here"),
            Some(tr!(
                "Share prices, history and symbol search. Device sync needs separate approval. Orders and accounts stay on this computer."
            )),
            |ui| {
                if card::switch_enabled(ui, &mut on, ready) {
                    actions.push(LinkAction::Enable(on));
                }
            },
        );
        if page.elsewhere {
            ui.add_space(10.0);
            status_message(
                ui,
                tr!(
                    "Local Charts is open twice, and the phone link belongs to the other window. Change it there, or close that one first."
                ),
                true,
            );
            return;
        }
        ui.add_space(10.0);
        note(
            ui,
            tr!("Works while Local Charts is open and this computer is awake."),
        );
        if !page.enabled {
            ui.add_space(6.0);
            note(
                ui,
                tr!(
                    "Windows may ask about network access when you turn this on. Allow private networks only."
                ),
            );
        }
        if let Some(problem) = &page.problem {
            ui.add_space(10.0);
            status_message(ui, problem, true);
        }
        if page.unreadable {
            ui.add_space(10.0);
            status_message(
                ui,
                tr!(
                    "The list of paired phones cannot be read, so nothing is served. Make a new identity to start over."
                ),
                true,
            );
        } else if page.enabled {
            ui.add_space(12.0);
            status(ui, page, actions);
        }
    });
    if page.elsewhere {
        *state = LinkState::default();
        return;
    }
    networks::show(ui, page, actions);
    phones::show(ui, state, page, now_ms, actions);
    pairing_sheet(ui, state, page, actions);
    confirm(ui.ctx(), state, actions);
}

/// The QR, number comparison and consent sheet shared with Device sync.
pub(in crate::ui) fn pairing_sheet(
    ui: &mut Ui,
    state: &mut LinkState,
    page: &LinkPage,
    actions: &mut Vec<LinkAction>,
) {
    if page.adding {
        ui.ctx().request_repaint_after(REFRESH);
        pair_sheet::show(ui.ctx(), &mut state.sheet, page, actions);
    } else {
        state.sheet = Default::default();
    }
}

fn gateway(status: GatewayStatus) -> (&'static str, Tone) {
    match status {
        GatewayStatus::Unknown => (tr!("Not used yet"), Tone::Neutral),
        GatewayStatus::Connected => (tr!("Connected"), Tone::Good),
        GatewayStatus::Closed => (tr!("Gateway is closed"), Tone::Warning),
        GatewayStatus::SignedOut => (tr!("Gateway needs a sign-in"), Tone::Warning),
    }
}

/// A name and its state at the right edge, or under it where the two do not fit beside each other.
fn state_row(ui: &mut Ui, title: &str, state: &str, tone: Tone) {
    let title = kit::text(
        title,
        kit::size::SUBHEADLINE + 1.0,
        kit::REGULAR,
        theme::text_primary(),
    );
    let wide = egui::WidgetText::from(title.clone())
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::FontSelection::Default,
        )
        .size()
        .x;
    let badge = kit::status_badge_size(ui, state).x;
    if wide + badge + 12.0 > ui.available_width() {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add(egui::Label::new(title).wrap());
            kit::status_badge(ui, state, tone);
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        ui.label(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            kit::status_badge(ui, state, tone);
        });
    });
}

/// Where the link answers, and whether it has anything to say.
fn status(ui: &mut Ui, page: &LinkPage, actions: &mut Vec<LinkAction>) {
    let view = &page.view;
    crate::ui::settings::window::card(ui, |ui| {
        let (words, tone) = gateway(view.gateway);
        state_row(ui, "Interactive Brokers", words, tone);
        for address in &view.addresses {
            kit::divider(ui);
            let place = match view.port {
                Some(port) => std::net::SocketAddr::new(address.address, port).to_string(),
                None => address.address.to_string(),
            };
            let (words, tone) = match &address.state {
                AddressState::Listening => (tr!("Ready"), Tone::Good),
                AddressState::PortInUse => (tr!("Port in use"), Tone::Warning),
                AddressState::Failed(_) => (tr!("Not available"), Tone::Bad),
            };
            state_row(ui, &place, words, tone);
            if let AddressState::Failed(error) = &address.state {
                note(ui, error);
            }
        }
        if view.addresses.is_empty() && matches!(view.state, ServerState::On) {
            kit::divider(ui);
            note(
                ui,
                tr!("None of the networks you picked is connected right now."),
            );
        }
        if matches!(view.state, ServerState::Starting) {
            kit::divider(ui);
            note(ui, tr!("Starting…"));
        }
        if view
            .addresses
            .iter()
            .any(|address| address.state == AddressState::PortInUse)
        {
            kit::divider(ui);
            note(
                ui,
                tr!(
                    "Another program is using this port. Local Charts keeps trying. With another port, your phones have to scan a new code."
                ),
            );
            if kit::push_button(ui, None, tr!("Use another port"), true).clicked() {
                actions.push(LinkAction::AnotherPort);
            }
        }
    });
    if let ServerState::Failed(error) = &view.state {
        ui.add_space(10.0);
        status_message(ui, error, true);
    }
}

/// A Windows firewall rule for this program, this port and the networks a phone may come from. The app
/// never runs it: it is copied by somebody who can read it.
fn firewall_command(program: &str, port: u16) -> String {
    // PowerShell ends a quoted text at any of these, and takes two for one that belongs to it.
    let quoted = program.chars().fold(String::new(), |mut text, letter| {
        if matches!(letter, '\'' | '\u{2018}'..='\u{201b}') {
            text.push(letter);
        }
        text.push(letter);
        text
    });
    format!(
        "New-NetFirewallRule -DisplayName 'Local Charts phone link' -Direction Inbound -Action Allow \
         -Program '{quoted}' -Protocol TCP -LocalPort {port} -Profile Private \
         -RemoteAddress LocalSubnet,100.64.0.0/10,fd7a:115c:a1e0::/48"
    )
}

/// What to look at while no phone has ever come through.
fn trouble(ui: &mut Ui, state: &mut LinkState, port: Option<u16>) {
    let program = std::env::current_exe()
        .ok()
        .and_then(|path| path.to_str().map(str::to_owned));
    section(
        ui,
        tr!("If your phone cannot connect"),
        Some(tr!(
            "Check that the phone is on the same network or signed in to your Tailscale. If Windows Firewall blocks Local Charts, allow it on private networks."
        )),
        |ui| {
            let (Some(program), Some(port)) = (program, port) else {
                return;
            };
            let command = firewall_command(&program, port);
            crate::ui::settings::window::card(ui, |ui| {
                note(
                    ui,
                    tr!(
                        "This command allows only this app, this port and your own networks. Run it in PowerShell as administrator."
                    ),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&command)
                            .monospace()
                            .size(kit::size::CAPTION + 0.5)
                            .color(theme::text_secondary()),
                    )
                    .wrap(),
                );
                if copy_button(ui, tr!("Copy command"), &mut state.copied_command) {
                    ui.ctx().copy_text(command);
                    state.copied_command = Some(Instant::now());
                }
            });
        },
    );
}

fn identity(ui: &mut Ui, state: &mut LinkState) {
    section(
        ui,
        tr!("Identity"),
        Some(tr!(
            "Your phones recognize this computer by a certificate. Make a new one if this computer's data was copied or damaged. Every phone then has to be added again."
        )),
        |ui| {
            if kit::destructive_button(ui, tr!("Make a new identity…")).clicked() {
                state.renewing = true;
            }
        },
    );
}

fn confirm(ctx: &egui::Context, state: &mut LinkState, actions: &mut Vec<LinkAction>) {
    if let Some((id, name)) = &state.removing {
        let outcome = kit::confirm(
            ctx,
            Id::unique("phone-link-remove"),
            &kit::Confirm {
                icon: Icon::Phone,
                title: &tr!("Remove {name}?", name = name),
                message: tr!(
                    "It is disconnected at once. To use it again, add it with a new code."
                ),
                destructive: tr!("Remove"),
            },
        );
        if outcome == Some(kit::ConfirmOutcome::Confirmed) {
            actions.push(LinkAction::Remove(id.clone()));
        }
        if outcome.is_some() {
            state.removing = None;
        }
    }
    if state.renewing {
        let outcome = kit::confirm(
            ctx,
            Id::unique("phone-link-identity"),
            &kit::Confirm {
                icon: Icon::Phone,
                title: tr!("Make a new identity?"),
                message: tr!("Every phone is removed and has to be added again."),
                destructive: tr!("Make new"),
            },
        );
        if outcome == Some(kit::ConfirmOutcome::Confirmed) {
            actions.push(LinkAction::NewIdentity);
        }
        if outcome.is_some() {
            state.renewing = false;
        }
    }
}
