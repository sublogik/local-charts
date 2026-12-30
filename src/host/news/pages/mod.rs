//! The News pages of the app: one worker for all of them, alive only while one is open.
//!
//! Before the first page is shown there is no thread, no database and no request; when the last one
//! closes, its worker ends and takes all three with it. A page out of sight keeps the worker but
//! asks for nothing.
mod headlines;
mod login;
mod worker;

use super::*;
use crate::store::SharedStore;
use crate::ui::news::Place;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};

/// The way to Interactive Brokers' news. The app's own is [`Program`].
pub trait Wire: Send + Sync {
    /// The connection there is now, from what is known here. Never asks.
    fn generation(&self) -> Option<u64>;
    fn connect(&self, generation: u64) -> Result<Arc<dyn Ibkr>, Failure>;
    /// Whether the program may be looked for when there is no connection.
    fn is_wanted(&self) -> bool;
    /// Looks for it. May block.
    fn reach(&self);
    /// How many more live lines the login has to spare.
    fn room(&self) -> usize;
}

/// Trader Workstation or IB Gateway.
struct Program;

impl Wire for Program {
    fn generation(&self) -> Option<u64> {
        crate::service::news::generation()
    }
    fn connect(&self, generation: u64) -> Result<Arc<dyn Ibkr>, Failure> {
        connect(generation)
    }
    fn is_wanted(&self) -> bool {
        crate::service::news::is_wanted()
    }
    fn reach(&self) {
        crate::service::news::reach();
    }
    fn room(&self) -> usize {
        crate::service::ibkr::room()
    }
}

/// A market a page can be narrowed to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listing {
    pub symbol: Symbol,
    /// What IBKR's number is asked under, while it is not known.
    pub lookup: Option<Arc<str>>,
    /// The market its chart shows.
    pub instrument: Option<InstrumentId>,
}

/// What the rest of the app looks at: the chart used last, its watchlist and what is held.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Around {
    pub chart: Option<Listing>,
    pub watchlist: Vec<Listing>,
    pub positions: Vec<Listing>,
    pub canadian: bool,
}

impl Around {
    fn listings(&self) -> impl Iterator<Item = &Listing> {
        self.chart
            .iter()
            .chain(&self.watchlist)
            .chain(&self.positions)
    }

    /// The chart a story's ticker stands for: a market the app has at hand, else the US share of
    /// that name. Never a guess at which listing a foreign ticker means.
    pub fn instrument(&self, topic: &Topic) -> Option<InstrumentId> {
        if !topic.valid() {
            return None;
        }
        let known = |matches: &dyn Fn(&Symbol) -> bool| {
            self.listings()
                .filter(|listing| matches(&listing.symbol))
                .find_map(|listing| listing.instrument.clone())
        };
        match topic {
            Topic::Contract(conid, _) => known(&|symbol| symbol.conid == *conid),
            Topic::Us(ticker) => known(&|symbol| {
                symbol
                    .us_ticker
                    .as_ref()
                    .is_some_and(|own| own.eq_ignore_ascii_case(ticker))
            })
            .or_else(|| {
                let source = crate::service::keychain::api_keys::stock_source();
                Some(InstrumentId::new(source, ticker.as_ref()))
            }),
            Topic::Cik(cik) => known(&|symbol| symbol.cik == Some(*cik)),
        }
    }

    /// A lookup can finish after the chart supplied its unnumbered listing.
    /// Use the worker's verified alias, never the caption on the ticker chip.
    pub(crate) fn linked_instrument(
        &self,
        topic: &Topic,
        context: &Context,
    ) -> Option<InstrumentId> {
        self.instrument(topic).or_else(|| {
            let Topic::Contract(id, _) = topic else {
                return None;
            };
            if !topic.valid() {
                return None;
            }
            let mut aliases = context
                .listings()
                .filter(|s| s.conid == *id)
                .filter_map(|s| s.us_ticker.as_ref());
            let us = aliases.next()?;
            if aliases.any(|other| other != us) {
                return None;
            }
            self.listings()
                .filter(|l| l.symbol.conid == 0 && l.symbol.us_ticker.as_ref() == Some(us))
                .find_map(|l| l.instrument.clone())
        })
    }
}

enum Ask {
    Show {
        id: Id,
        /// Which showing of the page it is; an answer to an earlier one is dropped.
        epoch: u64,
        settings: Settings,
        /// Where in the list the page was when it was left.
        place: Option<Place>,
    },
    Hide(Id),
    Act(Id, Action),
    Around(Arc<Around>),
    Reconnect,
    /// A background job ended.
    Wake,
    /// The last page closed.
    End,
}

/// What the worker shows to the pages.
#[derive(Default)]
struct Board {
    pages: Mutex<BTreeMap<Id, Slot>>,
    revision: AtomicU64,
}

#[derive(Default)]
struct Slot {
    epoch: u64,
    snapshot: Option<Arc<Snapshot>>,
    headlines: Option<Arc<headlines::Headlines>>,
}

/// What a worker is started with.
#[derive(Clone)]
struct Setup {
    /// Where the archive is kept.
    folder: Option<PathBuf>,
    store: SharedStore,
    public: Arc<dyn Fn() -> Arc<dyn Public> + Send + Sync>,
    wire: Arc<dyn Wire>,
    notify: Notify,
}

/// Shared by every window. A clone is the same host.
#[derive(Clone)]
pub struct NewsHost(Arc<Inner>);

