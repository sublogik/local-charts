//! Twelve Data: US shares and funds, currency pairs, metals, energies and coins on one key
//! (Settings ▸ Market Data ▸ Twelve Data), which the free plan gives for nothing: 8 credits a minute and 800 a
//! day, the US markets, currency pairs and coins. Its socket is a Pro plan's, so charts and
//! watchlists poll, within the budget the plan says (`Pace::TwelveData`).
//!
//! Its concerns are beside this file: `klines` (candles), `catalog` (the market lists and the
//! search over them), `wire` (the key, the host, the budget and what the statuses mean) and
//! `quotes` (watchlist prices).

mod catalog;
mod klines;
mod quotes;
mod wire;

use self::catalog::Listed;
use self::wire::{Api, FREE_PER_MINUTE};
use super::catalog::Catalog;
use super::ports::clock::Clock;
use super::ports::context::MarketContext;
use super::ports::credentials::Credentials;
use super::ports::http::Pace;
use super::venue::Venue;
use super::venue::candles::Candles;
use super::venue::info::{Caching, VenueInfo};
use super::venue::quotes::QuoteSource;
use super::venue::search::{NamedAssets, SymbolSearch};
use crate::error::ProviderError;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Listing};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const PLAN_RETRY_MS: i64 = 60_000;

struct InFlight {
    key: String,
    id: u64,
}

#[derive(Default)]
struct PlanState {
    generation: u64,
    next_probe: u64,
    last_key: Option<String>,
    ok_for_key: Option<String>,
    retry_after_ms: Option<i64>,
    in_flight: Option<InFlight>,
}

struct PlanGuard<'a> {
    plan: &'a Mutex<PlanState>,
    done: &'a Condvar,
    probe_id: u64,
    active: bool,
}

impl PlanGuard<'_> {
    fn finish(&mut self, state: &mut PlanState) {
        self.active = false;
        if state
            .in_flight
            .as_ref()
            .is_some_and(|slot| slot.id == self.probe_id)
        {
            state.in_flight = None;
            self.done.notify_all();
        }
    }
}

impl Drop for PlanGuard<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut state = lock(self.plan);
        self.finish(&mut state);
    }
}

pub struct TwelveData {
    api: Api,
    clock: Arc<dyn Clock>,
    credentials: Arc<dyn Credentials>,
    /// Every market the lists name, the same for every key, downloaded at most once a day.
    catalog: Catalog<Listed>,
    /// Which key's plan has been read, whether a probe is running, and when to retry a failure.
    plan: Mutex<PlanState>,
    plan_done: Condvar,
}

impl TwelveData {
    pub fn new(context: &MarketContext) -> Self {
        Self {
            api: Api::new(context.http.clone()),
            clock: context.clock.clone(),
            credentials: context.credentials.clone(),
            catalog: Catalog::new(
                Listing::spot(DataSource::TwelveData),
                "catalog_twelvedata",
                context,
            ),
            plan: Mutex::new(PlanState::default()),
            plan_done: Condvar::new(),
        }
    }

    /// Settings ▸ Market Data ▸ Twelve Data ▸ Test Connection: the plan of the saved key, which only a key
    /// that is accepted can read.
    pub fn test_connection(&self) -> Result<(), ProviderError> {
        let key = self.credentials.twelvedata().ok_or(ProviderError::new(
            DataSource::TwelveData,
            crate::error::ErrorKind::MissingKey,
        ))?;
        self.read_plan_for(&key, true)
    }

    fn read_plan_for(&self, key: &str, force: bool) -> Result<(), ProviderError> {
        let (generation, probe_id) = {
            let mut state = lock(&self.plan);
            loop {
                if self.credentials.twelvedata().as_deref() != Some(key) {
                    drop(state);
                    return if force {
                        self.api.read_plan(key).map(|_| ())
                    } else {
                        Ok(())
                    };
                }
                let now = self.clock.now_ms();
                if state.last_key.as_deref() != Some(key) {
                    state.generation = state.generation.wrapping_add(1);
                    state.last_key = Some(key.to_owned());
                    state.ok_for_key = None;
                    state.retry_after_ms = None;
                    state.in_flight = None;
                    self.api.reset_plan();
                    self.plan_done.notify_all();
                }
                if !force
                    && (state.ok_for_key.as_deref() == Some(key)
                        || state.retry_after_ms.is_some_and(|until| now < until))
                {
                    return Ok(());
                }
                if state.in_flight.as_ref().is_some_and(|slot| slot.key == key) {
                    let waited_gen = state.generation;
                    state = self
                        .plan_done
                        .wait(state)
                        .unwrap_or_else(|poison| poison.into_inner());
                    if state.generation != waited_gen {
                        drop(state);
                        return if force {
                            self.api.read_plan(key).map(|_| ())
                        } else {
                            Ok(())
                        };
                    }
                    continue;
                }
                state.next_probe = state.next_probe.wrapping_add(1);
                let probe_id = state.next_probe;
                state.in_flight = Some(InFlight {
                    key: key.to_owned(),
                    id: probe_id,
                });
                break (state.generation, probe_id);
            }
        };
        let mut guard = PlanGuard {
            plan: &self.plan,
            done: &self.plan_done,
            probe_id,
            active: true,
        };
        let result = self.api.read_plan(key);
        let mut state = lock(&self.plan);
        if state.generation == generation {
            match &result {
                Ok(limit) => {
                    self.api.set_plan(*limit);
                    state.ok_for_key = Some(key.to_owned());
                    state.retry_after_ms = None;
                }
                Err(_) => {
                    state.ok_for_key = None;
                    state.retry_after_ms = Some(self.clock.now_ms() + PLAN_RETRY_MS);
                }
            }
        }
        guard.finish(&mut state);
        drop(state);
        drop(guard);
        result.map(|_| ())
    }
}

