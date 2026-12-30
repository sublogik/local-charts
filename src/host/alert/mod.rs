//! Shared alert runtime host: loads the persisted snapshot, drains the GUI -> runtime command
//! queue, and exposes the evaluated snapshot. The exclusive runtime owner may be either the GUI
//! fallback or the embedded login-item agent.

pub mod activity;
mod history;
mod pine_delivery;
pub(crate) mod pine_worker;
pub mod rates;
pub mod runtime;
#[cfg(test)]
mod save_tests;

use crate::model::alert::engine::AlertEngine;
use crate::model::alert::feed::UnseenAlerts;
use crate::model::alert::message::render_for_event;
use crate::model::alert::notification::{
    begin_attempt, delivered, failed, notifications_enabled, pending_deliveries,
    price_alert_content, suppressed,
};
use crate::model::alert::{
    AlertNotificationSettings, AlertPersistenceSnapshot, AlertRuntimeHealth, AlertRuntimeOwner,
    AlertTriggerEvent, FxRates, MarketQuote,
};
use crate::model::watchlist::quote::{Freshness, maximum_price_age_secs};
use crate::model::webhook::WebhookDeliverySource;
use crate::model::webhook::policy::price_event_is_sendable;
use crate::service::alert::macos_notifications::Notifier;
use crate::service::keychain::webhook_secrets::KeychainWebhookSecretStore;
use crate::service::sound::Sounder;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::service::webhook::delivery::{self, Mode, UreqTransport};
use crate::store::alert::AlertChanges;
use crate::store::{SharedStore, Store};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

/// Plays the sound each trigger carries (`AlertTriggerEvent::sound`, decided when it fired), so
/// an alert sounds the same whether this app or the login-item agent evaluates it. A trigger with
/// no sound, which includes every one fired while the master sound switch was off, plays nothing.
pub fn play_alert_sounds(events: &[AlertTriggerEvent], sounder: &dyn Sounder, now_ms: i64) {
    for choice in events
        .iter()
        .filter(|event| event.may_notify(now_ms))
        .filter_map(|event| event.sound)
    {
        sounder.play_alert(choice);
    }
}

#[derive(Default)]
struct ViewChanges {
    full: bool,
    health: bool,
    rules: BTreeSet<usize>,
    records: BTreeSet<usize>,
}

/// Maximum age of a deferred, same-side price.
const DRIFT_SAVE_MS: i64 = 30_000;

pub struct AlertHost {
    changes: Option<ViewChanges>,
    chart_rules: std::sync::OnceLock<Arc<[crate::model::alert::PriceAlert]>>,
    engine: AlertEngine,
    unseen: UnseenAlerts,
    stored: bool,
    stored_health: AlertRuntimeHealth,
    drifting_since_ms: Option<i64>,
    saved_revision: u64,
    quote_sequence: i64,
    saved_history: usize,
    pending_dispatch: Vec<AlertTriggerEvent>,
    save_error: Option<String>,
    pending_ack_ids: Vec<u64>,
    load_error: Option<String>,
    transport: Arc<UreqTransport>,
    secrets: Arc<KeychainWebhookSecretStore>,
}

impl AlertHost {
    /// Loads the snapshot (or starts from defaults when nothing was ever saved) and seeds the
    /// unseen-count from the stored last-seen timestamp.
    pub fn load(store: &Store, now_ms: i64) -> Self {
        let loaded = store.load_alert_state();
        let load_error = loaded.as_ref().err().map(ToString::to_string);
        let (loaded, quote_sequence) = loaded.unwrap_or_default();
        let stored = loaded.is_some();
        let engine = AlertEngine::new(loaded);
        let (mut unseen, to_save) = UnseenAlerts::new(store.last_seen_at(), now_ms);
        if let Some(ms) = to_save {
            let _ = store.set_last_seen_at(ms);
        }
        for event in &engine.snapshot().history {
            unseen.receive(crate::model::alert::AlertDomainEvent::PriceAlertTriggered {
                event_id: event.id,
                at_ms: event.timestamp_ms,
            });
        }
        Self {
            changes: None,
            chart_rules: Default::default(),
            stored,
            stored_health: engine.snapshot().health.clone(),
            drifting_since_ms: None,
            saved_revision: engine.snapshot().revision,
            quote_sequence,
            saved_history: engine.snapshot().history.len(),
            pending_dispatch: engine
                .snapshot()
                .history
                .iter()
                .filter(|e| e.delivery.pending_dispatch)
                .cloned()
                .collect(),
            save_error: None,
            engine,
            unseen,
            pending_ack_ids: Vec::new(),
            load_error,
            transport: Arc::new(UreqTransport::default()),
            secrets: Arc::new(KeychainWebhookSecretStore::default()),
        }
    }

    pub(crate) fn watch_view(&mut self) {
        self.changes = Some(ViewChanges {
            full: true,
            ..Default::default()
        });
    }

    pub(crate) fn chart_rules(&self) -> Arc<[crate::model::alert::PriceAlert]> {
        self.chart_rules
            .get_or_init(|| self.snapshot().alerts.clone().into())
            .clone()
    }

    pub(crate) fn report_error(&mut self, message: String) {
        self.load_error = Some(message);
    }

