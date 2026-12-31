//! The Alerts window and its price and Pine alert editors.

use super::fx::SharedFxRates;
use super::registration::AlertRegistration;
use crate::app::AppAction;
use crate::app::window::raise_viewport;
use crate::clock::now_ms;
use crate::host::alert::AlertHost;
use crate::host::pine::subscription::PineSubscriptionHost;
use crate::i18n::tr;
use crate::model::alert::batch::{SelectedRule, SelectionChange};
use crate::model::alert::pine::{PineAlertState, PineAlertSubscription};
use crate::model::alert::{AlertRuntimeCommand, AlertRuntimeCommandPayload, AlertState, PriceUnit};
use crate::model::watchlist::quote::Freshness;
use crate::service::watchlist_quotes::{
    SIDEBAR_LEASE_MS, WatchlistQuoteBook, WatchlistQuoteCoordinator,
};
use crate::store::SharedStore;
use crate::ui::alert::center::{
    self, AlertCenterAction, AlertCenterInput, AlertCenterState, QuoteSummary,
};
use crate::ui::alert::editor::{self, PriceAlertEditorOutcome, PriceAlertEditorState};
use crate::ui::alert::pine_editor::{
    self, PineAlertEditorOutcome, PineAlertEditorState, PineAlertMarket,
};
use crate::ui::alert::script_list::ScriptAlertRow;
use eframe::egui;
use local_charts_market_core::{DataSource, lock::lock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The Alerts window's viewport.
pub(in crate::app) fn alerts_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("degenview-alerts")
}

/// The script alert editor's window.
pub(in crate::app) fn script_editor_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("degenview-script-alert-editor")
}

/// What the Alerts window keeps across frames.
#[derive(Default)]
struct AlertsWindowState {
    /// Where the editor's window opened: centred on the Alerts window, and kept from then on so
    /// it does not follow it around.
    editor_position: Option<egui::Pos2>,
    /// Whether the Alerts window had the focus the frame before.
    was_focused: bool,
    /// The centre's tab, search and dialogs.
    center: AlertCenterState,
    /// The price-alert editor its Edit opened.
    editor: Option<PriceAlertEditorState>,
    /// Opening or drawing the editor renews its FX demand for one quote lease.
    editor_seen_ms: i64,
    script_editor: Option<ScriptEditor>,
    action_error: Option<String>,
}

struct ScriptEditor {
    state: PineAlertEditorState,
    resume_on_save: bool,
    /// Compare the old definition before replacing a legacy row. New alerts have no original.
    original: Option<PineAlertSubscription>,
}

/// Whether the Alerts window is open, and what it keeps across frames. Cheap to clone; its
/// viewport callback holds one. The app thread and the callback both run on the main thread, one
/// after the other, so the state's one lock is never contended.
#[derive(Clone, Default)]
pub(super) struct AlertsWindow {
    open: Arc<AtomicBool>,
    state: Arc<Mutex<AlertsWindowState>>,
}

impl AlertsWindow {
    /// Opens the window, or raises it when it is already open.
    pub(super) fn open(&self, ctx: &egui::Context) {
        if self.open.swap(true, Ordering::AcqRel) {
            raise_viewport(ctx, alerts_viewport_id());
        }
    }

    pub(super) fn open_at(&self, ctx: &egui::Context, target: center::Destination) {
        let mut state = lock(&self.state);
        // A second window must never replace an unfinished draft.
        if state.editor.is_none() && state.script_editor.is_none() {
            state.center.navigate(target);
        }
        drop(state);
        self.open(ctx);
    }

    pub(super) fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    pub(super) fn script_editor_is_open(&self) -> bool {
        self.is_open()
            && self
                .state
                .lock()
                .is_ok_and(|state| state.script_editor.is_some())
    }

