//! Credentials for the two personal stock feeds. The form never reads saved
//! material back into a text field. The service does the exchange away from egui.
use crate::i18n::tr;
use crate::service::equity_access::{self, Challenge, Failure, REDIRECT, Request};
use crate::service::provider_message;
use crate::service::work_queue::Pending;
use crate::ui::{kit, theme};
use eframe::egui;
use local_charts_market_core::DataSource;

#[derive(Default)]
pub(in crate::ui) struct Form {
    app: String,
    secret: String,
    autosave: kit::Autosave,
    callback: String,
    challenge: Option<Challenge>,
    reconnecting: Option<Pending<Result<Challenge, Failure>>>,
    change_app: bool,
    work: Option<Pending<Result<(), Failure>>>,
    success: Option<&'static str>,
    status: Option<(String, bool)>,
    removing: bool,
    copied: Option<std::time::Instant>,
}

pub(in crate::ui) fn privacy_notice(ui: &mut egui::Ui) {
    ui.add(egui::Label::new(kit::text(
        tr!("Local Charts sends us no data. Keys are saved on this device and used only with your provider."),
        kit::size::SUBHEADLINE,
        kit::REGULAR,
        theme::text_secondary(),
    )).wrap());
}

/// Use the same instructions in setup, Settings and Help. The names of products
/// and pages stay as printed in the Schwab developer portal.
pub(in crate::ui) fn schwab_approval(ui: &mut egui::Ui) {
    kit::steps_bare(
        ui,
        &[
            kit::Step::new(tr!(
                "Register as an Individual Developer and request access to Trader API – Individual."
            )),
            kit::Step::new(tr!(
                "Once approved, open Dashboard → Apps → Create App. Name your app and select Market Data Production."
            )),
            kit::Step::new(tr!(
                "Set the callback URL below, submit and wait for Ready For Use. Open the app details to get your key and secret."
            )),
        ],
        None,
    );
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        kit::open_button(ui, tr!("Developer portal"), "https://developer.schwab.com/");
        kit::open_button(
            ui,
            "Trader API",
            "https://developer.schwab.com/products/trader-api--individual",
        );
        kit::open_button(
            ui,
            tr!("App setup guide"),
            "https://developer.schwab.com/user-guides/apis-and-apps/create-an-app",
        );
    });
}

pub(in crate::ui) fn schwab_callback(ui: &mut egui::Ui, copied: &mut Option<std::time::Instant>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            REDIRECT,
            kit::size::BODY,
            kit::MEDIUM,
            theme::text_primary(),
        ));
        let recently = copied.is_some_and(|at| at.elapsed().as_secs() < 2);
        let label = if recently { tr!("Copied") } else { tr!("Copy") };
        if kit::sheet_button(ui, label, false, true).clicked() {
            ui.ctx().copy_text(REDIRECT.to_owned());
            *copied = Some(std::time::Instant::now());
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(2));
        }
    });
}

fn describe(error: Failure) -> String {
    match error {
        Failure::Callback => tr!("The callback does not match. Start a new sign-in.").into(),
        Failure::Network => tr!("Could not connect").into(),
        Failure::Storage => tr!("Not saved").into(),
        Failure::Rejected => tr!("Check the app key and secret, then sign in again.").into(),
        Failure::Data(error) => provider_message::message(&error),
    }
}

impl Form {
    fn start(&mut self, ui: &egui::Ui, request: Request, success: Option<&'static str>) {
        self.work = Some(equity_access::submit(request, ui.ctx().into()));
        self.success = success;
        self.status = None;
        self.removing = false;
    }

    fn clear_secrets(&mut self) {
        self.secret.clear();
        self.callback.clear();
        self.app.clear();
        self.challenge = None;
        self.change_app = false;
    }

    fn authorize(&mut self, ui: &egui::Ui, result: Result<Challenge, Failure>) {
        match result {
            Ok(challenge) => {
                self.clear_secrets();
                ui.ctx().open_url(egui::OpenUrl::new_tab(challenge.url()));
                self.challenge = Some(challenge);
                self.status = None;
                self.removing = false;
            }
            Err(error) => self.status = Some((describe(error), false)),
        }
    }

