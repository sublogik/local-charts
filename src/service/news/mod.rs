//! The News worker's read-only ports. Only IBKR accepts contracts. Public feeds
//! have no parameter for a symbol, search string, watchlist or account.
mod public;
pub use public::{Feeds, Public, PublicFeed, filings};

use crate::model::news::{Article, Code, Provider, Story, StoryId, Symbol};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Failure {
    Lost,
    Refused(i32),
    Unavailable,
    Malformed,
    Storage,
    Incomplete,
}

pub struct History<'a> {
    pub symbol: &'a Symbol,
    pub codes: &'a [Code],
    /// Exclusive UTC bound in milliseconds, never paired with an end time.
    pub before: Option<i64>,
    /// The last interested slot can disappear while the pacing queue waits.
    pub wanted: &'a dyn Fn() -> bool,
}

pub struct Batch {
    pub stories: Vec<Story>,
    pub next: Option<i64>,
    /// IBKR can send an unreadable item or saturate a whole second.
    pub incomplete: bool,
}

pub trait Tape: Send {
    /// Non-blocking. Incomplete means one bad or missing item was consumed
    /// and the stream is still usable. Other errors end this subscription.
    fn next(&mut self) -> Result<Option<Story>, Failure>;
}

pub trait Ibkr: Send + Sync {
    fn providers(&self) -> &[Provider];
    fn current(&self) -> bool;
    fn history(&self, request: History<'_>) -> Result<Batch, Failure>;
    fn broad_tape(&self, code: &Code) -> Result<Box<dyn Tape>, Failure>;
    fn article(&self, key: &StoryId) -> Result<Article, Failure>;
    /// IBKR's number of `ticker`, as the app names an IBKR market. `None` when it lists none.
    fn conid(&self, _ticker: &str) -> Result<Option<i32>, Failure> {
        Err(Failure::Unavailable)
    }
    /// The accounts of this login, which say whose archive to open.
    fn accounts(&self) -> &[String] {
        &[]
    }
}

/// Whether the program for Interactive Brokers may be looked for. A computer that never used it is
/// left alone.
pub fn is_wanted() -> bool {
    use super::ibkr::GatewayState;
    crate::paths::PERSONAL
        || super::wiring::tws_gateway()
            .state()
            .is_some_and(|state| state != GatewayState::Unknown)
}

/// Connects to the program if it runs. Blocks, and is paced like every other attempt.
pub fn reach() {
    super::wiring::tws_gateway().probe_link();
}

/// News is tied to the socket login. Switching price providers also changes the
/// program selector's generation, which is not the socket's session number.
pub(crate) fn generation() -> Option<u64> {
    super::wiring::tws_gateway().connected_generation()
}

/// On a worker, after the coordinator has confirmed this market-data generation.
pub fn connect(generation: u64) -> Result<Arc<dyn Ibkr>, Failure> {
    super::wiring::gateway::news::connect(super::wiring::tws_gateway(), generation)
}
