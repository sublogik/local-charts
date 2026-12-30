//! Exclusive ownership and the shared price-alert runtime loop used by both the GUI fallback and
//! the embedded login item. Pine uses a separate lease so it can share the GUI market data.

use crate::clock::now_ms;
use crate::host::alert::AlertHost;
use crate::host::alert::activity::AlertActivity;
use crate::host::alert::rates::AlertRates;
use crate::model::alert::{
    AlertCurrency, AlertRuntimeHealth, AlertRuntimeOwner, AlertServiceState, AlertTriggerEvent,
};
use crate::service::alert::macos_notifications::{Notifier, default_notifier};
use crate::service::custom::{self, away};
use crate::service::fx::FxRateService;
use crate::service::sound::Sounder;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::{self, SharedStore};
use local_charts_market::ports::series::SeriesLibrary;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub const HEARTBEAT_FRESH_MS: i64 = 5_000;
pub const AGENT_STARTUP_GRACE_MS: i64 = 3_000;
const ALERT_QUOTE_CONSUMER: u64 = u64::MAX - 1;

pub struct AlertRuntimeLease {
    file: File,
}

impl AlertRuntimeLease {
    pub fn try_acquire(directory: &Path) -> io::Result<Option<Self>> {
        Self::try_acquire_named(directory, "alert_runtime.lock")
    }

    pub(super) fn try_acquire_named(directory: &Path, name: &str) -> io::Result<Option<Self>> {
        std::fs::create_dir_all(directory)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join(name))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

impl Drop for AlertRuntimeLease {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuiRuntimeDecision {
    Agent,
    StartupGrace,
    Foreground,
}

pub fn agent_heartbeat_is_fresh(health: &AlertRuntimeHealth, now_ms: i64) -> bool {
    health.owner == AlertRuntimeOwner::Agent
        && health.heartbeat_ms.is_some_and(|heartbeat| {
            (0..=HEARTBEAT_FRESH_MS).contains(&now_ms.saturating_sub(heartbeat))
        })
}

/// The login item is running, and from another build than this app: it is what an update (or a
/// bundle dragged over the old one) left behind. It still reads its old bundle, which has moved
/// or is gone, so it cannot reach the shared Keychain access group or post notifications. Health
/// from before the agent reported its build (empty) counts as another build.
pub fn agent_is_stale(
    service_state: AlertServiceState,
    health: &AlertRuntimeHealth,
    now_ms: i64,
    own_build: &str,
) -> bool {
    service_state == AlertServiceState::Enabled
        && agent_heartbeat_is_fresh(health, now_ms)
        && health.build != own_build
}

pub fn gui_runtime_decision(
    service_state: AlertServiceState,
    health: &AlertRuntimeHealth,
    now_ms: i64,
    registration_attempted_at_ms: i64,
) -> GuiRuntimeDecision {
    if service_state == AlertServiceState::Enabled && agent_heartbeat_is_fresh(health, now_ms) {
        GuiRuntimeDecision::Agent
    } else if service_state == AlertServiceState::Enabled
        && (0..AGENT_STARTUP_GRACE_MS)
            .contains(&now_ms.saturating_sub(registration_attempted_at_ms))
    {
        GuiRuntimeDecision::StartupGrace
    } else {
        GuiRuntimeDecision::Foreground
    }
}

type Announce =
    Box<dyn Fn(&[AlertTriggerEvent], &crate::model::alert::AlertNotificationSettings, i64) + Send>;

pub struct AlertRuntimeRunner {
    announce: Option<Announce>,
    owner: AlertRuntimeOwner,
    refresh_quotes: bool,
    unconfirmed: HashSet<String>,
    demand: Option<u64>,
    updates: Option<std::sync::mpsc::Receiver<crate::service::alert::inbox::Update>>,
    last_tick_ms: i64,
    history: super::history::History,
    lines: crate::service::alert::gateway::Lines,
    live_trades: HashMap<String, i64>,
}

impl AlertRuntimeRunner {
    pub fn new(owner: AlertRuntimeOwner) -> Self {
        Self {
            owner,
            announce: None,
            refresh_quotes: true,
            unconfirmed: HashSet::new(),
            demand: None,
            updates: None,
            last_tick_ms: i64::MIN / 2,
            history: Default::default(),
            lines: Default::default(),
            live_trades: HashMap::new(),
        }
    }

