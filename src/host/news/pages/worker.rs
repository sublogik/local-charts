//! The thread behind the News pages. It owns the archive and every subscription, and ends when the
//! host lets go of it.
use super::login::{Found, Login, last_owner};
use super::*;
use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

/// Live lines the pages take at most, so that charts keep theirs.
const MAX_TAPES: usize = 8;
/// Markets of one list whose numbers are asked for.
const MAX_LOOKUPS: usize = 100;
/// How long to wait after something failed before trying it again.
const AGAIN_MS: i64 = 30_000;

struct Page {
    epoch: u64,
    settings: Settings,
}

struct Worker {
    setup: Setup,
    board: Arc<Board>,
    public: Arc<dyn Public>,
    /// Wakes this thread when a job of its own ends.
    wake: Notify,
    desk: Option<Desk>,
    owner: [u8; 32],
    archive_due: i64,
    lookup_due: i64,
    login: Login,
    generation: Option<u64>,
    ibkr: Option<Arc<dyn Ibkr>>,
    pages: BTreeMap<Id, Page>,
    around: Arc<Around>,
    context: Context,
    /// IBKR's numbers of the markets around, for this connection. `None` is "not listed".
    numbers: HashMap<Arc<str>, Option<i32>>,
    lookup: Option<(Arc<str>, Job<Option<i32>>)>,
    grants: Vec<Code>,
}

/// Starts a worker. `None` when the system gives no thread: the page then stays at "Loading" and
/// the next showing tries again.
pub(super) fn start(setup: Setup, board: Arc<Board>, around: &Arc<Around>) -> Option<Asks> {
    let (asks, heard) = mpsc::channel();
    let around = around.clone();
    let jobs = asks.clone();
    std::thread::Builder::new()
        .name("news".into())
        .spawn(move || {
            let wake = Notify::new(move || {
                let _ = jobs.send(Ask::Wake);
            });
            Worker::new(setup, board, around, wake).run(&heard);
        })
        .ok()?;
    Some(Asks(asks))
}

impl Worker {
    fn new(setup: Setup, board: Arc<Board>, around: Arc<Around>, wake: Notify) -> Self {
        let owner = last_owner(&setup.store);
        let mut worker = Self {
            public: (setup.public)(),
            setup,
            board,
            wake,
            desk: None,
            owner,
            archive_due: 0,
            lookup_due: 0,
            login: Login::default(),
            generation: None,
            ibkr: None,
            pages: BTreeMap::new(),
            around,
            context: Context::default(),
            numbers: HashMap::new(),
            lookup: None,
            grants: Vec::new(),
        };
        worker.context = worker.surroundings();
        worker
    }

    fn run(&mut self, heard: &Receiver<Ask>) {
        let mut delay = None;
        loop {
            // With no page in sight there is nothing to wake up for.
            let first = match delay {
                Some(delay) => heard.recv_timeout(Duration::from_millis(delay)).ok(),
                None => match heard.recv() {
                    Ok(ask) => Some(ask),
                    Err(_) => return,
                },
            };
            for ask in first.into_iter().chain(heard.try_iter()) {
                if !self.take(ask) {
                    return;
                }
            }
            delay = self.advance(crate::clock::now_ms());
        }
    }

    /// Whether to go on.
    fn take(&mut self, ask: Ask) -> bool {
        match ask {
            Ask::End => return false,
            Ask::Wake => {}
            Ask::Show {
                id,
                epoch,
                settings,
                place,
            } => {
                self.pages.insert(
                    id,
                    Page {
                        epoch,
                        settings: settings.clone(),
                    },
                );
                self.open(crate::clock::now_ms());
                if let Some(desk) = &mut self.desk {
                    desk.show(id, self.context.clone(), settings);
                    if let Some((place, snapshot)) = place.zip(desk.snapshot(id)) {
                        let reader = place.reader(snapshot);
                        if let Some(action) = place.resume(snapshot) {
                            let _ = desk.act(id, action);
                        }
                        if let Some(key) = reader {
                            desk.restore_reader(id, key);
                        }
                    }
                }
            }
            Ask::Hide(id) => {
                self.pages.remove(&id);
                if let Some(desk) = &mut self.desk {
                    desk.hide(id);
                }
                if self.pages.is_empty() {
                    self.lookup = None;
                }
            }
            Ask::Act(id, action) => {
                if matches!(action, Action::Refresh) {
                    self.archive_due = 0;
                }
                if let Some(desk) = &mut self.desk {
                    // A storage failure shows on the page.
                    if let Ok(Some(Intent::Reconnect)) = desk.act(id, action) {
                        self.login.hurry();
                    }
                    if let Some(page) = self.pages.get_mut(&id)
                        && let Some(snapshot) = desk.snapshot(id)
                    {
                        page.settings = snapshot.settings.clone();
                    }
                }
            }
            Ask::Around(around) => {
                self.around = around;
                self.follow();
            }
            Ask::Reconnect => self.login.hurry(),
        }
        true
    }

