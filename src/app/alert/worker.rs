//! A price worker with no dependency on the frame rate or a GUI lock.
//! The same runner is also used in the separate background process.
use super::SharedFxRates;
use super::registration::AlertRegistration;
use super::trail::PriceTrails;
use crate::clock::now_ms;
use crate::host::alert::AlertHost;
use crate::host::alert::activity::AlertActivity;
use crate::host::alert::runtime::{AlertRuntimeRunner, GuiRuntimeDecision};
use crate::model::alert::{
    AlertNotificationSettings, AlertRuntimeOwner, AlertServiceState, AlertTriggerEvent,
};
use crate::service::sound::SystemSounder;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::ui::alert::banner::{MarketContext, SharedAlertBanner};
use eframe::egui;
use local_charts_market_core::lock::lock;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(super) struct Inputs {
    pub view: Arc<Mutex<AlertHost>>,
    pub registration: AlertRegistration,
    pub ui_store: SharedStore,
    pub book: WatchlistQuoteBook,
    pub coordinator: WatchlistQuoteCoordinator,
    pub banner: SharedAlertBanner,
    pub rates: SharedFxRates,
    pub ctx: egui::Context,
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    flush: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    needs_rates: AtomicBool,
    refresh_rates: AtomicBool,
}

pub(super) struct PriceWorker {
    control: Arc<Control>,
    handle: JoinHandle<()>,
}

impl Drop for PriceWorker {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        self.handle.thread().unpark();
    }
}

impl PriceWorker {
    pub(super) fn start(inputs: Inputs) -> Option<Self> {
        let control = Arc::new(Control::default());
        let flags = control.clone();
        let view = inputs.view.clone();
        match thread::Builder::new()
            .name("price-alerts".into())
            .spawn(move || inputs.run(&flags))
        {
            Ok(handle) => Some(Self { control, handle }),
            Err(error) => {
                lock(&view).report_error(error.to_string());
                None
            }
        }
    }

    /// The GUI mirror never holds the latest price. Let its owner save before
    /// shutdown without blocking the UI indefinitely if a service hangs.
    pub(super) fn flush(&self) {
        if self.stopped() {
            return;
        }
        let (complete, done) = std::sync::mpsc::channel();
        *lock(&self.control.flush) = Some(complete);
        self.handle.thread().unpark();
        let _ = done.recv_timeout(Duration::from_secs(1));
    }

    pub(super) fn stopped(&self) -> bool {
        self.handle.is_finished()
    }

    pub(super) fn refresh_rates(&self) {
        self.control.refresh_rates.store(true, Ordering::Release);
        self.handle.thread().unpark();
    }

    pub(super) fn needs_rates(&self) -> bool {
        self.control.needs_rates.load(Ordering::Acquire)
    }
}

#[derive(Clone)]
struct Cards {
    banner: SharedAlertBanner,
    ctx: egui::Context,
    book: WatchlistQuoteBook,
    trails: Arc<Mutex<PriceTrails>>,
}

impl Cards {
    fn show(&self, events: &[AlertTriggerEvent], settings: &AlertNotificationSettings, now: i64) {
        for event in events {
            let key = event.asset.key();
            let market = MarketContext {
                change_percent: self
                    .book
                    .get_by_key(&key)
                    .and_then(|q| q.shown().change_percent),
                trail: lock(&self.trails).of(&key, event.observed_value),
            };
            if self.banner.show_price(event, market, settings, now) {
                self.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }
}

impl Inputs {
    fn run(self, flags: &Control) {
        let store = loop {
            if flags.stop.load(Ordering::Acquire) {
                return;
            }
            let result = lock(&self.ui_store).alert_connection();
            match result {
                Ok(store) => break store,
                Err(error) => {
                    lock(&self.view).report_error(error.to_string());
                    self.ctx.request_repaint_of(egui::ViewportId::ROOT);
                    thread::park_timeout(Duration::from_secs(1));
                }
            }
        };
        let mut host = AlertHost::load(&lock(&store), now_ms());
        host.watch_view();
        let mut runner = AlertRuntimeRunner::new(AlertRuntimeOwner::App);
        let mut activity = AlertActivity::default();
        let mut rates = self.rates.with(Clone::clone).unwrap_or_default();
        let cards = Cards {
            banner: self.banner.clone(),
            ctx: self.ctx.clone(),
            book: self.book.clone(),
            trails: Default::default(),
        };
        let announcer = cards.clone();
        runner.on_committed(Box::new(move |events, settings, now| {
            announcer.show(events, settings, now)
        }));
        let mut generation = None;
        let mut last_read = i64::MIN / 2;
        while !flags.stop.load(Ordering::Acquire) {
            let now = now_ms();
            if flags.refresh_rates.swap(false, Ordering::AcqRel) {
                rates = self.rates.with(Clone::clone).unwrap_or_default();
                runner.invalidate_quotes();
            }
            let mut turn = self.registration.decide(host.health(), now);
            let owning = turn.decision == GuiRuntimeDecision::Foreground && turn.owns_lease;
            if owning {
                if turn.took_lease {
                    runner.resume();
                    generation = None;
                    let mut events = host.reload_from_store(&lock(&store), now);
                    events.retain(|e| !e.delivery.pending_dispatch);
                    cards.show(&events, host.settings(), now);
                }
                let state = if !cfg!(windows) && turn.service_state == AlertServiceState::Enabled {
                    AlertServiceState::Disabled
                } else {
                    turn.service_state
                };
                runner.tick(
                    &mut host,
                    &store,
                    &self.book,
                    &self.coordinator,
                    self.registration.notifier().as_ref(),
                    &SystemSounder,
                    &rates,
                    state,
                    now,
                );
                if generation != Some(host.demand_revision()) {
                    generation = Some(host.demand_revision());
                    flags
                        .needs_rates
                        .store(host.needs_rates(), Ordering::Release);
                    activity.sync(usize::from(host.watching()));
                }
            } else {
                activity.sync(0);
                runner.suspend_quotes(&self.book, &self.coordinator);
                if let Some(lease) = turn.released.take() {
                    // The next owner reads immediately after acquiring this lock.
                    // Keep it through a failed commit, and retry before reloading.
                    if !host.save_if_dirty(&lock(&store)) {
                        lock(&self.registration.runtime_control).lease = Some(lease);
                        if host.publish_view(&self.view, &lock(&store), now) {
                            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
                        }
                        thread::park_timeout(Duration::from_millis(100));
                        continue;
                    }
                    drop(lease);
                }
                if !(0..500).contains(&now.saturating_sub(last_read)) {
                    last_read = now;
                    let events = host.reload_from_store(&lock(&store), now);
                    cards.show(&events, host.settings(), now);
                }
            }
            if host.publish_view(&self.view, &lock(&store), now) {
                self.ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            {
                let mut trails = lock(&cards.trails);
                if trails.is_due(now) {
                    trails.record(now, host.watched_markets(), |key| {
                        self.book.get_by_key(key).and_then(|q| q.last)
                    });
                }
            }
            let flush = lock(&flags.flush).take();
            if let Some(complete) = flush {
                if owning {
                    host.save_if_dirty(&lock(&store));
                }
                let _ = complete.send(());
            }
            drop(turn);
            thread::park_timeout(Duration::from_millis(100));
        }
        runner.suspend_quotes(&self.book, &self.coordinator);
        if self.registration.owns_lease() {
            host.save_if_dirty(&lock(&store));
        }
    }
}

#[cfg(test)]
#[path = "latency.rs"]
mod latency;