    fn close(&self, quotes: &WatchlistQuoteCoordinator) {
        self.open.store(false, Ordering::Release);
        let mut state = lock(&self.state);
        state.editor = None;
        state.script_editor = None;
        state.editor_position = None;
        state.center.cancel_navigation();
        drop(state);
        quotes.release(editor::ALERTS_WINDOW_QUOTE_OWNER);
    }

    /// The editor open in the window prices its alert in a currency other than the dollar.
    pub(super) fn editor_needs_fx_rates(&self) -> bool {
        self.is_open()
            && self.state.lock().is_ok_and(|state| {
                (0..=SIDEBAR_LEASE_MS).contains(&now_ms().saturating_sub(state.editor_seen_ms))
                    && state
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.draft.needs_fx_rates())
            })
    }

    /// Puts the price-alert editor on `alert`.
    pub(super) fn edit(&self, alert: crate::model::alert::PriceAlert) {
        let mut state = lock(&self.state);
        state.editor_seen_ms = now_ms();
        state.editor = Some(PriceAlertEditorState::new(alert.asset.clone(), Some(alert)));
    }

    pub(super) fn set_error(&self, error: String) {
        lock(&self.state).action_error = Some(error);
    }
}

/// What the Alerts window's callback reads and changes; cloned into it each frame.
#[derive(Clone)]
pub(super) struct AlertsWindowEnv {
    pub(super) window: AlertsWindow,
    pub(super) alert_host: Arc<Mutex<AlertHost>>,
    pub(super) registration: AlertRegistration,
    pub(super) fx: SharedFxRates,
    pub(super) store: SharedStore,
    pub(super) quote_book: WatchlistQuoteBook,
    pub(super) quote_coordinator: WatchlistQuoteCoordinator,
    pub(super) pine_host: Arc<Mutex<PineSubscriptionHost>>,
    pub(super) app_actions: Arc<Mutex<Vec<AppAction>>>,
    pub(super) updates: crate::host::update::UpdateHost,
    pub(super) market: Option<PineAlertMarket>,
}

/// Shows the Alerts window (the caller checked it is open).
pub(super) fn sync_viewport(ctx: &egui::Context, env: AlertsWindowEnv) {
    let builder = crate::ui::window::chrome::branded(
        egui::ViewportBuilder::default()
            .with_title(tr!("Alerts"))
            .with_inner_size([880.0, 600.0])
            .with_min_inner_size([760.0, 480.0]),
    );
    let editor = script_editor_window(ctx, &env.window);
    let for_editor = env.clone();
    let desktop = env.updates.desktop.clone();
    ctx.show_viewport_deferred(alerts_viewport_id(), builder, move |ui, _class| {
        show(ui, &env);
    });
    // The script alert editor is a window of its own over the Alerts window: its two columns
    // need more room than a small Alerts window has.
    if let Some(builder) = editor {
        ctx.show_viewport_deferred(script_editor_viewport_id(), builder, move |ui, _class| {
            show_script_editor_window(ui, &for_editor);
        });
    } else {
        desktop.note_viewport_focus(script_editor_viewport_id(), false);
    }
}

/// The builder of the editor's window while an editor is open, centred over the Alerts window
/// the first time.
fn script_editor_window(
    ctx: &egui::Context,
    window: &AlertsWindow,
) -> Option<egui::ViewportBuilder> {
    let mut state = lock(&window.state);
    let Some(editor) = &state.script_editor else {
        state.editor_position = None;
        return None;
    };
    let [width, height] = pine_editor::window_size(&editor.state);
    let title = pine_editor::window_title(&editor.state);
    if state.editor_position.is_none() {
        state.editor_position = ctx
            .input_for(alerts_viewport_id(), |input| input.viewport().outer_rect)
            .map(|alerts| alerts.center() - egui::vec2(width, height) / 2.0);
    }
    let mut builder = crate::ui::window::chrome::branded(
        egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([width, height])
            .with_min_inner_size(pine_editor::MIN_WINDOW),
    );
    if let Some(position) = state.editor_position {
        builder = builder.with_position(position);
    }
    Some(builder)
}

