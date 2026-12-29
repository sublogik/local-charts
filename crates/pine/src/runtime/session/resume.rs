//! Running the newest bars of a loaded history again without the bars before them.
//!
//! A live chart commits a bar when its clock closes and gets the bar's final values seconds later.
//! That is another history, to be run from the start; but every bar before the changed one would
//! run exactly as it did. So a load keeps an [`Anchor`] a few bars before its end
//! ([`Point::Anchor`]), and [`Session::resume_history`] goes back to it and runs what follows. The
//! outcome is that of `load_history` over the same bars, or the anchor is not used at all:
//!
//! - Everything the bars before it left behind is put back: the state by its marks, the few parts
//!   outside it from the anchor.
//! - What they read besides the bars must read the same now. The session notes a read of anything
//!   that says where the chart ends or what time it is (`Session::read_moment`); a run that made one
//!   before the anchor keeps none. The candles requests were given are asked for again, as a load
//!   does, and compared where those bars could have read them. A run that was not given a series
//!   keeps no anchor: another load may be.
//! - Whatever cannot be told (a script that logs, a run without a known bar length, a debugger) keeps
//!   no anchor either.

use std::collections::HashSet;
use std::sync::Arc;

use super::Session;
use crate::builtins::random::Generator;
use crate::runtime::fast_hash::FastMap;
use crate::runtime::rewind::Point;
use crate::runtime::security_call::Opening;
use crate::runtime::state::FixedOptions;
use crate::runtime::support::SecurityKey;
use crate::time::bucket;
use local_charts_market_core::Kline;

/// How many of the newest confirmed bars a load can be asked to run again: the one that has just
/// closed, and two before it for a correction that comes late.
pub(crate) const RERUN_BARS: usize = 3;

const DAY_MS: i64 = 86_400_000;

/// Where a run can be taken up again, and what of it is not in the marked state.
pub(super) struct Anchor {
    /// The bars before it.
    bars: usize,
    /// Until when those bars read: where the last of them closes.
    closed_by: i64,
    /// The latest open of a requested candle they could have looked for.
    opened_by: i64,
    mintick: f64,
    /// What the provider had answered by then, in the order it was asked.
    series: Vec<(SecurityKey, Arc<Vec<Kline>>)>,
    unseeded: Generator,
    lasting: HashSet<String>,
    request_options: FastMap<usize, FixedOptions>,
    request_contexts: usize,
    openings: Vec<Opening>,
}

impl Session {
    /// How many bars the anchor stands on, if this run has one.
    pub(crate) fn anchored_bars(&self) -> Option<usize> {
        self.anchor.as_ref().map(|anchor| anchor.bars)
    }

    /// Where a history of `count` bars gets its anchor: None for a run that keeps none.
    pub(super) fn anchor_place(&self, count: usize) -> Option<usize> {
        let keeps = self.keeps_anchor
            && self.hooks.is_none()
            // Told, not read off the bars, whose last ones would change it.
            && self.known_bar_seconds().is_some()
            // A script that looks ahead reads the last bars from the first one on.
            && !self.keeps_known_bars;
        count
            .checked_sub(RERUN_BARS)
            .filter(|place| keeps && *place > 0)
    }

    /// Anchors the run on `bars[..place]`, all of them run as history, unless they read something a
    /// later load may answer differently. The bars before `from` are those of an earlier anchor,
    /// which read until `closed_by`.
    pub(super) fn anchor(&mut self, bars: &[Kline], from: usize, place: usize, closed_by: i64) {
        if self.read_moment.get() || self.logs.has_news() {
            return;
        }
        let Some(last) = place.checked_sub(1).map(|index| &bars[index]) else {
            return;
        };
        let closed_by = bars[from..place]
            .iter()
            .map(|bar| self.bar_end(bar))
            .fold(closed_by, i64::max);
        // A chart bar of a day or more finds its candle by date (`Session::open_at`).
        let opened_by = if self.bar_seconds >= 86_400.0 {
            closed_by.max(last.open_time - last.open_time.rem_euclid(DAY_MS) + DAY_MS - 1)
        } else {
            closed_by
        };
        let mut answers: Vec<_> = self.security_series.iter().collect();
        answers.sort_by_key(|(_, answer)| answer.asked);
        let Some(series) = answers
            .into_iter()
            .map(|(key, answer)| Some((key.clone(), answer.candles.clone()?)))
            .collect()
        else {
            return;
        };
        self.working.checkpoint(Point::Anchor);
        self.series_bars.checkpoint(Point::Anchor);
        self.anchor = Some(Box::new(Anchor {
            bars: place,
            closed_by,
            opened_by,
            mintick: self.mintick,
            series,
            unseeded: self.unseeded,
            lasting: self.slice_claims.lasting().clone(),
            request_options: self.request_options.clone(),
            request_contexts: self.request_contexts.len(),
            openings: self.openings.clone(),
        }));
    }

