//! Small shared pools for blocking, replaceable background requests, and [`Pending`], the handle
//! the frame loop keeps for one answer from them.
//!
//! Work started from a frame (a search, a test connection, a file dialog) goes through
//! [`WorkQueue::start`], [`start`] or [`start_for`] and is polled each frame through the
//! [`Pending`] it returns; the job calls its [`Notify`] when it ends, so the answer is drawn at once.

use crate::service::notify::Notify;
use local_charts_market::ports::http::Pace;
use local_charts_market_core::DataSource;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::grammar::perpetual::split_market;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc};

type Job = Box<dyn FnOnce() + Send + 'static>;

/// The stack of every thread that runs the user's scripts. A script may go as deep as its thread's
/// stack lets it before it is stopped with an error, so this is twice the usual 2 MB: a script
/// that fits those runs, with what the engine keeps in reserve to spare. The system hands out only
/// what a thread uses.
pub const SCRIPT_STACK_BYTES: usize = 4 << 20;

/// How soon what a job asks its provider for is wanted, most urgent first. A provider that lets
/// few requests through at a time (Interactive Brokers) takes them in this order.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Urgency {
    /// The newest candles of a chart on screen.
    Shown,
    /// What completes that chart: its studies' own history and its nights.
    Study,
    /// The candles before the ones a chart holds.
    Older,
    /// What nobody is looking at: sparklines, scans.
    Background,
}

thread_local! {
    static SET_ASIDE: Cell<bool> = const { Cell::new(false) };
    static URGENCY: Cell<Urgency> = const { Cell::new(Urgency::Shown) };
    static PERMITS: RefCell<Option<Arc<Permits>>> = const { RefCell::new(None) };
}

/// The urgency of the job this thread runs.
pub fn urgency() -> Urgency {
    URGENCY.get()
}

/// Runs `job` with another urgency than its worker's.
pub fn with_urgency<T>(urgency: Urgency, job: impl FnOnce() -> T) -> T {
    struct Before(Urgency);
    impl Drop for Before {
        fn drop(&mut self) {
            URGENCY.set(self.0);
        }
    }
    let _before = Before(URGENCY.replace(urgency));
    job()
}

/// How many more jobs of a queue may compute now. Below zero while more do than that.
struct Permits {
    free: Mutex<isize>,
    freed: Condvar,
}

/// The most jobs of one queue that computed at once beyond what it lets start.
#[cfg(test)]
pub(crate) static MOST_OVER: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);

impl Permits {
    /// For a job that starts, which holds nothing yet: waits until one is free.
    fn take(&self) {
        let mut free = self
            .freed
            .wait_while(lock(&self.free), |free| *free <= 0)
            .unwrap_or_else(PoisonError::into_inner);
        *free -= 1;
    }

    /// For a job that goes on after its wait. It never waits here: it can hold a lock that the
    /// jobs with the other permits wait for. New jobs start again once the count is above zero.
    fn take_back(&self) {
        let mut free = lock(&self.free);
        *free -= 1;
        #[cfg(test)]
        MOST_OVER.fetch_max(-*free, std::sync::atomic::Ordering::Relaxed);
    }

    fn give_back(&self) {
        *lock(&self.free) += 1;
        self.freed.notify_one();
    }
}

/// Runs `wait`, which mostly waits for a provider, without counting this thread among the jobs
/// that compute on its queue ([`WorkQueue::waiting_apart`]): another may start meanwhile. After it
/// this thread goes on at once, so for a moment more can compute than may start.
pub fn while_waiting<T>(wait: impl FnOnce() -> T) -> T {
    struct Resume(Arc<Permits>);
    impl Drop for Resume {
        fn drop(&mut self) {
            self.0.take_back();
            PERMITS.set(Some(self.0.clone()));
        }
    }
    let _resume = PERMITS.take().map(|permits| {
        permits.give_back();
        Resume(permits)
    });
    wait()
}

/// Whether this thread is a worker set aside to wait for a provider's budget a minute. Any other
/// (the UI thread, the general workers that every provider shares) must not be held that long.
pub fn may_wait_for_budget() -> bool {
    SET_ASIDE.get()
}

/// For the threads this one starts to do its own work: run on each, it gives them this one's
/// leave to wait for a budget and its urgency.
pub fn pass_on_budget_leave() -> impl Fn() + Send + Sync {
    let (allowed, urgency) = (may_wait_for_budget(), urgency());
    move || {
        SET_ASIDE.set(allowed);
        URGENCY.set(urgency);
    }
}

/// A fixed set of worker threads, started on first use, fed from one queue.
pub struct WorkQueue {
    workers: usize,
    /// Its workers may wait for a budget ([`may_wait_for_budget`]).
    set_aside: bool,
    urgency: Urgency,
    /// While this many of its jobs compute none starts, when fewer than its workers.
    computing: Option<isize>,
    sender: OnceLock<mpsc::Sender<Job>>,
}

impl WorkQueue {
    pub const fn new(workers: usize) -> Self {
        Self {
            workers,
            set_aside: false,
            urgency: Urgency::Shown,
            computing: None,
            sender: OnceLock::new(),
        }
    }

    /// A queue that starts a job while fewer than `computing` run, not counting the ones that are
    /// waiting for a provider ([`while_waiting`]), up to `workers` in all.
    pub(crate) const fn waiting_apart(computing: isize, workers: usize) -> Self {
        let mut queue = Self::new(workers);
        queue.computing = Some(computing);
        queue
    }

    const fn urgency(mut self, urgency: Urgency) -> Self {
        self.urgency = urgency;
        self
    }