/// One frame of the script alert editor's window.
fn show_script_editor_window(ui: &mut egui::Ui, env: &AlertsWindowEnv) {
    let mut window = lock(&env.window.state);
    if ui.input(|input| input.viewport().close_requested()) {
        window.script_editor = None;
        env.updates
            .desktop
            .note_viewport_focus(ui.ctx().viewport_id(), false);
    } else {
        let focused = ui.input(|input| {
            input.viewport().focused == Some(true) && input.viewport().minimized != Some(true)
        });
        env.updates
            .desktop
            .note_viewport_focus(ui.ctx().viewport_id(), focused);
        show_script_editor(ui, &mut window, env);
    }
    if window.script_editor.is_none() {
        env.updates
            .desktop
            .note_viewport_focus(ui.ctx().viewport_id(), false);
        // The app stops asking for this window on its next frame.
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// One frame of the Alerts window.
///
/// Only the UI thread takes the window state. Release the store before invoking an editor, which
/// can read the store while it draws the symbol picker.
fn show(ui: &mut egui::Ui, env: &AlertsWindowEnv) {
    if ui.input(|input| input.viewport().close_requested()) {
        env.window.close(&env.quote_coordinator);
        if let Ok(store) = env.store.lock()
            && let Ok(mut host) = env.alert_host.lock()
        {
            host.set_alerts_window_active(false, &store, now_ms());
        }
        env.updates
            .desktop
            .note_viewport_focus(ui.ctx().viewport_id(), false);
        return;
    }
    let visible = ui.is_visible() && ui.input(|input| input.viewport().minimized != Some(true));
    let store = lock(&env.store);
    let focused = ui.input(|input| {
        input.viewport().focused == Some(true) && input.viewport().minimized != Some(true)
    });
    env.updates
        .desktop
        .note_viewport_focus(ui.ctx().viewport_id(), focused);
    if let Ok(mut host) = env.alert_host.lock() {
        host.set_alerts_window_active(focused, &store, now_ms());
    }
    if !visible {
        return;
    }
    // Only the root is woken by the workers. Read health and delivery changes
    // here and keep an open editor's quote lease alive between quiet ticks.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
    let mut window = lock(&env.window.state);
    let window = &mut *window;
    // With the editor open this window waits for it, as it did when the editor was a sheet over
    // it: coming back to this window brings the editor to the front again.
    let editor_open = window.script_editor.is_some();
    let focused = ui.input(|input| input.viewport().focused.unwrap_or(false));
    if editor_open && focused && !window.was_focused {
        raise_viewport(ui.ctx(), script_editor_viewport_id());
    }
    window.was_focused = focused;
    let script_alerts: Vec<ScriptAlertRow> = {
        let pine = lock(&env.pine_host);
        store
            .pine_subscriptions_cached()
            .iter()
            .map(|subscription| {
                ScriptAlertRow::from_subscription(
                    subscription,
                    pine.data_status(subscription.id).as_ref(),
                    pine.failure(subscription.id).as_ref(),
                )
            })
            .collect()
    };
    let script_history = store.pine_alert_history_cached();
    let muted = store.muted_alerts_cached();
    let sync_enabled = store.sync_enabled();
    let actions = if let Ok(host) = env.alert_host.lock() {
        let snapshot = host.snapshot();
        let input = AlertCenterInput {
            load_error: host.load_error(),
            action_error: window.action_error.as_deref(),
            script_history: &script_history,
            alerts: &snapshot.alerts,
            history: &snapshot.history,
            health: &snapshot.health,
            service_state: env.registration.service_state(),
            quote: &|key| {
                let quote = env.quote_book.get_by_key(key)?;
                Some(QuoteSummary {
                    price: quote.last?,
                    unit: PriceUnit::Quote,
                    fresh: quote.freshness == Freshness::Live,
                })
            },
            webhook_summary: &|event_id| store.webhook_delivery_summary(event_id),
            script_alerts: &script_alerts,
            muted: &muted,
            sync_enabled,
            now_ms: now_ms(),
            utc_offset_secs: crate::service::system::timezone::local_utc_offset_secs(now_ms()),
        };
        ui.add_enabled_ui(!editor_open, |ui| {
            center::show(ui, &mut window.center, &input)
        })
        .inner
    } else {
        Vec::new()
    };
    drop(store);
    for action in actions {
        match action {
            AlertCenterAction::Test => {
                let command = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::Test, now_ms());
                if let Err(error) = lock(&env.store).enqueue_alert_command(&command) {
                    window.action_error = Some(error.to_string());
                } else {
                    window.center.tab = center::AlertTab::History;
                    window.center.search.clear();
                }
            }
            #[cfg(windows)]
            AlertCenterAction::KeepRunning(value) => {
                if !env.registration.set_enabled(value, now_ms()) {
                    window.action_error = Some(
                        tr!("Windows could not change the background alert setting.").to_owned(),
                    );
                }
            }
            AlertCenterAction::Selected(change, targets) => {
                let store = lock(&env.store);
                let now = now_ms();
                match store.apply_alert_selection(change, &targets, now) {
                    Ok(())
                        if change == SelectionChange::Resume
                            && targets
                                .iter()
                                .any(|t| matches!(t, SelectedRule::Script { .. })) =>
                    {
                        env.registration.enable_monitoring(&store, now);
                    }
                    Ok(()) => {}
                    Err(rusqlite::Error::QueryReturnedNoRows) => {
                        window.action_error = Some(pine_conflict())
                    }
                    Err(error) => window.action_error = Some(error.to_string()),
                }
            }
            AlertCenterAction::ClearHistory => {
                let store = lock(&env.store);
                let result: rusqlite::Result<()> = store.in_transaction(|| {
                    store.clear_pine_alert_history()?;
                    store.enqueue_alert_command(&AlertRuntimeCommand::new(
                        AlertRuntimeCommandPayload::ClearHistory,
                        now_ms(),
                    ))
                });
                if let Err(error) = result {
                    window.action_error = Some(error.to_string());
                }
            }
            AlertCenterAction::SetEvaluateHere(id, watch) => {
                let store = lock(&env.store);
                let key = id.to_string();
                let origin = store
                    .alert_local(&key)
                    .ok()
                    .flatten()
                    .map_or_else(|| "local".to_owned(), |(_, origin)| origin);
                if let Err(error) = store.set_alert_local(&key, watch, &origin) {
                    window.action_error = Some(error.to_string());
                }
            }
            AlertCenterAction::Toggle(id) => {
                let store = lock(&env.store);
                if let Ok(host) = env.alert_host.lock() {
                    let state = host
                        .snapshot()
                        .alerts
                        .iter()
                        .find(|alert| alert.id == id)
                        .map(|alert| match alert.state {
                            AlertState::Active => AlertState::Paused,
                            _ => AlertState::Active,
                        });
                    if let Some(state) = state {
                        if let Err(error) = store.enqueue_alert_command(&AlertRuntimeCommand::new(
                            AlertRuntimeCommandPayload::SetState {
                                id,
                                state,
                                baseline: None,
                            },
                            now_ms(),
                        )) {
                            window.action_error = Some(error.to_string());
                        }
                    }
                }
            }
            AlertCenterAction::CreateScript => {
                window.script_editor = Some(ScriptEditor {
                    state: PineAlertEditorState::from_library(
                        env.store.clone(),
                        env.market.clone(),
                    ),
                    original: None,
                    resume_on_save: false,
                });
            }
            AlertCenterAction::EditScript(id)
            | AlertCenterAction::DuplicateScript(id)
            | AlertCenterAction::UpdateScript(id)
            | AlertCenterAction::ToggleScript(id, _)
            | AlertCenterAction::OpenScriptChart(id) => {
                if let Err(error) = apply_script_action(action, id, window, env) {
                    window.action_error = Some(error);
                }
            }
            AlertCenterAction::DismissError => window.action_error = None,
            // The Windows note names Windows Settings; DegenView's own page has no way there.
            AlertCenterAction::OpenNotificationSettings if cfg!(windows) => {
                crate::platform::open_notification_settings();
            }
            // On macOS the Notifications page shows the permission and leads to System Settings.
            AlertCenterAction::OpenNotificationSettings => {
                if let Ok(mut pending) = env.app_actions.lock() {
                    pending.push(AppAction::OpenSettings);
                }
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            AlertCenterAction::Edit(id) => {
                if let Ok(host) = env.alert_host.lock()
                    && let Some(alert) = host.snapshot().alerts.iter().find(|alert| alert.id == id)
                {
                    let editor =
                        PriceAlertEditorState::new(alert.asset.clone(), Some(alert.clone()));
                    window.editor = Some(editor);
                }
            }
            AlertCenterAction::Duplicate(id) => {
                // A copy of the rule, saved at once as a new, active alert.
                let original = env.alert_host.lock().ok().and_then(|host| {
                    host.snapshot()
                        .alerts
                        .iter()
                        .find(|alert| alert.id == id)
                        .cloned()
                });
                if let Some(original) = original {
                    let now = now_ms();
                    let copy = original.duplicate(now);
                    // A paused market can leave an old quote in the book. Start
                    // the duplicate from its first confirmed price.
                    if let Err(error) =
                        env.registration
                            .commit(&lock(&env.store), Box::new(copy), None, now)
                    {
                        window.action_error = Some(error.to_string());
                    }
                }
            }
        }
    }
    // Price-alert editor window.
    let mut failure = None;
    let slot = &mut window.editor;
    let mut finished = false;
    if let Some(state) = slot.as_mut() {
        window.editor_seen_ms = now_ms();
        let rates = env.fx.with(Clone::clone).unwrap_or_default();
        env.quote_coordinator.set_sidebar_demand(
            editor::ALERTS_WINDOW_QUOTE_OWNER,
            vec![state.draft.asset().instrument.clone()],
            true,
        );
        state.feed_from_book(&env.quote_book, &rates);
        let endpoints = lock(&env.store).webhook_endpoints_cached();
        let now = now_ms();
        match editor::show(ui.ctx(), state, &endpoints, &env.store, now) {
            Some(PriceAlertEditorOutcome::Save(alert)) => {
                let baseline = state.draft.current_price();
                match env
                    .registration
                    .commit(&lock(&env.store), alert, baseline, now)
                {
                    Ok(()) => finished = true,
                    Err(error) => {
                        failure = Some(tr!(
                            "Could not save alert. {error}",
                            error = error.to_string()
                        ))
                    }
                }
            }
            Some(PriceAlertEditorOutcome::Delete(original)) => {
                match lock(&env.store).enqueue_alert_delete(original, now) {
                    Ok(()) => finished = true,
                    Err(error) => failure = Some(error.to_string()),
                }
            }
            Some(PriceAlertEditorOutcome::Cancel) => finished = true,
            Some(PriceAlertEditorOutcome::OpenWebhookSettings) => {
                open_alert_settings(ui.ctx(), env, None);
            }
            Some(PriceAlertEditorOutcome::OpenMarketSettings(source)) => {
                open_alert_settings(ui.ctx(), env, Some(source));
            }
            None => {}
        }
    }
    if finished {
        *slot = None;
        env.quote_coordinator
            .release(editor::ALERTS_WINDOW_QUOTE_OWNER);
    }
    if let Some(message) = failure {
        window.action_error = Some(message);
    }
}

fn apply_script_action(
    action: AlertCenterAction,
    id: u64,
    window: &mut AlertsWindowState,
    env: &AlertsWindowEnv,
) -> Result<(), String> {
    let mut alert = lock(&env.store)
        .pine_alert(id)
        .map_err(|error| error.to_string())?
        .ok_or_else(pine_conflict)?;
    let revision = alert.snapshot.as_ref().map(|snapshot| snapshot.revision);
    match action {
        AlertCenterAction::OpenScriptChart(_) => {
            lock(&env.app_actions).push(AppAction::OpenPineAlertChart {
                symbol_key: alert.symbol_key,
                timeframe: alert.timeframe,
            });
        }
        AlertCenterAction::DuplicateScript(_) => {
            window.script_editor = Some(ScriptEditor {
                state: PineAlertEditorState::for_duplicate(env.store.clone(), &alert),
                original: None,
                resume_on_save: false,
            });
        }
        AlertCenterAction::ToggleScript(_, expected) if expected != revision => {
            return Err(pine_conflict());
        }
        AlertCenterAction::ToggleScript(_, Some(revision)) => {
            let now = now_ms();
            if !alert.is_active()
                && alert
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.expires_at_ms)
                    .is_some_and(|expires_at| expires_at <= now)
            {
                window.script_editor = Some(ScriptEditor {
                    state: PineAlertEditorState::for_edit(env.store.clone(), &alert),
                    original: Some(alert),
                    resume_on_save: true,
                });
            } else {
                alert.state = if alert.is_active() {
                    PineAlertState::Paused
                } else {
                    PineAlertState::Active
                };
                let store = lock(&env.store);
                pine_write(store.update_pine_alert(&alert, revision))?;
                if alert.is_active() {
                    env.registration.enable_monitoring(&store, now);
                }
            }
        }
        AlertCenterAction::EditScript(_)
        | AlertCenterAction::ToggleScript(_, None)
        | AlertCenterAction::UpdateScript(_) => {
            let mut state = PineAlertEditorState::for_edit(env.store.clone(), &alert);
            if matches!(action, AlertCenterAction::UpdateScript(_)) {
                state.use_latest_script();
            }
            window.script_editor = Some(ScriptEditor {
                state,
                original: Some(alert),
                resume_on_save: false,
            });
        }
        _ => unreachable!("only script actions reach this handler"),
    }
    Ok(())
}

fn show_script_editor(ui: &mut egui::Ui, window: &mut AlertsWindowState, env: &AlertsWindowEnv) {
    let Some(editor) = window.script_editor.as_mut() else {
        return;
    };
    let endpoints = lock(&env.store).webhook_endpoints_cached();
    match pine_editor::show_window(ui, &mut editor.state, &endpoints) {
        Some(PineAlertEditorOutcome::Save(mut alert)) => {
            let now = now_ms();
            if editor.resume_on_save {
                if alert
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.expires_at_ms)
                    .is_some_and(|expires_at| expires_at <= now)
                {
                    editor.state.set_save_error(
                        tr!("Choose a new expiration before resuming the alert.").to_owned(),
                    );
                    return;
                }
                alert.state = PineAlertState::Active;
            }
            let store = lock(&env.store);
            let result = match &editor.original {
                Some(original) => match &original.snapshot {
                    Some(snapshot) => {
                        pine_write(store.update_pine_alert(&alert, snapshot.revision))
                    }
                    None => {
                        if matches!(
                            alert.state,
                            PineAlertState::ScriptChanged | PineAlertState::ScriptDeleted
                        ) {
                            alert.state = PineAlertState::Paused;
                        }
                        pine_write(store.review_pine_alert(original, &alert))
                    }
                },
                None => store
                    .insert_pine_alert(&alert)
                    .map_err(|error| error.to_string()),
            };
            match result {
                Ok(()) => {
                    if alert.is_active()
                        && editor.original.as_ref().is_none_or(|original| {
                            original.snapshot.is_none() || !original.is_active()
                        })
                    {
                        env.registration.enable_monitoring(&store, now);
                    }
                    window.script_editor = None;
                    window.action_error = None;
                }
                Err(error) => editor.state.set_save_error(error),
            }
        }
        Some(PineAlertEditorOutcome::Cancel) => window.script_editor = None,
        Some(PineAlertEditorOutcome::OpenWebhookSettings) => {
            open_alert_settings(ui.ctx(), env, None);
        }
        Some(PineAlertEditorOutcome::OpenMarketSettings(source)) => {
            open_alert_settings(ui.ctx(), env, Some(source));
        }
        None => {}
    }
}

