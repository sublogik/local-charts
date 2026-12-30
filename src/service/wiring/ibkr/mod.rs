//! Interactive Brokers through whichever of its programs answers: Trader Workstation or IB Gateway
//! (`gateway`), and IBKR Desktop (`desktop`) where neither runs. This is what the app's venue and
//! services hold.
//!
//! Without a saved token of IBKR Desktop's every call goes straight to Trader Workstation: no other
//! port is tried and nothing is timed differently. With one, Trader Workstation still comes first,
//! as it pushes its prices. Only an answer that it is not running leads to IBKR Desktop, and it is
//! looked for again every [`LOOK_EVERY`] while IBKR Desktop is asked.
//!
//! Nothing of the two is mixed. A change of program drops what was read through the other, and an
//! answer begun before the change is not used. Whoever joins several answers to one series compares
//! [`Gateway::program`] before and after (the venue), or how often the series was dropped
//! (`service::cache`).

use super::desktop::DesktopGateway;
use super::gateway::{Activity, ChartLink, LiveFeed, TwsGateway};
use crate::service::keychain::api_keys::ApiKeyStore;
use crate::service::notify::Notify;
use crate::service::work_queue;
use local_charts_market::ports::gateway::{
    Bar, BarsRequest, Error, Gateway, OptionMark, Price, Share,
};
use local_charts_market_core::lock::lock;
use local_charts_market_core::screener::{Candidate, Filters, Preset};
use local_charts_market_core::{DataSource, Timeframe};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often Trader Workstation is looked for while IBKR Desktop is asked.
const LOOK_EVERY: Duration = Duration::from_secs(20);
/// How often a program that is not there is looked for on behalf of an open chart.
const PROBE_EVERY: Duration = Duration::from_secs(4);

/// The program that is asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Road {
    /// Trader Workstation or IB Gateway.
    Tws,
    Desktop,
}

struct Standing {
    road: Road,
    /// How many times the road changed: what an answer is checked against.
    turns: u64,
    /// IBKR Desktop stopped answering and nothing has answered since.
    offline: bool,
    restored: Option<Instant>,
    /// Someone has had an answer, good or bad, so a change is news to the charts.
    spoken: bool,
    looked: Option<Instant>,
    looking: bool,
    probed: Option<Instant>,
    probing: bool,
}

type Asks = Box<dyn Fn() -> bool + Send + Sync>;

struct Inner {
    tws: Arc<TwsGateway>,
    desktop: Arc<DesktopGateway>,
    standing: Mutex<Standing>,
    /// One caller finds out whether IBKR Desktop answers; the others wait for that and take what it
    /// found: when that was, and why the program did not answer.
    turning: Mutex<Option<(Instant, Error)>>,
    /// Whether a token is saved: asked on a worker, and known to a frame.
    has_token: Asks,
    knows_token: Asks,
    look_every: Duration,
}

pub(crate) struct IbkrGateway(Arc<Inner>);

impl Default for IbkrGateway {
    fn default() -> Self {
        let token = ApiKeyStore::ibkr_desktop;
        Self::new(
            Arc::default(),
            Arc::default(),
            Box::new(move || token().is_configured()),
            Box::new(move || token().stamp().configured == Some(true)),
            LOOK_EVERY,
        )
    }
}

impl IbkrGateway {
    fn new(
        tws: Arc<TwsGateway>,
        desktop: Arc<DesktopGateway>,
        has_token: Asks,
        knows_token: Asks,
        look_every: Duration,
    ) -> Self {
        Self(Arc::new(Inner {
            tws,
            desktop,
            standing: Mutex::new(Standing {
                road: Road::Tws,
                turns: 0,
                offline: false,
                restored: None,
                spoken: false,
                looked: None,
                looking: false,
                probed: None,
                probing: false,
            }),
            turning: Mutex::default(),
            has_token,
            knows_token,
            look_every,
        }))
    }

    /// The program that is asked now. Reads memory only.
    pub(crate) fn road(&self) -> Road {
        lock(&self.0.standing).road
    }