    /// Do not hold a GUI mutex while evaluating, writing SQLite, playing a
    /// sound or calling the notification service. If a window is busy, the next
    /// turn picks up all commits since its last successful refresh.
    pub(crate) fn publish_view(
        &mut self,
        shared: &std::sync::Mutex<Self>,
        store: &Store,
        now: i64,
    ) -> bool {
        let Some(changes) = &mut self.changes else {
            return false;
        };
        let Ok(mut view) = shared.try_lock() else {
            return false;
        };
        let error = self.load_error.clone().or_else(|| self.save_error.clone());
        let changed = view.load_error != error;
        view.load_error = error;
        if view.load_error.is_some()
            || self.engine.unsaved().is_urgent()
            || !self.pending_ack_ids.is_empty()
        {
            return changed;
        }
        if !changes.full && !changes.health && self.saved_revision == view.saved_revision {
            return changed;
        }
        // Sample non-triggering activity on the heartbeat as well as at commits. A busy
        // window retains every changed position until the next successful publication.
        changes.rules.append(&mut self.engine.changed_alerts);
        let start = view.saved_history;
        let snapshot = self.engine.snapshot();
        let full = changes.full
            || start > snapshot.history.len()
            || self.engine.demand_revision != view.engine.demand_revision;
        let progressed = !changes.rules.is_empty();
        let cached = view.chart_rules.get().is_some();
        drop(view);

        // Only this worker replaces the mirror. Prepare the changed rows and any shared
        // chart copy here so a chart frame never waits for a large collection to clone.
        let mut replacement = full.then(|| {
            let mut engine = AlertEngine::new(Some(snapshot.clone()));
            engine.demand_revision = self.engine.demand_revision;
            engine
        });
        let mut rows = Vec::new();
        if !full {
            rows.extend(
                changes
                    .rules
                    .iter()
                    .map(|&i| (i, snapshot.alerts[i].clone())),
            );
        }
        let prices =
            (cached && (full || progressed)).then(|| Arc::<[_]>::from(snapshot.alerts.as_slice()));
        let Ok(mut view) = shared.try_lock() else {
            return changed;
        };
        if let Some(engine) = &mut replacement {
            std::mem::swap(&mut view.engine, engine);
        } else {
            view.engine
                .update_view(&self.engine, &changes.records, &mut rows);
        }
        let _old_prices = (full || progressed).then(|| view.chart_rules.take());
        if let Some(prices) = prices {
            view.chart_rules = std::sync::OnceLock::from(prices);
        }
        view.saved_revision = self.saved_revision;
        view.quote_sequence = self.quote_sequence;
        view.saved_history = self.saved_history;
        let added = if full {
            &snapshot.history[..]
        } else {
            &snapshot.history[start..]
        };
        view.receive_events(added, store, now);
        drop(view);
        *changes = ViewChanges::default();
        full || progressed || changed || !added.is_empty()
    }

    pub(crate) fn demand_revision(&self) -> u64 {
        self.engine.demand_revision
    }

