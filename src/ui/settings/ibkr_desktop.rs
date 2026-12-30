//! IBKR Desktop, the other program Interactive Brokers charts can be read from: its port, access
//! token and certificate, a test that it answers, and which program is read now. Settings ▸ Market
//! Data ▸ Interactive Brokers and the Setup Assistant both draw it. Everything saves as it is
//! entered; a saved token is never shown again.

use crate::i18n::tr;
use crate::model::custom::Secret;
use crate::service::ibkr::desktop::{
    self, CertificateProblem, DEFAULT_PORT, Settings, Source, looks_like_token, read_certificate,
};
use crate::service::provider_message;
use crate::service::work_queue::{self, Pending};
use crate::ui::kit::loading::LoadingIndicator;
use crate::ui::kit::{Autosave, Step, field};
use crate::ui::settings::card::StatusMessage;
use crate::ui::settings::connection_test::ConnectionTest;
use crate::ui::settings::window::{card, section, status_message};
use crate::ui::{kit, theme};
use eframe::egui;
use local_charts_market::error::{ErrorKind, ProviderError};

pub(super) const TITLE: &str = "IBKR Desktop";

/// What is saved, as a frame knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub settings: Settings,
    pub token: bool,
    /// The program that answers now.
    pub source: Source,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            token: false,
            source: Source::None,
        }
    }
}

/// What the form asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The settings, and a token typed there (empty: none).
    Save(Settings, Secret),
    /// Forget the token. The port and the certificate are no secrets and stay: a new token, which
    /// is what one is removed for, goes with the same ones.
    RemoveToken,
}

#[derive(Default)]
pub struct IbkrDesktopState {
    loaded: bool,
    /// The saved settings the draft was last read from; read again when they change under it.
    seen: Settings,
    port: String,
    /// What is typed; empty leaves the saved token as it is.
    token: Secret,
    /// Where the certificate file is. Only what is in it is kept.
    path: String,
    autosave: Autosave,
    file_autosave: Autosave,
    reading: Option<Pending<Result<String, CertificateProblem>>>,
    file_problem: Option<CertificateProblem>,
    /// Whether the system's password storage was asked for a token.
    sampled: Option<Pending<bool>>,
    test: ConnectionTest<(Settings, bool), Result<(), ProviderError>>,
    /// Why the last save failed, if it did.
    pub status: Option<StatusMessage>,
}

impl IbkrDesktopState {
    fn load(&mut self, saved: &Settings) {
        if !self.loaded || self.seen != *saved {
            self.loaded = true;
            self.seen = saved.clone();
            self.port = saved.port.map(|port| port.to_string()).unwrap_or_default();
        }
    }

    /// The token could not be kept: it stays typed, and the form says why.
    pub fn token_not_saved(&mut self, token: Secret, why: String) {
        self.token = token;
        self.status = Some(StatusMessage::error(why));
    }

    /// Drops what is known of the program: something it is asked with is another.
    pub fn forget_test(&mut self) {
        self.test.forget();
        self.status = None;
    }

    fn typed_port(&self) -> Result<Option<u16>, ()> {
        let port = self.port.trim();
        if port.is_empty() {
            return Ok(None);
        }
        port.parse()
            .ok()
            .filter(|port| *port > 0)
            .map(Some)
            .ok_or(())
    }

    /// Why the draft is not saved, if it is not.
    fn problem(&self) -> Option<&'static str> {
        if self.typed_port().is_err() {
            return Some(tr!(
                "Enter a port number between 1 and 65535, or leave it empty."
            ));
        }
        if !self.token.0.trim().is_empty() && !looks_like_token(&self.token.0) {
            return Some(tr!(
                "This does not look like IBKR Desktop's access token, which has 43 letters, digits, - and _."
            ));
        }
        match self.file_problem? {
            CertificateProblem::Unreadable => Some(tr!("This file could not be read.")),
            CertificateProblem::NotOne => {
                Some(tr!("This file does not hold exactly one certificate."))
            }
        }
    }

    /// What to save of the port and the token; each only once it can be right.
    fn save(&mut self, saved: &Settings) -> Option<Change> {
        let settings = Settings {
            port: self.typed_port().ok()?,
            ..saved.clone()
        };
        let token = if looks_like_token(&self.token.0) {
            std::mem::take(&mut self.token)
        } else {
            Secret::default()
        };
        if settings == *saved && token.0.is_empty() {
            return None;
        }
        self.seen = settings.clone();
        Some(Change::Save(settings, token))
    }
}