    /// The program that answers now, if one does. Reads memory only.
    pub(crate) fn connected_road(&self) -> Option<Road> {
        let road = self.road();
        let up = match road {
            Road::Tws => self.0.tws.connected_generation().is_some(),
            Road::Desktop => self.0.desktop.is_up(),
        };
        up.then_some(road)
    }

    /// The port, the certificate or the token of IBKR Desktop is another.
    pub(crate) fn desktop_changed(&self) {
        let turns = {
            let standing = lock(&self.0.standing);
            (standing.road == Road::Desktop).then_some(standing.turns)
        };
        match turns {
            Some(turns) => self.0.turn(turns, Road::Tws, false),
            None => self.0.desktop.forget(),
        }
    }

    pub(crate) fn test_tws(&self) -> Result<(), Error> {
        self.0.tws.check()
    }

    pub(crate) fn test_desktop(&self) -> Result<(), Error> {
        self.0.desktop.test()
    }

    /// The chart the person works with, whose candles are read before the others'.
    pub(crate) fn focus(&self, ticker: &str) {
        if (self.0.knows_token)() {
            self.0.desktop.focus(ticker);
        }
    }

    pub(crate) fn activity(&self) -> Activity {
        let mut all = self.0.tws.activity();
        if (self.0.knows_token)() {
            let desktop = self.0.desktop.usage();
            all.desktop = true;
            all.connections += desktop.connections;
            all.pages += desktop.pages;
            all.quotes += desktop.quotes;
            all.scans += desktop.scans;
            all.searches += desktop.searches;
            all.refused += desktop.refused;
            all.backed_off += desktop.backed_off;
            all.desktop_pages = desktop.pages_last_minute;
            all.desktop_paused_seconds = desktop.paused_seconds;
        }
        all
    }

    /// Changes whenever what was learnt of the markets no longer counts.
    pub(crate) fn generation(&self) -> u64 {
        lock(&self.0.standing).turns + self.0.tws.generation()
    }

    pub(crate) fn connected_generation(&self) -> Option<u64> {
        match self.road() {
            Road::Tws => {
                let generation = self.0.tws.connected_generation()?;
                Some(lock(&self.0.standing).turns + generation)
            }
            Road::Desktop => self.0.desktop.is_up().then(|| self.generation()),
        }
    }

    pub(crate) fn search_delay(&self) -> Duration {
        match self.road() {
            Road::Tws => self.0.tws.search_delay(),
            Road::Desktop => self.0.desktop.search_delay(),
        }
    }

    pub(crate) fn live_feed(
        &self,
        ticker: &str,
        reader: u64,
        wake: impl FnOnce() -> Notify,
    ) -> LiveFeed {
        match self.road() {
            Road::Tws => self.0.tws.live_feed(ticker, reader, wake),
            Road::Desktop => {
                let ticker = local_charts_market::ports::gateway::ticker(ticker);
                self.0.desktop.live_feed(&ticker, reader, wake)
            }
        }
    }

    /// How the link to the program stands, and whether [`Self::probe_link`] is due. Never waits.
    pub(crate) fn chart_link(&self, now: Instant) -> (ChartLink, bool) {
        if !(self.0.knows_token)() && self.road() == Road::Tws {
            return self.0.tws.chart_link(now);
        }
        let (mut link, mut probe) = match self.road() {
            Road::Tws => self.0.tws.chart_link(now),
            Road::Desktop => {
                Inner::look_for_tws(&self.0);
                (ChartLink::default(), false)
            }
        };
        let mut standing = lock(&self.0.standing);
        link.offline |= standing.offline;
        link.restored = link.restored.max(standing.restored);
        let due = standing
            .probed
            .is_none_or(|at| now.saturating_duration_since(at) >= PROBE_EVERY);
        probe |= standing.offline && due && !standing.probing;
        if probe {
            standing.probing = true;
            standing.probed = Some(now);
        }
        (link, probe)
    }

