//! What a US dollar is worth in the other currencies a price alert can be set in.

use crate::host::alert::rates::AlertRates;
use crate::model::alert::AlertCurrency;
use crate::model::chart::currency::DisplayRates;
use crate::service::fx::FxRateService;
use crate::service::work_queue::{self, Pending};
use eframe::egui;
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The rates for the chart windows' and the Alerts window's price-alert sheets. Cheap to clone;
/// the window callbacks each hold one.
#[derive(Clone)]
pub(in crate::app) struct SharedFxRates {
    alerts: Arc<Mutex<HashMap<AlertCurrency, f64>>>,
    service: Arc<FxRateService>,
    display: Arc<Mutex<ChartFeed>>,
}

/// All chart windows share a single in-flight read. A display preference must never change
/// which alert prices are calculated or when their evaluator is invalidated.
#[derive(Default)]
struct ChartFeed {
    request: Option<Pending<DisplayRates>>,
    rates: DisplayRates,
    retry_after: Option<Instant>,
}

impl SharedFxRates {
    /// Runs `read` on the rates, unless they cannot be reached.
    pub(in crate::app) fn with<R>(
        &self,
        read: impl FnOnce(&HashMap<AlertCurrency, f64>) -> R,
    ) -> Option<R> {
        self.alerts.lock().ok().map(|rates| read(&rates))
    }

    fn set(&self, rates: &HashMap<AlertCurrency, f64>) {
        if let Ok(mut shared) = self.alerts.lock() {
            shared.clone_from(rates);
        }
    }

    /// Only a visible chart with a convertible, non-native scale calls this.
    pub(in crate::app) fn display(&self, ctx: &egui::Context) -> DisplayRates {
        let mut state = lock(&self.display);
        if let Some(answer) = state
            .request
            .as_mut()
            .and_then(|job| job.poll_or(|| DisplayRates::Unavailable))
        {
            state.request = None;
            state.rates = answer;
            state.retry_after = (answer == DisplayRates::Unavailable)
                .then(|| Instant::now() + Duration::from_secs(300));
        }
        if matches!(state.rates, DisplayRates::Ready(table) if table.is_fresh(crate::clock::now_ms()))
            || state
                .retry_after
                .is_some_and(|deadline| Instant::now() < deadline)
        {
            return state.rates;
        }
        if state.request.is_none() {
            let service = self.service.clone();
            state.request = Some(work_queue::start(Some(ctx.into()), move || {
                service
                    .chart_rates()
                    .map_or(DisplayRates::Unavailable, DisplayRates::Ready)
            }));
        }
        DisplayRates::Loading
    }
}

/// USD rates of the alert currencies, while an alert or an open sheet needs them. The app thread
/// reads its own copy; the windows read the shared one.
pub(in crate::app) struct AlertFxFeed {
    feed: AlertRates,
    shared: SharedFxRates,
}

impl AlertFxFeed {
    pub(in crate::app) fn new(service: Arc<FxRateService>) -> Self {
        Self {
            feed: AlertRates::new(service.clone()),
            shared: SharedFxRates {
                alerts: Default::default(),
                service,
                display: Default::default(),
            },
        }
    }

    pub(super) fn rates(&self) -> &HashMap<AlertCurrency, f64> {
        self.feed.rates()
    }

    pub(in crate::app) fn shared(&self) -> &SharedFxRates {
        &self.shared
    }

    /// Takes a finished fetch's rates. True when new rates came in.
    pub(super) fn poll(&mut self) -> bool {
        let news = self.feed.poll();
        if news {
            self.shared.set(self.feed.rates());
        }
        news
    }

    /// Starts a fetch, unless one is running or the last one still holds.
    pub(super) fn refresh_if_stale(&mut self) {
        self.feed.refresh_if_stale();
    }
}