    pub(crate) fn watched_markets(&self) -> impl Iterator<Item = String> + '_ {
        self.engine.watched().cloned()
    }

    pub fn snapshot(&self) -> &AlertPersistenceSnapshot {
        self.engine.snapshot()
    }

    /// An alert of the same market, condition, currency and frequency, if one exists.
    pub fn find_identical(
        &self,
        candidate: &crate::model::alert::PriceAlert,
    ) -> Option<&crate::model::alert::PriceAlert> {
        self.engine.find_identical(candidate)
    }

    /// Why command `id` was refused, if it was.
    pub fn rejection(&self, id: u64) -> Option<crate::model::alert::AlertRejectReason> {
        self.engine.rejection(id)
    }

    pub fn settings(&self) -> &AlertNotificationSettings {
        &self.engine.snapshot().settings
    }

    pub fn health(&self) -> &AlertRuntimeHealth {
        &self.engine.snapshot().health
    }

    pub fn unseen(&self) -> &UnseenAlerts {
        &self.unseen
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref().or(self.save_error.as_deref())
    }

    pub(crate) fn watching(&self) -> bool {
        self.engine.watched().next().is_some()
    }

    pub(crate) fn needs_rates(&self) -> bool {
        self.snapshot()
            .alerts
            .iter()
            .any(|alert| self.engine.evaluates(alert) && alert.unit.needs_rates())
    }

    pub fn active_instruments(&self) -> Vec<local_charts_market_core::InstrumentId> {
        self.engine
            .active_assets()
            .into_iter()
            .map(|asset| asset.instrument)
            .collect()
    }

    pub fn update_health(&mut self, health: AlertRuntimeHealth) {
        if self.engine.snapshot().health != health {
            self.engine.replace_health(health);
            if let Some(changes) = &mut self.changes {
                changes.health = true;
            }
        }
    }

    /// Whether the health must reach the store. The login item's heartbeat is how the app knows
    /// that it runs, so each one does. The app's own is only shown, by this process, from memory:
    /// the store is told who took over and with what rights, not that a second has passed.
    fn health_is_due(&self) -> bool {
        let health = self.health();
        match health.owner {
            AlertRuntimeOwner::Agent => *health != self.stored_health,
            AlertRuntimeOwner::App | AlertRuntimeOwner::None => {
                self.stored && !health.same_standing(&self.stored_health)
            }
        }
    }

    /// Refreshes the UI's read model after the other process writes a newer snapshot. New trigger
    /// events are returned for banners and fed into the unseen counter exactly once. Asked every
    /// frame, so the alerts and the history are read only when their revision moved.
    pub fn reload_from_store(&mut self, store: &Store, now_ms: i64) -> Vec<AlertTriggerEvent> {
        if self.stored && self.load_error.is_none() {
            match store.alert_progress(self.saved_revision, self.quote_sequence) {
                Ok(Some((health, sequence, prices))) => {
                    if health != self.stored_health {
                        self.update_health(health.clone());
                        self.stored_health = health;
                    }
                    if !prices.is_empty() {
                        self.engine.receive_positions(prices);
                        self.chart_rules.take();
                        if let Some(changes) = &mut self.changes {
                            changes.health = true;
                        }
                    }
                    self.quote_sequence = sequence;
                    return Vec::new();
                }
                Ok(None) => {}
                Err(error) => {
                    self.load_error = Some(error.to_string());
                    return Vec::new();
                }
            }
        }
        let (loaded, sequence) = match store.load_alert_state() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.load_error = Some(error.to_string());
                return Vec::new();
            }
        };
        if loaded.is_none() && !self.stored && self.load_error.is_none() {
            return Vec::new();
        }
        self.stored = loaded.is_some();
        let loaded = loaded.unwrap_or_default();
        self.stored_health = loaded.health.clone();
        let known: HashSet<u64> = self
            .engine
            .snapshot()
            .history
            .iter()
            .map(|event| event.id)
            .collect();
        let events: Vec<_> = loaded
            .history
            .iter()
            .filter(|event| !known.contains(&event.id))
            .cloned()
            .collect();
        self.saved_revision = loaded.revision;
        self.quote_sequence = sequence;
        self.saved_history = loaded.history.len();
        self.pending_dispatch = loaded
            .history
            .iter()
            .filter(|e| e.delivery.pending_dispatch)
            .cloned()
            .collect();
        self.pending_ack_ids.clear();
        self.drifting_since_ms = None;
        self.save_error = None;
        self.engine = AlertEngine::new(Some(loaded));
        self.chart_rules.take();
        if let Some(changes) = self.changes.as_mut() {
            changes.full = true;
        }
        self.load_error = None;
        self.receive_events(&events, store, now_ms);
        events
    }

    pub fn receive_events(&mut self, events: &[AlertTriggerEvent], store: &Store, _now_ms: i64) {
        for event in events {
            if let Some(last_seen) =
                self.unseen
                    .receive(crate::model::alert::AlertDomainEvent::PriceAlertTriggered {
                        event_id: event.id,
                        at_ms: event.timestamp_ms,
                    })
            {
                let _ = store.set_last_seen_at(last_seen);
            }
        }
    }

    pub fn receive_script(&mut self, store: &Store, event_id: u64, at_ms: i64) {
        if let Some(last_seen) = self.unseen.receive(
            crate::model::alert::AlertDomainEvent::ScriptAlertTriggered { event_id, at_ms },
        ) {
            let _ = store.set_last_seen_at(last_seen);
        }
    }

    /// Mark the current feed read without changing the Alerts window's focus.
    /// An unsuccessful persistence attempt leaves the badge unchanged.
    pub(crate) fn mark_alerts_read(&mut self, store: &Store, now: i64) -> rusqlite::Result<()> {
        let at = self.unseen.last_seen_ms().max(now);
        store.set_last_seen_at(at)?;
        self.unseen.mark_all_seen(at);
        Ok(())
    }

    pub fn set_alerts_window_active(&mut self, active: bool, store: &Store, now_ms: i64) {
        if active == self.unseen.window_is_active() {
            return;
        }
        if active {
            let last_seen = self.unseen.window_did_become_active(now_ms);
            let _ = store.set_last_seen_at(last_seen);
        } else {
            self.unseen.window_did_resign();
        }
    }

    /// Applies every queued command exactly once (idempotent by command id) and marks the
    /// snapshot dirty.
    pub fn drain_commands(&mut self, store: &Store, now_ms: i64) -> bool {
        if self.load_error.is_some() {
            return false;
        }
        let (muted, commands) = match store.alert_inputs() {
            Ok(inputs) => inputs,
            Err(error) => {
                self.load_error = Some(error.to_string());
                return false;
            }
        };
        self.engine.set_muted_at(muted, now_ms);
        let mut authorize = false;
        for command in commands {
            if self.pending_ack_ids.contains(&command.id) {
                continue;
            }
            authorize |=
                matches!(&command.payload,
                crate::model::alert::AlertRuntimeCommandPayload::RequestNotificationAuthorization);
            let before = self.snapshot().history.len();
            self.engine.apply(&command, now_ms);
            let history = &self.engine.snapshot().history;
            if history.len() < before {
                self.pending_dispatch.clear();
            }
            if history.len() > before {
                self.pending_dispatch.extend_from_slice(&history[before..]);
            }
            self.pending_ack_ids.push(command.id);
        }
        if self
            .snapshot()
            .alerts
            .iter()
            .any(|alert| alert.watch.list.is_some())
        {
            match store.documents_strict("watchlist") {
                Ok(lists) => {
                    self.engine.follow_lists(&lists, now_ms);
                }
                Err(error) => {
                    self.load_error = Some(error.to_string());
                    return false;
                }
            }
        }
        authorize
    }

    /// Delivers each trigger to the alert's webhook endpoints: claim → deliver → finish. One
    /// trigger reaches one endpoint exactly once (the claim dedupes). The sendable gate and the
    /// disabled-endpoint skip mirror `PriceAlertWebhookDispatcher.swift`. Sends run on workers.
    pub fn dispatch_webhooks(
        &self,
        events: &[AlertTriggerEvent],
        store: &Store,
        handle: &SharedStore,
        now_ms: i64,
    ) {
        if events.is_empty() {
            return;
        }
        let endpoints = store.webhook_endpoints();
        if endpoints.is_empty() {
            return;
        }
        let delivery_enabled = self.engine.snapshot().settings.delivery_enabled;
        for event in events {
            if event.delivery.test || !price_event_is_sendable(event, delivery_enabled, now_ms) {
                continue;
            }
            let Some(alert) = self
                .engine
                .snapshot()
                .alerts
                .iter()
                .find(|alert| alert.id == event.alert_id)
            else {
                continue;
            };
            for endpoint_id in &alert.webhook_endpoint_ids {
                let Some(endpoint) = endpoints
                    .iter()
                    .find(|endpoint| endpoint.id == *endpoint_id)
                else {
                    continue;
                };
                if !endpoint.is_enabled {
                    continue;
                }
                let Some(delivery_id) = store.claim_webhook_delivery(
                    endpoint.id,
                    WebhookDeliverySource::Price,
                    event.id,
                    now_ms,
                ) else {
                    continue;
                };
                let message = render_for_event(alert.webhook_message.as_deref(), event, now_ms);
                // The claim is durable; the network attempt runs off the UI thread so a slow
                // endpoint never freezes the app.
                let transport = Arc::clone(&self.transport);
                let secrets = Arc::clone(&self.secrets);
                let handle = Arc::clone(handle);
                let endpoint = endpoint.clone();
                std::thread::spawn(move || {
                    let result = delivery::deliver(
                        transport.as_ref(),
                        secrets.as_ref(),
                        &message,
                        &endpoint,
                        Mode::Production,
                    );
                    if let Ok(store) = handle.lock() {
                        store.finish_webhook_delivery(delivery_id, &result);
                    }
                });
            }
        }
    }

    /// Builds a `MarketQuote` per active alert asset (and per alert unit) from the shared quote
    /// book and runs them through the engine. A source quote is in its market's quote; other units
    /// are converted with the FX rates. A unit that cannot be converted is skipped, never
    /// zero-filled.
    /// Uses an already fetched FX snapshot so the UI frame never waits on a rate request.
    #[cfg(test)]
    pub fn evaluate_from_book_with_rates(
        &mut self,
        book: &WatchlistQuoteBook,
        rates: &FxRates,
        now_ms: i64,
    ) -> Vec<AlertTriggerEvent> {
        self.evaluate_confirmed(book, &HashSet::new(), rates, now_ms)
    }

    fn evaluate_confirmed(
        &mut self,
        book: &WatchlistQuoteBook,
        unconfirmed: &HashSet<String>,
        rates: &FxRates,
        now_ms: i64,
    ) -> Vec<AlertTriggerEvent> {
        let mut events = Vec::new();
        for key in self.engine.watched().cloned().collect::<Vec<_>>() {
            if !unconfirmed.contains(&key)
                && let Some(quote) = book.get_by_key(&key)
            {
                self.evaluate_quote(&key, &quote, rates, now_ms, &mut events, true);
            }
        }
        events
    }

    fn evaluate_quote(
        &mut self,
        key: &str,
        quote: &crate::model::watchlist::quote::WatchlistQuote,
        rates: &FxRates,
        now_ms: i64,
        events: &mut Vec<AlertTriggerEvent>,
        confirmed: bool,
    ) -> Option<i64> {
        let Some((asset, units)) = self.engine.market_units(key) else {
            return None;
        };
        let source = asset.source();
        // A live IBKR midpoint is dated by the arrival of the bid and ask. It can price
        // the watchlist, but the alert evaluates these markets from completed bars.
        if (source == local_charts_market_core::DataSource::Ibkr
            && (!quote.verified_live(source, now_ms)
                || local_charts_market_core::market::ibkr_listing::parse(&asset.instrument.symbol)
                    .is_some_and(|listing| listing.uses_midpoint())))
            || quote.delayed
            || quote.previous_close_only
            || matches!(
                quote.freshness,
                Freshness::Delayed
                    | Freshness::PreviousClose
                    | Freshness::Frozen
                    | Freshness::Unverified
            )
        {
            return None;
        }
        let (Some(last), Some(source_timestamp_ms)) = (quote.last, quote.timestamp_ms) else {
            return None;
        };
        // IBKR alerts use their own lines outside the coordinator's confirmation cycle.
        // Reading a retained watchlist quote again is not a new delivery.
        let confirmed_at_ms = match (confirmed, source) {
            (false, _) => None,
            (true, local_charts_market_core::DataSource::Ibkr) => {
                quote.delivery.map(|d| d.received_at_ms)
            }
            (true, _) => Some(now_ms),
        };
        let mut accepted = None;
        for unit in units {
            let Some(price) = unit.rate(&asset, rates).map(|rate| last * rate) else {
                continue;
            };
            let market = MarketQuote {
                asset: asset.clone(),
                price,
                unit,
                source_timestamp_ms,
                received_at_ms: now_ms,
                maximum_age_secs: maximum_price_age_secs((&asset.instrument.symbol, source)) as f64,
                // Several trades can have the same provider timestamp.
                fingerprint: format!("{source_timestamp_ms}:{last}"),
                own: quote.own.clone(),
            };
            if market.is_fresh() {
                accepted = Some(source_timestamp_ms);
            }
            events.extend(
                self.engine
                    .process_quote(&market, None, Some(unit), confirmed_at_ms),
            );
        }
        accepted
    }

    /// Delivers the in-app/macOS notification for every trigger that is owed one, then records the
    /// attempt (delivered / failed / retry) on the event. Synchronous so the delivery result is
    /// durably recorded before this runtime tick commits its snapshot.
    pub fn dispatch_notifications(&mut self, notifier: &dyn Notifier, now_ms: i64) {
        if !notifications_enabled(self.settings()) {
            let updates: Vec<_> = pending_deliveries(&self.engine.snapshot().history, now_ms)
                .into_iter()
                .map(|event| (event.id, suppressed(&event.delivery)))
                .collect();
            for (event_id, record) in updates {
                self.engine.mark_delivery(event_id, record);
            }
            return;
        }
        let updates = {
            let pending = pending_deliveries(&self.engine.snapshot().history, now_ms);
            let mut updates = Vec::new();
            for event in pending {
                if !event.may_notify(now_ms) {
                    updates.push((event.id, suppressed(&event.delivery)));
                    continue;
                }
                let content = price_alert_content(event, self.settings());
                let attempted = begin_attempt(&event.delivery, now_ms);
                let record = match notifier.deliver(&content) {
                    Ok(()) => delivered(&attempted),
                    Err(error) => failed(&attempted, &error, now_ms),
                };
                updates.push((event.id, record));
            }
            updates
        };
        for (event_id, record) in updates {
            self.engine.mark_delivery(event_id, record);
        }
    }

    /// Commit any new quote positions at the end of the batch. Same-side moves can
    /// wait [`DRIFT_SAVE_MS`] before rewriting their full alert documents.
    pub fn save_due(&mut self, store: &Store, now_ms: i64) -> bool {
        let drifted = !self.engine.unsaved().drifted.is_empty();
        let since = *self.drifting_since_ms.get_or_insert(now_ms);
        // A clock set back counts as waited long enough.
        let waited = !(0..DRIFT_SAVE_MS).contains(&now_ms.saturating_sub(since));
        if !drifted {
            self.drifting_since_ms = None;
        }
        self.save(store, drifted && waited)
    }

    /// Everything not saved yet, before the runtime stops or another process takes it over.
    pub fn save_if_dirty(&mut self, store: &Store) -> bool {
        self.save(store, true)
    }

    fn save(&mut self, store: &Store, with_drift: bool) -> bool {
        if self.load_error.is_some() {
            return false;
        }
        let snapshot = self.engine.snapshot();
        let unsaved = self.engine.unsaved();
        let with_health = self.health_is_due();
        let changed = unsaved.is_urgent()
            || (with_drift && !unsaved.drifted.is_empty())
            || !self.pending_ack_ids.is_empty();
        let positions = !with_drift && !self.engine.positions.is_empty();
        if !changed && !with_health && !positions {
            return true;
        }
        let revision = snapshot.revision.wrapping_add(1);
        let first = !self.stored;
        let result = store.commit_alerts(
            self.stored.then_some(self.saved_revision),
            self.quote_sequence,
            || {
                if first {
                    let whole = AlertPersistenceSnapshot {
                        revision,
                        ..snapshot.clone()
                    };
                    return store
                        .save_alert_snapshot_and_acknowledge(&whole, &self.pending_ack_ids);
                }
                if changed {
                    store.save_alert_changes(&AlertChanges {
                        snapshot,
                        unsaved,
                        revision,
                        with_drift,
                        with_health,
                        command_ids: &self.pending_ack_ids,
                    })?;
                } else if with_health {
                    store.save_alert_health(&snapshot.health)?;
                }
                if positions {
                    store.save_alert_quotes(&self.engine.positions, &unsaved.drifted)?;
                }
                Ok(())
            },
        );
        // A failed transaction retains cursors, commands and pending effects for retry.
        self.quote_sequence = match result {
            Ok(sequence) => sequence,
            Err(error) => {
                self.save_error = Some(error.to_string());
                return false;
            }
        };
        self.engine.positions.clear();
        if first || with_health {
            self.stored_health = self.health().clone();
        }
        if first || changed {
            self.stored = true;
            self.saved_revision = revision;
            self.saved_history = self.snapshot().history.len();
            if let Some(changes) = &mut self.changes {
                changes.full |= !self.pending_ack_ids.is_empty();
                changes.rules.append(&mut self.engine.changed_alerts);
                changes.records.extend(&self.engine.changed_events);
            }
            self.engine.saved(revision, first || with_drift);
            self.pending_ack_ids.clear();
            if first || with_drift {
                self.drifting_since_ms = None;
            }
        }
        self.save_error = None;
        true
    }

    fn take_dispatches(&mut self) -> Vec<AlertTriggerEvent> {
        let events = std::mem::take(&mut self.pending_dispatch);
        for event in &events {
            let mut record = event.delivery.clone();
            record.pending_dispatch = false;
            self.engine.mark_delivery(event.id, record);
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertRuntimeCommand, AlertRuntimeCommandPayload};
    use crate::model::watchlist::new_id;

    #[test]
    fn a_fresh_host_starts_empty_and_seeds_last_seen() {
        let store = Store::open_in_memory().expect("open");
        let now_ms = 1_000;
        let mut host = AlertHost::load(&store, now_ms);
        assert!(host.snapshot().alerts.is_empty());
        assert_eq!(store.last_seen_at(), Some(now_ms));
        host.save_if_dirty(&store);
        assert!(store.load_alert_snapshot().expect("load").is_none());
    }

    #[test]
    fn a_trigger_from_while_the_app_was_closed_counts_on_the_bell() {
        use crate::model::alert::{AlertAsset, AlertCondition, PriceAlert, PriceUnit};
        use crate::model::watchlist::quote::WatchlistQuote;
        let store = Store::open_in_memory().expect("open");
        store.set_last_seen_at(1_000).expect("seen");
        let bitcoin = local_charts_market_core::InstrumentId::new(
            local_charts_market_core::DataSource::Binance,
            "BTCUSDT",
        );
        let mut agent = AlertHost::load(&store, 1_000);
        let mut alert = PriceAlert::new(
            AlertAsset::new(bitcoin.clone(), "BTC", "Bitcoin"),
            AlertCondition::CrossesAbove { target: 100.0 },
            1_000,
        );
        alert.unit = PriceUnit::Quote;
        agent.engine.save_alert(alert, Some(90.0), 1_000);
        let book = WatchlistQuoteBook::default();
        book.apply(std::collections::HashMap::from([(
            bitcoin.key(),
            WatchlistQuote {
                last: Some(101.0),
                timestamp_ms: Some(2_000),
                ..Default::default()
            },
        )]));
        let fired = agent.evaluate_from_book_with_rates(&book, &Default::default(), 2_000);
        assert_eq!(fired.len(), 1);
        agent.save_if_dirty(&store);

        let mut app = AlertHost::load(&store, 9_000);
        assert_eq!(app.unseen().count(), 1);
        app.set_alerts_window_active(true, &store, 9_000);
        assert_eq!(AlertHost::load(&store, 9_500).unseen().count(), 0);
    }

    #[test]
    fn commands_drain_once_and_persist() {
        let store = Store::open_in_memory().expect("open");
        let command = AlertRuntimeCommand {
            id: new_id(),
            created_at_ms: 1_000,
            precondition: None,
            payload: AlertRuntimeCommandPayload::ClearHistory,
        };
        store.enqueue_alert_command(&command).expect("enqueue");

        let mut host = AlertHost::load(&store, 1_000);
        host.drain_commands(&store, 1_000);
        assert_eq!(store.pending_alert_commands().len(), 1);
        host.save_if_dirty(&store);
        assert!(store.pending_alert_commands().is_empty());
        // A revision is now written, so a reload finds a snapshot.
        assert!(store.load_alert_snapshot().expect("load").is_some());
    }

    #[test]
    fn a_failed_snapshot_save_retries_without_losing_the_command() {
        let path = std::env::temp_dir().join(format!("degenview-alert-save-{}.sqlite", new_id()));
        let store = Store::open(&path).expect("open");
        let command = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::ClearHistory, 1_000);
        store.enqueue_alert_command(&command).expect("enqueue");
        let connection = rusqlite::Connection::open(&path).expect("second connection");
        connection
            .execute_batch(
                "CREATE TRIGGER reject_alert_revision BEFORE INSERT ON setting
             WHEN NEW.key = 'alert.revision' BEGIN SELECT RAISE(ABORT, 'save failed'); END;",
            )
            .expect("trigger");
        let mut host = AlertHost::load(&store, 1_000);
        host.drain_commands(&store, 1_000);
        host.save_if_dirty(&store);
        assert_eq!(store.pending_alert_commands().len(), 1);
        assert!(store.load_alert_snapshot().expect("load").is_none());
        connection
            .execute_batch("DROP TRIGGER reject_alert_revision")
            .expect("drop trigger");
        host.drain_commands(&store, 2_000);
        host.save_if_dirty(&store);
        assert!(store.pending_alert_commands().is_empty());
        assert!(store.load_alert_snapshot().expect("load").is_some());
        drop(store);
        drop(connection);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn unreadable_history_blocks_commands_and_saves() {
        let path = std::env::temp_dir().join(format!("degenview-alert-load-{}.sqlite", new_id()));
        let store = Store::open(&path).expect("open");
        store
            .save_alert_snapshot_and_acknowledge(&AlertPersistenceSnapshot::default(), &[])
            .expect("seed snapshot");
        let connection = rusqlite::Connection::open(&path).expect("second connection");
        connection
            .execute(
                "INSERT INTO alert_event (alert_id, timestamp, payload) VALUES ('7', 1, 'bad')",
                [],
            )
            .expect("seed event");
        let command = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::ClearHistory, 1_000);
        store.enqueue_alert_command(&command).expect("enqueue");
        let mut host = AlertHost::load(&store, 1_000);
        assert!(host.load_error().is_some());
        host.drain_commands(&store, 1_000);
        host.save_if_dirty(&store);
        assert_eq!(store.pending_alert_commands().len(), 1);
        assert!(store.load_alert_snapshot().is_err());
        drop(store);
        drop(connection);
        let _ = std::fs::remove_file(path);
    }

    /// Whether an alert at 20 on `symbol`, last seen at 18, fires on a price of 21 that is
    /// `age_secs` old when it is judged.
    fn fires_on(symbol: &str, age_secs: i64) -> bool {
        use crate::model::alert::{AlertAsset, AlertCondition, PriceAlert};
        use crate::model::watchlist::quote::WatchlistQuote;
        use local_charts_market_core::{DataSource, InstrumentId};

        let now_ms = 10_000_000;
        let store = Store::open_in_memory().expect("open");
        let instrument = InstrumentId::new(DataSource::Yahoo, symbol);
        let key = instrument.key();
        let alert = PriceAlert::new(
            AlertAsset::new(instrument, symbol, symbol),
            AlertCondition::CrossesAbove { target: 20.0 },
            now_ms - 1_000_000,
        );
        store
            .enqueue_alert_command(&AlertRuntimeCommand::new(
                AlertRuntimeCommandPayload::Save {
                    alert: Box::new(alert),
                    baseline: Some(18.0),
                },
                now_ms - 1_000_000,
            ))
            .expect("enqueue");
        let mut host = AlertHost::load(&store, now_ms);
        host.drain_commands(&store, now_ms);
        let book = WatchlistQuoteBook::default();
        let quote = WatchlistQuote {
            last: Some(21.0),
            timestamp_ms: Some(now_ms - age_secs * 1_000),
            ..WatchlistQuote::default()
        };
        book.apply(std::collections::HashMap::from([(key, quote)]));
        !host
            .evaluate_from_book_with_rates(&book, &Default::default(), now_ms)
            .is_empty()
    }

    /// Yahoo publishes some indices a quarter hour late (quotes 901 to 912 seconds old,
    /// 2026-12-04): their alerts judge the price as it arrives. A current market's price that
    /// old is no price to fire on, and a delayed one older than its delay and a minute is not
    /// either.
    #[test]
    fn an_alert_on_a_delayed_market_judges_its_late_price() {
        assert!(fires_on("^VIX", 912));
        assert!(fires_on("^RUT", 905));
        assert!(!fires_on("^VIX", 961));
        assert!(!fires_on("^GSPC", 905));
        assert!(fires_on("^GSPC", 40));
        assert!(!fires_on("^GSPC", 46));
    }

    /// A formula's quote says nothing of when it traded: it is current when it arrives, so an
    /// alert judges it.
    #[test]
    fn an_alert_on_a_formula_fires_on_its_quote() {
        use crate::model::alert::{AlertAsset, AlertCondition, PriceAlert};
        use crate::model::watchlist::quote::WatchlistQuote;
        use local_charts_market_core::market::quote::SourceQuote;
        use local_charts_market_core::{DataSource, InstrumentId};

        let now_ms = 10_000_000;
        let store = Store::open_in_memory().expect("open");
        let symbol = "BINANCE:ETHUSDT/BINANCE:BTCUSDT";
        let instrument = InstrumentId::new(DataSource::Formula, symbol);
        let key = instrument.key();
        let alert = PriceAlert::new(
            AlertAsset::new(instrument, symbol, symbol),
            AlertCondition::CrossesAbove { target: 0.031 },
            now_ms,
        );
        store
            .enqueue_alert_command(&AlertRuntimeCommand::new(
                AlertRuntimeCommandPayload::Save {
                    alert: Box::new(alert),
                    baseline: Some(0.030),
                },
                now_ms,
            ))
            .expect("enqueue");
        let mut host = AlertHost::load(&store, now_ms);
        host.drain_commands(&store, now_ms);
        let answer = SourceQuote {
            price: 0.032,
            ..SourceQuote::default()
        };
        let quote = WatchlistQuote::from_source((symbol, DataSource::Formula), &answer, now_ms);
        let book = WatchlistQuoteBook::default();
        book.apply(std::collections::HashMap::from([(key, quote)]));
        let events = host.evaluate_from_book_with_rates(&book, &Default::default(), now_ms);
        assert_eq!(events.len(), 1);
    }

    /// Yahoo's futures are 10 minutes late, its currency pairs are not.
    #[test]
    fn an_alert_on_a_future_judges_its_late_price() {
        assert!(fires_on("GC=F", 605));
        assert!(!fires_on("GC=F", 661));
        assert!(fires_on("EURUSD=X", 40));
        assert!(!fires_on("EURUSD=X", 605));
    }

    #[test]
    fn an_ibkr_midpoint_is_a_watchlist_price_but_only_a_completed_bar_triggers() {
        use crate::model::alert::{AlertAsset, AlertCondition, PriceAlert};
        use crate::model::watchlist::quote::WatchlistQuote;
        use local_charts_market::ports::fakes::Rig;
        use local_charts_market::ports::gateway::{MarketDataKind, Price, PriceBasis};
        use local_charts_market::venue::quotes::{QuoteRequest, QuoteSource};
        use local_charts_market::venues::Venues;
        use local_charts_market_core::exchange::Market;
        use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};

        let now = 1_797_435_090_000; // Wednesday, 10:31:30 in New York.
        let symbol = "EUR.USD@IDEALPRO.USD.CASH.12087792";
        let instrument = InstrumentId::new(DataSource::Ibkr, symbol);
        let rig = Rig::new();
        rig.gateway.answer_prices(vec![Price {
            ticker: symbol.into(),
            last: 1.21,
            bid: Some(1.20),
            ask: Some(1.22),
            previous_close: None,
            trade_at_ms: None,
            received_at_ms: now,
            closed: false,
            data_kind: MarketDataKind::Realtime,
            basis: PriceBasis::Midpoint,
        }]);
        let requests = [QuoteRequest::plain(DataSource::Ibkr, symbol)];
        let fetched = Venues::new(&rig.context())
            .ibkr
            .fetch_quotes(Market::Spot, &requests)
            .unwrap();
        let snapshot = WatchlistQuote::from_source(
            (symbol, DataSource::Ibkr),
            &fetched.outcome.quotes[symbol],
            now,
        );
        assert_eq!(snapshot.last, Some(1.21));
        assert!(snapshot.verified_live(DataSource::Ibkr, now));
        let book = WatchlistQuoteBook::default();
        book.apply([(instrument.key(), snapshot)].into());

        let start = now - 30_000;
        let mut alert = PriceAlert::new(
            AlertAsset::new(instrument, "EURUSD", "Euro"),
            AlertCondition::CrossesAbove { target: 1.20 },
            start,
        );
        alert.watch.timeframe = Timeframe::MINUTE_1;
        let market = alert.market();
        let mut host = AlertHost::load(&Store::open_in_memory().unwrap(), start);
        host.engine.save_alert(alert, Some(1.19), start);
        assert!(
            host.evaluate_from_book_with_rates(&book, &Default::default(), now)
                .is_empty()
        );
        assert_eq!(host.snapshot().alerts[0].previous_value, Some(1.19));
        let bar = Kline {
            open_time: start,
            close_time: start + 59_999,
            open: 1.19,
            high: 1.22,
            low: 1.18,
            close: 1.21,
            volume: f64::NAN,
        };
        let events = host
            .engine
            .replay(&market, Timeframe::MINUTE_1, &[bar], start + 90_000);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn ibkr_delayed_untimed_and_close_only_quotes_do_not_fire_live_alerts() {
        use crate::model::alert::{AlertAsset, AlertCondition, PriceAlert};
        use crate::model::watchlist::quote::WatchlistQuote;
        use local_charts_market_core::market::quote::SourceQuote;
        use local_charts_market_core::{DataSource, InstrumentId};

        // Wednesday 2026-12-16 15:31:30 UTC = 10:31:30 EST (US regular session open).
        let now_ms = 1_797_435_090_000;
        let fires = |source_quote: SourceQuote| -> bool {
            let store = Store::open_in_memory().expect("open");
            let instrument = InstrumentId::new(DataSource::Ibkr, "AAPL");
            let key = instrument.key();
            let alert = PriceAlert::new(
                AlertAsset::new(instrument, "AAPL", "Apple"),
                AlertCondition::CrossesAbove { target: 200.0 },
                now_ms - 1_000_000,
            );
            store
                .enqueue_alert_command(&AlertRuntimeCommand::new(
                    AlertRuntimeCommandPayload::Save {
                        alert: Box::new(alert),
                        baseline: Some(195.0),
                    },
                    now_ms - 1_000_000,
                ))
                .expect("enqueue");
            let mut host = AlertHost::load(&store, now_ms);
            host.drain_commands(&store, now_ms);
            let quote =
                WatchlistQuote::from_source(("AAPL", DataSource::Ibkr), &source_quote, now_ms);
            let book = WatchlistQuoteBook::default();
            book.apply(std::collections::HashMap::from([(key, quote)]));
            !host
                .evaluate_from_book_with_rates(&book, &Default::default(), now_ms)
                .is_empty()
        };

        // Exercise the actual IBKR adapter with the same recent timestamp for all feed modes.
        use local_charts_market::ports::fakes::Rig;
        use local_charts_market::ports::gateway::{MarketDataKind, Price, PriceBasis};
        use local_charts_market::venue::quotes::{QuoteRequest, QuoteSource};
        use local_charts_market::venues::Venues;
        use local_charts_market_core::exchange::Market;

        let rig = Rig::new();
        let venues = Venues::new(&rig.context());
        let request = [QuoteRequest::plain(DataSource::Ibkr, "AAPL")];
        for (data_kind, timed, expected) in [
            (MarketDataKind::Realtime, true, Freshness::Live),
            (MarketDataKind::Realtime, false, Freshness::Unverified),
            (MarketDataKind::Frozen, true, Freshness::Frozen),
            (MarketDataKind::Unknown, true, Freshness::Unverified),
            (MarketDataKind::Delayed, true, Freshness::Delayed),
            (MarketDataKind::DelayedFrozen, true, Freshness::Frozen),
        ] {
            rig.gateway.answer_prices(vec![Price {
                ticker: "AAPL".into(),
                last: 205.0,
                bid: None,
                ask: None,
                previous_close: Some(195.0),
                trade_at_ms: timed.then_some(now_ms - 5_000),
                received_at_ms: now_ms,
                closed: false,
                data_kind,
                basis: PriceBasis::Trade,
            }]);
            let mut fetched = venues.ibkr.fetch_quotes(Market::Spot, &request).unwrap();
            let source_quote = fetched.outcome.quotes.remove("AAPL").unwrap();
            let row =
                WatchlistQuote::from_source(("AAPL", DataSource::Ibkr), &source_quote, now_ms);
            let live = expected == Freshness::Live;
            assert_eq!(row.freshness, expected, "{data_kind:?}, timed={timed}");
            assert_eq!(row.timestamp_ms, timed.then_some(now_ms - 5_000));
            assert_eq!(row.delivery.unwrap().received_at_ms, now_ms);
            assert_eq!(row.verified_live(DataSource::Ibkr, now_ms), live);
            assert_eq!(fires(source_quote), live, "{data_kind:?}, timed={timed}");
            // A new chart candle must never change the status of the broker quote.
            let charted = row.at_chart_price(("AAPL", DataSource::Ibkr), 206.0, now_ms);
            assert_eq!(charted.freshness, expected);
            assert_eq!(charted.timestamp_ms, row.timestamp_ms);
            if !live {
                assert_eq!(charted.last, row.last);
            }
        }

        // Real-time IBKR trade without a trade timestamp is skipped.
        assert!(!fires(SourceQuote {
            price: 205.0,
            previous_day_price: Some(195.0),
            timestamp_ms: None,
            trade_time_unknown: true,
            ..SourceQuote::default()
        }));

        // Delayed IBKR trade is skipped even if its timestamp is recent or missing.
        assert!(!fires(SourceQuote {
            price: 205.0,
            previous_day_price: Some(195.0),
            timestamp_ms: Some(now_ms - 5_000),
            delayed: true,
            ..SourceQuote::default()
        }));
        assert!(!fires(SourceQuote {
            price: 205.0,
            previous_day_price: Some(195.0),
            timestamp_ms: None,
            trade_time_unknown: true,
            delayed: true,
            ..SourceQuote::default()
        }));

        // Close-only IBKR quote during an open session is skipped.
        assert!(!fires(SourceQuote {
            price: 205.0,
            timestamp_ms: Some(now_ms),
            trade_time_unknown: true,
            previous_close_only: true,
            ..SourceQuote::default()
        }));
    }

    mod sound_and_notification {
        use super::*;
        use crate::model::alert::notification::NotificationContent;
        use crate::model::alert::{
            AlertAsset, AlertCondition, AlertSound, AlertSoundChoice, AlertSoundRepeat, PriceAlert,
        };
        use crate::model::watchlist::quote::WatchlistQuote;
        use crate::service::sound::Sound;
        use local_charts_market_core::{DataSource, InstrumentId};
        use std::collections::HashMap;
        use std::sync::Mutex;

        /// What the host asked the notifier and the sounder for, so the two can be compared.
        #[derive(Default)]
        struct Recording {
            chimes: Mutex<Vec<bool>>,
            played: Mutex<Vec<AlertSoundChoice>>,
        }

        impl Recording {
            fn chimes(&self) -> Vec<bool> {
                self.chimes.lock().unwrap().clone()
            }

            fn played(&self) -> Vec<AlertSoundChoice> {
                self.played.lock().unwrap().clone()
            }
        }

        impl Notifier for Recording {
            fn deliver(&self, content: &NotificationContent) -> Result<(), String> {
                self.chimes.lock().unwrap().push(content.sound);
                Ok(())
            }
        }

        impl Sounder for Recording {
            fn play(&self, _: Sound) {
                panic!("a price alert never plays a paper-fill sound");
            }

            fn play_alert(&self, choice: AlertSoundChoice) {
                self.played.lock().unwrap().push(choice);
            }
        }

        const BELL_TWICE: AlertSoundChoice = AlertSoundChoice {
            sound: AlertSound::Bell,
            repeat: AlertSoundRepeat::Twice,
        };

        /// An alert at 100 crossed by a price of 110, fired now, with the sound state and the
        /// master switches given.
        fn fire(
            sound_on: bool,
            settings: AlertNotificationSettings,
            now_ms: i64,
        ) -> (AlertHost, Vec<AlertTriggerEvent>, Store) {
            let store = Store::open_in_memory().expect("open");
            let instrument = InstrumentId::new(DataSource::Binance, "BTCUSDT");
            let mut alert = PriceAlert::new(
                AlertAsset::new(instrument.clone(), "BTC", "Bitcoin"),
                AlertCondition::CrossesAbove { target: 100.0 },
                now_ms,
            );
            alert.sound_choice = sound_on.then_some(BELL_TWICE);
            store
                .enqueue_alert_command(&AlertRuntimeCommand::new(
                    AlertRuntimeCommandPayload::Save {
                        alert: Box::new(alert),
                        baseline: Some(90.0),
                    },
                    now_ms,
                ))
                .expect("queue");
            store
                .enqueue_alert_command(&AlertRuntimeCommand::new(
                    AlertRuntimeCommandPayload::UpdateSettings(settings),
                    now_ms,
                ))
                .expect("queue");
            let mut host = AlertHost::load(&store, now_ms);
            host.drain_commands(&store, now_ms);
            let book = WatchlistQuoteBook::default();
            book.apply(HashMap::from([(
                instrument.key(),
                WatchlistQuote {
                    last: Some(110.0),
                    timestamp_ms: Some(now_ms),
                    ..WatchlistQuote::default()
                },
            )]));
            let events = host.evaluate_from_book_with_rates(&book, &Default::default(), now_ms);
            assert_eq!(events.len(), 1, "the alert fires");
            (host, events, store)
        }

        /// From the quote that crosses the target to the text posted, with no message typed.
        #[test]
        fn the_default_webhook_message_posts_the_price_that_fired_the_alert() {
            let (_, events, _store) = fire(true, AlertNotificationSettings::default(), 1_000);
            assert_eq!(
                render_for_event(None, &events[0], 2_000),
                "BTCUSDT alert: 110"
            );
        }

        /// The three combinations a person can set: one sound, never two.
        #[test]
        fn the_alert_sound_and_the_notification_chime_are_never_heard_together() {
            // Sound on globally and on the alert: its own WAV plays and the notification is silent.
            let recorded = Recording::default();
            let (mut host, events, _store) =
                fire(true, AlertNotificationSettings::default(), 1_000);
            host.dispatch_notifications(&recorded, 2_000);
            play_alert_sounds(&events, &recorded, 2_000);
            assert_eq!(recorded.chimes(), vec![false]);
            assert_eq!(recorded.played(), vec![BELL_TWICE]);

            // The alert's own sound off: the notification keeps its chime.
            let recorded = Recording::default();
            let (mut host, events, _store) =
                fire(false, AlertNotificationSettings::default(), 1_000);
            host.dispatch_notifications(&recorded, 2_000);
            play_alert_sounds(&events, &recorded, 2_000);
            assert_eq!(recorded.chimes(), vec![true]);
            assert_eq!(recorded.played(), Vec::new());

            // The master switch off: neither the WAV nor the chime.
            let recorded = Recording::default();
            let settings = AlertNotificationSettings {
                sound_enabled: false,
                ..Default::default()
            };
            let (mut host, events, _store) = fire(true, settings, 1_000);
            host.dispatch_notifications(&recorded, 2_000);
            play_alert_sounds(&events, &recorded, 2_000);
            assert_eq!(recorded.chimes(), vec![false]);
            assert_eq!(
                recorded.played(),
                Vec::new(),
                "the master switch is the master"
            );
        }

        /// The sound is decided when the alert fires and travels on the trigger, so what happens to
        /// the alert afterwards cannot make the notification chime over the WAV that played.
        #[test]
        fn a_deleted_alert_does_not_bring_the_chime_back() {
            let recorded = Recording::default();
            let (mut host, events, store) = fire(true, AlertNotificationSettings::default(), 1_000);
            play_alert_sounds(&events, &recorded, 2_000);
            store
                .enqueue_alert_command(&AlertRuntimeCommand::new(
                    AlertRuntimeCommandPayload::Delete(events[0].alert_id),
                    1_500,
                ))
                .expect("queue");
            host.drain_commands(&store, 1_500);
            assert!(host.snapshot().alerts.is_empty(), "the alert is gone");
            host.dispatch_notifications(&recorded, 2_000);
            assert_eq!(recorded.played(), vec![BELL_TWICE]);
            assert_eq!(recorded.chimes(), vec![false], "one sound, never two");
        }
    }
}