    /// Workers for requests that may wait for their provider's budget.
    const fn set_aside(workers: usize) -> Self {
        let mut queue = Self::new(workers);
        queue.set_aside = true;
        queue
    }

    pub fn submit(&self, job: impl FnOnce() + Send + 'static) {
        let sender = self.sender.get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<Job>();
            let receiver = Arc::new(Mutex::new(receiver));
            let permits = self.computing.map(|computing| {
                Arc::new(Permits {
                    free: Mutex::new(computing),
                    freed: Condvar::new(),
                })
            });
            for _ in 0..self.workers {
                let receiver = receiver.clone();
                let permits = permits.clone();
                let (set_aside, urgency) = (self.set_aside, self.urgency);
                let worker = std::thread::Builder::new().stack_size(SCRIPT_STACK_BYTES);
                let started = worker.spawn(move || {
                    SET_ASIDE.set(set_aside);
                    URGENCY.set(urgency);
                    loop {
                        let job = lock(&receiver).recv();
                        let Ok(job) = job else { break };
                        let Some(permits) = &permits else {
                            job();
                            continue;
                        };
                        permits.take();
                        PERMITS.set(Some(permits.clone()));
                        let computed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                        PERMITS.set(None);
                        permits.give_back();
                        if let Err(panic) = computed {
                            std::panic::resume_unwind(panic);
                        }
                    }
                });
                // As `std::thread::spawn` does: without its workers the queue would never answer.
                started.expect("start a worker thread");
            }
            sender
        });
        let _ = sender.send(Box::new(job));
    }

    /// Runs `job` on these workers and returns the handle its answer arrives on. When the job ends
    /// (answered, panicked, or dropped before it ran) `notify` is called to ask for a frame, so a view
    /// that polls the handle sees the end without a timer of its own.
    pub fn start<T: Send + 'static>(
        &self,
        notify: Option<Notify>,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Pending<T> {
        let (sender, receiver) = mpsc::channel();
        let finish = Finish {
            sender: Some(sender),
            notify,
        };
        self.submit(move || {
            // Caught so a panicking job never takes a shared worker down with it; the panic hook
            // has already reported it.
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).ok();
            finish.answer(answer);
        });
        Pending {
            state: State::Running(receiver),
        }
    }
}

/// The job's end of a [`Pending`]: sends the answer, then (also when it is dropped unanswered, by
/// a queue that never ran it) closes the channel and notifies, in that order, so the
/// frame it wakes sees the end.
struct Finish<T> {
    sender: Option<mpsc::Sender<T>>,
    notify: Option<Notify>,
}

impl<T> Finish<T> {
    fn answer(self, answer: Option<T>) {
        if let (Some(sender), Some(answer)) = (&self.sender, answer) {
            // The handle may be gone: nobody wants the answer any more.
            let _ = sender.send(answer);
        }
    }
}

impl<T> Drop for Finish<T> {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(notify) = &self.notify {
            notify.notify();
        }
    }
}

/// One answer from a job started on a [`WorkQueue`], polled from the frame loop.
///
/// A job that panicked or was dropped before it ran ends without an answer: [`Pending::poll`] then
/// returns `None` and [`Pending::is_pending`] turns false, and [`Pending::poll_or`] answers in its
/// place. Dropping the handle never blocks and does not stop the job: it runs to the end and its
/// answer is thrown away.
pub struct Pending<T> {
    state: State<T>,
}

enum State<T> {
    Running(mpsc::Receiver<T>),
    /// Ended without an answer, not yet reported by [`Pending::poll_or`].
    Lost,
    /// Answered (and the answer taken), or the loss reported.
    Done,
}

impl<T> Pending<T> {
    /// The answer, the one time it is there; `None` while the job runs and after.
    pub fn poll(&mut self) -> Option<T> {
        let State::Running(receiver) = &self.state else {
            return None;
        };
        match receiver.try_recv() {
            Ok(answer) => {
                self.state = State::Done;
                Some(answer)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.state = State::Lost;
                None
            }
        }
    }

    /// Like [`Self::poll`], but a job that ended without an answer answers `lost()`, once.
    pub fn poll_or(&mut self, lost: impl FnOnce() -> T) -> Option<T> {
        let answer = self.poll();
        if matches!(self.state, State::Lost) {
            self.state = State::Done;
            return Some(lost());
        }
        answer
    }

    /// Whether the job may still answer.
    pub fn is_pending(&self) -> bool {
        matches!(self.state, State::Running(_))
    }
}

/// Several jobs answered together, such as one search asked of several providers.
pub struct PendingAll<T> {
    jobs: Vec<(Pending<T>, Option<T>)>,
    taken: bool,
}

impl<T> PendingAll<T> {
    pub fn new(jobs: impl IntoIterator<Item = Pending<T>>) -> Self {
        Self {
            jobs: jobs.into_iter().map(|job| (job, None)).collect(),
            taken: false,
        }
    }

    /// Once every job has ended, the answers in the order the jobs were given (`None` for a job
    /// that ended without one); `None` before that, and after they were taken.
    pub fn poll(&mut self) -> Option<Vec<Option<T>>> {
        if self.taken {
            return None;
        }
        for (job, answer) in &mut self.jobs {
            if let Some(arrived) = job.poll() {
                *answer = Some(arrived);
            }
        }
        if self.jobs.iter().any(|(job, _)| job.is_pending()) {
            return None;
        }
        self.taken = true;
        Some(
            std::mem::take(&mut self.jobs)
                .into_iter()
                .map(|(_, answer)| answer)
                .collect(),
        )
    }
}

