//! The app's alert coordinator: the alert host, the runtime this window runs when the login-item
//! agent does not, the FX rates sheets and alerts are priced with, the Alerts window and the
//! banner that shows what fired.

#[cfg(test)]
pub(in crate::app) mod bench;
mod fx;
mod local;
mod registration;
#[cfg(test)]
mod tests;
mod trail;
mod window;
mod worker;

pub(super) use registration::AlertRegistration;
pub(super) use window::alerts_viewport_id;
pub(super) use window::script_editor_viewport_id;

#[cfg(test)]
pub(super) use fx::AlertFxFeed;
#[cfg(not(test))]
use fx::AlertFxFeed;
pub(super) use fx::SharedFxRates;

use super::LocalChartsApp;
use super::now_ms;
use super::tabs::TabContent;
use crate::host::alert::AlertHost;
#[cfg(test)]
use crate::host::alert::runtime::AlertRuntimeRunner;
#[cfg(test)]
use crate::model::alert::{AlertRuntimeOwner, AlertServiceState};

use crate::model::alert::AlertCurrency;

use crate::service::alert::background_service::BackgroundAlertService;
use crate::service::alert::macos_notifications::Notifier;
use crate::service::fx::FxRateService;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::ui::alert::banner::{self, SharedAlertBanner};
use eframe::egui;
use local_charts_market_core::lock::lock;
use registration::AlertRuntimeControl;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use window::{AlertsWindow, AlertsWindowEnv};

/// Price and script alerts at the app level. The alert host and the registration are shared with
/// the windows; the rest is the app thread's own.
pub(super) struct AlertCoordinator {
    host: Arc<Mutex<AlertHost>>,
    worker: Option<worker::PriceWorker>,
    registration: AlertRegistration,
    fx: AlertFxFeed,
    window: AlertsWindow,
    banner: SharedAlertBanner,
    local: local::LocalAlerts,
    script_cursor: Option<(i64, i64)>,
    last_script_poll: i64,
    checked_offer: bool,
}

/// Offer after the first committed rule, including saves from another
/// process. This flag belongs to the local installation, not to a synced
/// alert. A failed write leaves the offer pending.
fn background_offer(
    db: &crate::store::Store,
    state: crate::model::alert::AlertServiceState,
) -> rusqlite::Result<bool> {
    const KEY: &str = "alerts.backgroundOffered";
    if db.setting_strict::<bool>(KEY)?.unwrap_or_default() {
        return Ok(false);
    }
    db.set_setting(KEY, &true)?;
    Ok(state != crate::model::alert::AlertServiceState::Enabled)
}

impl AlertCoordinator {
    /// Registers the background service now if any alert exists (else only asks how it
    /// stands), so the login-item agent can run alerts while the app is closed.
    pub(super) fn new(
        host: AlertHost,
        notifier: Arc<dyn Notifier>,
        fx_rates: Arc<FxRateService>,
        has_script_alerts: bool,
    ) -> Self {
        let runtime_started_at = now_ms();
        let has_price_alerts = !host.snapshot().alerts.is_empty();
        let mut service = BackgroundAlertService::default();
        let service_state = if cfg!(windows) || has_price_alerts || has_script_alerts {
            service.ensure_registered()
        } else {
            service.status()
        };
        let control = AlertRuntimeControl::new(service_state, runtime_started_at);
        Self {
            host: Arc::new(Mutex::new(host)),
            worker: None,
            registration: AlertRegistration::new(notifier, service, control),
            fx: AlertFxFeed::new(fx_rates),
            window: AlertsWindow::default(),
            banner: SharedAlertBanner::default(),
            local: local::LocalAlerts::default(),
            script_cursor: None,
            last_script_poll: i64::MIN / 2,
            checked_offer: !cfg!(windows),
        }
    }

    pub(super) fn host(&self) -> &Arc<Mutex<AlertHost>> {
        &self.host
    }

    pub(super) fn window_is_open(&self) -> bool {
        self.window.is_open()
    }

    pub(super) fn script_editor_is_open(&self) -> bool {
        self.window.script_editor_is_open()
    }

    pub(super) fn registration(&self) -> &AlertRegistration {
        &self.registration
    }

    /// The FX rates as the app thread last took them.
    pub(super) fn fx_rates(&self) -> &HashMap<AlertCurrency, f64> {
        self.fx.rates()
    }

    /// The FX rates for the windows' price-alert sheets.
    pub(super) fn fx_shared(&self) -> &SharedFxRates {
        self.fx.shared()
    }

    pub(super) fn open_window(&self, ctx: &egui::Context) {
        self.window.open(ctx);
    }

    pub(super) fn show_center(
        &self,
        ctx: &egui::Context,
        target: crate::ui::alert::center::Destination,
    ) {
        self.window.open_at(ctx, target);
    }

    pub(super) fn show_save_error(&self, ctx: &egui::Context, error: rusqlite::Error) {
        self.window.set_error(crate::i18n::tr!(
            "Could not save alert. {error}",
            error = error.to_string()
        ));
        self.window.open(ctx);
    }

    /// Opens the Alerts window on the editor of alert `id`, or on the list when it is gone.
    pub(super) fn edit(&self, ctx: &egui::Context, id: crate::model::alert::AlertId) {
        let alert = lock(&self.host)
            .snapshot()
            .alerts
            .iter()
            .find(|alert| alert.id == id)
            .cloned();
        if let Some(alert) = alert {
            self.window.edit(alert);
        }
        self.window.open(ctx);
    }