pub fn body(ui: &mut egui::Ui, state: &mut IbkrDesktopState, saved: &Saved) -> Option<Change> {
    state.load(&saved.settings);
    if state.sampled.is_none() {
        let repaint = Some(ui.ctx().clone());
        state.sampled = Some(
            work_queue::SNAPSHOTS.start(repaint.as_ref().map(Into::into), desktop::sample_token),
        );
    }
    let mut change = None;
    section(ui, TITLE, None, |ui| {
        ui.add(
            egui::Label::new(kit::text(
                tr!(
                    "Charts can also come from IBKR Desktop. It gives prices about once a second, where the other two stream them, and is asked only while neither of them runs. Interactive Brokers has not switched this on for every account: until Settings in IBKR Desktop has an API page, there is nothing to enter here."
                ),
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
        ui.add_space(12.0);
        kit::steps_bare(
            ui,
            &[
                Step::new(tr!(
                    "In IBKR Desktop, open Settings ▸ API and turn on the local API server."
                ))
                .detail(tr!(
                    "It may have to be turned on again each time you sign in there."
                )),
                Step::new(tr!(
                    "Copy the access token and the path of the certificate there, and paste both below."
                )),
            ],
            None,
        );
        ui.add_space(12.0);
        card(ui, |ui| {
            ui.vertical(|ui| {
                let port = field(
                    ui,
                    "ibkr-desktop-port",
                    tr!("Port"),
                    Some(tr!("Leave empty for 8811, the one IBKR Desktop uses.")),
                    &DEFAULT_PORT.to_string(),
                    &mut state.port,
                    false,
                );
                state.autosave.watch(&port, false);
                ui.add_space(12.0);
                if saved.token {
                    if saved_row(ui, tr!("Access token")) {
                        change = Some(Change::RemoveToken);
                    }
                } else {
                    let token = field(
                        ui,
                        "ibkr-desktop-token",
                        tr!("Access token"),
                        Some(tr!(
                            "Kept in this computer's password storage and sent only to IBKR Desktop."
                        )),
                        "",
                        &mut state.token.0,
                        true,
                    );
                    // A secret waits for the field to be left: a pause must not save half of it.
                    state.autosave.watch(&token, true);
                }
                ui.add_space(12.0);
                let fingerprint = saved.settings.fingerprint();
                let hint = fingerprint.map_or_else(
                    || tr!("The file localApi.cer. Local Charts trusts no other.").to_owned(),
                    |fingerprint| {
                        tr!(
                            "Saved. Its SHA-256 fingerprint begins with {fingerprint}.",
                            fingerprint = fingerprint
                        )
                    },
                );
                let path = field(
                    ui,
                    "ibkr-desktop-certificate",
                    tr!("Certificate file"),
                    Some(&hint),
                    "localApi.cer",
                    &mut state.path,
                    false,
                );
                state.file_autosave.watch(&path, true);
            });
            test_row(ui, state, saved);
        });
        let holds = (saved.settings.clone(), saved.token);
        for status in [state.test.answer(&holds), state.status.as_ref()]
            .into_iter()
            .flatten()
        {
            ui.add_space(8.0);
            status_message(ui, &status.text(), status.is_error);
        }
        if let Some(problem) = state.problem() {
            ui.add_space(8.0);
            status_message(ui, problem, true);
        }
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(kit::text(
                source_line(saved.source),
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
    });
    if change.is_none() {
        change = read_file(ui, state, &saved.settings);
    }
    if change.is_none() && state.autosave.due(ui.ctx()) {
        change = state.save(&saved.settings);
    }
    change
}

fn source_line(source: Source) -> &'static str {
    match source {
        Source::Tws => tr!("Prices come from Trader Workstation or IB Gateway now."),
        Source::Desktop => tr!("Prices come from IBKR Desktop now."),
        Source::None => tr!("No Interactive Brokers program is connected now."),
    }
}

/// Reads a file that was named, on a worker. What to save once it holds a certificate.
fn read_file(ui: &egui::Ui, state: &mut IbkrDesktopState, saved: &Settings) -> Option<Change> {
    if state.file_autosave.due(ui.ctx()) {
        state.file_problem = None;
        state.reading = None;
        let path = state.path.trim().to_owned();
        if !path.is_empty() {
            let repaint = Some(ui.ctx().clone());
            state.reading = Some(
                work_queue::SNAPSHOTS.start(repaint.as_ref().map(Into::into), move || {
                    read_certificate(&path)
                }),
            );
        }
    }
    let read = state.reading.as_mut()?.poll()?;
    state.reading = None;
    match read {
        Ok(certificate) => {
            state.path.clear();
            let settings = Settings {
                certificate,
                ..saved.clone()
            };
            state.seen = settings.clone();
            Some(Change::Save(settings, Secret::default()))
        }
        Err(problem) => {
            state.file_problem = Some(problem);
            None
        }
    }
}

/// A secret that is kept: that it is, and a button to remove it.
fn saved_row(ui: &mut egui::Ui, title: &str) -> bool {
    kit::field_title(ui, title);
    ui.horizontal(|ui| {
        kit::status_badge(ui, tr!("Saved"), kit::Tone::Good);
        ui.add_space(8.0);
        kit::sheet_button(ui, tr!("Remove"), false, true).clicked()
    })
    .inner
}

fn test_row(ui: &mut egui::Ui, state: &mut IbkrDesktopState, saved: &Saved) {
    let holds = (saved.settings.clone(), saved.token);
    state.test.follow(&holds, |outcome| match outcome {
        Some(Ok(())) => StatusMessage::ok(tr!("Connected to IBKR Desktop.")),
        Some(Err(error)) => StatusMessage::error(refusal(&error)),
        None => StatusMessage::error(tr!("The connection test stopped unexpectedly.")),
    });
    if state.test.is_running() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(150));
    }
    // The test asks with what is saved, so it waits for what is typed.
    let settled = saved.token
        && !saved.settings.certificate.is_empty()
        && state.problem().is_none()
        && state.typed_port() == Ok(saved.settings.port)
        && state.reading.is_none()
        && !state.autosave.is_pending();
    ui.horizontal(|ui| {
        if state.test.is_running() {
            ui.add(LoadingIndicator::new().size(14.0));
        } else if kit::sheet_button(ui, tr!("Test Connection"), false, settled).clicked() {
            state.status = None;
            let repaint = Some(ui.ctx().clone());
            state.test.start(holds, || {
                work_queue::SNAPSHOTS.start(repaint.as_ref().map(Into::into), || {
                    crate::service::ibkr_desktop_test_connection()
                })
            });
        }
    });
}

/// What the test of IBKR Desktop says; elsewhere a program that is not there can be either.
fn refusal(error: &ProviderError) -> String {
    match error.kind {
        ErrorKind::NotListening => tr!(
            "Nothing answers on this port. Sign in to IBKR Desktop and turn on its local API server."
        )
        .to_owned(),
        ErrorKind::SignedOut => {
            tr!("IBKR Desktop is not connected to Interactive Brokers: sign in there").to_owned()
        }
        _ => provider_message::message(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> String {
        "aB3-_".repeat(9)[..43].to_owned()
    }

    #[test]
    fn only_a_whole_token_and_a_real_port_are_saved_and_the_token_leaves_the_form() {
        let mut state = IbkrDesktopState::default();
        let saved = Settings::default();
        state.load(&saved);
        assert_eq!(state.save(&saved), None, "nothing typed");
        state.token = Secret("half".to_owned());
        assert!(state.problem().is_some());
        assert_eq!(state.save(&saved), None);
        state.token = Secret(token());
        for bad in ["abc", "0", "70000"] {
            state.port = bad.to_owned();
            assert!(state.problem().is_some(), "{bad}");
            assert_eq!(state.save(&saved), None, "{bad}");
        }
        state.port = " 9000 ".to_owned();
        let wanted = Settings {
            port: Some(9000),
            ..saved.clone()
        };
        assert_eq!(
            state.save(&saved),
            Some(Change::Save(wanted, Secret(token())))
        );
        assert_eq!(state.token, Secret::default());
    }

    #[test]
    fn a_saved_token_is_not_shown_and_can_be_removed() {
        use crate::ui::render_tests::Screen;
        let mut screen = Screen::new(egui::vec2(560.0, 700.0));
        let mut state = IbkrDesktopState::default();
        let saved = Saved {
            token: true,
            ..Saved::default()
        };
        let mut last = None;
        for _ in 0..3 {
            last = Some(screen.run(Vec::new(), |ui| {
                assert_eq!(body(ui, &mut state, &saved), None);
            }));
        }
        let shown = Screen::words(&last.expect("a frame"));
        assert!(shown.iter().any(|text| text == "Saved"), "{shown:?}");
        assert!(shown.iter().any(|text| text == "Remove"));
    }
}