    /// Does what `load_history` does with `bars`, whose first [`Self::anchored_bars`] are the ones
    /// this run was loaded with, by running only the rest. False when that would not come to the
    /// same, or a bar failed: the state is then of no use and the history is to be loaded.
    pub(crate) fn resume_history(
        &mut self,
        bars: &[Kline],
        live: Option<&Kline>,
        seed: Option<f64>,
    ) -> bool {
        if self.halted.is_some() {
            return false;
        }
        let Some(anchor) = self.anchor.take_if(|anchor| anchor.bars < bars.len()) else {
            return false;
        };
        let written = self.logs.position();
        self.discard_uncommitted();
        self.working.rewind(Point::Anchor);
        self.series_bars.rewind(Point::Anchor);
        self.intrabar.clear();
        self.intrabar_objects.clear();
        self.request_carried.clear();
        self.once_per_bar_ledger.clear();
        self.emitted_alerts.clear();
        self.footprints.clear();
        self.request_contexts.truncate(anchor.request_contexts);
        self.request_options = anchor.request_options;
        self.missed_history.clear();
        self.openings = anchor.openings;
        self.slice_claims.restore_lasting(anchor.lasting);
        self.last_open_time = Some(bars[anchor.bars - 1].open_time);
        self.last_committed_open_time = self.last_open_time;
        self.forget_answers();
        self.unseeded = anchor.unseeded;
        self.start_deadline();
        self.set_extent(bars, live.map(|bar| bar.open_time), live, seed);

        let resumed = self.mintick.to_bits() == anchor.mintick.to_bits()
            && self.answers_agree(&anchor.series, anchor.closed_by, anchor.opened_by)
            && self.openings_agree(bars[anchor.bars].open_time)
            && self.run_from_anchor(bars, anchor.bars, anchor.closed_by, live.is_some());
        self.deadline_at = None;
        if !resumed {
            // The load that follows writes the same, asks for the same series, which it gets
            // these answers for, and keeps every one of its own if this run missed one.
            self.logs.take_back(written);
            self.answered = std::mem::take(&mut self.security_series);
            self.reclaim.take_missed();
        }
        resumed
    }

    /// Runs `bars` from `start` on as history, moving the anchor up on the way.
    fn run_from_anchor(
        &mut self,
        bars: &[Kline],
        start: usize,
        closed_by: i64,
        precedes_live_bar: bool,
    ) -> bool {
        // The bars before the old anchor read nothing of the moment; those up to the new may have.
        self.read_moment.set(false);
        let place = self
            .anchor_place(bars.len())
            .map_or(start, |place| place.max(start));
        let mut failed_bar = start;
        self.bulk_replay = true;
        let mut run = |session: &mut Self, range| {
            session
                .replay_history(bars, range, precedes_live_bar, &mut failed_bar)
                .is_ok()
                && !session.reclaim.has_missed()
        };
        let ran = run(self, start..place) && {
            self.anchor(bars, start, place, closed_by);
            run(self, place..bars.len())
        };
        self.bulk_replay = false;
        ran
    }

    /// Asks for every series of `series` again and says whether the bars before the anchor would
    /// have read the same: a request on history takes the candles closed by the bar's own close,
    /// and of the others only when they open. Stops at the first that differs: the load that
    /// follows asks for the others if it gets to them, and a provider that is failing is not asked
    /// more often than by that load alone.
    fn answers_agree(
        &mut self,
        series: &[(SecurityKey, Arc<Vec<Kline>>)],
        closed_by: i64,
        opened_by: i64,
    ) -> bool {
        series.iter().all(|(key, before)| {
            let Some(now) = self.series(key.clone(), false, true) else {
                return false;
            };
            let grid = self.series_grid(&key.symbol);
            let read =
                |candles: &[Kline]| candles.partition_point(|candle| candle.open_time <= opened_by);
            let (before, now) = (&before[..read(before)], &now[..read(&now)]);
            before.len() == now.len()
                && before.iter().zip(now).all(|(before, now)| {
                    same_bar(before, now)
                        || before.open_time == now.open_time
                            && bucket::end(grid, before.open_time, key.interval) > closed_by
                })
        })
    }
}

/// Whether two bars are the same to the bit, so that a value that is not a number (a market
/// without volume) is the same as itself.
pub(crate) fn same_bar(a: &Kline, b: &Kline) -> bool {
    let bits = |bar: &Kline| [bar.open, bar.high, bar.low, bar.close, bar.volume].map(f64::to_bits);
    a.open_time == b.open_time && a.close_time == b.close_time && bits(a) == bits(b)
}