    pub(in crate::ui) fn show(&mut self, ui: &mut egui::Ui, source: DataSource) {
        if let Some(pending) = &mut self.reconnecting
            && let Some(result) = pending.poll_or(|| Err(Failure::Network))
        {
            self.reconnecting = None;
            self.authorize(ui, result);
        }
        if let Some(work) = &mut self.work
            && let Some(result) = work.poll_or(|| Err(Failure::Network))
        {
            self.status = match result {
                Ok(()) => self.success.take().map(|v| (v.to_owned(), true)),
                Err(error) => Some((describe(error), false)),
            };
            self.work = None;
        }
        let saved = equity_access::configured(source);
        if saved.is_none() && self.work.is_none() && self.status.is_none() {
            self.start(ui, Request::Inspect(source), None);
        }
        if self.work.is_some() || self.reconnecting.is_some() {
            ui.horizontal(|ui| {
                ui.add(kit::loading::LoadingIndicator::new().size(14.0));
                ui.label(tr!("Loading…"));
            });
            return;
        }
        privacy_notice(ui);
        ui.add_space(12.0);
        if source == DataSource::Schwab {
            self.schwab(ui, saved == Some(true));
        } else if let Some(key) = self.massive(ui) {
            self.start(ui, Request::SaveMassive(key), Some(tr!("Saved")));
        }
        if saved == Some(true)
            && self.challenge.is_none()
            && self.work.is_none()
            && self.reconnecting.is_none()
            && !self.change_app
        {
            ui.add_space(9.0);
            ui.horizontal_wrapped(|ui| {
                if self.removing {
                    if kit::sheet_button(ui, tr!("Remove Key"), true, true).clicked() {
                        self.clear_secrets();
                        self.start(ui, Request::Forget(source), Some(tr!("Not connected")));
                    }
                    if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                        self.removing = false;
                    }
                } else {
                    if kit::sheet_button(ui, tr!("Test Connection"), false, true).clicked() {
                        self.start(ui, Request::Check(source), Some(tr!("Connected")));
                    }
                    if kit::sheet_button(ui, tr!("Forget"), false, true).clicked() {
                        self.removing = true;
                    }
                }
            });
        }
        if let Some((text, good)) = &self.status {
            ui.add_space(8.0);
            ui.label(kit::text(
                text,
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                if *good {
                    theme::text_secondary()
                } else {
                    kit::ORANGE
                },
            ));
        }
    }

    fn massive(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let response = kit::field(
            ui,
            "massive-api-key",
            tr!("API key"),
            None,
            "",
            &mut self.secret,
            true,
        );
        self.autosave.watch(&response, true);
        if response.changed() {
            self.status = None;
            self.removing = false;
        }
        if self.autosave.due(ui.ctx()) && !self.secret.trim().is_empty() {
            if self.secret.trim().bytes().all(|c| c.is_ascii_graphic()) {
                return Some(std::mem::take(&mut self.secret));
            } else {
                self.status = Some((tr!("Not saved").into(), false));
            }
        }
        None
    }

    fn schwab(&mut self, ui: &mut egui::Ui, saved: bool) {
        if self.challenge.is_some() {
            kit::field_hint(
                ui,
                tr!(
                    "After signing in, paste the entire redirect URL from the browser. A local connection error is expected."
                ),
            );
            kit::field(
                ui,
                "schwab-callback",
                tr!("Redirect URL"),
                None,
                "",
                &mut self.callback,
                true,
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if kit::sheet_button(ui, tr!("Connect"), true, !self.callback.trim().is_empty())
                    .clicked()
                    && let Some(challenge) = self.challenge.take()
                {
                    let callback = std::mem::take(&mut self.callback);
                    self.start(
                        ui,
                        Request::Connect(challenge, callback),
                        Some(tr!("Saved")),
                    );
                }
                if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                    self.clear_secrets();
                }
            });
        } else if saved && !self.change_app {
            if self.removing {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if kit::sheet_button(ui, tr!("Reconnect"), false, true).clicked() {
                    self.status = None;
                    self.reconnecting = Some(equity_access::reconnect(ui.ctx().into()));
                }
                if kit::sheet_button(ui, tr!("Use a different app"), false, true).clicked() {
                    self.status = None;
                    self.change_app = true;
                }
            });
        } else {
            schwab_approval(ui);
            ui.add_space(8.0);
            schwab_callback(ui, &mut self.copied);
            ui.add_space(12.0);
            kit::field(
                ui,
                "schwab-client",
                tr!("App key"),
                None,
                "",
                &mut self.app,
                true,
            );
            ui.add_space(8.0);
            kit::field(
                ui,
                "schwab-secret",
                tr!("Secret key"),
                None,
                "",
                &mut self.secret,
                true,
            );
            ui.add_space(10.0);
            let valid = !self.app.trim().is_empty() && !self.secret.trim().is_empty();
            ui.horizontal_wrapped(|ui| {
                if kit::sheet_button(ui, tr!("Sign in"), true, valid).clicked() {
                    self.authorize(ui, Challenge::begin(&self.app, &self.secret));
                }
                if saved && kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                    self.clear_secrets();
                    self.status = None;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;

    #[test]
    fn massive_submits_a_complete_key_only_once_when_the_field_is_left() {
        let mut screen = Screen::new(egui::vec2(360.0, 180.0));
        let mut form = Form::default();
        let id = kit::field_id("massive-api-key");
        for value in ["", "invalid key", "sample-key"] {
            form.secret.clear();
            screen.ctx.memory_mut(|m| m.request_focus(id));
            let mut submitted = Vec::new();
            let mut draw = |screen: &mut Screen, events| {
                let output = screen.run(events, |ui| {
                    submitted.extend(form.massive(ui));
                });
                assert!(
                    !Screen::words(&output)
                        .iter()
                        .any(|word| word.contains("sample-key"))
                );
            };
            draw(&mut screen, vec![egui::Event::Paste(value.into())]);
            draw(&mut screen, vec![]);
            assert!(submitted.is_empty());
            let enter = egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [vec![enter], vec![]] {
                screen.run(events, |ui| submitted.extend(form.massive(ui)));
            }
            if value == "sample-key" {
                assert!(submitted == [value]);
                assert!(form.secret.is_empty());
            } else {
                assert!(submitted.is_empty());
            }
        }
    }

    /// Leaving the page or closing the window at once never lets the field lose the focus.
    #[test]
    fn massive_submits_a_complete_key_when_its_page_goes_away() {
        let mut screen = Screen::new(egui::vec2(360.0, 180.0));
        let mut form = Form::default();
        let id = kit::field_id("massive-api-key");
        for (value, saved) in [("invalid key", vec![]), ("sample-key", vec!["sample-key"])] {
            form.secret.clear();
            screen.ctx.memory_mut(|memory| memory.request_focus(id));
            let paste = vec![egui::Event::Paste(value.into())];
            let mut submitted = Vec::new();
            screen.run(paste, |ui| submitted.extend(form.massive(ui)));
            assert!(submitted.is_empty());
            screen.run(vec![], |ui| {
                let ctx = ui.ctx().clone();
                submitted.extend(kit::last_look(&ctx, || form.massive(ui)));
            });
            assert_eq!(submitted, saved);
        }
    }
}