    /// Looks for a program that answers, on a worker.
    pub(crate) fn probe_link(&self) {
        match self.road() {
            Road::Tws => self.0.tws.probe_link(),
            Road::Desktop => self.0.tws.skip_probe(),
        }
        let _ = self.check();
        lock(&self.0.standing).probing = false;
    }

    pub(crate) fn expire_bars(&self, symbol: &str, length: Timeframe, since: Instant) {
        match self.road() {
            Road::Tws => self.0.tws.expire_bars(symbol, length, since),
            Road::Desktop => self.0.desktop.expire_bars(symbol, length, since),
        }
    }

    /// See [`TwsGateway::bars_age`](super::gateway::TwsGateway::bars_age).
    pub(crate) fn bars_age(
        &self,
        symbol: &str,
        length: Option<Timeframe>,
        since: Instant,
    ) -> Option<(Duration, bool)> {
        match self.road() {
            Road::Tws => self.0.tws.bars_age(symbol, length, since),
            Road::Desktop => None,
        }
    }

    pub(crate) fn stock_scan(
        &self,
        preset: Preset,
        filters: Filters,
    ) -> Result<Vec<Candidate>, Error> {
        self.0.ask(
            |tws| tws.stock_scan(preset, filters.clone()),
            |desktop| desktop.stock_scan(preset, filters.clone()),
        )
    }

    pub(crate) fn stock_name(&self, symbol: &str) -> Option<String> {
        match self.road() {
            Road::Tws => self.0.tws.stock_name(symbol),
            Road::Desktop => self.0.desktop.stock_name(symbol),
        }
    }

    fn same<T>(&self, call: impl Fn(&dyn Gateway) -> Result<T, Error>) -> Result<T, Error> {
        self.0.ask(|tws| call(tws), |desktop| call(desktop))
    }
}

impl Inner {
    fn ask<T>(
        self: &Arc<Self>,
        tws: impl Fn(&TwsGateway) -> Result<T, Error>,
        desktop: impl Fn(&DesktopGateway) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if !(self.has_token)() {
            return tws(&self.tws);
        }
        let (road, turns) = {
            let standing = lock(&self.standing);
            (standing.road, standing.turns)
        };
        let turns = match road {
            Road::Desktop => {
                Self::look_for_tws(self);
                turns
            }
            Road::Tws => match tws(&self.tws) {
                Err(why @ Error::NotRunning(_)) => match self.try_desktop(turns, why) {
                    Ok(turns) => turns,
                    Err(why) => {
                        lock(&self.standing).spoken = true;
                        return Err(why);
                    }
                },
                answer => return self.settled(turns, answer),
            },
        };
        let answer = desktop(&self.desktop);
        if matches!(answer, Err(Error::NotRunning(_))) {
            self.turn(turns, Road::Tws, false);
            return answer;
        }
        self.settled(turns, answer)
    }

    /// Whether `answer` is still of the program that is asked, and what it says of the link.
    fn settled<T>(&self, turns: u64, answer: Result<T, Error>) -> Result<T, Error> {
        let mut standing = lock(&self.standing);
        if standing.turns != turns {
            return Err(Error::ConnectionLost);
        }
        standing.spoken = true;
        match &answer {
            Ok(_) if standing.offline => {
                // What traded meanwhile is missing from the charts.
                standing.offline = false;
                standing.restored = Some(Instant::now());
            }
            Err(why) if standing.road == Road::Desktop => {
                standing.offline |= match why {
                    Error::Disconnected => true,
                    Error::Desktop(fault) => fault.is_for_the_person(),
                    _ => false,
                };
            }
            _ => {}
        }
        answer
    }

    /// Trader Workstation is not running. Turns to IBKR Desktop if it answers. What the person can
    /// put right there is said rather than `why`.
    fn try_desktop(&self, turns: u64, why: Error) -> Result<u64, Error> {
        match work_queue::while_waiting(|| self.find_desktop(turns)) {
            Err(Error::NotRunning(_)) => Err(why),
            found => found,
        }
    }

