//! `trading::ibkr::port` on the real program: a connection of its own, number 4321, that reads
//! accounts, positions, orders, trades and account values. Market data has its own connection
//! (`wiring::gateway`), and the one that will send orders is not built yet.
//!
//! It cannot change anything at Interactive Brokers. `door` lists what it may ask, `client` is the
//! only file that holds an `ibapi` client, and `tests::source` reads all of it.

mod client;
mod convert;
mod door;
mod rounds;
mod session;
#[cfg(test)]
mod tests;
mod watch;

use crate::clock::now_ms;
use crate::service::notify::Notify;
use crate::trading::ibkr::port::{AccountReader, INTEREST_STANDS, Interest};
use crate::trading::ibkr::snapshot::{Snapshot, State};
use local_charts_market_core::lock::lock;
use session::{Now, Session};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Wishes {
    on: bool,
    /// Whether a thread runs. Only the thread itself takes it back.
    running: bool,
    interest: Option<(Interest, Instant)>,
    look_again: bool,
    follow: bool,
}

struct Shared {
    wishes: Mutex<Wishes>,
    changed: Condvar,
    snapshot: Mutex<Arc<Snapshot>>,
    notify: Notify,
    door: fn() -> Box<dyn door::Door>,
}

/// Reads the accounts on a thread of its own while it is switched on.
pub(crate) struct GatewayReader(Arc<Shared>);

impl GatewayReader {
    /// `notify` is called from the reader's thread when there is a new snapshot.
    pub(crate) fn new(notify: Notify) -> Self {
        Self::through(notify, || Box::new(client::GatewayDoor))
    }

    fn through(notify: Notify, door: fn() -> Box<dyn door::Door>) -> Self {
        Self(Arc::new(Shared {
            wishes: Mutex::default(),
            changed: Condvar::new(),
            snapshot: Mutex::default(),
            notify,
            door,
        }))
    }

    fn wish(&self, wish: impl FnOnce(&mut Wishes)) {
        wish(&mut lock(&self.0.wishes));
        self.0.changed.notify_all();
    }
}

impl AccountReader for GatewayReader {
    fn set_on(&self, on: bool) {
        let mut wishes = lock(&self.0.wishes);
        wishes.on = on;
        if on && !wishes.running {
            wishes.running = true;
            let shared = Arc::clone(&self.0);
            std::thread::spawn(move || shared.run());
        }
        drop(wishes);
        self.0.changed.notify_all();
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        lock(&self.0.snapshot).clone()
    }

    fn set_interest(&self, interest: Interest) {
        let mut wishes = lock(&self.0.wishes);
        // The same page says the same on every frame; only news wakes the thread.
        let is_news = wishes
            .interest
            .as_ref()
            .is_none_or(|(old, since)| *old != interest || since.elapsed() > INTEREST_STANDS);
        wishes.interest = Some((interest, Instant::now()));
        drop(wishes);
        if is_news {
            self.0.changed.notify_all();
        }
    }

    fn look_again(&self) {
        self.wish(|wishes| wishes.look_again = true);
    }

    fn follow(&self) {
        self.wish(|wishes| wishes.follow = true);
    }
}

impl Drop for GatewayReader {
    fn drop(&mut self) {
        self.wish(|wishes| wishes.on = false);
    }
}

impl Shared {
    fn publish(&self, snapshot: &Snapshot) {
        *lock(&self.snapshot) = Arc::new(snapshot.clone());
        self.notify.notify();
    }

    fn run(&self) {
        let before = lock(&self.snapshot).clone();
        let mut session = Session::new((self.door)(), before.revision, before.generation);
        let mut interest_at = None;
        loop {
            let now = Now {
                at: Instant::now(),
                ms: now_ms(),
            };
            {
                let mut wishes = lock(&self.wishes);
                if !wishes.on {
                    wishes.running = false;
                    // Nothing stays behind, and the numbers go on so that a later run is newer.
                    let last = session.snapshot();
                    let off = Snapshot {
                        revision: last.revision + 1,
                        generation: last.generation,
                        presence: last.presence,
                        ..Snapshot::default()
                    };
                    debug_assert_eq!(off.state, State::Off);
                    self.publish(&off);
                    return;
                }
                if std::mem::take(&mut wishes.look_again) {
                    session.look_again(now);
                }
                if std::mem::take(&mut wishes.follow) {
                    session.follow(now);
                }
                if let Some((interest, at)) = &wishes.interest
                    && interest_at != Some(*at)
                {
                    interest_at = Some(*at);
                    session.set_interest(interest.clone(), *at);
                }
            }
            let rest = session.step(now, &mut |snapshot| self.publish(snapshot));
            let wishes = lock(&self.wishes);
            let nothing_new = |wishes: &mut Wishes| {
                wishes.on
                    && !wishes.look_again
                    && !wishes.follow
                    && (!rest.is_zero()
                        && wishes.interest.as_ref().map(|(_, at)| *at) == interest_at
                        || rest <= Duration::from_millis(250))
            };
            drop(
                self.changed
                    .wait_timeout_while(wishes, rest, nothing_new)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
    }
}
