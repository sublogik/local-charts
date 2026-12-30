//! Shared by the Finnhub card and Setup Assistant. Never repopulate a
//! field with a saved key. A prompt from the secret store runs on a worker.
use crate::i18n::tr;
use crate::service::keychain::api_keys::ApiKeyStore;
use crate::service::work_queue::{Pending, SNAPSHOTS};
use crate::ui::{kit, theme};
use eframe::egui;
use zeroize::Zeroizing;

#[derive(Default)]
pub(in crate::ui) struct Form {
    value: Zeroizing<String>,
    save: kit::Autosave,
    job: Option<Pending<bool>>,
    /// The first look for a saved key in this run. Nothing else is sure to have looked.
    look: Option<Pending<()>>,
    failed: bool,
}

impl Form {
    /// Whether a key is saved, or `None` while that is being found out.
    pub(in crate::ui) fn saved(&mut self, ctx: &egui::Context) -> Option<bool> {
        self.saved_in(ctx, ApiKeyStore::finnhub())
    }

    fn saved_in(&mut self, ctx: &egui::Context, store: &'static ApiKeyStore) -> Option<bool> {
        let known = store.stamp().configured;
        if known.is_some() {
            self.look = None;
        } else if self.look.is_none() {
            self.look = Some(SNAPSHOTS.start(Some(ctx.into()), move || {
                store.is_configured();
            }));
        }
        known
    }

    pub(in crate::ui) fn show(&mut self, ui: &mut egui::Ui) {
        self.show_in(ui, ApiKeyStore::finnhub());
    }

    fn show_in(&mut self, ui: &mut egui::Ui, store: &'static ApiKeyStore) {
        if let Some(job) = &mut self.job
            && let Some(ok) = job.poll_or(|| false)
        {
            self.failed = !ok;
            self.job = None;
        }
        let saved = self.saved_in(ui.ctx(), store) == Some(true);
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            let prompt = if saved {
                tr!("Saved in your system's secure storage. Type a new one to replace it.")
            } else {
                tr!("API key")
            };
            let response = kit::field(
                ui,
                "finnhub_key",
                tr!("API key"),
                None,
                prompt,
                &mut self.value,
                true,
            );
            self.save.watch(&response, true);
            ui.add_space(8.);
            let remove = ui
                .horizontal_wrapped(|ui| {
                    kit::open_button(ui, tr!("Get API Key"), "https://finnhub.io/register");
                    saved && kit::sheet_button(ui, tr!("Remove key"), false, true).clicked()
                })
                .inner;
            if self.job.is_none()
                && (remove || self.save.due(ui.ctx()) && !self.value.trim().is_empty())
            {
                self.save.cancel();
                let key = std::mem::take(&mut self.value);
                self.job = Some(SNAPSHOTS.start(Some(ui.ctx().into()), move || {
                    if remove {
                        store.remove().is_ok()
                    } else {
                        store.save(&key).is_ok()
                    }
                }));
            }
        });
        if self.job.is_some() {
            ui.add(kit::loading::LoadingIndicator::new().size(14.));
        } else if self.failed {
            ui.label(kit::text(
                tr!("Not saved"),
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::down(),
            ));
        }
    }
}

#[cfg(test)]
mod tests;