    fn find_desktop(&self, turns: u64) -> Result<u64, Error> {
        let asked = Instant::now();
        let mut found = lock(&self.turning);
        {
            let standing = lock(&self.standing);
            if standing.turns != turns {
                return if standing.road == Road::Desktop {
                    Ok(standing.turns)
                } else {
                    Err(Error::ConnectionLost)
                };
            }
        }
        if let Some((at, fault)) = &*found
            && *at >= asked
        {
            return Err(fault.clone());
        }
        match self.desktop.check() {
            Ok(()) => {
                *found = None;
                self.turn(turns, Road::Desktop, true);
                Ok(turns + 1)
            }
            Err(fault) => {
                *found = Some((Instant::now(), fault.clone()));
                Err(fault)
            }
        }
    }

    /// Asks `to` from now on, unless the road has changed since `turns`. `answers` says that it is
    /// known to answer.
    fn turn(&self, turns: u64, to: Road, answers: bool) {
        let from = {
            let mut standing = lock(&self.standing);
            if standing.turns != turns {
                return;
            }
            let now = Instant::now();
            let from = std::mem::replace(&mut standing.road, to);
            standing.turns += 1;
            standing.looked = Some(now);
            standing.offline = !answers;
            if answers && standing.spoken {
                standing.restored = Some(now);
            }
            // Before anyone can ask the other program: what it answers then finds the series
            // dropped, and is not joined to one of this program.
            crate::service::cache::forget_source(DataSource::Ibkr);
            from
        };
        match from {
            Road::Tws => self.tws.forget(),
            Road::Desktop => self.desktop.forget(),
        }
        crate::service::ibkr::preview::clear_memory();
    }

    /// Goes back to Trader Workstation once it runs. Looked for on a thread of its own, and only
    /// while something is asked for.
    fn look_for_tws(this: &Arc<Self>) {
        let turns = {
            let mut standing = lock(&this.standing);
            let due = standing
                .looked
                .is_none_or(|at| at.elapsed() >= this.look_every);
            if standing.road != Road::Desktop || standing.looking || !due {
                return;
            }
            standing.looking = true;
            standing.looked = Some(Instant::now());
            standing.turns
        };
        let inner = Arc::clone(this);
        let started = std::thread::Builder::new()
            .name("ibkr-look".to_owned())
            .spawn(move || {
                let found = inner.tws.check().is_ok();
                lock(&inner.standing).looking = false;
                if found {
                    inner.turn(turns, Road::Tws, true);
                }
            });
        if started.is_err() {
            lock(&this.standing).looking = false;
        }
    }
}

impl Gateway for IbkrGateway {
    fn program(&self) -> u64 {
        lock(&self.0.standing).turns
    }

    fn check(&self) -> Result<(), Error> {
        self.same(|gateway| gateway.check())
    }

    fn bars(&self, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
        self.same(|gateway| gateway.bars(request))
    }

    fn search(&self, query: &str) -> Result<Vec<Share>, Error> {
        self.same(|gateway| gateway.search(query))
    }

    fn cached_search(&self, query: &str) -> Option<(Vec<Share>, bool)> {
        match self.road() {
            Road::Tws => self.0.tws.cached_search(query),
            Road::Desktop => self.0.desktop.cached_search(query),
        }
    }

    fn prices(&self, tickers: &[&str]) -> Result<Vec<Price>, Error> {
        self.same(|gateway| gateway.prices(tickers))
    }

    fn option_expiries(&self, ticker: &str) -> Result<Vec<i64>, Error> {
        self.same(|gateway| gateway.option_expiries(ticker))
    }

    fn option_contracts(&self, ticker: &str, expiry_day: i64) -> Result<Vec<String>, Error> {
        self.same(|gateway| gateway.option_contracts(ticker, expiry_day))
    }

    fn option_marks(&self, symbols: &[&str]) -> Result<Vec<OptionMark>, Error> {
        self.same(|gateway| gateway.option_marks(symbols))
    }
}

#[cfg(test)]
mod tests;