    pub fn suspend_quotes(
        &mut self,
        book: &WatchlistQuoteBook,
        quote_coordinator: &WatchlistQuoteCoordinator,
    ) {
        if self.updates.take().is_some() {
            book.alerts().stop();
            self.lines.replace(book, &mut Vec::new());
            quote_coordinator.release(ALERT_QUOTE_CONSUMER);
        }
    }

    pub(crate) fn on_committed(&mut self, announce: Announce) {
        self.announce = Some(announce);
    }

    pub fn resume(&mut self) {
        self.history = Default::default();
        self.live_trades.clear();
        self.unconfirmed.clear();
        self.demand = None;
        self.updates = None;
        self.last_tick_ms = i64::MIN / 2;
        self.invalidate_quotes();
    }

    pub fn invalidate_quotes(&mut self) {
        self.refresh_quotes = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        host: &mut AlertHost,
        store_handle: &SharedStore,
        quote_book: &WatchlistQuoteBook,
        quote_coordinator: &WatchlistQuoteCoordinator,
        notifier: &dyn Notifier,
        sounder: &dyn Sounder,
        rates: &HashMap<AlertCurrency, f64>,
        service_state: AlertServiceState,
        now_ms: i64,
    ) -> Vec<AlertTriggerEvent> {
        let maintenance = !(0..1_000).contains(&now_ms.saturating_sub(self.last_tick_ms));
        if host.load_error.is_some() {
            host.reload_from_store(&lock(store_handle), now_ms);
            if host.load_error.is_some() {
                return Vec::new();
            }
        }
        // A committed, interrupted dispatch precedes any later edit or clear.
        // A failed commit keeps its inputs until it succeeds.
        if !host.pending_dispatch.is_empty() || host.save_error.is_some() {
            return self.publish(host, store_handle, notifier, sounder, now_ms);
        }
        if maintenance {
            self.last_tick_ms = now_ms;

            let requests_authorization = host.drain_commands(&lock(store_handle), now_ms);
            if host.load_error.is_some() {
                self.last_tick_ms = i64::MIN / 2;
                return Vec::new();
            }
            if requests_authorization {
                let _ = notifier.request_authorization();
            }
            if self.demand != Some(host.engine.demand_revision) {
                let mut instruments = host.active_instruments();
                let keys: std::collections::HashSet<_> =
                    instruments.iter().map(InstrumentId::key).collect();
                self.live_trades.retain(|key, _| keys.contains(key));
                if self.updates.is_none() {
                    let thread = std::thread::current();
                    self.updates = Some(quote_book.alerts().listen(
                        keys,
                        crate::service::notify::Notify::new(move || thread.unpark()),
                    ));
                } else {
                    quote_book.alerts().update(keys);
                }
                self.lines.replace(quote_book, &mut instruments);
                quote_coordinator.set_demand(ALERT_QUOTE_CONSUMER, instruments, true);
                self.history.sync(host);
                self.demand = Some(host.engine.demand_revision);
                self.refresh_quotes = true;
            }
            // An unrequested market's last price can still be in the book.
            // Reconsider that standing price only once its supplier has answered.
            let unconfirmed = quote_coordinator.unconfirmed();
            self.refresh_quotes |= !self.unconfirmed.is_subset(&unconfirmed);
            self.unconfirmed = unconfirmed;
            self.lines.poll(ALERT_QUOTE_CONSUMER);
            self.history.poll(host, now_ms);
            host.update_health(AlertRuntimeHealth {
                owner: self.owner,
                service_state,
                heartbeat_ms: Some(now_ms),
                notification_permission: notifier.permission(),
                providers: quote_coordinator.provider_health(),
                unreconciled_gaps: self.history.gaps(),
                live_trades: self.live_trades.clone(),
                build: crate::build_info::BUILD_ID.to_owned(),
            });
        }

        let mut events = Vec::new();
        if let Some(updates) = &self.updates {
            // Bound a turn, not the inbox. A busy market must not indefinitely
            // delay the checkpoint and delivery of an earlier trigger.
            let mut count = 0;
            for (key, quote, streamed) in updates.try_iter().take(512) {
                let time = host.evaluate_quote(&key, &quote, rates, now_ms, &mut events, false);
                if streamed && let Some(time) = time {
                    self.live_trades
                        .entry(key)
                        .and_modify(|t| *t = (*t).max(time))
                        .or_insert(time);
                }
                count += 1;
            }
            if count == 512 {
                // Do not look at the book's newest price ahead of queued trades.
                std::thread::current().unpark();
                host.pending_dispatch.extend(events);
                return self.publish(host, store_handle, notifier, sounder, now_ms);
            }
        }
        if self.refresh_quotes {
            self.refresh_quotes = false;
            events.extend(host.evaluate_confirmed(quote_book, &self.unconfirmed, rates, now_ms));
        }
        host.pending_dispatch.extend(events);
        if maintenance || host.engine.unsaved().is_urgent() || !host.pending_dispatch.is_empty() {
            return self.publish(host, store_handle, notifier, sounder, now_ms);
        }
        // A stream can wake us between maintenance ticks. Checkpoint its order without
        // scanning pending notifications or rewriting the full alert on every trade.
        if !host.engine.positions.is_empty() {
            host.save_due(&lock(store_handle), now_ms);
        }
        Vec::new()
    }