/// Jobs under way, one per key and no more than a limit at once. For many small requests: what
/// has not been started yet is still the caller's to drop.
pub struct PendingMap<K, T> {
    jobs: HashMap<K, Pending<T>>,
    limit: usize,
}

impl<K: Clone + Eq + Hash, T> PendingMap<K, T> {
    pub fn new(limit: usize) -> Self {
        Self {
            jobs: HashMap::new(),
            limit,
        }
    }

    pub fn contains(&self, key: &K) -> bool {
        self.jobs.contains_key(key)
    }

    /// Starts `job` for `key`, unless one is under way for it or the limit is reached.
    pub fn start_with(&mut self, key: &K, job: impl FnOnce() -> Pending<T>) {
        if self.jobs.len() < self.limit && !self.jobs.contains_key(key) {
            self.jobs.insert(key.clone(), job());
        }
    }

    /// The jobs that ended since the last call, each with its answer or `None` when it ended
    /// without one.
    pub fn take_ended(&mut self) -> Vec<(K, Option<T>)> {
        let mut ended = Vec::new();
        for (key, job) in &mut self.jobs {
            let answer = job.poll();
            if answer.is_some() || !job.is_pending() {
                ended.push((key.clone(), answer));
            }
        }
        for (key, _) in &ended {
            self.jobs.remove(key);
        }
        ended
    }
}

/// How long a test waits for a background job before it calls it hung. Only a hang gets this far: a
/// test goes on as soon as the job ends. It is long because the tests share the queues above with
/// every other test running, so on a loaded machine a job that takes no time can wait its turn for
/// many seconds.
#[cfg(test)]
pub(crate) const JOB_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);

