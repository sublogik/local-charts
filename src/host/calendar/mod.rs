//! What charts and the calendar panel read the economic calendar through: what is held is shared by
//! every window. A chart asks each frame it marks releases and the panel each frame it is open;
//! enabled reminders also follow the current week. All three reuse held replies until stale.

#[cfg(test)]
mod tests;

use crate::clock::now_ms;
use crate::service::calendar;
use crate::service::notify::Notify;
use crate::service::work_queue::{self, Pending};
use eframe::egui;
use local_charts_calendar::bls::{BlsBreakdown, BlsError, BlsReport};
use local_charts_calendar::refresh::{COUNTRIES_FRESH_MS, Held, next_due};
use local_charts_calendar::{Country, EconomicEvent, Error};
use local_charts_market_core::lock::lock;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What is known of one BLS release breakdown.
#[derive(Clone, Default)]
pub struct BlsView {
    pub data: Option<Arc<BlsBreakdown>>,
    /// Why the last fetch failed; `data` still holds the last good breakdown if any.
    pub error: Option<BlsError>,
    pub loading: bool,
    pub answered: bool,
}

/// What is known of the calendar.
#[derive(Clone, Default)]
pub struct Calendar {
    pub events: Arc<Vec<EconomicEvent>>,
    /// Why the last fetch failed; the events are the last good ones.
    pub error: Option<Error>,
    /// Whether an answer, good or bad, has come at all.
    pub answered: bool,
}

/// One thing asked of the provider: what is held of it and the request under way.
#[derive(Default)]
struct Asked<T> {
    held: Held<T>,
    pending: Option<Pending<Result<T, Error>>>,
}

impl<T: Send + 'static> Asked<T> {
    fn poll(&mut self, now: i64, next_due: fn(&T, i64) -> i64) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        if let Some(answer) = pending.poll_or(|| Err(Error::Unreadable)) {
            self.pending = None;
            self.held.take(answer, now, next_due);
        }
    }
}

#[derive(Default)]
struct AskedBls {
    cache: calendar::bls::CacheEntry,
    pending: Option<Pending<Result<BlsBreakdown, BlsError>>>,
}

impl AskedBls {
    fn poll(&mut self, now: i64) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        if let Some(answer) = pending.poll_or(|| Err(BlsError::Unreadable)) {
            self.pending = None;
            self.cache.record(answer, now);
        }
    }

    fn view(&self) -> BlsView {
        BlsView {
            data: self.cache.data.as_ref().map(Arc::clone),
            error: self.cache.error.clone(),
            loading: self.pending.is_some(),
            answered: self.cache.answered,
        }
    }
}

#[derive(Default)]
struct State {
    /// The important releases of the whole window, for charts.
    marks: Asked<Vec<EconomicEvent>>,
    /// Every release of the weeks the panel has shown, by their Mondays.
    weeks: BTreeMap<i64, Asked<Vec<EconomicEvent>>>,
    countries: Asked<Vec<Country>>,
    /// Cached BLS release breakdowns, fetched lazily on drill-down.
    bls: BTreeMap<BlsReport, AskedBls>,
}

/// A cheap handle: clones share what is held.
#[derive(Clone, Default)]
pub struct CalendarHost {
    state: Arc<Mutex<State>>,
    viewers: Arc<Mutex<HashSet<egui::ViewportId>>>,
}

impl CalendarHost {
    /// The important releases, fetching again if stale. Remembers `ctx`'s window, which repaints
    /// when an answer comes and when the next one is due.
    pub fn view(&self, ctx: &egui::Context) -> Calendar {
        let now = now_ms();
        let mut state = lock(&self.state);
        self.ask(ctx, now, &mut state.marks, releases_due, move || {
            calendar::fetch(now)
        })
    }

    /// Every release of the week from `monday`, fetched and kept like [`Self::view`]'s.
    pub fn week(&self, ctx: &egui::Context, monday: i64) -> Calendar {
        self.ask_week(ctx, monday).0
    }

    /// Follow the same all-impact week as the panel, even if no chart shows event markers.
    /// After a sleep or a failed refresh the previous schedule may be wrong. Wait for the
    /// pending answer before delivering a time-sensitive notification.
    pub(crate) fn reminder_week(
        &self,
        ctx: &egui::Context,
        monday: i64,
    ) -> Option<Arc<Vec<EconomicEvent>>> {
        let (calendar, ready) = self.ask_week(ctx, monday);
        ready.then_some(calendar.events)
    }

    fn ask_week(&self, ctx: &egui::Context, monday: i64) -> (Calendar, bool) {
        let now = now_ms();
        let mut state = lock(&self.state);
        let week = state.weeks.entry(monday).or_default();
        let calendar = self.ask(ctx, now, week, releases_due, move || {
            calendar::fetch_week(monday)
        });
        let ready = calendar.answered && calendar.error.is_none() && week.pending.is_none();
        (calendar, ready)
    }

