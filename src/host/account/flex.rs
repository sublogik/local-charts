//! When Flex reports are fetched, and what became of them. Once each morning a report of the days
//! since the last one; the first time, everything IBKR still has, a year at a time.

use super::{Inner, look};
use crate::i18n::tr;
use crate::service::flex::{self, DAYS_AT_MOST, FlexError};
use crate::service::system::file_dialog;
use crate::service::work_queue::{self, Pending};
use crate::store::{SharedStore, Store};
use crate::trading::ibkr::flex::{Refusal, Report, read_report};
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use local_charts_market_core::lock::lock;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const KEY: &str = "ibkr.flex";
/// IBKR's reports are made after its own day ends.
const NEW_YORK: &str = "America/New_York";
const MORNING_HOUR: i8 = 6;
/// A failed report is asked for again after this long.
const AGAIN_AFTER_MS: i64 = 60 * 60 * 1_000;
/// IBKR can still correct a trade a few days later.
const LOOK_BACK_DAYS: i32 = 7;
/// IBKR keeps this year and the four before it.
const YEARS_BACK: i16 = 4;
const MAX_FILE: usize = 128 * 1024 * 1024;

/// What the person set up. The token is in the system's password storage.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FlexSettings {
    pub query_id: String,
    pub has_token: bool,
    /// The last day, `yyyymmdd`, that a report covered whole.
    pub fetched_to: Option<String>,
    pub fetched_ms: Option<i64>,
}

impl FlexSettings {
    pub fn is_ready(&self) -> bool {
        self.has_token && is_query_id(&self.query_id)
    }
}

/// Client Portal's query numbers are digits only.
pub fn is_query_id(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlexProblem {
    Refused(Refusal),
    Network,
    NoToken,
    /// The system's password storage would not take the token.
    TokenNotKept,
    /// The query gives no single executions.
    NoExecutions,
    /// The file could not be opened.
    File,
    /// The report was read and could not be written down.
    Store,
}

/// What a report brought.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Imported {
    pub new: usize,
    pub completed: usize,
    pub unreadable: usize,
    /// Accounts in it that the person has not called live or paper.
    pub unknown_accounts: usize,
}

#[derive(Clone, Debug, Default)]
pub struct FlexView {
    pub settings: FlexSettings,
    pub is_running: bool,
    pub imported: Option<Imported>,
    pub problem: Option<FlexProblem>,
    /// The two above are of a file the person opened, not of a report that was fetched.
    pub from_file: bool,
}

/// A fetch that came to its end.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fetched {
    /// The query it was for: the person may have changed it meanwhile.
    query_id: String,
    /// [`FlexSettings::fetched_to`] from now on.
    pub(super) to: Option<String>,
    at_ms: i64,
}

impl Fetched {
    /// Written down in `settings`, if they are still about the same query.
    fn note_in(&self, settings: &mut FlexSettings) -> bool {
        let is_same = settings.query_id == self.query_id;
        if is_same {
            settings.fetched_to.clone_from(&self.to);
            settings.fetched_ms = Some(self.at_ms);
        }
        is_same
    }
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) imported: Option<Imported>,
    pub(super) fetched: Option<Fetched>,
    pub(super) problem: Option<FlexProblem>,
    from_file: bool,
}

/// Fetches the report of a query from one day to another; see [`flex::fetch`].
pub(super) type Fetch = dyn Fn(&str, &str, &str) -> Result<String, FlexError> + Send + Sync;

pub(super) struct FlexState {
    view: FlexView,
    running: Option<Pending<Outcome>>,
    tried_ms: Option<i64>,
    revision: u64,
    pub(super) fetch: Arc<Fetch>,
}

impl Default for FlexState {
    fn default() -> Self {
        Self {
            view: FlexView::default(),
            running: None,
            tried_ms: None,
            revision: 0,
            fetch: Arc::new(flex::fetch),
        }
    }
}

impl FlexState {
    pub(super) fn load(store: &Store) -> Self {
        Self {
            view: FlexView {
                settings: store.setting(KEY).unwrap_or_default(),
                ..FlexView::default()
            },
            ..Self::default()
        }
    }

    pub(super) fn view(&self) -> FlexView {
        self.view.clone()
    }

