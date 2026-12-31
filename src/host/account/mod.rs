//! The person's Interactive Brokers accounts, as the pages read them: one reader for all windows,
//! what the person said of each account, the trades written down, and the Flex reports.
//!
//! It only reads. Nothing here can send, change or cancel an order.

mod flex;
mod look;
#[cfg(test)]
mod tests;
mod trades;
mod yearly;

pub use flex::KEY as FLEX_KEY;
pub use flex::{FlexProblem, FlexSettings, FlexView, is_query_id};
pub use trades::TradeFeed;
pub use yearly::{Yearly, YearlyFigures};

use crate::clock::now_ms;
use crate::model::custom::Secret;
use crate::service::notify::Notify;
use crate::service::work_queue::{self, Pending};
use crate::store::{SharedStore, Store, portfolio::PRIVACY_KEY};
use crate::trading::ibkr::gap::Difference;
use crate::trading::ibkr::port::{AccountReader, INTEREST_STANDS, Interest};
use crate::trading::ibkr::snapshot::{Presence, ReadOnlyReason, Snapshot, State};
use crate::trading::ibkr::standing::{AccountId, Standing, Standings};
use crate::trading::ibkr::trade::Trade;
use local_charts_market_core::lock::lock;
use look::Looked;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const KEY: &str = "ibkr.accountPages";

/// The person's own choices. On this computer only, like the connection itself.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Choices {
    /// Off: no connection, no page, nothing in memory. What was written down stays.
    pub is_on: bool,
    /// Every amount and account number is covered, on screen and in pictures.
    #[serde(skip_serializing)]
    pub hides_amounts: bool,
    /// The columns and figures shown or hidden against their default, by name. Names an older
    /// build does not know stay.
    pub flipped: BTreeSet<String>,
    /// Positions in the account's own currency instead of each in its own.
    pub in_base: bool,
    /// Options and futures under what they are written on.
    pub grouped: bool,
    /// Positions on one page; `None` is one scrolling list.
    pub per_page: Option<usize>,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            is_on: true,
            hides_amounts: false,
            flipped: BTreeSet::new(),
            in_base: false,
            grouped: false,
            per_page: None,
        }
    }
}

/// Everything a page needs for one frame.
#[derive(Clone, Debug, Default)]
pub struct AccountView {
    pub snapshot: Arc<Snapshot>,
    /// The reader's state, and what the person has still to say.
    pub state: State,
    pub choices: Choices,
    pub standings: Standings,
    /// What changed while nobody looked and no trade explains.
    pub gaps: BTreeMap<AccountId, Vec<Difference>>,
    /// Times whose trades may be missing, with no report that covers them yet.
    pub unwatched: BTreeMap<AccountId, Vec<(i64, i64)>>,
    pub flex: FlexView,
}

impl AccountView {
    /// The accounts the person has not called live or paper yet.
    pub fn unconfirmed(&self) -> impl Iterator<Item = &AccountId> {
        self.snapshot
            .accounts
            .iter()
            .filter(|account| self.standings.of(account).is_none())
    }
}

/// Whether the pages are offered, for the toolbars, which know no host. Set by [`AccountHost`].
static OFFERED: AtomicBool = AtomicBool::new(false);

/// Whether a way to the pages is to be shown.
pub fn is_offered() -> bool {
    OFFERED.load(Ordering::Relaxed)
}

/// Whether the user has configured or used IBKR in `store` (custom connection, IBKR Desktop,
/// confirmed IBKR accounts, or explicitly enabled account pages).
pub fn is_ibkr_configured_in(store: &Store) -> bool {
    if crate::service::ibkr::is_connection_configured_in(store) {
        return true;
    }
    if store
        .account_standings()
        .is_ok_and(|standings| standings.known().next().is_some())
    {
        return true;
    }
    store
        .setting::<Choices>(KEY)
        .is_some_and(|choices| choices.is_on)
}

fn note_offered(presence: Presence, is_on: bool) {
    // One for the whole process, so tests that run side by side leave it alone.
    #[cfg(not(test))]
    OFFERED.store(is_on && presence == Presence::Found, Ordering::Relaxed);
    #[cfg(test)]
    let _ = (presence, is_on);
}

