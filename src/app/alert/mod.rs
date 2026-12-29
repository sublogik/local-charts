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

pub(super) use fx::SharedFxRates;

use super::LocalChartsApp;
use super::now_ms;
use super::tabs::TabContent;
use crate::host::alert::AlertHost;
use crate::host::alert::activity::AlertActivity;
use crate::host::alert::runtime::{AlertRuntimeRunner, GuiRuntimeDecision};

use crate::model::alert::{AlertCurrency, AlertRuntimeOwner, AlertServiceState, AlertState};

use crate::service::alert::background_service::BackgroundAlertService;
use crate::service::alert::macos_notifications::Notifier;
use crate::service::fx::FxRateService;
use crate::service::sound::SystemSounder;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::ui::alert::banner::{self, MarketContext, SharedAlertBanner};
use eframe::egui;
use fx::AlertFxFeed;
use local_charts_market_core::lock::lock;
use registration::{AlertRegistration, AlertRuntimeControl};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use window::{AlertsWindow, AlertsWindowEnv};

/// Price and script alerts at the app level. The alert host and the registration are shared with
/// the windows; the rest is the app thread's own.
pub(super) struct AlertCoordinator {
    host: Arc<Mutex<AlertHost>>,
    runner: AlertRuntimeRunner,
    registration: AlertRegistration,
    fx: AlertFxFeed,
    window: AlertsWindow,
    banner: SharedAlertBanner,
    local: local::LocalAlerts,
    trails: trail::PriceTrails,
    script_cursor: Option<(i64, i64)>,
    last_script_poll: i64,
    /// Keeps the system from napping this app while it has price alerts to judge.
    activity: AlertActivity,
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
        let service_state = if has_price_alerts || has_script_alerts {
            service.ensure_registered()
        } else {
            service.status()
        };
        let control = AlertRuntimeControl::new(service_state, runtime_started_at);
        Self {
            host: Arc::new(Mutex::new(host)),
            runner: AlertRuntimeRunner::new(AlertRuntimeOwner::App),
            registration: AlertRegistration::new(notifier, service, control),
            fx: AlertFxFeed::new(fx_rates),
            window: AlertsWindow::default(),
            banner: SharedAlertBanner::default(),
            local: local::LocalAlerts::default(),
            trails: trail::PriceTrails::default(),
            script_cursor: None,
            last_script_poll: i64::MIN / 2,
            activity: AlertActivity::default(),
        }
    }

    pub(super) fn host(&self) -> &Arc<Mutex<AlertHost>> {
        &self.host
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

    /// An active alert is converted from its market's quote.
    fn alerts_need_fx_rates(&self) -> bool {
        self.host.lock().is_ok_and(|host| {
            host.snapshot()
                .alerts
                .iter()
                .any(|alert| alert.state == AlertState::Active && alert.unit.needs_rates())
        })
    }

    /// One turn of the alerts: new FX rates, a fetch when an alert or a sheet (`charts_need_fx`
    /// for the chart windows') needs them, then the runtime when this window runs it, or a reload
    /// of what the agent did. What fired shows in the banner.
    pub(super) fn tick(
        &mut self,
        store: &SharedStore,
        quote_book: &WatchlistQuoteBook,
        quote_coordinator: &WatchlistQuoteCoordinator,
        charts_need_fx: impl FnOnce() -> bool,
    ) {
        if self.fx.poll() {
            self.runner.invalidate_quotes();
        }
        if self.alerts_need_fx_rates() || charts_need_fx() || self.window.editor_needs_fx_rates() {
            self.fx.refresh_if_stale();
        }
        let now = now_ms();
        let health = self
            .host
            .lock()
            .map(|host| host.health().clone())
            .unwrap_or_default();
        let turn = self.registration.decide(&health, now);

        let events = if turn.decision == GuiRuntimeDecision::Foreground && turn.owns_lease {
            let mut host = lock(&self.host);
            let mut events = if turn.took_lease {
                host.reload_from_store(&lock(store), now)
            } else {
                Vec::new()
            };
            let runtime_state = if turn.service_state == AlertServiceState::Enabled {
                AlertServiceState::Disabled
            } else {
                turn.service_state
            };
            events.extend(self.runner.tick(
                &mut host,
                store,
                quote_book,
                quote_coordinator,
                self.registration.notifier().as_ref(),
                &SystemSounder,
                self.fx.rates(),
                runtime_state,
                now,
            ));
            self.activity.sync(host.active_instruments().len());
            events
        } else {
            // The agent judges them, and holds an activity of its own.
            self.activity.sync(0);
            self.runner.suspend_quotes(quote_coordinator);
            let store = lock(store);
            let mut host = lock(&self.host);
            if let Some(lease) = turn.released {
                host.save_if_dirty(&store);
                drop(lease);
            }
            host.reload_from_store(&store, now)
        };
        // The login item can have delivered events while the GUI was away. Only recent
        // deliveries get a banner; older unseen events still contribute to the bell.
        if now.saturating_sub(self.last_script_poll) >= 500 {
            self.last_script_poll = now;
            let db = lock(store);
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
        if !events.is_empty()
            && let Ok(host) = self.host.lock()
        {
            for event in &events {
                let key = event.asset.key();
                let market = MarketContext {
                    change_percent: quote_book
                        .get_by_key(&key)
                        .and_then(|quote| quote.shown().change_percent),
                    trail: self.trails.of(&key, event.observed_value),
                };
                self.banner.show_price(event, market, host.settings(), now);
            }
        }
        // After the cards: an alert that fires once is no longer watched from here on.
        if self.trails.is_due(now)
            && let Ok(host) = self.host.lock()
        {
            let watched = host
                .snapshot()
                .alerts
                .iter()
                .filter(|alert| alert.state == AlertState::Active)
                .map(|alert| alert.asset.key());
            self.trails.record(now, watched, |key| {
                quote_book.get_by_key(key).and_then(|quote| quote.last)
            });
        }
    }

    /// Saves what the runtime of this window has not saved yet, before the app goes.
    pub(super) fn flush(&self, store: &SharedStore) {
        if self.registration.owns_lease() {
            let store = lock(store);
            lock(&self.host).save_if_dirty(&store);
        }
    }
}

impl LocalChartsApp {
    pub(super) fn tick_alerts(&mut self, ctx: &egui::Context) {
        let tabs = &self.tabs;
        self.alerts.tick(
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
                settings_host: Arc::clone(&self.settings_host),
                pine_host: Arc::clone(&self.pine_host),
                app_actions: Arc::clone(&self.actions),
            },
        );
    }
}