fn open_alert_settings(ctx: &egui::Context, env: &AlertsWindowEnv, source: Option<DataSource>) {
    let action = match source {
        None => AppAction::OpenWebhookSettings,
        Some(DataSource::Alpaca) => AppAction::OpenAlpacaSettings,
        Some(source @ (DataSource::Schwab | DataSource::Massive | DataSource::Ibkr)) => {
            AppAction::OpenStockSettings(source)
        }
        Some(DataSource::Oanda) => AppAction::OpenOandaSettings,
        Some(DataSource::Tiingo) => AppAction::OpenTiingoSettings,
        Some(DataSource::Bitpanda) => AppAction::OpenBitpandaSettings,
        Some(DataSource::TwelveData) => AppAction::OpenTwelveDataSettings,
        Some(_) => AppAction::OpenSettings,
    };
    if let Ok(mut pending) = env.app_actions.lock() {
        pending.push(action);
    }
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

fn pine_write(result: rusqlite::Result<bool>) -> Result<(), String> {
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err(pine_conflict()),
        Err(error) => Err(error.to_string()),
    }
}

fn pine_conflict() -> String {
    tr!("This alert changed or was removed. Reopen it and try again.").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertAsset, AlertCondition, AlertCurrency, PriceAlert};
    use local_charts_market_core::InstrumentId;

    use crate::app::alert::{AlertFxFeed, AlertRuntimeControl, AlertServiceState};
    use crate::service::alert::macos_notifications::NullNotifier;
    use crate::service::fx::FxRateService;
    use crate::service::watchlist_quotes::SIDEBAR_LEASE_MS;
    use crate::ui::render_tests::Screen;
    use std::time::Duration;

    fn idle_window(screen: &Screen) -> AlertsWindowEnv {
        let store = crate::store::Store::open_in_memory().unwrap();
        let book = WatchlistQuoteBook::default();
        let env = AlertsWindowEnv {
            window: AlertsWindow::default(),
            alert_host: Arc::new(Mutex::new(AlertHost::load(&store, now_ms()))),
            pine_host: Arc::new(Mutex::new(PineSubscriptionHost::load(&store))),
            registration: AlertRegistration::new(
                Arc::new(NullNotifier),
                Default::default(),
                AlertRuntimeControl::new(AlertServiceState::Disabled, now_ms()),
            ),
            fx: AlertFxFeed::new(Arc::new(FxRateService::offline()))
                .shared()
                .clone(),
            store: Arc::new(Mutex::new(store)),
            quote_coordinator: WatchlistQuoteCoordinator::offline(book.clone()),
            quote_book: book,
            updates: Default::default(),
            app_actions: Default::default(),
            market: None,
        };
        env.window.open(&screen.ctx);
        env
    }

    fn edit_in_euros(env: &AlertsWindowEnv) {
        let id = InstrumentId::new(DataSource::CoinMarketCap, "SIM0");
        let mut alert = PriceAlert::new(
            AlertAsset::new(id, "SIM0", "Sample"),
            AlertCondition::Crosses { target: 10. },
            now_ms(),
        );
        alert.unit = PriceUnit::Converted(AlertCurrency::Eur);
        env.window.edit(alert);
    }

    fn next_repaint(screen: &mut Screen, env: &AlertsWindowEnv) -> Duration {
        let viewport = alerts_viewport_id();
        let mut frame = || {
            let output = screen.run_in(viewport, Vec::new(), |ui| {
                show(ui, env);
                // A caret can schedule repaints that disappear once the field loses focus.
                ui.memory_mut(|memory| {
                    if let Some(field) = memory.focused() {
                        memory.surrender_focus(field);
                    }
                });
            });
            output.viewport_output[&viewport].repaint_delay
        };
        for _ in 0..6 {
            frame();
        }
        frame()
    }

    #[test]
    fn quiet_window_alert_editor_renews_without_a_caret_or_price_tick() {
        let mut screen = Screen::new(egui::vec2(880., 640.));
        let env = idle_window(&screen);
        edit_in_euros(&env);
        let delay = next_repaint(&mut screen, &env);
        assert!(env.quote_coordinator.has_subscriptions());
        assert!(
            delay < Duration::from_millis(SIDEBAR_LEASE_MS as u64),
            "the editor loses its quote before its next frame ({delay:?})"
        );
    }

    #[test]
    fn quiet_window_hidden_alert_editor_releases_fx_then_resumes() {
        let clock = crate::clock::stopped::Stopped::new(now_ms());
        let mut screen = Screen::new(egui::vec2(880., 640.));
        let env = idle_window(&screen);
        edit_in_euros(&env);
        next_repaint(&mut screen, &env);
        assert!(env.window.editor_needs_fx_rates());
        // A minimized viewport stops drawing. The root keeps ticking.
        env.quote_coordinator.expire_hidden_views();
        clock.set(now_ms() + SIDEBAR_LEASE_MS + 1);
        assert!(env.window.is_open());
        assert!(!env.quote_coordinator.has_subscriptions());
        assert!(!env.window.editor_needs_fx_rates());
        next_repaint(&mut screen, &env);
        assert!(env.window.editor_needs_fx_rates());
        assert!(env.quote_coordinator.has_subscriptions());
    }

    #[test]
    fn closing_alerts_releases_the_editor_and_its_currency_feed() {
        let window = AlertsWindow::default();
        let ctx = egui::Context::default();
        let quotes = WatchlistQuoteCoordinator::offline(WatchlistQuoteBook::default());
        let id = InstrumentId::new(DataSource::Binance, "BTCUSDT");
        let mut alert = PriceAlert::new(
            AlertAsset::new(id.clone(), "BTC", "Bitcoin"),
            AlertCondition::Crosses { target: 10. },
            1,
        );
        alert.unit = PriceUnit::Converted(AlertCurrency::Eur);
        window.open(&ctx);
        window.edit(alert);
        quotes.set_sidebar_demand(editor::ALERTS_WINDOW_QUOTE_OWNER, vec![id], true);
        assert!(window.editor_needs_fx_rates());
        window.close(&quotes);
        assert!(!window.editor_needs_fx_rates());
        assert!(!quotes.has_subscriptions());
        window.open(&ctx);
        assert!(lock(&window.state).editor.is_none());
    }

    #[test]
    fn alert_settings_triggers_queue_app_actions_for_the_focused_tab_window() {
        let screen = Screen::new(egui::vec2(880., 640.));
        let env = idle_window(&screen);
        open_alert_settings(&screen.ctx, &env, None);
        open_alert_settings(&screen.ctx, &env, Some(DataSource::Alpaca));
        open_alert_settings(&screen.ctx, &env, Some(DataSource::Schwab));
        open_alert_settings(&screen.ctx, &env, Some(DataSource::Binance));
        let queued = lock(&env.app_actions).clone();
        assert_eq!(
            queued,
            vec![
                AppAction::OpenWebhookSettings,
                AppAction::OpenAlpacaSettings,
                AppAction::OpenStockSettings(DataSource::Schwab),
                AppAction::OpenSettings,
            ]
        );
    }
}