/// What a form asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountAsk {
    SetOn(bool),
    Confirm(AccountId, Standing),
    /// The query's number, and a token typed for it (empty: none).
    SetFlex(String, Secret),
    FetchFlex,
    ForgetFlex,
    /// Asks for a report file and reads it.
    ImportFlex,
}

/// What the forms show.
#[derive(Clone, Debug, Default)]
pub struct AccountInputs {
    /// A program to read was found, now or before.
    pub is_found: bool,
    pub is_on: bool,
    pub hides_amounts: bool,
    pub accounts: Vec<(AccountId, Option<Standing>)>,
    pub flex: FlexView,
}

#[derive(Clone)]
pub struct AccountHost(Arc<Inner>);

struct Inner {
    reader: Box<dyn AccountReader>,
    store: SharedStore,
    notify: Notify,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    choices: Choices,
    /// What each drawn page wants to know, and when it last said so.
    interests: BTreeMap<u64, (Interest, Instant)>,
    standings: Standings,
    /// Goes up when the person says something new of an account.
    standings_revision: u64,
    gaps: BTreeMap<AccountId, Vec<Difference>>,
    /// The same finding once more makes it a gap: a position and its trade never come together.
    suspected: BTreeMap<AccountId, Vec<Difference>>,
    unwatched: BTreeMap<AccountId, Vec<(i64, i64)>>,
    trades_revision: u64,
    written: Option<Written>,
    writing: Option<(Written, Pending<Option<Looked>>)>,
    flex: flex::FlexState,
}

/// Which news of the reader has been written down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Written {
    generation: u64,
    fills: u64,
    confirmed_ms: Option<i64>,
    standings: u64,
}

impl AccountHost {
    /// Reads the saved choices and, if the pages are switched on, starts to look for the program.
    pub fn new(store: SharedStore, reader: Box<dyn AccountReader>, notify: Notify) -> Self {
        let held = {
            let store = lock(&store);
            let mut choices: Choices = store.setting(KEY).unwrap_or_default();
            // Older builds kept a separate eye on the account pages. Preserve
            // a hidden page even if the portfolio had been left unmasked.
            if choices.hides_amounts
                && store
                    .in_transaction(|| {
                        let saved: Choices = store.setting_strict(KEY)?.unwrap_or_default();
                        if saved.hides_amounts {
                            store.set_setting(PRIVACY_KEY, &true)?;
                            store.set_setting(KEY, &saved)?;
                        }
                        Ok::<_, rusqlite::Error>(())
                    })
                    .is_ok()
            {
                choices.hides_amounts = false;
            }
            Held {
                choices,
                standings: store.account_standings().unwrap_or_default(),
                flex: flex::FlexState::load(&store),
                ..Held::default()
            }
        };
        reader.set_on(held.choices.is_on);
        Self(Arc::new(Inner {
            reader,
            store,
            notify,
            held: Mutex::new(held),
        }))
    }

    pub fn view(&self) -> AccountView {
        let snapshot = self.0.reader.snapshot();
        let hidden = self
            .0
            .store
            .try_lock()
            .map_or(true, |store| store.privacy_mode());
        let held = lock(&self.0.held);
        AccountView {
            state: held.state(&snapshot),
            snapshot,
            choices: Choices {
                hides_amounts: hidden || held.choices.hides_amounts,
                ..held.choices.clone()
            },
            standings: held.standings.clone(),
            gaps: held.gaps.clone(),
            unwatched: held.unwatched.clone(),
            flex: held.flex.view(),
        }
    }

    /// What [`is_offered`] says in the running app, for one host.
    pub fn is_offered_now(&self) -> bool {
        let Ok(held) = self.0.held.try_lock() else {
            return false;
        };
        held.choices.is_on && self.0.reader.snapshot().presence == Presence::Found
    }

    #[cfg(test)]
    fn is_offered(&self) -> bool {
        lock(&self.0.held).choices.is_on && self.0.reader.snapshot().presence == Presence::Found
    }

    /// Shows `view` as if it had come of a report.
    #[cfg(test)]
    pub(crate) fn pretend_flex(&self, view: FlexView) {
        lock(&self.0.held).flex.pretend(view);
    }

