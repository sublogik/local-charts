//! `ports::gateway` on IBKR Desktop. That program has no Trader Workstation socket; it has a small
//! HTTPS server on this computer that forwards requests to IBKR's Web API with the person's own
//! sign-in. It is asked and pushes nothing.
//!
//! Written from IBKR's documentation and not yet tried against the real program, which does not
//! offer the server to everyone. What is assumed is listed in `docs/interactive-brokers.md`.
//!
//! Its concerns are beside this file: `endpoint` (all that can be asked, which is what keeps this
//! read-only), `queue` (the connection, one request at a time within IBKR's limits), `history`,
//! `quotes`, `live`, `lookup`, `options` and `scanner` (what the answers mean).

mod config;
mod endpoint;
#[cfg(test)]
pub(crate) mod fake;
mod history;
mod live;
mod lookup;
mod options;
mod queue;
mod quotes;
mod scanner;
#[cfg(test)]
mod tests;

pub use config::{
    CertificateProblem, DEFAULT_PORT, KEY as SETTINGS_KEY, Settings, looks_like_token,
    read_certificate,
};
pub(in crate::service) use config::{current as settings, set as configure};

use super::gateway::{Directory, LiveFeed};
use crate::service::keychain::api_keys::ApiKeyStore;
use config::Access;
use local_charts_market::ports::gateway::{
    Bar, BarsRequest, Error, Gateway, OptionMark, Priced, Share,
};
use local_charts_market_core::Timeframe;
use local_charts_market_core::lock::lock;
use local_charts_market_core::screener::{Candidate, Filters, Preset};
use queue::{Limits, Queue};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct DesktopGateway {
    queue: Queue,
    contracts: lookup::Contracts,
    // Never held while something is asked.
    directory: Mutex<Directory>,
    kept: history::Kept,
    book: quotes::Book,
    lines: live::Lines,
    chains: options::Chains,
    /// Price lines left to another program of the same account.
    reserved_lines: fn() -> usize,
    now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
}

/// What was asked of the program since launch, and how its allowance stands.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Usage {
    pub(super) connections: u64,
    pub(super) pages: u64,
    pub(super) quotes: u64,
    pub(super) scans: u64,
    pub(super) searches: u64,
    pub(super) refused: u64,
    pub(super) backed_off: u64,
    pub(super) pages_last_minute: u64,
    pub(super) paused_seconds: u64,
}

/// A number, or a text that is one.
fn number(value: &serde_json::Value) -> Option<f64> {
    value.as_f64().or_else(|| {
        let digits: String = value.as_str()?.chars().filter(|c| *c != ',').collect();
        digits.trim().parse().ok()
    })
}

impl Default for DesktopGateway {
    fn default() -> Self {
        Self::new(
            Limits::default(),
            || Access::new(&config::current(), ApiKeyStore::ibkr_desktop().api_key()),
            crate::clock::now_ms,
        )
    }
}

impl DesktopGateway {
    fn new(
        limits: Limits,
        access: impl Fn() -> Access + Send + Sync + 'static,
        now_ms: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            queue: Queue::new(limits, access),
            contracts: lookup::Contracts::default(),
            directory: Mutex::default(),
            kept: history::Kept::default(),
            book: quotes::Book::default(),
            lines: live::Lines::default(),
            chains: options::Chains::default(),
            reserved_lines: || super::gateway::preview_connection().reserved_lines(),
            now_ms: Box::new(now_ms),
        }
    }

    fn now_ms(&self) -> i64 {
        (self.now_ms)()
    }

    /// Drops everything read so far: it is another connection's.
    pub(super) fn forget(&self) {
        self.queue.forget();
        self.lines.clear();
        self.kept.clear();
        self.book.clear();
        self.contracts.clear();
        self.chains.clear();
        lock(&self.directory).clear();
    }

    pub(super) fn is_up(&self) -> bool {
        self.queue.is_up()
    }

    /// The chart whose requests go before the others'.
    pub(super) fn focus(&self, ticker: &str) {
        self.queue.focus(ticker);
    }

    pub(super) fn live_feed(
        self: &Arc<Self>,
        ticker: &str,
        reader: u64,
        wake: impl FnOnce() -> crate::service::notify::Notify,
    ) -> LiveFeed {
        live::feed(self, ticker, reader, wake)
    }

    pub(super) fn expire_bars(&self, symbol: &str, length: Timeframe, since: Instant) {
        let ticker = local_charts_market::ports::gateway::ticker(symbol);
        self.kept.expire(&ticker, length, since);
    }

    /// How long a picker waits before it searches: a question for every letter typed would use up
    /// the allowance.
    pub(super) fn search_delay(&self) -> Duration {
        self.directory
            .try_lock()
            .ok()
            .and_then(|directory| directory.last_sent)
            .map_or(Duration::ZERO, |sent| {
                Duration::from_millis(300).saturating_sub(sent.elapsed())
            })
    }

    /// Asks the program itself, whatever was found out before: what the person does after changing
    /// something.
    pub(super) fn test(&self) -> Result<(), Error> {
        self.queue.look_again();
        self.queue.check()
    }

    pub(super) fn usage(&self) -> Usage {
        let counts = self.queue.counts();
        let (pages, paused) = self.queue.budget();
        Usage {
            connections: counts.connections,
            pages: counts.pages,
            quotes: counts.quotes,
            scans: counts.scans,
            searches: counts.searches,
            refused: counts.refused,
            backed_off: counts.backed_off,
            pages_last_minute: pages as u64,
            paused_seconds: paused.as_secs(),
        }
    }

    pub(super) fn stock_scan(
        &self,
        preset: Preset,
        filters: Filters,
    ) -> Result<Vec<Candidate>, Error> {
        scanner::scan(self, preset, filters)
    }

    pub(super) fn stock_name(&self, symbol: &str) -> Option<String> {
        lookup::name(self, symbol)
    }
}

impl Gateway for DesktopGateway {
    fn check(&self) -> Result<(), Error> {
        self.queue.check()
    }

    fn bars(&self, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
        crate::service::work_queue::while_waiting(|| history::bars(self, request))
    }

    fn search(&self, query: &str) -> Result<Vec<Share>, Error> {
        lookup::search(self, query)
    }

    fn cached_search(&self, query: &str) -> Option<(Vec<Share>, bool)> {
        if !self.is_up() {
            return None;
        }
        let directory = self.directory.try_lock().ok()?;
        directory.lookup(self.queue.epoch(), query, Instant::now())
    }

    fn priced(&self, tickers: &[&str]) -> Result<Priced, Error> {
        Ok(Priced {
            prices: quotes::prices(self, tickers)?,
            waiting: Vec::new(),
        })
    }

    fn option_expiries(&self, ticker: &str) -> Result<Vec<i64>, Error> {
        options::expiries(self, ticker)
    }

    fn option_contracts(&self, ticker: &str, expiry_day: i64) -> Result<Vec<String>, Error> {
        options::contracts(self, ticker, expiry_day)
    }

    fn option_marks(&self, symbols: &[&str]) -> Result<Vec<OptionMark>, Error> {
        options::marks(self, symbols)
    }
}