    /// The economies the calendar carries; empty until they have come.
    pub fn countries(&self, ctx: &egui::Context) -> Arc<Vec<Country>> {
        let now = now_ms();
        let mut state = lock(&self.state);
        let due: fn(&Vec<Country>, i64) -> i64 = |_, now| now + COUNTRIES_FRESH_MS;
        self.ask_held(
            ctx,
            now,
            &mut state.countries,
            due,
            calendar::fetch_countries,
        );
        Arc::clone(&state.countries.held.known)
    }

    /// What is known, asking for nothing: for a view that only reports on what others asked for.
    pub fn known(&self) -> Calendar {
        let mut state = lock(&self.state);
        state.marks.poll(now_ms(), releases_due);
        calendar_of(&state.marks.held)
    }

    /// Cached BLS breakdown for `report`, fetched lazily on a background worker when stale.
    pub fn bls(&self, ctx: &egui::Context, report: BlsReport, post_release: bool) -> BlsView {
        let now = now_ms();
        self.ask_bls_with(ctx, now, report, post_release, false, move || {
            calendar::bls::fetch(report, now)
        })
    }

    /// User-triggered refresh for a BLS breakdown, respecting the 10-second manual throttle.
    pub fn refresh_bls(&self, ctx: &egui::Context, report: BlsReport) {
        let now = now_ms();
        let _ = self.ask_bls_with(ctx, now, report, false, true, move || {
            calendar::bls::fetch(report, now)
        });
    }

    fn ask_bls_with(
        &self,
        ctx: &egui::Context,
        now: i64,
        report: BlsReport,
        post_release: bool,
        force: bool,
        fetch: impl FnOnce() -> Result<BlsBreakdown, BlsError> + Send + 'static,
    ) -> BlsView {
        lock(&self.viewers).insert(ctx.viewport_id());
        let mut state = lock(&self.state);
        let asked = state.bls.entry(report).or_default();
        asked.poll(now);
        let should_fetch = if force {
            asked.pending.is_none() && asked.cache.can_manual_refresh(now)
        } else {
            asked.pending.is_none() && asked.cache.is_due(now, post_release)
        };
        if should_fetch {
            if force {
                asked.cache.last_attempt_ms = Some(now);
            }
            let viewers = Arc::clone(&self.viewers);
            let repaint = ctx.clone();
            let notify = Notify::new(move || {
                for viewport in lock(&viewers).drain() {
                    crate::host::repaint_live(&repaint, viewport);
                }
            });
            asked.pending = Some(work_queue::start(Some(notify), fetch));
        }
        if asked.pending.is_none()
            && let Some(wait) = asked.cache.wait_ms(now, post_release)
        {
            ctx.request_repaint_after(Duration::from_millis(wait));
        }
        asked.view()
    }

    fn ask(
        &self,
        ctx: &egui::Context,
        now: i64,
        asked: &mut Asked<Vec<EconomicEvent>>,
        next_due: fn(&Vec<EconomicEvent>, i64) -> i64,
        fetch: impl FnOnce() -> Result<Vec<EconomicEvent>, Error> + Send + 'static,
    ) -> Calendar {
        self.ask_held(ctx, now, asked, next_due, fetch);
        calendar_of(&asked.held)
    }

    fn ask_held<T: Send + 'static>(
        &self,
        ctx: &egui::Context,
        now: i64,
        asked: &mut Asked<T>,
        next_due: fn(&T, i64) -> i64,
        fetch: impl FnOnce() -> Result<T, Error> + Send + 'static,
    ) {
        lock(&self.viewers).insert(ctx.viewport_id());
        asked.poll(now, next_due);
        if asked.pending.is_none() && now >= asked.held.due_ms {
            let viewers = Arc::clone(&self.viewers);
            let repaint = ctx.clone();
            let notify = Notify::new(move || {
                for viewport in lock(&viewers).drain() {
                    crate::host::repaint_live(&repaint, viewport);
                }
            });
            asked.pending = Some(work_queue::start(Some(notify), fetch));
        }
        if asked.pending.is_none() {
            let wait = (asked.held.due_ms - now).max(0) as u64;
            ctx.request_repaint_after(Duration::from_millis(wait));
        }
    }
}

fn calendar_of(held: &Held<Vec<EconomicEvent>>) -> Calendar {
    Calendar {
        events: Arc::clone(&held.known),
        error: held.error.clone(),
        answered: held.answered,
    }
}

// The type of [`Held::take`]'s argument, which holds a `Vec`.
#[allow(clippy::ptr_arg)]
fn releases_due(events: &Vec<EconomicEvent>, now: i64) -> i64 {
    next_due(events, now)
}