    /// What changes when anything a page shows does.
    pub fn revision(&self) -> (u64, u64) {
        let revision = self.0.reader.snapshot().revision;
        let held = lock(&self.0.held);
        (revision, held.trades_revision + held.flex.revision())
    }

    /// The page `id` is drawn now and wants to know `interest`. Pages in several windows are drawn
    /// side by side, so the reader hears what all of them want.
    pub fn show(&self, id: u64, interest: Interest) {
        let now = Instant::now();
        let mut held = lock(&self.0.held);
        held.interests.insert(id, (interest, now));
        held.interests
            .retain(|_, (_, at)| now.saturating_duration_since(*at) <= INTEREST_STANDS);
        let all = held
            .interests
            .values()
            .fold(Interest::default(), |all, (one, _)| all.and(one));
        drop(held);
        self.0.reader.set_interest(all);
    }

    pub fn look_again(&self) {
        self.0.reader.look_again();
    }

    pub fn follow(&self) {
        self.0.reader.follow();
    }

    pub fn choices(&self) -> Choices {
        lock(&self.0.held).choices.clone()
    }

    pub fn set_hidden(&self, hidden: bool) {
        if lock(&self.0.store)
            .set_setting(PRIVACY_KEY, &hidden)
            .is_ok()
        {
            self.0.notify.notify();
        }
    }

    pub fn set_choices(&self, mut choices: Choices) {
        // A delayed settings edit must never overwrite a newer privacy choice.
        choices.hides_amounts = self.choices().hides_amounts;
        if self.choices() == choices {
            return;
        }
        // The store is never asked for while the held state is locked: Settings reads that state
        // with the store in hand.
        let _ = lock(&self.0.store).set_setting(KEY, &choices);
        let mut held = lock(&self.0.held);
        if held.choices.is_on != choices.is_on {
            self.0.reader.set_on(choices.is_on);
            note_offered(self.0.reader.snapshot().presence, choices.is_on);
            held.gaps.clear();
            held.suspected.clear();
            held.unwatched.clear();
            held.written = None;
        }
        held.choices = choices;
        drop(held);
        self.0.notify.notify();
    }

    /// Settings and the Setup Assistant already hold the store lock.
    pub fn inputs(&self, store: &Store) -> AccountInputs {
        let snapshot = self.0.reader.snapshot();
        let held = lock(&self.0.held);
        let mut accounts: Vec<AccountId> = snapshot.accounts.clone();
        for (account, _) in held.standings.known() {
            if !accounts.contains(account) {
                accounts.push(account.clone());
            }
        }
        AccountInputs {
            // Whoever switched it off had a program, and nothing looks for one meanwhile.
            is_found: snapshot.presence == Presence::Found
                || !accounts.is_empty()
                || !held.choices.is_on,
            is_on: held.choices.is_on,
            hides_amounts: store.privacy_mode() || held.choices.hides_amounts,
            accounts: accounts
                .into_iter()
                .map(|account| {
                    let standing = held.standings.of(&account);
                    (account, standing)
                })
                .collect(),
            flex: held.flex.view(),
        }
    }

    /// Carries out what a form asked for, on a worker: the form holds the store meanwhile, and the
    /// password storage can take its time.
    pub fn carry_out(&self, ask: AccountAsk) {
        let host = self.clone();
        work_queue::ACCOUNTS.submit(move || match ask {
            AccountAsk::SetOn(is_on) => host.set_choices(Choices {
                is_on,
                ..host.choices()
            }),
            AccountAsk::Confirm(account, standing) => host.confirm(&account, standing),
            AccountAsk::SetFlex(query_id, token) => host.set_flex(&query_id, &token.0),
            AccountAsk::FetchFlex => host.fetch_flex(),
            AccountAsk::ForgetFlex => host.forget_flex(),
            AccountAsk::ImportFlex => host.import_flex_file(),
        });
    }

