//! The port the account pages read through. It has no function that sends, changes or cancels
//! anything, and none may be added here: orders get a port of their own.

use super::snapshot::Snapshot;
use super::standing::AccountId;
use std::sync::Arc;
use std::time::Duration;

/// How long an interest stands without being repeated.
pub const INTEREST_STANDS: Duration = Duration::from_secs(5);

/// What is on screen now, which decides how much is asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Interest {
    /// Any account page is drawn.
    pub showing: bool,
    /// The orders page is drawn: its lists are read again every few seconds.
    pub orders: bool,
    /// The positions drawn now, whose results are kept current first. `None` while no page of
    /// positions is drawn: then nobody sees any of their results.
    pub positions: Option<Vec<(AccountId, i32)>>,
}

impl Interest {
    /// What two pages want together, each in a window of its own.
    pub fn and(mut self, other: &Self) -> Self {
        self.showing |= other.showing;
        self.orders |= other.orders;
        if let Some(more) = &other.positions {
            let mine = self.positions.get_or_insert_default();
            for key in more {
                if !mine.contains(key) {
                    mine.push(key.clone());
                }
            }
        }
        self
    }
}

pub trait AccountReader: Send + Sync {
    /// Starts or ends everything. Off: no connection, no thread, nothing in memory.
    fn set_on(&self, on: bool);
    fn snapshot(&self) -> Arc<Snapshot>;
    /// Only the last call counts, and it lapses by itself when a page stops drawing.
    fn set_interest(&self, interest: Interest);
    /// Reads every list again now, or tries a lost connection again.
    fn look_again(&self);
    /// Follows the program to the address market data found it at. Only a person asks for this.
    fn follow(&self);
}