/// Calls `step` until it says it is done, pausing a moment between calls, and fails the test with
/// `what` if it is still not done after [`JOB_DEADLINE`]. For a test that polls as frames do: the
/// wait is a time, not a number of tries, and running out of it is never silent.
#[cfg(test)]
#[track_caller]
pub(crate) fn wait_until(what: &str, mut step: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !step() {
        assert!(started.elapsed() < JOB_DEADLINE, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(test)]
impl<T> Pending<T> {
    /// A handle answered by whatever a test sends on the other end of `receiver`.
    pub fn from_receiver(receiver: mpsc::Receiver<T>) -> Self {
        Self {
            state: State::Running(receiver),
        }
    }

    /// Blocks until the answer comes, for a test with no frame loop: `None` when the job ended
    /// without one. Gives up after [`JOB_DEADLINE`].
    pub fn wait(mut self) -> Option<T> {
        let State::Running(receiver) = std::mem::replace(&mut self.state, State::Done) else {
            return None;
        };
        match receiver.recv_timeout(JOB_DEADLINE) {
            Ok(answer) => Some(answer),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the job never answered"),
        }
    }
}

/// Image downloads get their own workers, so a screenful of new logos never queues in front of a
/// chart's candles.
pub static IMAGES: WorkQueue = WorkQueue::new(4);

/// Pictures for drawings are read and decoded on workers of their own, so a chart with a few large
/// images never holds up a chart's candles.
pub static ASSETS: WorkQueue = WorkQueue::new(2);

/// Link previews are fetched one at a time and only when the user asks, from a pool of their own.
pub static LINKS: WorkQueue = WorkQueue::new(1);

/// The updater's release check and download get one worker of their own: a download can run for
/// minutes and must never hold one of the general workers that fetch candles and alert quotes.
pub static UPDATES: WorkQueue = WorkQueue::new(1);

/// A sign-in waits on the user at the broker's site for up to ten minutes, so it has a worker of
/// its own and never holds one of the others.
pub static SIGN_IN: WorkQueue = WorkQueue::new(1);

/// Chart snapshots, file dialogs and tests that read a saved key wait on things that take as long
/// as the user or the network does (a save panel, a Keychain prompt, an upload), so they never
/// borrow a general worker.
pub static SNAPSHOTS: WorkQueue = WorkQueue::new(2);

/// Chart-local studies and interactive Pine work can still start while every history
/// worker is waiting for a provider. These pools are lazy and share no provider workers.
pub static SCRIPTS: WorkQueue = WorkQueue::new(2);
/// A chart script can wait synchronously for request.* candles. Keep at most four such
/// chart runs computing, the same bound as before the interactive pool was split out. One that
/// waits for the Gateway does not count: the studies of ten charts can wait for ten answers. The
/// ones answered together go on together.
pub static SCRIPT_HISTORY: WorkQueue = WorkQueue::waiting_apart(4, 32).urgency(Urgency::Study);

/// The workers that requests to market providers run on, and everything else without a pool of its
/// own. The app has one set, [`LANES`]; a test that has to hold workers busy builds its own, so it
/// never delays the tests that run beside it.
struct Lanes {
    /// Candle fetches, and any job with no more particular home.
    general: WorkQueue,
    /// Searches the user is typing into run apart from candle fetches, so a picker never waits
    /// behind a busy chart; a rate-limited provider's search still takes that provider's lane.
    searches: WorkQueue,
    /// Rate-limited providers get a worker each: a request sleeping until its slot comes (seconds,
    /// for CoinGecko, GeckoTerminal and Kraken; a second and the download for Tiingo, a second for
    /// the crypto market caps) must not hold
    /// one of the general workers that fetch other charts' candles. One worker matches the limiter,
    /// which lets one request through at a time anyway.
    coingecko: WorkQueue,
    geckoterminal: WorkQueue,
    kraken: WorkQueue,
    tiingo: WorkQueue,
    crypto_cap: WorkQueue,
    deriv: WorkQueue,
    /// Deriv's older pages, which may sleep up to a minute on the small allowance for old
    /// history: no chart's newest candles wait behind them.
    deriv_older: WorkQueue,
    /// The user's MetaTrader terminal answers one question at a time, and a first download keeps
    /// it for seconds.
    metatrader: WorkQueue,
    /// The user's Trader Workstation or IB Gateway keeps one connection and spaces its history
    /// requests, and a call waits as long as the program takes to answer or to be found: no chart
    /// of another provider waits behind it.
    ibkr: WorkQueue,
    /// Symbol discovery has its own pacing budget. Neither bars nor chart
    /// openings should keep an interactive ticker search queued.
    ibkr_search: WorkQueue,
    /// The candles before the ones a chart holds. Each waits for its turn in the Gateway's one
    /// history queue, so as many as the charts of a full layout may.
    ibkr_older: WorkQueue,
    /// The sparklines of watchlist rows, one job a row: apart from the older candles, which a
    /// long list would hold up here before the Gateway's queue could order them.
    ibkr_glance: WorkQueue,
    /// Interactive Brokers screener scans, which can take minutes: one worker, so nothing a chart
    /// needs stalls behind them.
    ibkr_background: WorkQueue,
    /// The nights of 24-hour charts, whose venue takes many seconds to answer several requests:
    /// a chart that already shows its day session waits here, never in the way of another opening.
    ibkr_nights: WorkQueue,
    schwab: WorkQueue,
    massive: WorkQueue,
    /// Alpaca's requests go at once while its budget has room, so as many as the general workers.
    /// The only workers that wait for it: elsewhere its requests are counted and go.
    alpaca: WorkQueue,
    /// Binance's, as Alpaca's. Its futures API keeps a budget of its own, so a wait for that one
    /// holds up no spot chart.
    binance: WorkQueue,
    binance_futures: WorkQueue,
    /// Twelve Data's: a few credits a minute, so a request waits its turn on the plan's budget
    /// here and holds no worker anything else needs.
    twelvedata: WorkQueue,
    /// A formula's candles wait on whatever its markets' venues keep to, so they take none of the
    /// workers above and may wait for a budget.
    formula: WorkQueue,
    /// A formula with a market whose host spaces its requests: it sleeps through those slots, so
    /// it waits apart from the formulas that need not.
    paced_formula: WorkQueue,
}

impl Lanes {
    const fn new() -> Self {
        Self {
            general: WorkQueue::new(4),
            searches: WorkQueue::new(4),
            coingecko: WorkQueue::new(1),
            geckoterminal: WorkQueue::new(1),
            kraken: WorkQueue::new(1),
            tiingo: WorkQueue::new(1),
            crypto_cap: WorkQueue::new(1),
            deriv: WorkQueue::new(1),
            deriv_older: WorkQueue::new(1),
            metatrader: WorkQueue::set_aside(2),
            // Independent price histories can open together. Repeated contracts and
            // the sustained rate still share the Gateway's pacing budget.
            ibkr: WorkQueue::set_aside(12),
            ibkr_search: WorkQueue::set_aside(1),
            ibkr_older: WorkQueue::set_aside(8).urgency(Urgency::Older),
            ibkr_glance: WorkQueue::set_aside(3).urgency(Urgency::Background),
            ibkr_background: WorkQueue::set_aside(1).urgency(Urgency::Background),
            ibkr_nights: WorkQueue::set_aside(8).urgency(Urgency::Study),
            schwab: WorkQueue::set_aside(2),
            massive: WorkQueue::set_aside(1),
            alpaca: WorkQueue::set_aside(4),
            binance: WorkQueue::set_aside(4),
            binance_futures: WorkQueue::set_aside(4),
            twelvedata: WorkQueue::set_aside(2),
            formula: WorkQueue::set_aside(4),
            paced_formula: WorkQueue::set_aside(2),
        }
    }

    /// The workers that suit requests to `source`'s provider: a lane of their own where its host
    /// keeps a schedule (the lane of that schedule), else the general workers.
    fn of(&self, source: DataSource) -> &WorkQueue {
        if source == DataSource::Formula {
            return &self.formula;
        }
        if source == DataSource::MetaTrader {
            return &self.metatrader;
        }
        if source == DataSource::Ibkr {
            return &self.ibkr;
        }
        match crate::service::for_source(source).info().pace {
            Some(Pace::CoinGecko) => &self.coingecko,
            Some(Pace::GeckoTerminal) => &self.geckoterminal,
            Some(Pace::Kraken) => &self.kraken,
            Some(Pace::Tiingo) => &self.tiingo,
            Some(Pace::Schwab) => &self.schwab,
            Some(Pace::Massive) => &self.massive,
            Some(Pace::CryptoCap) => &self.crypto_cap,
            Some(Pace::Deriv | Pace::DerivHistory) => &self.deriv,
            Some(Pace::Alpaca { .. }) => &self.alpaca,
            Some(Pace::Binance { futures: true, .. } | Pace::BinanceOpenInterest) => {
                &self.binance_futures
            }
            Some(Pace::Binance { .. }) => &self.binance,
            Some(Pace::TwelveData { .. }) => &self.twelvedata,
            None => &self.general,
        }
    }

    /// [`Self::of`] for the candles or price of the market `symbol` names on `source`.
    fn of_market(&self, source: DataSource, symbol: &str) -> &WorkQueue {
        if source == DataSource::Formula && is_paced_formula(symbol) {
            return &self.paced_formula;
        }
        if source == DataSource::Binance && split_market(symbol).1 == Market::Perpetual {
            return &self.binance_futures;
        }
        self.of(source)
    }

    /// [`Self::of`] for background work (such as screener scans) that must not block interactive
    /// searches or chart switches.
    fn of_background(&self, source: DataSource) -> &WorkQueue {
        if source == DataSource::Ibkr {
            return &self.ibkr_background;
        }
        self.of(source)
    }

    /// [`Self::of_market`] for the candles before the ones a chart holds.
    fn of_older(&self, source: DataSource, symbol: &str) -> &WorkQueue {
        if source == DataSource::Deriv {
            return &self.deriv_older;
        }
        if source == DataSource::Ibkr {
            return &self.ibkr_older;
        }
        self.of_market(source, symbol)
    }

    /// [`Self::of_market`] for what nobody is waiting for.
    fn of_glance(&self, source: DataSource, symbol: &str) -> &WorkQueue {
        if source == DataSource::Ibkr {
            return &self.ibkr_glance;
        }
        self.of_market(source, symbol)
    }

    /// The workers that suit a search of `source`'s provider: its lane where its host spaces
    /// requests, otherwise the search workers (a search never waits for a budget of candles).
    /// Twelve Data's first search downloads its lists, seven requests of a budget of a few a
    /// minute, which only its own lane's workers wait for.
    fn of_search(&self, source: DataSource) -> &WorkQueue {
        if source == DataSource::Ibkr {
            return &self.ibkr_search;
        }
        if crate::service::is_paced(source)
            || source == DataSource::TwelveData
            || source == DataSource::MetaTrader
        {
            self.of(source)
        } else {
            &self.searches
        }
    }
}

static LANES: Lanes = Lanes::new();

/// Whether the formula `symbol` has a market whose host spaces its requests.
pub fn is_paced_formula(symbol: &str) -> bool {
    DataSource::Formula
        .request_sources(symbol)
        .into_iter()
        .any(crate::service::is_paced)
}

pub fn submit(job: impl FnOnce() + Send + 'static) {
    LANES.general.submit(job);
}

/// Runs `job` on the general workers; see [`WorkQueue::start`].
pub fn start<T: Send + 'static>(
    notify: Option<Notify>,
    job: impl FnOnce() -> T + Send + 'static,
) -> Pending<T> {
    LANES.general.start(notify, job)
}

/// Runs a request to `source`'s provider on the workers that suit it.
pub fn submit_for(source: DataSource, job: impl FnOnce() + Send + 'static) {
    LANES.of(source).submit(job);
}

/// Runs a request to `source`'s provider on the workers that suit it, as [`WorkQueue::start`].
pub fn start_for<T: Send + 'static>(
    source: DataSource,
    notify: Option<Notify>,
    job: impl FnOnce() -> T + Send + 'static,
) -> Pending<T> {
    LANES.of(source).start(notify, job)
}