    fn publish(
        &self,
        host: &mut AlertHost,
        store_handle: &SharedStore,
        notifier: &dyn Notifier,
        sounder: &dyn Sounder,
        now_ms: i64,
    ) -> Vec<AlertTriggerEvent> {
        if !host.save_due(&lock(store_handle), now_ms) {
            return Vec::new();
        }
        let events = host.take_dispatches();
        super::play_alert_sounds(&events, sounder, now_ms);
        if !events.is_empty() {
            if let Some(announce) = &self.announce {
                announce(&events, host.settings(), now_ms);
            }
            let store = lock(store_handle);
            host.receive_events(&events, &store, now_ms);
            host.dispatch_webhooks(&events, &store, store_handle, now_ms);
        }
        host.dispatch_notifications(notifier, now_ms);
        host.save_due(&lock(store_handle), now_ms);
        events
    }
}

/// How often the alert service looks at what the user's own data needs of it.
const DATA_LOOK_MS: i64 = 1_000;

/// The user's own data in the alert service: the series the app saved, so that their quotes can be
/// read, and the reading of their files while the app is closed ([`away`]).
#[derive(Default)]
struct OwnData {
    reader: away::AwayReader,
    looked_at: Option<i64>,
}

impl OwnData {
    fn follow(
        &mut self,
        directory: &Path,
        store: &SharedStore,
        alerts_on: &[InstrumentId],
        now_ms: i64,
    ) {
        if self
            .looked_at
            .is_some_and(|at| (0..DATA_LOOK_MS).contains(&now_ms.saturating_sub(at)))
        {
            return;
        }
        self.looked_at = Some(now_ms);
        let (series, sources) = {
            let store = lock(store);
            (store.data_series(), store.data_sources())
        };
        if *custom::library().definitions() != *series {
            custom::set_definitions(series.clone());
        }
        let symbols: Vec<String> = alerts_on
            .iter()
            .flat_map(|instrument| instrument.source.own_series(&instrument.symbol))
            .collect();
        let open = away::app_is_open(directory);
        let mut symbols = symbols;
        if !open {
            for alert in lock(store)
                .pine_subscriptions_cached()
                .iter()
                .filter(|a| a.is_active() && a.snapshot.is_some())
            {
                let key = crate::model::chart::session_choice::split(&alert.symbol_key).0;
                if let Some((source, symbol)) = local_charts_market_core::market::venue::resolve(
                    key,
                    local_charts_market_core::DataSource::Alpaca,
                ) {
                    symbols.extend(source.own_series(&symbol));
                }
            }
        }
        self.reader.follow(open, sources, &series, &symbols);
    }
}

pub fn run_alert_agent() -> Result<(), Box<dyn std::error::Error>> {
    let directory =
        crate::paths::data_dir().ok_or("cannot locate the application data directory")?;
    // On Windows one lightweight waiter lives for the lifetime of the
    // desktop process. Opening the app ends the active process, including
    // all of its provider sockets. A fresh waiter has no open database,
    // workers or Gateway connection until it wins the runtime lease.
    #[cfg(windows)]
    let Some(waiter) = AlertRuntimeLease::try_acquire_named(&directory, "alert_wait.lock")? else {
        return Ok(());
    };
    let _lease = loop {
        #[cfg(windows)]
        {
            if !crate::service::alert::startup::native::permitted() {
                return Ok(());
            }
            if away::app_is_open(&directory) {
                std::thread::park_timeout(Duration::from_millis(150));
                continue;
            }
        }
        if let Some(lease) = AlertRuntimeLease::try_acquire(&directory)? {
            break lease;
        }
        std::thread::park_timeout(Duration::from_millis(100));
    };
    #[cfg(windows)]
    drop(waiter);
    let store = store::open_default()?;
    #[cfg(windows)]
    {
        if !crate::service::alert::startup::native::permitted() || away::app_is_open(&directory) {
            return Ok(());
        }
        crate::service::ibkr::load_for_alerts(&lock(&store));
    }
    // This process is separate from the app: it reads the proxy setting when it starts and
    // follows what the app saves after (`net::follow`, in the loop).
    crate::service::net::init(&lock(&store));
    let mut data = OwnData::default();
    data.follow(&directory, &store, &[], now_ms());
    // Notifications are worded here, in this process, so it reads the language the app saved and
    // follows a change made in Settings (`language.follow`, in the loop).
    let mut language = crate::host::language::Follower::start(&lock(&store));
    let quote_book = WatchlistQuoteBook::default();
    let quote_coordinator = WatchlistQuoteCoordinator::new(quote_book.clone(), Arc::new(|| {}));
    let notifier = default_notifier();
    // The agent plays an alert's own sound too, which is the case that matters when DegenView is
    // quit: the app is not there to play it.
    let sounder = crate::service::sound::SystemSounder;
    let _pine = super::pine_worker::PineWorker::start(store.clone(), notifier.clone(), None);
    let mut rates = AlertRates::new(Arc::new(FxRateService::live(
        crate::service::cache::disk::global().directory(crate::service::cache::disk::Kind::Fx),
    )));
    let mut host = {
        let store = lock(&store);
        AlertHost::load(&store, now_ms())
    };
    let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::Agent);
    // The agent runs with no window at all, which the system treats as a reason to nap it: it
    // holds an activity for as long as it has a price alert to judge (`PineWorker` holds its own).
    let mut activity = AlertActivity::default();