    #[cfg(test)]
    pub(super) fn pretend(&mut self, view: FlexView) {
        self.view = view;
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn tick(&mut self, inner: &Arc<Inner>, now_ms: i64) {
        if self.running.is_none()
            && self.view.settings.is_ready()
            && is_due(self.view.settings.fetched_ms, self.tried_ms, now_ms)
        {
            self.start(inner, now_ms);
        }
    }

    fn start(&mut self, inner: &Arc<Inner>, now_ms: i64) {
        self.tried_ms = Some(now_ms);
        let settings = self.view.settings.clone();
        let store = Arc::clone(&inner.store);
        let fetch = Arc::clone(&self.fetch);
        self.run(
            work_queue::REPORTS.start(Some(inner.notify.clone()), move || {
                fetch_all(&store, &settings, now_ms, &|from, to| {
                    fetch(&settings.query_id, from, to)
                })
            }),
        );
    }

    fn run(&mut self, job: Pending<Outcome>) {
        self.running = Some(job);
        self.view.is_running = true;
        self.view.problem = None;
        self.view.imported = None;
        self.revision += 1;
    }

    /// Takes in a report that has ended; whether it may have brought trades.
    pub(super) fn poll(&mut self) -> bool {
        let Some(running) = &mut self.running else {
            return false;
        };
        let Some(outcome) = running.poll_or(|| failed(FlexProblem::Store)) else {
            return false;
        };
        self.running = None;
        self.view.is_running = false;
        self.view.problem = outcome.problem;
        self.view.imported = outcome.imported;
        self.view.from_file = outcome.from_file;
        if let Some(fetched) = outcome.fetched {
            fetched.note_in(&mut self.view.settings);
        }
        self.revision += 1;
        true
    }
}

impl super::AccountHost {
    /// Saves the query's number and, where one was typed, the token.
    pub fn set_flex(&self, query_id: &str, token: &str) {
        let mut settings = lock(&self.0.held).flex.view.settings.clone();
        let mut problem = None;
        if !token.trim().is_empty() {
            match flex::save_token(token) {
                Ok(()) => settings.has_token = true,
                Err(_) => problem = Some(FlexProblem::TokenNotKept),
            }
        }
        let query_id = query_id.trim();
        if settings.query_id != query_id {
            settings.query_id = query_id.to_owned();
            // Another query can have other accounts in it.
            settings.fetched_to = None;
            settings.fetched_ms = None;
        }
        let _ = lock(&self.0.store).set_setting(KEY, &settings);
        let mut held = lock(&self.0.held);
        held.flex.view.settings = settings;
        held.flex.view.problem = problem;
        held.flex.tried_ms = None;
        held.flex.revision += 1;
        drop(held);
        self.0.notify.notify();
    }

    /// Forgets the token and the query. The trades they brought stay.
    pub fn forget_flex(&self) {
        let _ = flex::remove_token();
        let _ = lock(&self.0.store).remove_setting(KEY);
        let mut held = lock(&self.0.held);
        held.flex.view = FlexView::default();
        held.flex.revision += 1;
        drop(held);
        self.0.notify.notify();
    }

    /// The person has read why a report did not come.
    pub fn dismiss_flex_problem(&self) {
        let mut held = lock(&self.0.held);
        held.flex.view.problem = None;
        held.flex.revision += 1;
        drop(held);
        self.0.notify.notify();
    }

    pub fn fetch_flex(&self) {
        let mut held = lock(&self.0.held);
        if held.flex.running.is_none() && held.flex.view.settings.is_ready() {
            held.flex.start(&self.0, crate::clock::now_ms());
        }
    }