static INFO: VenueInfo = VenueInfo {
    id: DataSource::TwelveData,
    // A series is asked for again only when a chart needs newer bars: every request is a credit.
    caching: Caching::Always(Duration::from_secs(30)),
    pace: Some(Pace::TwelveData {
        per_minute: FREE_PER_MINUTE,
    }),
};

impl Venue for TwelveData {
    fn info(&self) -> &'static VenueInfo {
        &INFO
    }

    fn candles(&self) -> Candles<'_> {
        Candles::Ranged(self)
    }

    fn search(&self) -> &dyn SymbolSearch {
        self
    }

    fn quotes(&self) -> Option<&dyn QuoteSource> {
        Some(self)
    }

    fn asset_names(&self) -> Option<&dyn NamedAssets> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_or_superseded_plan_guard_never_clears_a_newer_same_key_probe() {
        let plan = Mutex::new(PlanState {
            generation: 1,
            next_probe: 1,
            last_key: Some("same-key".to_owned()),
            in_flight: Some(InFlight {
                key: "same-key".to_owned(),
                id: 1,
            }),
            ..Default::default()
        });
        let done = Condvar::new();
        let mut first = PlanGuard {
            plan: &plan,
            done: &done,
            probe_id: 1,
            active: true,
        };
        {
            let mut state = lock(&plan);
            first.finish(&mut state);
            assert!(state.in_flight.is_none());
            state.next_probe = 2;
            state.in_flight = Some(InFlight {
                key: "same-key".to_owned(),
                id: 2,
            });
        }
        // Dropping the finished guard must not release the next same-key probe at the same generation.
        drop(first);
        assert_eq!(lock(&plan).in_flight.as_ref().map(|slot| slot.id), Some(2));

        // Even an active guard for an older probe_id (e.g. unwinding after supersession) cannot clear slot 2.
        let stale = PlanGuard {
            plan: &plan,
            done: &done,
            probe_id: 1,
            active: true,
        };
        drop(stale);
        assert_eq!(lock(&plan).in_flight.as_ref().map(|slot| slot.id), Some(2));

        // Dropping the active guard that owns slot 2 still clears it on unwind.
        let second = PlanGuard {
            plan: &plan,
            done: &done,
            probe_id: 2,
            active: true,
        };
        drop(second);
        assert!(lock(&plan).in_flight.is_none());
    }

    #[test]
    fn forced_same_key_probes_serialize_and_publish_the_latest_plan() {
        use crate::ports::fakes::Rig;
        use crate::ports::http::{Answer, Error, Http, Request};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;

        struct SequentialPlans {
            calls: AtomicUsize,
            second_started: mpsc::Sender<()>,
            release_second: Mutex<Option<mpsc::Receiver<()>>>,
            third_started: mpsc::Sender<()>,
        }
        impl Http for SequentialPlans {
            fn get(&self, request: &Request<'_>) -> Result<String, Error> {
                assert!(request.url.ends_with("/api_usage"));
                match self.calls.fetch_add(1, Ordering::SeqCst) {
                    0 => Ok(r#"{"plan_limit":16}"#.to_owned()),
                    1 => {
                        self.second_started.send(()).unwrap();
                        if let Some(rx) = lock(&self.release_second).take() {
                            rx.recv_timeout(Duration::from_secs(10)).unwrap();
                        }
                        Ok(r#"{"plan_limit":8}"#.to_owned())
                    }
                    2 => {
                        self.third_started.send(()).unwrap();
                        Ok(r#"{"plan_limit":56}"#.to_owned())
                    }
                    other => panic!("unexpected /api_usage call #{other}"),
                }
            }

            fn get_raw(&self, _: &Request<'_>) -> Result<Answer, Error> {
                unreachable!()
            }

            fn post_json(&self, _: &Request<'_>, _: &str) -> Result<Answer, Error> {
                unreachable!()
            }
        }

        let rig = Rig::new();
        let mut context = rig.context();
        let (second_tx, second_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (third_tx, third_rx) = mpsc::channel();
        context.http = Arc::new(SequentialPlans {
            calls: AtomicUsize::new(0),
            second_started: second_tx,
            release_second: Mutex::new(Some(release_rx)),
            third_started: third_tx,
        });
        let venue = TwelveData::new(&context);
        rig.credentials.save_twelvedata("same-key");

        venue.test_connection().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| venue.test_connection().unwrap());
            second_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            scope.spawn(|| venue.test_connection().unwrap());
            // The third probe must wait while the second probe holds the same-key slot.
            assert!(
                third_rx.recv_timeout(Duration::from_millis(80)).is_err(),
                "a concurrent same-key probe entered /api_usage while another was still in flight"
            );
            release_tx.send(()).unwrap();
            third_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        assert_eq!(venue.api.pace(), Pace::TwelveData { per_minute: 42 });
    }
}
