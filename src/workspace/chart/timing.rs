//! Separate load milestones for a chart: when the first bar becomes visible (which may be a
//! passive preview or cached/kept series) versus when current provider data arrives and when
//! full initial history finishes.

use std::time::{Duration, Instant};

/// What supplied the chart's first visible bar in the current load cycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::workspace) enum FirstVisibleKind {
    /// Passive saved preview silhouette (`opening_preview`, never live).
    Preview,
    /// Cached or kept bars from disk or a stale fallback (never live).
    Cached,
    /// Fast opening slice of current bars (e.g. continuous future `Opening::Newest`, or day session).
    OpeningSlice,
    /// Full current provider history.
    Current,
}

/// Separate timings recorded for the current load or reconnect cycle.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::workspace) struct LoadTiming {
    started: Option<Instant>,
    first_visible: Option<Duration>,
    first_visible_kind: Option<FirstVisibleKind>,
    current_data: Option<Duration>,
    full_history: Option<Duration>,
}

impl LoadTiming {
    /// Starts timing if no cycle is active yet.
    pub(super) fn begin(&mut self, now: Instant) {
        self.started.get_or_insert(now);
    }

    /// Starts a fresh measurement cycle (e.g. on reconnect or waking from disk).
    pub(super) fn restart(&mut self, now: Instant) {
        *self = Self {
            started: Some(now),
            first_visible: None,
            first_visible_kind: None,
            current_data: None,
            full_history: None,
        };
    }

    /// Records the time until the first bar became visible, once per cycle.
    pub(super) fn note_first_visible(&mut self, kind: FirstVisibleKind, now: Instant) {
        if self.first_visible.is_some() {
            return;
        }
        let started = *self.started.get_or_insert(now);
        self.first_visible = Some(now.saturating_duration_since(started));
        self.first_visible_kind = Some(kind);
    }

    /// Records arrival of current (non-stale, gap-free) provider data.
    pub(super) fn note_current(&mut self, full: bool, now: Instant) {
        let started = *self.started.get_or_insert(now);
        let elapsed = now.saturating_duration_since(started);
        if self.first_visible.is_none() {
            self.first_visible = Some(elapsed);
            self.first_visible_kind = Some(if full {
                FirstVisibleKind::Current
            } else {
                FirstVisibleKind::OpeningSlice
            });
        }
        self.current_data.get_or_insert(elapsed);
        if full {
            self.full_history.get_or_insert(elapsed);
        }
    }

    /// Time from load/reconnect start to the first visible bar (preview, cached, opening slice, or current).
    #[cfg(test)]
    pub(in crate::workspace) fn first_visible_bar(&self) -> Option<Duration> {
        self.first_visible
    }

    /// Source of the first visible bar recorded in this cycle.
    #[cfg(test)]
    pub(in crate::workspace) fn first_visible_kind(&self) -> Option<FirstVisibleKind> {
        self.first_visible_kind
    }

    /// Time from load/reconnect start to current (non-stale, gap-free) provider data.
    #[cfg(test)]
    pub(in crate::workspace) fn current_data(&self) -> Option<Duration> {
        self.current_data
    }

    /// Time from load/reconnect start to full (non-partial, non-stale, gap-free) history.
    #[cfg(test)]
    pub(in crate::workspace) fn full_history(&self) -> Option<Duration> {
        self.full_history
    }
}