    /// Asks for a report the person downloaded and reads it.
    pub fn import_flex_file(&self) {
        let mut held = lock(&self.0.held);
        if held.flex.running.is_some() {
            return;
        }
        let store = Arc::clone(&self.0.store);
        let before = held.flex.view.clone();
        held.flex.run(
            work_queue::REPORTS.start(Some(self.0.notify.clone()), move || {
                let of_file = |outcome: Outcome| Outcome {
                    from_file: true,
                    ..outcome
                };
                match file_dialog::choose_xml(tr!("Choose a Flex report")) {
                    Ok(Some(path)) => match file_dialog::read_text_up_to(&path, MAX_FILE) {
                        Ok(text) => match take_in(&store, &text) {
                            Ok(imported) => of_file(Outcome {
                                imported: Some(imported),
                                ..Outcome::default()
                            }),
                            Err(problem) => of_file(failed(problem)),
                        },
                        Err(_) => of_file(failed(FlexProblem::File)),
                    },
                    // Nothing was chosen: all is as it was.
                    Ok(None) => Outcome {
                        imported: before.imported,
                        problem: before.problem,
                        from_file: before.from_file,
                        ..Outcome::default()
                    },
                    Err(_) => of_file(failed(FlexProblem::File)),
                }
            }),
        );
    }
}

fn failed(problem: FlexProblem) -> Outcome {
    Outcome {
        problem: Some(problem),
        ..Outcome::default()
    }
}

/// Once each morning New York time, and an hour after a try that failed.
pub(super) fn is_due(fetched_ms: Option<i64>, tried_ms: Option<i64>, now_ms: i64) -> bool {
    if tried_ms.is_some_and(|tried| now_ms - tried < AGAIN_AFTER_MS) {
        return false;
    }
    let Some(fetched) = fetched_ms else {
        return true;
    };
    let Some(now) = in_new_york(now_ms) else {
        return false;
    };
    let morning = now
        .date()
        .to_datetime(Time::constant(MORNING_HOUR, 0, 0, 0));
    let morning_ms = TimeZone::get(NEW_YORK)
        .ok()
        .and_then(|zone| zone.to_timestamp(morning).ok())
        .map_or(i64::MAX, |at| at.as_millisecond());
    let last_morning = if now_ms >= morning_ms {
        morning_ms
    } else {
        morning_ms - 24 * 60 * 60 * 1_000
    };
    fetched < last_morning
}

fn in_new_york(ms: i64) -> Option<jiff::civil::DateTime> {
    let zone = TimeZone::get(NEW_YORK).ok()?;
    Some(zone.to_datetime(Timestamp::from_millisecond(ms).ok()?))
}

/// The stretches to ask for, the newest first: from shortly before the last report, or from the
/// first year IBKR still has, up to yesterday.
pub(super) fn stretches(fetched_to: Option<&str>, now_ms: i64) -> Vec<(Date, Date)> {
    let Some(today) = in_new_york(now_ms).map(|now| now.date()) else {
        return Vec::new();
    };
    let Ok(yesterday) = today.yesterday() else {
        return Vec::new();
    };
    let oldest = Date::new(today.year() - YEARS_BACK, 1, 1).unwrap_or(yesterday);
    let first = fetched_to
        .and_then(|day| Date::strptime("%Y%m%d", day).ok())
        .and_then(|day| day.checked_sub(LOOK_BACK_DAYS.days()).ok())
        .unwrap_or(oldest)
        .max(oldest);
    let mut found = Vec::new();
    let mut last = yesterday;
    while last >= first {
        let from = last
            .checked_sub((DAYS_AT_MOST - 1).days())
            .unwrap_or(first)
            .max(first);
        found.push((from, last));
        let Ok(before) = from.yesterday() else { break };
        last = before;
    }
    found
}

pub(super) fn fetch_all(
    store: &SharedStore,
    settings: &FlexSettings,
    now_ms: i64,
    fetch: &dyn Fn(&str, &str) -> Result<String, FlexError>,
) -> Outcome {
    let mut all = Imported::default();
    let mut newest = None;
    for (from, to) in stretches(settings.fetched_to.as_deref(), now_ms) {
        let day = |date: Date| date.strftime("%Y%m%d").to_string();
        let one = fetch(&day(from), &day(to))
            .map_err(|error| match error {
                FlexError::NoToken => FlexProblem::NoToken,
                FlexError::Network => FlexProblem::Network,
                FlexError::Refused(why) => FlexProblem::Refused(why),
            })
            .and_then(|text| take_in(store, &text));
        match one {
            Ok(one) => {
                newest.get_or_insert_with(|| day(to));
                all.new += one.new;
                all.completed += one.completed;
                all.unreadable += one.unreadable;
                all.unknown_accounts = all.unknown_accounts.max(one.unknown_accounts);
            }
            // Only the known no-history response after a newer stretch succeeded
            // ends the search. An unknown refusal must leave these years due.
            Err(FlexProblem::Refused(Refusal::Other(1003))) if newest.is_some() => break,
            Err(problem) => {
                return Outcome {
                    imported: Some(all),
                    // Not all of it came: the next try starts over, and brings nothing twice.
                    problem: Some(problem),
                    ..Outcome::default()
                };
            }
        }
    }
    let before = settings.fetched_to.clone();
    let fetched = Fetched {
        query_id: settings.query_id.clone(),
        // Only days whose trades were all taken in are not asked for again.
        to: if all.unknown_accounts > 0 {
            // The account may have been there for years before anyone was asked about it.
            None
        } else if all.unreadable > 0 {
            before
        } else {
            newest.or(before)
        },
        at_ms: now_ms,
    };
    let store = lock(store);
    if let Some(mut now) = store.setting::<FlexSettings>(KEY)
        && fetched.note_in(&mut now)
    {
        let _ = store.set_setting(KEY, &now);
    }
    Outcome {
        imported: Some(all),
        fetched: Some(fetched),
        ..Outcome::default()
    }
}

pub(super) fn take_in(store: &SharedStore, xml: &str) -> Result<Imported, FlexProblem> {
    let standings = lock(store)
        .account_standings()
        .map_err(|_| FlexProblem::Store)?;
    let Report {
        covered,
        trades,
        unknown_accounts,
        unreadable,
        no_executions,
    } = read_report(xml, &standings).map_err(FlexProblem::Refused)?;
    if no_executions {
        return Err(FlexProblem::NoExecutions);
    }
    let (new, completed) = look::write(store, &trades).map_err(|_| FlexProblem::Store)?;
    // Days with a trade that could not be read are not covered.
    if unreadable == 0 {
        lock(store)
            .record_covered(&covered, &standings)
            .map_err(|_| FlexProblem::Store)?;
    }
    Ok(Imported {
        new,
        completed,
        unreadable,
        unknown_accounts: unknown_accounts.len(),
    })
}
