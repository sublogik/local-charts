//! The one instance of the key and address forms, and what they read and do. Settings and the
//! Setup Assistant both draw it, so a key typed in one is still in the other, and a form's action
//! is applied here whichever view it came from.
//!
//! Lock order: the store first, then the forms. `with` never takes the store, so a view drawing
//! under the store's lock (Settings does) can draw a form; `inputs` and `apply` take the store as an
//! argument and are called with it already held.

use crate::host::account::AccountHost;
use crate::i18n::tr;
use crate::pine_studio::ai::history::History;
use crate::service::fundamentals;
use crate::service::ibkr::desktop;
use crate::service::llm::prefs::AiPrefs;
use crate::store::Store;
use crate::store::frame_cache::ChangeCached;
use crate::ui::settings::ai::AiAction;
use crate::ui::settings::card::StatusMessage;
use crate::ui::settings::forms::{FormAction, FormInputs, KeyForms};
use crate::ui::settings::ibkr_desktop;
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A clone shares the instance.
#[derive(Clone, Default)]
pub struct SharedForms(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    forms: KeyForms,
    /// The saved assistant settings, read from the store when a form first needs them.
    ai_prefs: Option<AiPrefs>,
    ai_prefs_read_at: Option<Instant>,
    /// The saved SEC contact address, read again only after a write.
    sec_contact: ChangeCached<String>,
    /// The saved connection to Trader Workstation or IB Gateway, read again only after a write.
    ibkr: ChangeCached<crate::service::ibkr::Connection>,
    account: Option<AccountHost>,
}

impl SharedForms {
    /// Whose account the account forms show and change.
    pub fn attach_account(&self, host: AccountHost) {
        lock(&self.0).account = Some(host);
    }

    /// The saved values the forms show. The assistant prefs are read again every second: the
    /// assistant panel changes them too, in another window.
    pub fn inputs(&self, store: &Store) -> FormInputs {
        let mut inner = lock(&self.0);
        if inner.ai_prefs.is_none()
            || inner
                .ai_prefs_read_at
                .is_none_or(|at| at.elapsed() > Duration::from_secs(1))
        {
            inner.ai_prefs = Some(AiPrefs::load(store));
            inner.ai_prefs_read_at = Some(Instant::now());
        }
        let ai_prefs = inner.ai_prefs.clone().unwrap_or_default();
        let sec_contact = inner.sec_contact.get(store.change_stamp(), || {
            store
                .setting::<String>(fundamentals::CONTACT_KEY)
                .unwrap_or_default()
        });
        let ibkr = inner.ibkr.get(store.change_stamp(), || {
            store
                .setting(crate::service::ibkr::CONNECTION_KEY)
                .unwrap_or_default()
        });
        FormInputs {
            ai_prefs,
            sec_contact: sec_contact.to_string(),
            ibkr: (*ibkr).clone(),
            ibkr_desktop: ibkr_desktop::Saved {
                settings: desktop::settings(),
                token: desktop::has_token(),
                source: desktop::source(),
            },
            metatrader: crate::service::metatrader::bridge().settings(),
            dxfeed: crate::service::dxfeed::link().settings(),
            account: inner
                .account
                .as_ref()
                .map(|host| host.inputs(store))
                .unwrap_or_default(),
        }
    }

    /// Draws with the forms. Never takes the store.
    pub fn with<R>(&self, draw: impl FnOnce(&mut KeyForms) -> R) -> R {
        draw(&mut lock(&self.0).forms)
    }

