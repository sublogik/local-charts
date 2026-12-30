//! Recovery for an open chart. A live TWS socket does not imply the link
//! between TWS and IB is up. A quick restore can happen entirely between two
//! frames, so use ibapi's counters, not a disconnected -> connected edge.
use super::{Link, RETRY_AFTER, TwsGateway};
use ibapi::client::blocking::Client;
use ibapi::notices::TwsLink;
use local_charts_market::ports::gateway::Error;
use local_charts_market_core::lock::lock;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Stamp {
    session: u64,
    epoch: u64,
    losses: u64,
    pub(super) lost: bool,
}

impl Stamp {
    pub(super) fn read(client: &Client) -> Self {
        let state = client.link_state();
        Self {
            session: state.session,
            epoch: state.epoch,
            losses: state.data_losses,
            lost: matches!(state.tws, TwsLink::Lost { .. }),
        }
    }

    pub(super) fn invalidates_streams(self, previous: Self) -> bool {
        self.session != previous.session || self.losses != previous.losses
    }
}

/// The program's notice that another session has the account's live data: TWS, IBKR Desktop or the
/// phone app under the same login. It sends the same during a long internet outage.
pub(super) const COMPETING_SESSION: i32 = 10197;
/// How long that notice stands without being repeated. A line that hears nothing after it is opened
/// again every [`ASK_TAKEN_AGAIN`], which repeats it for as long as it is true, so in a quiet market
/// no price has to come before the data counts as back.
const TAKEN_STANDS: Duration = Duration::from_secs(90);
pub(super) const ASK_TAKEN_AGAIN: Duration = Duration::from_secs(30);

/// When the program last said that another session has the live data, until it has it again.
#[derive(Default)]
pub(super) struct Taken(Mutex<Option<Instant>>);

impl Taken {
    pub(super) fn note(&self) {
        *lock(&self.0) = Some(Instant::now());
    }

    pub(super) fn is_taken(&self) -> bool {
        lock(&self.0).is_some()
    }

    pub(super) fn forget(&self) {
        *lock(&self.0) = None;
    }

    /// Whether the data is back with this: `priced` is that a new live price came, else enough time
    /// has passed. Only the first to ask is told so.
    fn ends(&self, priced: bool) -> bool {
        lock(&self.0)
            .take_if(|said| priced || said.elapsed() >= TAKEN_STANDS)
            .is_some()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ChartLink {
    pub(crate) offline: bool,
    /// Shared by all tabs. Observing the recovery in one does not consume it
    /// for another, including a tab that was in the background.
    pub(crate) restored: Option<Instant>,
    /// When it was last seen up.
    pub(crate) up: Option<Instant>,
}

/// How the program stands, as last found. Nothing is asked to find out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum GatewayState {
    /// Not asked yet: nothing has needed it since the app started.
    #[default]
    Unknown,
    /// Running, and connected to Interactive Brokers.
    Connected,
    /// Nothing answers where it is expected.
    Closed,
    /// Running, but not connected to Interactive Brokers: signed out, restarting or its link is down.
    SignedOut,
}

#[derive(Default)]
struct Pulse {
    link: ChartLink,
    sampled: Option<Instant>,
    queued: bool,
}

#[derive(Default)]
pub(super) struct Watch(Mutex<Pulse>);

impl Watch {
    pub(super) fn restored(&self) {
        lock(&self.0).link = ChartLink {
            offline: false,
            restored: Some(Instant::now()),
            up: Some(Instant::now()),
        };
    }
    pub(super) fn up(&self) {
        lock(&self.0).link.up = Some(Instant::now());
    }
    pub(super) fn offline(&self) {
        lock(&self.0).link.offline = true;
    }
}

impl TwsGateway {
    /// Cheap UI-side observation. Never join a connection attempt or hold
    /// the watch while someone is opening a socket or cancelling readers.
    pub(crate) fn chart_link(&self, now: Instant) -> (ChartLink, bool) {
        let mut pulse = lock(&self.watch.0);
        if pulse.queued
            || pulse
                .sampled
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(500))
        {
            return (pulse.link, false);
        }
        let Ok(link) = self.link.try_lock() else {
            return (pulse.link, false);
        };
        pulse.sampled = Some(now);
        let (offline, probe) = match link.as_ref() {
            None => (false, false), // Only a real market request initiates a connection.
            Some(Link::Down { since, wanted, .. }) => (
                true,
                now.saturating_duration_since(*since) >= RETRY_AFTER || *wanted != self.wanted(),
            ),
            Some(Link::Idle) => (true, true),
            Some(Link::Up {
                client,
                wanted,
                stamp,
                ..
            }) => {
                if *wanted != self.wanted() || !client.is_connected() {
                    (true, true)
                } else {
                    let latest = Stamp::read(client);
                    let changed = latest != *stamp;
                    (
                        latest.lost || (changed && latest.invalidates_streams(*stamp)),
                        changed,
                    )
                }
            }
        };
        pulse.link.offline = offline;
        if !offline && matches!(link.as_ref(), Some(Link::Up { .. })) {
            pulse.link.up = Some(now);
        }
        pulse.queued = probe;
        (pulse.link, probe)
    }

