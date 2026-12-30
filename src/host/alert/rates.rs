//! What a US dollar is worth in the other currencies a price alert can be set in, read off the
//! caller's thread by whichever process judges the alerts: the app or the login item.

use crate::model::alert::AlertCurrency;
use crate::model::portfolio::PortfolioCurrency;
use crate::service::fx::FxRateService;
use crate::service::work_queue;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// Every currency but the dollar, with its name for the rate service.
const CURRENCIES: [(AlertCurrency, PortfolioCurrency); 4] = [
    (AlertCurrency::Eur, PortfolioCurrency::Eur),
    (AlertCurrency::Gbp, PortfolioCurrency::Gbp),
    (AlertCurrency::Jpy, PortfolioCurrency::Jpy),
    (AlertCurrency::Chf, PortfolioCurrency::Chf),
];
const REFRESH: Duration = Duration::from_secs(3600);
/// With a currency missing, its alerts are not judged at all: the computer was offline, say.
const RETRY: Duration = Duration::from_secs(60);

type Rates = HashMap<AlertCurrency, f64>;

pub struct AlertRates {
    read: Arc<dyn Fn() -> Rates + Send + Sync>,
    rates: Rates,
    receiver: Option<Receiver<Rates>>,
    due: Option<Instant>,
}

impl AlertRates {
    pub fn new(service: Arc<FxRateService>) -> Self {
        // The service itself keeps serving the last rates for five days when a fetch fails, so a
        // currency it leaves out has no usable rate.
        Self::reading(move || {
            CURRENCIES
                .into_iter()
                .filter_map(|(currency, code)| {
                    let rate = service.rate(PortfolioCurrency::Usd, code)?;
                    Some((currency, rate))
                })
                .collect()
        })
    }

    fn reading(read: impl Fn() -> Rates + Send + Sync + 'static) -> Self {
        Self {
            read: Arc::new(read),
            rates: Rates::new(),
            receiver: None,
            due: None,
        }
    }

    pub fn rates(&self) -> &Rates {
        &self.rates
    }

    /// Takes a finished fetch's rates. True when new rates came in.
    pub fn poll(&mut self) -> bool {
        let Some(receiver) = &self.receiver else {
            return false;
        };
        let answer = match receiver.try_recv() {
            Ok(rates) => Some(rates),
            Err(mpsc::TryRecvError::Disconnected) => None,
            Err(mpsc::TryRecvError::Empty) => return false,
        };
        self.receiver = None;
        let complete = answer
            .as_ref()
            .is_some_and(|rates| rates.len() == CURRENCIES.len());
        self.due = Some(Instant::now() + if complete { REFRESH } else { RETRY });
        let Some(rates) = answer.filter(|rates| *rates != self.rates) else {
            return false;
        };
        self.rates = rates;
        true
    }

    /// Starts a fetch, unless one is running or the last one still holds.
    pub fn refresh_if_stale(&mut self) {
        if self.receiver.is_some() || self.due.is_some_and(|due| Instant::now() < due) {
            return;
        }
        let read = Arc::clone(&self.read);
        let (sender, receiver) = mpsc::channel();
        work_queue::submit(move || {
            let _ = sender.send(read());
        });
        self.receiver = Some(receiver);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn answered(feed: &mut AlertRates) -> bool {
        feed.refresh_if_stale();
        let mut news = false;
        work_queue::wait_until("the rates never came", || {
            news = feed.poll();
            feed.receiver.is_none()
        });
        news
    }

    #[test]
    fn rates_missing_while_offline_are_asked_for_again_soon_and_whole_ones_hourly() {
        let online = Arc::new(AtomicBool::new(false));
        let mut feed = AlertRates::reading({
            let online = Arc::clone(&online);
            move || {
                CURRENCIES
                    .into_iter()
                    .filter(|_| online.load(Ordering::Relaxed))
                    .map(|(currency, _)| (currency, 0.9))
                    .collect()
            }
        });
        assert!(!answered(&mut feed));
        let wait = |feed: &AlertRates| feed.due.unwrap().duration_since(Instant::now());
        assert!(wait(&feed) <= RETRY);
        feed.refresh_if_stale();
        assert!(feed.receiver.is_none(), "not on every frame");

        online.store(true, Ordering::Relaxed);
        feed.due = Some(Instant::now());
        assert!(answered(&mut feed));
        assert_eq!(feed.rates().len(), CURRENCIES.len());
        assert!(wait(&feed) > RETRY);
        feed.due = Some(Instant::now());
        assert!(!answered(&mut feed), "the same rates are no news");
    }
}
