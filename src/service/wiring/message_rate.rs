//! How many messages a second the app sends Trader Workstation or IB Gateway. The program takes half
//! as many as the account has market data lines, 50 for the usual 100, from every program connected
//! to it together:
//! <https://www.interactivebrokers.com/docs/tws-api/doc/pacing-limitations/introduction>.
//! Both shares are here so that they cannot grow past that apart.

use ibapi::RateLimiter;
use std::sync::OnceLock;
use std::time::Duration;

const MARKET_DATA: u32 = 35;
/// Accounts and orders, all their connections together.
const TRADING: u32 = 12;
const PROGRAM_TAKES: u32 = 50;
/// What of [`TRADING`] the streams of figures may take, opened and closed together. The rest is for
/// the lists. `ibapi` lets a cancel out at once and counts it afterwards, so its limiter alone does
/// not keep a page that closes from sending dozens of them in one moment.
pub(super) const FIGURES: u32 = 8;
const _: () = assert!(MARKET_DATA + TRADING <= PROGRAM_TAKES && FIGURES < TRADING);
/// The pause between two messages about figures.
pub(super) const FIGURES_APART: Duration = Duration::from_millis(1_000 / FIGURES as u64);

/// A new limiter for a market data connection. Clones of it share the limit.
pub(super) fn market_data() -> RateLimiter {
    RateLimiter::per_second(MARKET_DATA)
}

/// The one limiter of every connection that reads accounts or, later, trades.
pub(super) fn trading() -> RateLimiter {
    static SHARED: OnceLock<RateLimiter> = OnceLock::new();
    SHARED
        .get_or_init(|| RateLimiter::per_second(TRADING))
        .clone()
}