    /// Saves what a form asked for. A failure is said on the form it came from.
    pub fn apply(&self, store: &Store, action: FormAction) {
        let mut inner = lock(&self.0);
        match action {
            FormAction::SetSecContact(contact) => {
                inner.forms.sec_edgar.status =
                    match store.set_setting(fundamentals::CONTACT_KEY, &contact) {
                        Ok(()) => {
                            fundamentals::set_contact(&contact);
                            None
                        }
                        Err(error) => Some(StatusMessage::error(tr!(
                            "Could not save the settings: {error}",
                            error = error
                        ))),
                    };
            }
            FormAction::SetIbkrConnection(connection) => {
                inner.forms.ibkr.status =
                    match store.set_setting(crate::service::ibkr::CONNECTION_KEY, &connection) {
                        Ok(()) => {
                            crate::service::ibkr::apply(connection);
                            None
                        }
                        Err(error) => Some(StatusMessage::error(tr!(
                            "Could not save the settings: {error}",
                            error = error
                        ))),
                    };
            }
            FormAction::SetIbkrPreviews(enabled) => {
                use crate::service::ibkr::preview;
                inner.forms.ibkr.status = match store.set_setting(preview::SETTING, &enabled) {
                    Ok(()) => {
                        preview::enable(enabled);
                        None
                    }
                    Err(error) => Some(StatusMessage::error(tr!(
                        "Could not save the settings: {error}",
                        error = error
                    ))),
                };
            }
            FormAction::Account(ask) => {
                if let Some(host) = &inner.account {
                    host.carry_out(ask);
                }
            }
            FormAction::SetIbkrDesktop(change) => {
                let form = &mut inner.forms.ibkr_desktop;
                form.forget_test();
                let (settings, token) = match change {
                    ibkr_desktop::Change::Save(settings, token) => (settings, token),
                    ibkr_desktop::Change::RemoveToken => {
                        if let Err(error) = desktop::save_token("") {
                            form.status = Some(StatusMessage::error(tr!(
                                "The token could not be removed: {error}",
                                error = error
                            )));
                        }
                        return;
                    }
                };
                if !token.0.is_empty()
                    && let Err(error) = desktop::save_token(&token.0)
                {
                    form.token_not_saved(
                        token,
                        tr!("The token could not be saved: {error}", error = error),
                    );
                }
                match store.set_setting(desktop::SETTINGS_KEY, &settings) {
                    Ok(()) => desktop::apply(settings),
                    Err(error) => {
                        form.status = Some(StatusMessage::error(tr!(
                            "Could not save the settings: {error}",
                            error = error
                        )));
                    }
                }
            }
            FormAction::SetMetaTrader(enabled) => {
                let bridge = crate::service::metatrader::bridge();
                let settings = crate::model::metatrader::Settings {
                    enabled,
                    ..bridge.settings()
                };
                // Applied even when the save fails, like the time zone.
                let _ = store.set_metatrader(&settings);
                bridge.configure(settings);
            }
            FormAction::SetDxFeed(settings, token) => {
                let link = crate::service::dxfeed::link();
                let mut settings = settings;
                if !token.0.is_empty() {
                    match link.save_token(&settings, &token.0) {
                        Ok(host) => settings.token_host = host,
                        Err(error) => inner.forms.dxfeed.token_not_saved(
                            token,
                            tr!("The token could not be saved: {error}", error = error),
                        ),
                    }
                }
                // Applied even when the save fails, like the time zone.
                let _ = store.set_dxfeed(&settings);
                link.configure(settings);
            }
            FormAction::Ai(AiAction::SavePrefs(prefs)) => {
                if let Err(error) = prefs.save(store) {
                    inner.forms.ai.status = Some(StatusMessage::error(tr!(
                        "Could not save the settings: {error}",
                        error = error
                    )));
                }
                inner.ai_prefs = Some(prefs);
                inner.ai_prefs_read_at = Some(Instant::now());
            }
            // The window sends these to the MCP host and to the assistant (`SettingsAction`).
            FormAction::Ai(AiAction::SetDojiAlwaysAllow(_)) => {}
            FormAction::Ai(AiAction::ClearHistory) => {
                let mut history = History::load(store);
                history.clear();
                inner.forms.ai.status = Some(match history.save(store) {
                    Ok(()) => StatusMessage::ok(tr!("Saved conversations cleared.")),
                    Err(error) => {
                        StatusMessage::error(tr!("Could not clear them: {error}", error = error))
                    }
                });
            }
        }
    }
}