    /// `None` while a connection is being made: what was known before still stands.
    pub(crate) fn state(&self) -> Option<GatewayState> {
        let link = self.link.try_lock().ok()?;
        Some(match link.as_ref() {
            None => GatewayState::Unknown,
            Some(Link::Idle) => GatewayState::Closed,
            Some(Link::Down { why, .. }) => match why {
                Error::NotRunning(_) => GatewayState::Closed,
                _ => GatewayState::SignedOut,
            },
            Some(Link::Up { client, .. }) => {
                if !client.is_connected() {
                    GatewayState::Closed
                } else if Stamp::read(client).lost {
                    GatewayState::SignedOut
                } else {
                    GatewayState::Connected
                }
            }
        })
    }

    /// Join normal reconnect pacing on a worker, even if all charts are
    /// between refreshes or have a fetch waiting on the previous session.
    pub(crate) fn probe_link(&self) {
        let _ = self.connected_client();
        let mut pulse = lock(&self.watch.0);
        pulse.queued = false;
        pulse.sampled = None;
    }

    /// The probe [`Self::chart_link`] asked for is not made: another program is asked now. The next
    /// look at the link may ask for one again.
    pub(crate) fn skip_probe(&self) {
        let mut pulse = lock(&self.watch.0);
        pulse.queued = false;
        pulse.sampled = None;
    }
}

impl TwsGateway {
    /// After another session had the data: the kept candles miss what traded meanwhile, so every
    /// chart reads them again, as after a lost connection. The price lines stay, being what said so.
    pub(super) fn data_may_be_back(&self, priced: bool) {
        if !self.taken.ends(priced) {
            return;
        }
        self.forget_pages();
        for (_, live) in lock(&self.live).drain() {
            live.stop();
        }
        self.watch.restored();
    }

    /// A manual refresh requests fresh data. A reader can still be
    /// opening when the key is pressed. Join that opening off the UI
    /// thread before retiring it and never cancel a newer sibling.
    pub(crate) fn expire_bars(
        &self,
        symbol: &str,
        length: local_charts_market_core::Timeframe,
        since: Instant,
    ) {
        let ticker = local_charts_market::ports::gateway::ticker(symbol);
        let matches = |key: &super::bars::LiveKey| key.0 == ticker && key.1 == length;
        let openings: Vec<_> = lock(&self.opening)
            .iter()
            .filter(|(key, _)| matches(key))
            .filter_map(|(_, gate)| gate.upgrade())
            .collect();
        for opening in openings {
            drop(lock(&opening));
        }
        let mut stop = vec![];
        lock(&self.live).retain(|key, live| {
            if matches(key) && live.opened < since {
                stop.push(live.clone());
                false
            } else {
                true
            }
        });
        for live in stop {
            live.stop();
        }
        self.daily.expire(&ticker, length, since);
        self.continuous.expire(&ticker, length, since);
    }
}