    let mut checked = None;
    let mut last_follow = i64::MIN / 2;
    loop {
        let now = now_ms();
        if checked.is_none_or(|t: std::time::Instant| t.elapsed() >= Duration::from_millis(100)) {
            checked = Some(std::time::Instant::now());
            #[cfg(windows)]
            if !crate::service::alert::startup::native::permitted() || away::app_is_open(&directory)
            {
                // Preserve even a non-triggering baseline for the next owner.
                finish_agent_handoff(&mut host, &store, wait_for_callbacks)?;
                return Ok(());
            }
        }
        if !(0..DATA_LOOK_MS).contains(&now.saturating_sub(last_follow)) {
            last_follow = now;
            crate::service::net::follow(&lock(&store));
            language.follow(&lock(&store));
            data.follow(&directory, &store, &host.active_instruments(), now);
            if host.needs_rates() {
                rates.refresh_if_stale();
            }
        }
        if rates.poll() {
            runner.invalidate_quotes();
        }
        runner.tick(
            &mut host,
            &store,
            &quote_book,
            &quote_coordinator,
            notifier.as_ref(),
            &sounder,
            rates.rates(),
            AlertServiceState::Enabled,
            now,
        );
        activity.sync(usize::from(host.watching()));
        wait_for_callbacks();
    }
}

#[cfg(any(windows, test))]
fn finish_agent_handoff(
    host: &mut AlertHost,
    store: &SharedStore,
    mut wait: impl FnMut(),
) -> io::Result<()> {
    // The next owner loads from disk as soon as we leave. An incomplete
    // read must never overwrite that state. Retrying save on such a host
    // cannot recover it, because the normal tick loop has already stopped.
    if host.load_error.is_some() {
        return Err(io::Error::other("Cannot hand off unreadable alert state"));
    }
    let started = std::time::Instant::now();
    let grace = Duration::from_millis(AGENT_STARTUP_GRACE_MS as u64);
    for attempt in 0.. {
        if host.save_if_dirty(&lock(store)) {
            return Ok(());
        }
        // Each Windows callback wait is 200 ms. Bound both early wakeups
        // and slow SQLite writes. A failed transaction leaves its commands
        // on disk for the desktop, which must still be able to take the lock.
        if attempt >= AGENT_STARTUP_GRACE_MS / 200 || started.elapsed() >= grace {
            return Err(io::Error::other(
                "Cannot save alerts before desktop handoff",
            ));
        }
        wait();
    }
    unreachable!()
}

#[cfg(target_os = "macos")]
fn wait_for_callbacks() {
    let limit = objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.2);
    objc2_foundation::NSRunLoop::currentRunLoop().runUntilDate(&limit);
}