    /// Opens the archive, once a page wants it.
    fn open(&mut self, now: i64) {
        if self.desk.is_some() || self.pages.is_empty() || now < self.archive_due {
            return;
        }
        let archive = self.setup.folder.as_ref().and_then(|folder| {
            std::fs::create_dir_all(folder).ok()?;
            Archive::open(folder, self.owner).ok()
        });
        let Some(archive) = archive else {
            self.archive_due = now.saturating_add(AGAIN_MS);
            return;
        };
        let mut desk = Desk::new(archive, self.public.clone());
        for (id, page) in &self.pages {
            desk.show(*id, self.context.clone(), page.settings.clone());
        }
        self.desk = Some(desk);
    }

    fn advance(&mut self, now: i64) -> Option<u64> {
        if self.pages.is_empty() {
            return None;
        }
        self.open(now);
        if self.desk.as_ref().is_some_and(|desk| !desk.is_connected()) {
            self.sign_in(now);
            // A connection exists but its owner is not confirmed. Reading
            // or polling the previous archive here can expose its marks and
            // request the public feed a second time when the owner changes.
            if self.setup.wire.generation().is_some()
                && self.desk.as_ref().is_some_and(|desk| !desk.is_connected())
            {
                self.put(|_, page| {
                    Some(Snapshot {
                        settings: page.settings.clone(),
                        state: if self.login.checking() {
                            State::Loading
                        } else {
                            State::Lost
                        },
                        now,
                        ..Snapshot::default()
                    })
                });
                return Some(self.login.delay(now));
            }
        }
        self.look_up(now);
        let Some(desk) = &mut self.desk else {
            self.publish_closed(now);
            return Some((self.archive_due - now).clamp(500, AGAIN_MS) as u64);
        };
        // A line is kept while it is wanted; a new one is only taken from what is to spare.
        let wanted = desk.tapes();
        self.grants.retain(|code| wanted.contains(code));
        let mut spare = self
            .setup
            .wire
            .room()
            .min(MAX_TAPES.saturating_sub(self.grants.len()));
        for code in wanted {
            if spare > 0 && !self.grants.contains(&code) {
                self.grants.push(code);
                spare -= 1;
            }
        }
        let mut delay = desk
            .advance(now, &self.grants, Some(&self.wake))
            .unwrap_or(1_000);
        if !desk.is_connected() {
            delay = delay.min(self.login.delay(now));
        }
        self.publish();
        Some(delay)
    }

    fn sign_in(&mut self, now: i64) {
        let Some(found) = self.login.step(&self.setup, now, &self.wake) else {
            return;
        };
        match found {
            Found::Login(ibkr, owner, generation) => {
                self.generation = Some(generation);
                if owner != self.owner {
                    // Another person's login: nothing of the last one's stays on the page.
                    self.owner = owner;
                    self.desk = None;
                    self.archive_due = 0;
                    self.open(now);
                }
                if let Some(desk) = &mut self.desk {
                    desk.connection(Some(ibkr.clone()), None);
                }
                self.lookup_due = 0;
                // What the last connection did not find, this one may.
                self.numbers.retain(|_, number| number.is_some());
                self.ibkr = Some(ibkr);
            }
            Found::Nothing => {
                self.generation = None;
                self.ibkr = None;
                if let Some(desk) = &mut self.desk
                    && !desk.is_lost()
                {
                    desk.connection(None, None);
                }
            }
        }
    }