    /// The banner slot every workspace window paints.
    pub(super) fn banner(&self) -> &SharedAlertBanner {
        &self.banner
    }

    /// The frame handles the editors and script history. Price judgment
    /// continues on the worker even with every viewport minimized.
    pub(super) fn tick(
        &mut self,
        ctx: &egui::Context,
        store: &SharedStore,
        quote_book: &WatchlistQuoteBook,
        quote_coordinator: &WatchlistQuoteCoordinator,
        charts_need_fx: impl FnOnce() -> bool,
    ) {
        if self
            .worker
            .as_ref()
            .is_none_or(worker::PriceWorker::stopped)
        {
            self.worker = worker::PriceWorker::start(worker::Inputs {
                view: self.host.clone(),
                registration: self.registration.clone(),
                ui_store: store.clone(),
                book: quote_book.clone(),
                coordinator: quote_coordinator.clone(),
                banner: self.banner.clone(),
                rates: self.fx.shared().clone(),
                ctx: ctx.clone(),
            });
        }
        if self.fx.poll()
            && let Some(worker) = &self.worker
        {
            worker.refresh_rates();
        }
        if self
            .worker
            .as_ref()
            .is_some_and(worker::PriceWorker::needs_rates)
            || charts_need_fx()
            || self.window.editor_needs_fx_rates()
        {
            self.fx.refresh_if_stale();
        }
        let now = now_ms();
        // The login item can have delivered events while the GUI was away. Only recent
        // deliveries get a banner; older unseen events still contribute to the bell.
        if !(0..500).contains(&now.saturating_sub(self.last_script_poll)) {
            self.last_script_poll = now;
            let db = lock(store);
            if !self.checked_offer
                && (!lock(&self.host).snapshot().alerts.is_empty()
                    || !db.pine_subscriptions_cached().is_empty())
                && let Ok(offer) = background_offer(&db, self.registration.service_state())
            {
                self.checked_offer = true;
                if offer {
                    self.window.open(ctx);
                }
            }
            let (at, rowid) = *self
                .script_cursor
                .get_or_insert_with(|| (db.last_seen_at().unwrap_or(now), i64::MAX));
            if let Ok(rows) = db.pine_since(at, rowid)
                && !rows.is_empty()
            {
                let mut host = lock(&self.host);
                for (id, event) in rows {
                    self.script_cursor = Some((event.timestamp_ms, id));
                    host.receive_script(&db, event.id, event.timestamp_ms);
                    if event.may_notify(now)
                        && now.saturating_sub(event.timestamp_ms) < banner::AUTO_DISMISS_MS
                        && crate::model::alert::notification::banners_enabled(host.settings())
                    {
                        self.banner.show_script(
                            event.id,
                            &event.name,
                            &event.message,
                            event.timestamp_ms,
                        );
                    }
                }
            }
        }
    }
    /// Only the worker can save the current judgment. The GUI holds a read-only mirror.
    pub(super) fn flush(&self, _store: &SharedStore) {
        if self.registration.owns_lease()
            && let Some(worker) = &self.worker
        {
            worker.flush();
        }
    }
}

impl LocalChartsApp {
    pub(super) fn tick_alerts(&mut self, ctx: &egui::Context) {
        let tabs = &self.tabs;
        self.alerts.tick(
            ctx,
            &self.store,
            &self.quote_book,
            &self.quote_coordinator,
            || {
                tabs.slots().iter().any(|tab| {
                    tab.content.lock().is_ok_and(|content| {
                        matches!(&*content, TabContent::Chart(workspace) if workspace.alert_editor_needs_fx_rates())
                    })
                })
            },
        );
        // Price and script events have taken the shared banner first. Other
        // alerts can now queue behind them without losing a simultaneous hit.
        self.tick_local_alerts(ctx);
        // The banner is painted by the tab windows, which have nothing else to wake them: keep
        // them drawing while it is up, so it appears, expires and is dismissed in all of them.
        if !self.alerts.banner().is_empty() {
            self.tabs.repaint_windows(ctx);
        }
    }

    /// Shows the Alerts window while it is open.
    pub(super) fn sync_alerts_viewport(&self, ctx: &egui::Context) {
        let alerts = &self.alerts;
        if !alerts.window.is_open() {
            self.updates
                .desktop
                .note_viewport_focus(window::alerts_viewport_id(), false);
            return;
        }
        window::sync_viewport(
            ctx,
            AlertsWindowEnv {
                window: alerts.window.clone(),
                market: self.focused_pine_target().map(|target| {
                    crate::ui::alert::pine_editor::PineAlertMarket {
                        symbol_key: target.symbol_key,
                        timeframe: target.timeframe.interval().to_owned(),
                        construction: target.construction,
                    }
                }),
                alert_host: Arc::clone(&alerts.host),
                registration: alerts.registration.clone(),
                fx: alerts.fx.shared().clone(),
                store: Arc::clone(&self.store),
                quote_book: self.quote_book.clone(),
                quote_coordinator: self.quote_coordinator.clone(),
                pine_host: Arc::clone(&self.pine_host),
                app_actions: Arc::clone(&self.actions),
                updates: self.updates.clone(),
            },
        );
    }
}