/// Runs a background request (such as a screener scan) to `source`'s provider on the workers
/// that suit it: Interactive Brokers gets its own single background worker so interactive searches
/// and chart switches never stall behind multi-minute scans.
pub fn start_background_for<T: Send + 'static>(
    source: DataSource,
    notify: Option<Notify>,
    job: impl FnOnce() -> T + Send + 'static,
) -> Pending<T> {
    LANES.of_background(source).start(notify, job)
}

/// [`submit_for`] a request for the market `symbol` names: a formula's go where its markets'
/// providers let them.
pub fn submit_for_market(source: DataSource, symbol: &str, job: impl FnOnce() + Send + 'static) {
    LANES.of_market(source, symbol).submit(job);
}

/// Fetches the nights of an Interactive Brokers chart that already shows its day session.
pub fn submit_for_nights(job: impl FnOnce() + Send + 'static) {
    LANES.ibkr_nights.submit(job);
}

/// [`submit_for_market`] a request for the candles before the ones a chart holds.
pub fn submit_for_older(source: DataSource, symbol: &str, job: impl FnOnce() + Send + 'static) {
    LANES
        .of_older(source, symbol)
        .submit(move || with_urgency(Urgency::Older, job));
}

/// [`submit_for_market`] a request nobody is waiting for, such as a row's sparkline: it goes after
/// what the charts on screen need where a provider takes its requests in order.
pub fn submit_for_glance(source: DataSource, symbol: &str, job: impl FnOnce() + Send + 'static) {
    LANES
        .of_glance(source, symbol)
        .submit(move || with_urgency(Urgency::Background, job));
}

/// [`submit_for_older`] as [`WorkQueue::start`].
pub fn start_for_older<T: Send + 'static>(
    source: DataSource,
    symbol: &str,
    notify: Option<Notify>,
    job: impl FnOnce() -> T + Send + 'static,
) -> Pending<T> {
    LANES
        .of_older(source, symbol)
        .start(notify, move || with_urgency(Urgency::Older, job))
}

/// [`submit_for_market`] as [`WorkQueue::start`].
pub fn start_for_market<T: Send + 'static>(
    source: DataSource,
    symbol: &str,
    notify: Option<Notify>,
    job: impl FnOnce() -> T + Send + 'static,
) -> Pending<T> {
    LANES.of_market(source, symbol).start(notify, job)
}