    /// Asks for the number of one market the pages want and that has none.
    fn look_up(&mut self, now: i64) {
        if let Some((name, job)) = &mut self.lookup {
            let Some(answer) = job.poll() else {
                return;
            };
            let name = name.clone();
            self.lookup = None;
            match answer {
                Ok(number) => {
                    self.numbers.insert(name, number);
                    if number.is_some() {
                        self.follow();
                    }
                }
                Err(_) => self.lookup_due = now.saturating_add(AGAIN_MS),
            }
        }
        if now < self.lookup_due || !self.desk.as_ref().is_some_and(Desk::is_connected) {
            return;
        }
        let Some(ibkr) = self.ibkr.clone() else {
            return;
        };
        let scopes = |scope| self.pages.values().any(|page| page.settings.scope == scope);
        let chart = self.around.chart.iter().filter(|_| scopes(Scope::Symbol));
        let list = self
            .around
            .watchlist
            .iter()
            .take(MAX_LOOKUPS)
            .filter(|_| scopes(Scope::Watchlist));
        let next = chart
            .chain(list)
            .filter(|listing| listing.symbol.conid == 0)
            .filter_map(|listing| listing.lookup.clone())
            .find(|name| !self.numbers.contains_key(name));
        if let Some(name) = next {
            let ticker = name.clone();
            let job = Job::start(Lane::Background, Some(&self.wake), move |wanted| {
                if !wanted() {
                    return Err(Failure::Unavailable);
                }
                ibkr.conid(&ticker)
            });
            self.lookup = Some((name, job));
        }
    }

    fn follow(&mut self) {
        self.context = self.surroundings();
        if let Some(desk) = &mut self.desk {
            for id in self.pages.keys() {
                desk.follow(*id, self.context.clone());
            }
        }
    }

    /// What is around, with the numbers found so far.
    fn surroundings(&self) -> Context {
        let symbol = |listing: &Listing| {
            let mut symbol = listing.symbol.clone();
            if symbol.conid == 0
                && let Some(Some(number)) = listing
                    .lookup
                    .as_ref()
                    .and_then(|name| self.numbers.get(name))
            {
                symbol.conid = *number;
            }
            symbol
        };
        Context {
            symbol: self.around.chart.as_ref().map(symbol),
            watchlist: self.around.watchlist.iter().map(symbol).collect(),
            positions: self.around.positions.iter().map(symbol).collect(),
            canadian: self.around.canadian,
        }
    }

    fn publish(&self) {
        let Some(desk) = &self.desk else {
            return;
        };
        self.put(|id, _| desk.snapshot(id).cloned());
    }

    /// The archive cannot be opened: the page says so.
    fn publish_closed(&self, now: i64) {
        self.put(|_, page| {
            Some(Snapshot {
                state: State::Lost,
                settings: page.settings.clone(),
                context: self.context.clone(),
                storage_error: true,
                now,
                ..Snapshot::default()
            })
        });
    }

    fn put(&self, snapshot: impl Fn(Id, &Page) -> Option<Snapshot>) {
        let mut changed = false;
        for (id, page) in &self.pages {
            let Some(new) = snapshot(*id, page) else {
                continue;
            };
            let mut slots = lock(&self.board.pages);
            let Some(slot) = slots.get_mut(id).filter(|slot| slot.epoch == page.epoch) else {
                continue;
            };
            if slot
                .snapshot
                .as_ref()
                .is_none_or(|old| !old.looks_like(&new))
            {
                drop(slots);
                let headlines = self
                    .desk
                    .as_ref()
                    .and_then(|desk| {
                        headlines::Headlines::from_page(
                            *id,
                            &new,
                            self.generation,
                            &self.public,
                            desk.feeds.public_revision,
                        )
                    })
                    .map(Arc::new);
                let mut slots = lock(&self.board.pages);
                let Some(slot) = slots.get_mut(id).filter(|slot| slot.epoch == page.epoch) else {
                    continue;
                };
                slot.headlines = headlines;
                slot.snapshot = Some(Arc::new(new));
                changed = true;
            }
        }
        if changed {
            self.board.revision.fetch_add(1, Ordering::Release);
            self.setup.notify.notify();
        }
    }
}
