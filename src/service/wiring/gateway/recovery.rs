//! Recovery for an open chart. A live TWS socket does not imply the link
//! between TWS and IB is up. A quick restore can happen entirely between two
//! frames, so use ibapi's counters, not a disconnected -> connected edge.
use super::{Link, RETRY_AFTER, TwsGateway};
use ibapi::client::blocking::Client;
use ibapi::notices::TwsLink;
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

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ChartLink {
    pub(crate) offline: bool,
    /// Shared by all tabs. Observing the recovery in one does not consume it
    /// for another, including a tab that was in the background.
    pub(crate) restored: Option<Instant>,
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
        };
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
        pulse.sampled = Some(now);
        let Ok(link) = self.link.try_lock() else {
            return (pulse.link, false);
        };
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
        pulse.queued = probe;
        (pulse.link, probe)
    }

    /// Join normal reconnect pacing on a worker, even if all charts are
    /// between refreshes or have a fetch waiting on the previous session.
    pub(crate) fn probe_link(&self) {
        let _ = self.connected_client();
        let mut pulse = lock(&self.watch.0);
        pulse.queued = false;
        pulse.sampled = None;
    }
}

impl TwsGateway {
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
    }
}