#[cfg(not(target_os = "macos"))]
fn wait_for_callbacks() {
    std::thread::park_timeout(Duration::from_millis(200));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::alert::{
        AlertAsset, AlertCondition, AlertNotificationPermission, AlertNotificationSettings,
        AlertRuntimeCommand, AlertRuntimeCommandPayload, AlertRuntimeOwner, AlertSound,
        AlertSoundChoice, AlertSoundRepeat, PriceAlert,
    };
    use crate::model::watchlist::new_id;
    use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
    use crate::service::alert::macos_notifications::Notifier;
    use crate::service::watchlist_quotes::{Config, QuoteProvider, Supply};
    use crate::store::Store;
    use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
    use local_charts_market_core::{DataSource, InstrumentId, Listing};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    pub(crate) struct NoNetwork;

    impl QuoteProvider for NoNetwork {
        fn supply(&self, _: local_charts_market_core::Listing) -> Supply {
            Supply::Polled
        }

        fn quotes(
            &self,
            _: Listing,
            _: &[QuoteRequest],
        ) -> Result<Outcome, local_charts_market::error::ProviderError> {
            Ok(Outcome::default())
        }

        fn batch_size(&self, _: Listing) -> usize {
            usize::MAX
        }

        fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
            None
        }
    }

    #[derive(Default)]
    struct RecordingNotifier(AtomicUsize);

    impl Notifier for RecordingNotifier {
        fn deliver(
            &self,
            _: &crate::model::alert::notification::NotificationContent,
        ) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn permission(&self) -> AlertNotificationPermission {
            AlertNotificationPermission::Authorized
        }
    }

    /// What the agent asked a player to play, in order.
    #[derive(Default)]
    struct RecordingSounder(Mutex<Vec<AlertSoundChoice>>);

    impl RecordingSounder {
        fn played(&self) -> Vec<AlertSoundChoice> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Sounder for RecordingSounder {
        fn play(&self, _: crate::service::sound::Sound) {
            panic!("a price alert never plays a paper-fill sound");
        }

        fn play_alert(&self, choice: AlertSoundChoice) {
            self.0.lock().unwrap().push(choice);
        }
    }

    const BELL_THREE_TIMES: AlertSoundChoice = AlertSoundChoice {
        sound: AlertSound::Bell,
        repeat: AlertSoundRepeat::ThreeTimes,
    };

    /// The agent's state over one alert at 100 crossed by a quote of 110: its alert and notification
    /// settings queued for the owner, the shared store, and the quote book that fires it.
    fn agent_setup(
        settings: AlertNotificationSettings,
    ) -> (SharedStore, WatchlistQuoteBook, WatchlistQuoteCoordinator) {
        const T0: i64 = 1_700_000_000_000;
        let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let instrument = InstrumentId::new(DataSource::Binance, "BTCUSDT");
        let mut alert = PriceAlert::new(
            AlertAsset::new(instrument.clone(), "BTC", "Bitcoin"),
            AlertCondition::CrossesAbove { target: 100.0 },
            T0,
        );
        alert.sound_choice = Some(BELL_THREE_TIMES);
        {
            let store = store.lock().unwrap();
            store
                .enqueue_alert_command(&AlertRuntimeCommand::new(
                    AlertRuntimeCommandPayload::Save {
                        alert: Box::new(alert),
                        baseline: Some(90.0),
                    },
                    T0,
                ))
                .unwrap();
            store
                .enqueue_alert_command(&AlertRuntimeCommand::new(
                    AlertRuntimeCommandPayload::UpdateSettings(settings),
                    T0,
                ))
                .unwrap();
        }
        let book = WatchlistQuoteBook::default();
        book.apply(HashMap::from([(
            instrument.key(),
            WatchlistQuote {
                last: Some(110.0),
                timestamp_ms: Some(T0),
                freshness: Freshness::Live,
                ..Default::default()
            },
        )]));
        let coordinator = WatchlistQuoteCoordinator::with_provider(
            book.clone(),
            Arc::new(|| {}),
            Arc::new(NoNetwork),
            Config::default(),
        );
        (store, book, coordinator)
    }

    #[test]
    fn a_lease_is_exclusive_and_released_on_drop() {
        let directory = std::env::temp_dir().join(format!("degenview-lease-{}", new_id()));
        let first = AlertRuntimeLease::try_acquire(&directory)
            .unwrap()
            .expect("first owner");
        assert!(
            AlertRuntimeLease::try_acquire(&directory)
                .unwrap()
                .is_none()
        );
        drop(first);
        assert!(
            AlertRuntimeLease::try_acquire(&directory)
                .unwrap()
                .is_some()
        );
        let _ = std::fs::remove_file(directory.join("alert_runtime.lock"));
        let _ = std::fs::remove_dir(directory);
    }

    #[test]
    fn health_saved_before_the_build_field_reads_as_an_unknown_build() {
        let health: AlertRuntimeHealth =
            serde_json::from_str(r#"{"owner":"Agent","heartbeat_ms":5}"#).unwrap();
        assert_eq!(health.build, "");
        assert!(agent_is_stale(
            AlertServiceState::Enabled,
            &health,
            6,
            "abc"
        ));
    }

    #[test]
    fn a_fresh_agent_wins_then_stale_or_unavailable_falls_back() {
        let now = 20_000;
        let mut health = AlertRuntimeHealth {
            owner: AlertRuntimeOwner::Agent,
            heartbeat_ms: Some(now - 1_000),
            ..Default::default()
        };
        assert_eq!(
            gui_runtime_decision(AlertServiceState::Enabled, &health, now, now - 10_000),
            GuiRuntimeDecision::Agent
        );
        health.heartbeat_ms = Some(now - HEARTBEAT_FRESH_MS - 1);
        assert_eq!(
            gui_runtime_decision(AlertServiceState::Enabled, &health, now, now - 1_000),
            GuiRuntimeDecision::StartupGrace
        );
        assert_eq!(
            gui_runtime_decision(AlertServiceState::Enabled, &health, now, now - 10_000),
            GuiRuntimeDecision::Foreground
        );
        for state in [
            AlertServiceState::RequiresApproval,
            AlertServiceState::NotFound,
            AlertServiceState::Failed,
            AlertServiceState::Disabled,
            AlertServiceState::Unavailable,
        ] {
            assert_eq!(
                gui_runtime_decision(state, &health, now, now),
                GuiRuntimeDecision::Foreground
            );
        }
    }

    #[test]
    fn app_heartbeats_reach_the_view_without_invalidating_other_connections() {
        let t = 1_700_000_000_000;
        let path = std::env::temp_dir().join(format!("alerts-{}.sqlite", new_id()));
        let ui = Store::open(&path).unwrap();
        let store = ui.alert_connection().unwrap();
        let view = Mutex::new(AlertHost::load(&ui, t));
        let mut host = AlertHost::load(&lock(&store), t);
        host.watch_view();
        let (_, book, coordinator) = agent_setup(AlertNotificationSettings::default());
        let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::App);
        let stamp = ui.change_stamp().unwrap();
        for second in 0..=65 {
            let now = t + second * 1_000;
            runner.tick(
                &mut host,
                &store,
                &book,
                &coordinator,
                &RecordingNotifier::default(),
                &RecordingSounder::default(),
                &HashMap::new(),
                AlertServiceState::Disabled,
                now,
            );
            host.publish_view(&view, &lock(&store), now);
            assert_eq!(lock(&view).health().heartbeat_ms, Some(now));
            assert_eq!(ui.change_stamp(), Some(stamp), "idle second {second}");
        }
        drop(store);
        drop(ui);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn agent_handoff_releases_an_unreadable_snapshot_without_acknowledging_commands() {
        let t = 1_700_000_000_000;
        let (store, _, _) = agent_setup(AlertNotificationSettings::default());
        let mut host = AlertHost::load(&lock(&store), t);
        host.report_error("unreadable alert history".into());
        let before = lock(&store).pending_alert_commands().len();
        assert!(before > 0);
        let result = finish_agent_handoff(&mut host, &store, || panic!("retrying a blocked save"));
        assert!(result.is_err());
        assert_eq!(lock(&store).pending_alert_commands().len(), before);
        assert!(lock(&store).load_alert_snapshot().unwrap().is_none());
    }

    #[test]
    fn agent_handoff_retries_writes_but_yields_if_the_store_still_refuses_them() {
        let t = 1_700_000_000_000;
        let path = std::env::temp_dir().join(format!("alerts-{}.sqlite", new_id()));
        let store = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let command = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::ClearHistory, t);
        lock(&store).enqueue_alert_command(&command).unwrap();
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer
            .execute_batch(
                "CREATE TRIGGER reject_alert_revision BEFORE INSERT ON setting
            WHEN NEW.key = 'alert.revision' BEGIN SELECT RAISE(ABORT, 'save failed'); END;",
            )
            .unwrap();
        let mut host = AlertHost::load(&lock(&store), t);
        host.drain_commands(&lock(&store), t);
        let mut waits = 0;
        let result = finish_agent_handoff(&mut host, &store, || {
            waits += 1;
            assert!(waits <= 20, "the agent never lets go of the lease");
        });
        assert!(result.is_err());
        assert_eq!(lock(&store).pending_alert_commands().len(), 1);
        assert!(lock(&store).load_alert_snapshot().unwrap().is_none());
        // The next owner can still replay the command exactly once.
        let mut next = AlertHost::load(&lock(&store), t + 1);
        next.drain_commands(&lock(&store), t + 1);
        finish_agent_handoff(&mut next, &store, || {
            writer
                .execute_batch("DROP TRIGGER reject_alert_revision")
                .unwrap();
        })
        .unwrap();
        assert!(lock(&store).pending_alert_commands().is_empty());
        assert!(lock(&store).load_alert_snapshot().unwrap().is_some());
        drop(writer);
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn refused_commit_produces_no_effect_until_the_same_event_is_durable() {
        let t = 1_700_000_000_000;
        let (initial, book, coordinator) = agent_setup(AlertNotificationSettings::default());
        let path = std::env::temp_dir().join(format!("alerts-{}.sqlite", new_id()));
        let store = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        for command in lock(&initial).pending_alert_commands() {
            lock(&store).enqueue_alert_command(&command).unwrap();
        }
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer
            .execute_batch(
                "CREATE TRIGGER fail BEFORE INSERT ON alert_event
            BEGIN SELECT RAISE(ABORT, 'cannot write'); END;",
            )
            .unwrap();
        let mut host = AlertHost::load(&lock(&store), t - 1);
        let stale = AlertHost::load(&lock(&store), t - 1);
        let notifier = RecordingNotifier::default();
        let sounder = RecordingSounder::default();
        let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::App);
        let mut tick = |host: &mut AlertHost, at| {
            runner.tick(
                host,
                &store,
                &book,
                &coordinator,
                &notifier,
                &sounder,
                &HashMap::new(),
                AlertServiceState::Disabled,
                at,
            )
        };
        assert!(tick(&mut host, t).is_empty());
        assert!(host.load_error().is_some());
        assert!(sounder.played().is_empty());
        assert_eq!(notifier.0.load(Ordering::SeqCst), 0);
        assert!(lock(&store).load_alert_snapshot().unwrap().is_none());
        assert_eq!(lock(&store).pending_alert_commands().len(), 2);
        writer.execute_batch("DROP TRIGGER fail").unwrap();
        let event = tick(&mut host, t + 1).pop().unwrap();
        assert_eq!(event.timestamp_ms, t);
        assert!(host.load_error().is_none());
        assert!(tick(&mut host, t + 2_000).is_empty());
        assert_eq!(sounder.played().len(), 1);
        assert_eq!(notifier.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            AlertHost::load(&lock(&store), t + 3_000).unseen().count(),
            1
        );
        // The second host loaded before the first one won the lease.
        let mut stale = stale;
        stale.update_health(AlertRuntimeHealth {
            owner: AlertRuntimeOwner::Agent,
            ..Default::default()
        });
        assert!(!stale.save_if_dirty(&lock(&store)));
        let stored = lock(&store).load_alert_snapshot().unwrap().unwrap();
        assert_eq!(stored.history.len(), 1);
        assert_eq!(stored.history[0].id, event.id);
        assert!(!stored.history[0].delivery.pending_dispatch);
        assert_eq!(
            stored.history[0].delivery.state,
            crate::model::alert::AlertDeliveryState::Delivered
        );
        drop(writer);
        drop(store);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_restart_after_commit_delivers_even_with_no_new_quote() {
        let t = 1_700_000_000_000;
        let (store, book, coordinator) = agent_setup(AlertNotificationSettings::default());
        let mut host = AlertHost::load(&lock(&store), t - 1);
        host.drain_commands(&lock(&store), t);
        assert!(host.save_if_dirty(&lock(&store)));
        let events = host.evaluate_from_book_with_rates(&book, &HashMap::new(), t);
        assert!(host.save_if_dirty(&lock(&store)));
        drop(host);
        let notifier = RecordingNotifier::default();
        let sounder = RecordingSounder::default();
        for attempt in 0..2 {
            let mut next = AlertHost::load(&lock(&store), t + 60_000);
            let fired = AlertRuntimeRunner::new(AlertRuntimeOwner::Agent).tick(
                &mut next,
                &store,
                &WatchlistQuoteBook::default(),
                &coordinator,
                &notifier,
                &sounder,
                &HashMap::new(),
                AlertServiceState::Enabled,
                t + 60_000,
            );
            if attempt == 0 {
                assert_eq!(fired, events);
            } else {
                assert!(fired.is_empty());
            }
        }
        assert_eq!(sounder.played().len(), 1);
        assert_eq!(notifier.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn agent_only_crossing_persists_and_delivers_once() {
        const T0: i64 = 1_700_000_000_000;
        let (store, book, coordinator) = agent_setup(AlertNotificationSettings::default());
        let mut host = AlertHost::load(&store.lock().unwrap(), T0);
        let notifier = RecordingNotifier::default();
        let sounder = RecordingSounder::default();
        let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::Agent);
        let first = runner.tick(
            &mut host,
            &store,
            &book,
            &coordinator,
            &notifier,
            &sounder,
            &HashMap::new(),
            AlertServiceState::Enabled,
            T0,
        );
        assert_eq!(first.len(), 1);
        assert_eq!(
            sounder.played(),
            vec![BELL_THREE_TIMES],
            "the agent plays the alert's own sound with the app closed"
        );
        runner.tick(
            &mut host,
            &store,
            &book,
            &coordinator,
            &notifier,
            &sounder,
            &HashMap::new(),
            AlertServiceState::Enabled,
            T0 + 1_000,
        );
        assert_eq!(notifier.0.load(Ordering::SeqCst), 1);
        assert_eq!(sounder.played().len(), 1, "one trigger sounds once");
        let stored = store
            .lock()
            .unwrap()
            .load_alert_snapshot()
            .unwrap()
            .unwrap();
        assert_eq!(stored.history.len(), 1);
        assert_eq!(stored.health.owner, AlertRuntimeOwner::Agent);
        assert_eq!(stored.health.heartbeat_ms, Some(T0 + 1_000));
        assert!(store.lock().unwrap().pending_alert_commands().is_empty());
    }

    #[test]
    fn the_agent_stays_silent_when_the_master_sound_switch_is_off() {
        const T0: i64 = 1_700_000_000_000;
        let (store, book, coordinator) = agent_setup(AlertNotificationSettings {
            sound_enabled: false,
            ..Default::default()
        });
        let mut host = AlertHost::load(&store.lock().unwrap(), T0);
        let notifier = RecordingNotifier::default();
        let sounder = RecordingSounder::default();
        let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::Agent);
        let fired = runner.tick(
            &mut host,
            &store,
            &book,
            &coordinator,
            &notifier,
            &sounder,
            &HashMap::new(),
            AlertServiceState::Enabled,
            T0,
        );
        assert_eq!(fired.len(), 1, "the alert still fires");
        assert_eq!(notifier.0.load(Ordering::SeqCst), 1, "and still shows");
        assert!(
            sounder.played().is_empty(),
            "the global switch silences the alert's own sound too"
        );
    }
}