    /// Writes down what the person said of `account`. Its trades follow, wherever they were filed.
    pub fn confirm(&self, account: &AccountId, standing: Standing) {
        let answer = lock(&self.0.store).set_account_standing(account, standing);
        if let Ok(standings) = answer {
            let mut held = lock(&self.0.held);
            held.standings = standings;
            held.standings_revision += 1;
            held.trades_revision += 1;
        }
        self.0.notify.notify();
    }

    /// The person looked at a difference and says that what the account holds now is right.
    pub fn settle(&self, account: &AccountId) {
        let snapshot = self.0.reader.snapshot();
        if !snapshot.state.is_confirmed() {
            return;
        }
        let kept = look::keep(&lock(&self.0.store), account, &snapshot, now_ms());
        if kept.is_ok() {
            let mut held = lock(&self.0.held);
            held.gaps.remove(account);
            held.suspected.remove(account);
        }
        self.0.notify.notify();
    }

    /// Takes in what came since the last frame and starts what is due. Cheap when there is nothing.
    pub fn tick(&self) {
        let snapshot = self.0.reader.snapshot();
        let mut held = lock(&self.0.held);
        note_offered(snapshot.presence, held.choices.is_on);
        held.take_written();
        if held.choices.is_on {
            held.write_down(&self.0, snapshot);
            held.flex.tick(&self.0, now_ms());
        }
        if held.flex.poll() {
            held.trades_revision += 1;
            // A report may explain what was missing.
            held.written = None;
        }
    }
}

impl Held {
    fn state(&self, snapshot: &Snapshot) -> State {
        match snapshot.state {
            State::Ready if !self.standings.all_known(&snapshot.accounts) => {
                State::ReadOnly(ReadOnlyReason::UnconfirmedAccount)
            }
            State::Ready if self.gaps.values().any(|gaps| !gaps.is_empty()) => {
                State::ReadOnly(ReadOnlyReason::Gap)
            }
            state => state,
        }
    }

    fn take_written(&mut self) {
        let Some((what, pending)) = &mut self.writing else {
            return;
        };
        if let Some(answer) = pending.poll_or(|| None) {
            let what = *what;
            self.writing = None;
            // A failed write is tried again with the next news, never forgotten.
            let Some(looked) = answer else { return };
            self.written = Some(what);
            if looked.wrote {
                self.trades_revision += 1;
            }
            for (account, found) in looked.found {
                let seen_before = self.suspected.get(&account) == Some(&found);
                if found.is_empty() || seen_before {
                    self.gaps.insert(account.clone(), found.clone());
                }
                self.suspected.insert(account, found);
            }
            self.unwatched.extend(looked.unwatched);
        }
    }

    fn write_down(&mut self, inner: &Arc<Inner>, snapshot: Arc<Snapshot>) {
        let news = Written {
            generation: snapshot.generation,
            fills: snapshot.fills_revision,
            confirmed_ms: snapshot
                .confirmed_ms
                .filter(|_| snapshot.state.is_confirmed()),
            standings: self.standings_revision,
        };
        if self.writing.is_some() || self.written == Some(news) || snapshot.accounts.is_empty() {
            return;
        }
        // Trades of an account nobody has called live or paper are not written anywhere: they wait
        // in memory and are asked for again.
        let accounts: Vec<(AccountId, Standing)> = snapshot
            .accounts
            .iter()
            .filter_map(|account| Some((account.clone(), self.standings.of(account)?)))
            .collect();
        if accounts.is_empty() {
            self.written = Some(news);
            return;
        }
        let fresh = self
            .written
            .is_none_or(|last| (last.fills, last.standings) != (news.fills, news.standings));
        let trades: Vec<Trade> = if fresh {
            snapshot
                .fills
                .iter()
                .filter_map(|fill| {
                    let standing = self.standings.of(&fill.news.account)?;
                    Some(Trade::of(fill, standing))
                })
                .collect()
        } else {
            Vec::new()
        };
        let store = Arc::clone(&inner.store);
        let look = news.confirmed_ms.is_some();
        let job = work_queue::ACCOUNTS.start(Some(inner.notify.clone()), move || {
            look::write_and_look(
                &store,
                &trades,
                &accounts,
                look.then_some(&*snapshot),
                now_ms(),
            )
            .ok()
        });
        self.writing = Some((news, job));
    }
}