struct Inner {
    setup: Setup,
    board: Arc<Board>,
    epochs: AtomicU64,
    held: Mutex<Held>,
}

/// The worker's ear. Letting go of it ends the worker, which cannot notice by itself: its own jobs
/// speak through the same channel.
struct Asks(Sender<Ask>);

impl Drop for Asks {
    fn drop(&mut self) {
        let _ = self.0.send(Ask::End);
    }
}

#[derive(Default)]
struct Held {
    asks: Option<Asks>,
    around: Arc<Around>,
}

impl NewsHost {
    /// Starts nothing.
    pub fn new(store: SharedStore, notify: Notify) -> Self {
        Self::over(Setup {
            folder: crate::paths::cache_dir().map(|folder| folder.join("News")),
            store,
            public: Arc::new(|| Arc::new(Feeds::default())),
            wire: Arc::new(Program),
            notify,
        })
    }

    fn over(setup: Setup) -> Self {
        Self(Arc::new(Inner {
            setup,
            board: Arc::default(),
            epochs: AtomicU64::new(0),
            held: Mutex::default(),
        }))
    }

    /// The page `id` is on screen: from now on it is read for.
    pub fn show(&self, id: Id, settings: Settings, kept: Option<&Kept>) {
        let epoch = self.0.epochs.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut pages = lock(&self.0.board.pages);
            pages.retain(|_, slot| slot.epoch != 0);
            pages.insert(
                id,
                Slot {
                    epoch,
                    ..Slot::default()
                },
            );
        }
        let mut held = lock(&self.0.held);
        if held.asks.is_none() {
            held.asks = worker::start(self.0.setup.clone(), self.0.board.clone(), &held.around);
        }
        held.ask(Ask::Show {
            id,
            epoch,
            settings,
            place: kept.map(Kept::place),
        });
    }

    /// The page went out of sight. Nothing is asked for it until it is shown again.
    pub fn hide(&self, id: Id) {
        let mut pages = lock(&self.0.board.pages);
        let last = pages.len() == 1;
        if let Some(mut slot) = pages.remove(&id) {
            // The one shared preview may outlive the last awake page, never the tab.
            // Reject a late publish for its old epoch and discard the full snapshot.
            if last && slot.headlines.is_some() {
                slot.snapshot = None;
                slot.epoch = 0;
                pages.insert(id, slot);
            }
            drop(pages);
            lock(&self.0.held).ask(Ask::Hide(id));
            self.0.board.revision.fetch_add(1, Ordering::Release);
        }
    }

    /// The pages that are open, in sight or not. The rest is forgotten, and with no page left the
    /// worker ends.
    pub fn keep(&self, open: &[Id]) {
        let gone: Vec<Id> = lock(&self.0.board.pages)
            .keys()
            .filter(|id| !open.contains(id))
            .copied()
            .collect();
        for id in gone {
            if let Some(slot) = lock(&self.0.board.pages).remove(&id) {
                if slot.epoch != 0 {
                    lock(&self.0.held).ask(Ask::Hide(id));
                }
                self.0.board.revision.fetch_add(1, Ordering::Release);
            }
        }
        if open.is_empty() {
            lock(&self.0.held).asks = None;
        }
    }

    /// A sleeping footer preview has no epoch and needs no context updates.
    pub(crate) fn is_awake(&self) -> bool {
        lock(&self.0.board.pages)
            .values()
            .any(|slot| slot.epoch != 0)
    }

    pub fn act(&self, id: Id, action: Action) {
        lock(&self.0.held).ask(Ask::Act(id, action));
    }

    /// Looks for Trader Workstation or IB Gateway now instead of at the next turn.
    pub fn reconnect(&self) {
        lock(&self.0.held).ask(Ask::Reconnect);
    }

    /// Tells the pages what the app looks at. Free when it is what they know.
    pub fn follow(&self, around: Around) {
        let mut held = lock(&self.0.held);
        if *held.around != around {
            held.around = Arc::new(around);
            let around = held.around.clone();
            held.ask(Ask::Around(around));
        }
    }

    pub fn around(&self) -> Arc<Around> {
        lock(&self.0.held).around.clone()
    }

    /// What the page shows, once its worker has said anything.
    pub fn snapshot(&self, id: Id) -> Option<Arc<Snapshot>> {
        let pages = lock(&self.0.board.pages);
        let slot = pages.get(&id)?;
        // A frame can fall between a login or key change and the worker's
        // next turn. Withhold the old titles, reader and actions immediately.
        if slot
            .headlines
            .as_ref()
            .is_some_and(|h| !h.valid(self.0.setup.wire.as_ref()))
        {
            return None;
        }
        slot.snapshot.clone()
    }

    /// Goes up when a page has something new to draw.
    pub fn revision(&self) -> u64 {
        self.0.board.revision.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        lock(&self.0.held).asks.is_some()
    }

    /// Shows `snapshot` without a worker, for a picture.
    #[cfg(test)]
    pub(crate) fn pretend(&self, id: Id, snapshot: Snapshot) {
        let slot = Slot {
            epoch: 0,
            snapshot: Some(Arc::new(snapshot)),
            headlines: None,
        };
        lock(&self.0.board.pages).insert(id, slot);
    }
}

impl Held {
    fn ask(&mut self, ask: Ask) {
        if let Some(asks) = &self.asks
            && asks.0.send(ask).is_err()
        {
            // The worker is gone. The next page that is shown starts another.
            self.asks = None;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