/// Runs a search of `source`'s provider for a picker, as [`WorkQueue::start`]: on that provider's
/// lane when it has one, otherwise on the search workers.
pub fn start_search<T: Send + 'static>(
    source: DataSource,
    notify: Option<Notify>,
    job: impl FnOnce() -> T + Send + 'static,
) -> Pending<T> {
    LANES.of_search(source).start(notify, job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_history_that_waits_for_its_allowance_holds_up_no_newest_candles() {
        let lanes = Lanes::new();
        let newest = lanes.of_market(DataSource::Deriv, "R_75");
        assert!(!std::ptr::eq(
            lanes.of_older(DataSource::Deriv, "R_75"),
            newest
        ));
        let ibkr_interactive = lanes.of_market(DataSource::Ibkr, "AAPL");
        let search = lanes.of_search(DataSource::Ibkr);
        assert!(!std::ptr::eq(search, ibkr_interactive));
        assert!(!std::ptr::eq(search, lanes.of_background(DataSource::Ibkr)));
        let ibkr_older = lanes.of_older(DataSource::Ibkr, "AAPL");
        let ibkr_background = lanes.of_background(DataSource::Ibkr);
        assert!(!std::ptr::eq(ibkr_older, ibkr_interactive));
        assert!(!std::ptr::eq(ibkr_older, ibkr_background));
        assert!(std::ptr::eq(ibkr_background, &lanes.ibkr_background));
        // A long watchlist's sparklines hold up neither a page nor a chart.
        let ibkr_glance = lanes.of_glance(DataSource::Ibkr, "AAPL");
        for other in [ibkr_older, ibkr_interactive, ibkr_background, search] {
            assert!(!std::ptr::eq(ibkr_glance, other));
        }
        assert!(std::ptr::eq(
            lanes.of_background(DataSource::Yahoo),
            lanes.of(DataSource::Yahoo)
        ));
        assert!(std::ptr::eq(
            lanes.of_older(DataSource::Kraken, "BTC/USD"),
            lanes.of_market(DataSource::Kraken, "BTC/USD")
        ));
    }

    #[test]
    fn jobs_waiting_for_a_provider_leave_their_turn_to_compute_to_others() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let queue = WorkQueue::waiting_apart(2, 8).urgency(Urgency::Study);
        let computing = Arc::new(AtomicUsize::new(0));
        let (release, hold) = mpsc::channel::<()>();
        let hold = Arc::new(Mutex::new(hold));
        let (entered, waiting) = mpsc::channel();
        let compute = |computing: &AtomicUsize| {
            assert!(computing.fetch_add(1, Ordering::SeqCst) < 2);
            std::thread::sleep(std::time::Duration::from_millis(2));
            computing.fetch_sub(1, Ordering::SeqCst);
        };
        let blocked: Vec<_> = (0..6)
            .map(|n| {
                let (computing, hold, entered) = (computing.clone(), hold.clone(), entered.clone());
                queue.start(None, move || {
                    compute(&computing);
                    while_waiting(|| {
                        let _ = entered.send(());
                        let _ = lock(&hold).recv();
                        assert!(n != 0, "a wait that ends in a panic");
                    });
                    urgency()
                })
            })
            .collect();
        for _ in 0..6 {
            waiting.recv_timeout(JOB_DEADLINE).expect("all six wait");
        }
        let through = queue.start(None, move || 7);
        assert_eq!(through.wait(), Some(7), "a computing turn was free");
        drop(release);
        let ended: Vec<_> = blocked.into_iter().map(Pending::wait).collect();
        assert_eq!(ended[0], None);
        assert!(ended[1..].iter().all(|end| *end == Some(Urgency::Study)));
        for _ in 0..8 {
            assert_eq!(queue.start(None, || 1).wait(), Some(1));
        }
    }

    #[test]
    fn a_thread_a_job_starts_is_as_urgent_as_the_job() {
        with_urgency(Urgency::Background, || {
            let inherit = pass_on_budget_leave();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    assert_eq!(urgency(), Urgency::Shown);
                    inherit();
                    assert_eq!(urgency(), Urgency::Background);
                });
            });
        });
    }

    #[test]
    fn older_candles_are_asked_for_as_such_whatever_worker_reads_them() {
        for source in [DataSource::Formula, DataSource::Ibkr] {
            let (said, heard) = mpsc::channel();
            submit_for_older(source, "IBKR:AAPL/IBKR:MSFT", move || {
                let _ = said.send(urgency());
            });
            assert_eq!(heard.recv_timeout(JOB_DEADLINE), Ok(Urgency::Older));
            let started = start_for_older(source, "IBKR:AAPL/IBKR:MSFT", None, urgency);
            assert_eq!(started.wait(), Some(Urgency::Older));
        }
    }

    #[test]
    fn a_job_whose_answer_came_goes_on_though_all_others_wait_for_it() {
        let queue = WorkQueue::waiting_apart(4, 32);
        let held = Arc::new(Mutex::new(()));
        let (answer, answered) = mpsc::channel::<()>();
        let (started, starts) = mpsc::channel();
        let (ended, ends) = mpsc::channel();
        {
            let (held, started, ended) = (held.clone(), started.clone(), ended.clone());
            queue.submit(move || {
                let _held = lock(&held);
                while_waiting(|| {
                    let _ = started.send(());
                    let _ = answered.recv();
                });
                let _ = ended.send(());
            });
        }
        starts.recv_timeout(JOB_DEADLINE).expect("the first waits");
        for _ in 0..5 {
            let (held, started, ended) = (held.clone(), started.clone(), ended.clone());
            queue.submit(move || {
                let _ = started.send(());
                drop(lock(&held));
                let _ = ended.send(());
            });
        }
        for _ in 0..4 {
            starts.recv_timeout(JOB_DEADLINE).expect("every turn taken");
        }
        drop(answer);
        for n in 0..6 {
            ends.recv_timeout(JOB_DEADLINE)
                .unwrap_or_else(|_| panic!("only {n} of 6 jobs ended"));
        }
    }

    #[test]
    fn a_formula_with_a_paced_market_waits_apart() {
        let lanes = Lanes::new();
        let of = |symbol| lanes.of_market(DataSource::Formula, symbol) as *const WorkQueue;
        assert_eq!(of("KRAKEN:BTC/USD/2"), &lanes.paced_formula as *const _);
        assert_eq!(of("BINANCE:BTCUSDT/2"), &lanes.formula as *const _);
    }
    use crate::service::notify::counting::counter;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn poll_until<T>(pending: &mut Pending<T>) -> Option<T> {
        let mut answer = None;
        wait_until("the job never ended", || {
            answer = pending.poll();
            answer.is_some() || !pending.is_pending()
        });
        answer
    }

    #[test]
    fn a_finished_job_answers_once_and_asks_for_a_repaint() {
        let queue = WorkQueue::new(1);
        let (notify, repaints) = counter();
        let mut pending = queue.start(Some(notify), || 7);
        assert_eq!(poll_until(&mut pending), Some(7));
        assert!(!pending.is_pending());
        assert_eq!(pending.poll(), None, "the answer is taken once");
        assert_eq!(pending.poll_or(|| 0), None, "an answered job is not lost");
        assert!(repaints.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn a_job_still_running_is_pending() {
        let queue = WorkQueue::new(1);
        let (release, released) = mpsc::channel::<()>();
        let mut pending = queue.start(None, move || released.recv().is_ok());
        assert_eq!(pending.poll(), None);
        assert!(pending.is_pending());
        release.send(()).unwrap();
        assert_eq!(poll_until(&mut pending), Some(true));
    }

    #[test]
    fn a_panicking_job_ends_without_an_answer_and_the_worker_survives() {
        let queue = WorkQueue::new(1);
        let (notify, repaints) = counter();
        let mut lost = queue.start(Some(notify), || -> u8 { panic!("the job failed") });
        assert_eq!(poll_until(&mut lost), None);
        assert!(!lost.is_pending());
        assert_eq!(lost.poll_or(|| 9), Some(9), "the loss is answered once");
        assert_eq!(lost.poll_or(|| 9), None);
        assert!(
            repaints.load(Ordering::SeqCst) >= 1,
            "a lost job repaints too"
        );
        // The only worker is still there to run the next job.
        assert_eq!(queue.start(None, || 3).wait(), Some(3));
    }

    #[test]
    fn a_lost_job_is_reported_by_poll_or_on_the_frame_it_is_seen() {
        let (sender, receiver) = mpsc::channel::<u8>();
        let mut pending = Pending::from_receiver(receiver);
        assert_eq!(pending.poll_or(|| 1), None);
        drop(sender);
        assert_eq!(pending.poll_or(|| 1), Some(1));
        assert!(!pending.is_pending());
    }

    #[test]
    fn jobs_answered_together_wait_for_the_last_and_keep_their_order() {
        let queue = WorkQueue::new(2);
        let (release, released) = mpsc::channel::<()>();
        let mut all = PendingAll::new([
            queue.start(None, move || released.recv().map(|()| 1).unwrap_or(0)),
            queue.start(None, || -> u8 { panic!("this one fails") }),
            queue.start(None, || 3),
        ]);
        let deadline = Instant::now() + Duration::from_millis(100);
        while Instant::now() < deadline {
            assert_eq!(all.poll(), None, "the first is still running");
            std::thread::sleep(Duration::from_millis(5));
        }
        release.send(()).unwrap();
        let mut answers = None;
        wait_until("the jobs never ended", || {
            answers = all.poll();
            answers.is_some()
        });
        let answers = answers.expect("answered");
        assert_eq!(answers, [Some(1), None, Some(3)]);
        assert_eq!(all.poll(), None, "the answers are taken once");
    }

    #[test]
    fn a_map_of_jobs_keeps_to_its_limit_and_reports_the_lost_ones() {
        let queue = WorkQueue::new(4);
        let mut jobs: PendingMap<u8, u8> = PendingMap::new(2);
        let (release, released) = mpsc::channel::<()>();
        jobs.start_with(&1, || {
            queue.start(None, move || released.recv().map(|()| 1).unwrap_or(0))
        });
        jobs.start_with(&2, || {
            queue.start(None, || -> u8 { panic!("this one fails") })
        });
        jobs.start_with(&3, || unreachable!("over the limit"));
        jobs.start_with(&1, || unreachable!("already under way"));
        assert!(jobs.contains(&1) && jobs.contains(&2) && !jobs.contains(&3));

        let mut ended = Vec::new();
        wait_until("the job never ended", || {
            ended = jobs.take_ended();
            !ended.is_empty()
        });
        assert_eq!(ended, [(2, None)]);
        release.send(()).unwrap();
        let mut ended = Vec::new();
        wait_until("the job never ended", || {
            ended = jobs.take_ended();
            !ended.is_empty()
        });
        assert_eq!(ended, [(1, Some(1))]);
        assert!(!jobs.contains(&1));
    }

    #[test]
    fn dropping_the_handle_neither_blocks_nor_stops_the_job() {
        let queue = WorkQueue::new(1);
        let (release, released) = mpsc::channel::<()>();
        let (ran, did_run) = mpsc::channel::<()>();
        let pending = queue.start(None, move || {
            let _ = released.recv();
            let _ = ran.send(());
        });
        let dropped = Instant::now();
        drop(pending);
        assert!(dropped.elapsed() < Duration::from_secs(1));
        release.send(()).unwrap();
        did_run
            .recv_timeout(JOB_DEADLINE)
            .expect("the job ran to its end");
    }

    #[test]
    fn only_the_workers_of_a_budgets_lane_may_wait_for_it() {
        let lanes = Lanes::new();
        let may_wait = |queue: &WorkQueue| {
            poll_until(&mut queue.start(None, may_wait_for_budget)).expect("an answer")
        };
        assert!(may_wait(lanes.of(DataSource::Alpaca)));
        assert!(may_wait(lanes.of(DataSource::Ibkr)));
        assert!(may_wait(lanes.of_background(DataSource::Ibkr)));
        assert!(may_wait(lanes.of(DataSource::Binance)));
        assert!(may_wait(lanes.of_market(DataSource::Binance, "BTCUSDT.P")));
        assert!(!may_wait(&lanes.general), "Pine scripts and the like");
        assert!(!may_wait(&lanes.searches));
        assert!(!may_wait_for_budget(), "any other thread, the UI one too");
    }

    #[test]
    fn every_rate_limited_provider_has_a_lane_of_its_own() {
        let lanes = Lanes::new();
        let limited = [
            DataSource::CoinGecko,
            DataSource::DexScreener,
            DataSource::Kraken,
            DataSource::Tiingo,
            DataSource::CryptoCap,
        ]
        .map(|source| (lanes.of(source), lanes.of_search(source)));
        for (index, (queue, search)) in limited.iter().enumerate() {
            assert!(
                !std::ptr::eq(*queue, &lanes.general),
                "lane {index} is the general one"
            );
            assert!(
                !std::ptr::eq(*queue, &lanes.searches),
                "lane {index} is the search one"
            );
            assert!(
                std::ptr::eq(*queue, *search),
                "lane {index} is left by searches"
            );
            assert_eq!(
                limited
                    .iter()
                    .filter(|(other, _)| std::ptr::eq(*other, *queue))
                    .count(),
                1,
                "lane {index} is shared"
            );
        }
        // A budget a minute: candles on workers of their own, so that a wait holds up no other
        // provider's, and searches (which never wait) on the search ones.
        let alpaca = lanes.of(DataSource::Alpaca);
        assert!(std::ptr::eq(alpaca, &lanes.alpaca));
        assert!(std::ptr::eq(
            lanes.of_search(DataSource::Alpaca),
            &lanes.searches
        ));
        assert!(!crate::service::is_paced(DataSource::Alpaca));
        for (source, own) in [
            (DataSource::Schwab, &lanes.schwab),
            (DataSource::Massive, &lanes.massive),
        ] {
            assert!(std::ptr::eq(lanes.of(source), own));
            // Typing an exact ticker is local and must not queue behind a rate-limited history call.
            assert!(std::ptr::eq(lanes.of_search(source), &lanes.searches));
            assert!(!crate::service::is_paced(source));
        }
        let spot = lanes.of_market(DataSource::Binance, "BTCUSDT");
        let futures = lanes.of_market(DataSource::Binance, "BTCUSDT.P");
        assert!(std::ptr::eq(spot, &lanes.binance));
        assert!(std::ptr::eq(futures, &lanes.binance_futures));
        assert!(std::ptr::eq(
            lanes.of_search(DataSource::Binance),
            &lanes.searches
        ));
        assert!(!crate::service::is_paced(DataSource::Binance));
        // A formula may wait for any of them, on workers of its own, and so may its legs' threads.
        assert!(std::ptr::eq(lanes.of(DataSource::Formula), &lanes.formula));
        let mut pending = lanes.formula.start(None, || {
            let inherit = pass_on_budget_leave();
            std::thread::spawn(move || {
                inherit();
                may_wait_for_budget()
            })
            .join()
        });
        assert!(matches!(poll_until(&mut pending), Some(Ok(true))));
        // An unlimited provider keeps the general workers, and its searches the search ones.
        for source in DataSource::ALL.into_iter().filter(|source| {
            !matches!(
                source,
                DataSource::Alpaca
                    | DataSource::Schwab
                    | DataSource::Massive
                    | DataSource::Binance
                    | DataSource::Formula
            )
        }) {
            let limited = [
                DataSource::CoinGecko,
                DataSource::DexScreener,
                DataSource::Kraken,
                DataSource::Tiingo,
                DataSource::TwelveData,
                DataSource::CryptoCap,
                DataSource::Deriv,
                // The terminal answers one question at a time.
                DataSource::MetaTrader,
                // So does the program, and a call waits for it to be started.
                DataSource::Ibkr,
            ];
            let unlimited = !limited.contains(&source);
            assert_eq!(
                std::ptr::eq(lanes.of(source), &lanes.general),
                unlimited,
                "{source:?}"
            );
            assert_eq!(
                std::ptr::eq(lanes.of_search(source), &lanes.searches),
                unlimited,
                "searches of {source:?}"
            );
        }
    }

    #[test]
    fn a_throttled_kraken_does_not_hold_the_workers_that_fetch_other_charts() {
        let lanes = Lanes::new();
        // More requests stuck on Kraken's limiter than there are general workers.
        let (release, released) = mpsc::channel::<()>();
        let released = Arc::new(Mutex::new(released));
        for _ in 0..=lanes.general.workers {
            let released = Arc::clone(&released);
            lanes.of(DataSource::Kraken).submit(move || {
                let _ = lock(&released).recv();
            });
        }
        let candles = lanes.of(DataSource::Bybit).start(None, || 1);
        let search = lanes.of_search(DataSource::Bybit).start(None, || 2);
        assert_eq!(candles.wait(), Some(1));
        assert_eq!(search.wait(), Some(2));
        drop(release);
    }
}
