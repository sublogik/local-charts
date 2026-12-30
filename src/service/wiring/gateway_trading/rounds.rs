//! Which positions have their results followed now. IBKR takes one stream per position and sends each
//! every second, so a long list is followed in turns: the rows on screen all the time, the others a
//! while each. The set changes by one stream at a time, because each opening and each closing is a
//! message, and one sent too soon puts the thread to sleep that listens for fills.

use crate::service::wiring::message_rate::{FIGURES, FIGURES_APART};
use crate::trading::ibkr::standing::AccountId;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub(super) type Key = (AccountId, i32);

/// Streams at a time. IBKR publishes no limit; this many start within a few seconds.
const ROOM: usize = 40;
/// The least a stream stays open while others wait for its place.
const TURN: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Change {
    Open(Key),
    Close(Key),
}

/// The next change to the streams in `open`, each with the time it was opened, if one is due.
/// `served` says when a position last had one.
pub(super) fn next(
    visible: &BTreeSet<&Key>,
    held: &BTreeSet<Key>,
    open: &BTreeMap<Key, Instant>,
    served: &BTreeMap<Key, Instant>,
    now: Instant,
) -> Option<Change> {
    if let Some(gone) = open.keys().find(|key| !held.contains(*key)) {
        return Some(Change::Close(gone.clone()));
    }
    // Rows on screen first, then who has waited longest.
    let waiting = held
        .iter()
        .filter(|key| !open.contains_key(*key))
        .min_by_key(|key| (!visible.contains(*key), served.get(*key).copied()))?;
    if open.len() < ROOM {
        return Some(Change::Open(waiting.clone()));
    }
    let is_seen = visible.contains(waiting);
    open.iter()
        .filter(|(key, since)| match (is_seen, visible.contains(*key)) {
            (true, false) => true,
            (false, true) => false,
            _ => now.saturating_duration_since(**since) >= TURN,
        })
        .min_by_key(|(key, since)| (visible.contains(*key), **since))
        .map(|(key, _)| Change::Close(key.clone()))
}

/// Keeps the messages about figures apart.
#[derive(Default)]
pub(super) struct Pace {
    next: Option<Instant>,
    // The target spacing absorbs late polls. Only actual sends count against the rolling limit.
    recent: [Option<Instant>; FIGURES as usize],
    oldest: usize,
}

impl Pace {
    pub(super) fn is_free(&self, now: Instant) -> bool {
        self.next.is_none_or(|at| at <= now)
            && self.recent[self.oldest]
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1))
    }

    pub(super) fn sent(&mut self, now: Instant) {
        self.recent[self.oldest] = Some(now);
        self.oldest = (self.oldest + 1) % self.recent.len();
        // The session looks about ten times a second; what a look came late is not lost.
        let late = Duration::from_millis(100);
        let earliest = now.checked_sub(late).unwrap_or(now);
        let from = self.next.map_or(now, |at| at.max(earliest).min(now));
        self.next = Some(from + FIGURES_APART);
    }
}
