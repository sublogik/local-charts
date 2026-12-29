//! What a chart shows of its connection. A link that comes and goes many times a minute changes the
//! answer to every request, and a chart that showed each of them would flicker: loading, an error,
//! loading again, a mark on and off. The chart shows a settled state instead. Nothing here holds
//! back candles or prices, and alerts and scripts read the chart's real state, not this one.

use super::Chart;
use crate::service::chart_series::Reload;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market_core::DataSource;
use std::time::{Duration, Instant};

/// How long a change of the connection has to hold before it counts.
const HOLDS: Duration = Duration::from_secs(2);
/// The longest a mark that keeps coming back stays after its cause went.
const MOST_CALM: Duration = Duration::from_secs(32);
/// A mark that is back within this long of going was gone too soon.
const SOON: Duration = Duration::from_secs(60);
/// How long a chart with nothing to show goes on loading over failures that can pass.
pub(super) const LASTING: Duration = Duration::from_secs(20);
/// A link restored again within this long is unstable.
const UNSTABLE: Duration = Duration::from_secs(30);
/// The longest pause before a chart of an unstable link asks again.
const MOST_PAUSE: Duration = Duration::from_secs(8);

/// Whether a chart shows a mark whose cause can come and go.
#[derive(Default)]
pub(super) struct Mark {
    shown: bool,
    /// Since when the cause has said otherwise than what is shown.
    differs: Option<Instant>,
    hidden: Option<Instant>,
    calm: Duration,
}

impl Mark {
    /// Whether to show the mark at `now`, `cause` being whether it is true. It comes once the cause
    /// has held for `after` and goes once it has been away for a moment, each time for longer where
    /// it soon came back.
    pub(super) fn show(&mut self, cause: bool, after: Duration, now: Instant) -> bool {
        if cause == self.shown {
            self.differs = None;
            return self.shown;
        }
        let since = *self.differs.get_or_insert(now);
        let holds = if self.shown { self.calm } else { after };
        if now.saturating_duration_since(since) >= holds {
            self.shown = cause;
            self.differs = None;
            if !cause {
                self.hidden = Some(now);
            } else if self
                .hidden
                .is_some_and(|at| now.saturating_duration_since(at) < SOON)
            {
                self.calm = (self.calm * 8).min(MOST_CALM);
            } else {
                self.calm = HOLDS;
            }
        }
        self.shown
    }
}

/// The marks of a chart of Interactive Brokers.
#[derive(Default)]
pub(super) struct Marks {
    pub(super) stale: Mark,
    delayed: Mark,
    taken: Mark,
}

/// The wait for a chart's first candles, over however many requests.
#[derive(Default)]
pub(super) struct Wait {
    /// When the first request went out.
    since: Option<Instant>,
    /// Since when requests have failed as the last did.
    failing: Option<Instant>,
    /// The error the chart shows, once it shows one.
    shown: Option<ProviderError>,
    /// The person asked for the request that is out.
    asked: bool,
}

/// When a restored link has the chart ask again.
#[derive(Default)]
pub(super) struct Restores {
    last: Option<Instant>,
    /// How many came soon after the one before.
    soon: u32,
    due: Option<Instant>,
}

/// Whether the next attempt can answer though nothing changes in the app.
fn can_pass(error: &ProviderError) -> bool {
    error.is_transient() || matches!(error.kind, ErrorKind::Interrupted | ErrorKind::Transport(_))
}

fn is_like(one: &ProviderError, other: &ProviderError) -> bool {
    std::mem::discriminant(&one.kind) == std::mem::discriminant(&other.kind)
}

impl Chart {
    pub(super) fn wait_begins(&mut self, now: Instant) {
        if self.last_data_ms.is_none() {
            self.wait.since.get_or_insert(now);
        }
    }

    pub(super) fn wait_failed(&mut self, error: &ProviderError, now: Instant) {
        self.misses = self.misses.saturating_add(1);
        self.wait.asked = false;
        if !self.error.as_ref().is_some_and(|last| is_like(last, error)) {
            self.wait.failing = None;
        }
        self.wait.failing.get_or_insert(now);
    }

    pub(super) fn wait_over(&mut self) {
        self.misses = 0;
        self.wait = Wait::default();
    }

    /// The person asked for the candles again.
    pub(in crate::workspace) fn retry_asked(&mut self) {
        self.wait.asked = true;
    }

    /// How long the chart has waited for the first answer to what it shows now, `None` when it is
    /// not waiting. A refresh is no wait: a market that answered with no candles has answered,
    /// however often it is asked again. The requests that follow a failure go on with the same
    /// wait, and a change of market or timeframe begins another.
    pub(in crate::workspace) fn awaited_for(&self) -> Option<Duration> {
        self.awaited_at(Instant::now())
    }

    fn awaited_at(&self, now: Instant) -> Option<Duration> {
        if self.last_data_ms.is_some() {
            return None;
        }
        self.wait
            .since
            .or(self.loading.then_some(self.last_fetch))
            .map(|since| now.saturating_duration_since(since))
    }

    /// The error to draw at `now` and how long the chart has been busy, as [`ChartCard::body`]
    /// takes them. A failure that can pass is drawn once it has lasted, a definite one at once. The
    /// error then stays until candles come or another has lasted as long.
    pub(in crate::workspace) fn shown_state(
        &mut self,
        now: Instant,
    ) -> (Option<ProviderError>, Option<Duration>) {
        let waited = self.awaited_at(now);
        let Some(error) = &self.error else {
            self.wait.shown = None;
            return (None, waited);
        };
        if !self.candles.is_empty() {
            return (Some(error.clone()), waited);
        }
        let lasted = |since: Option<Instant>| {
            since.is_none_or(|since| now.saturating_duration_since(since) >= LASTING)
        };
        let replaces = !can_pass(error)
            || match &self.wait.shown {
                Some(shown) => is_like(shown, error) || lasted(self.wait.failing),
                None => lasted(self.wait.since),
            };
        if replaces && self.wait.shown.as_ref() != Some(error) {
            self.wait.shown = Some(error.clone());
        }
        if self.wait.shown.is_none() {
            return (None, waited);
        }
        let busy = self.loading && self.wait.asked;
        (self.wait.shown.clone(), waited.filter(|_| busy))
    }

    /// Marks the chart stale only while its connection has been away for a moment.
    pub(super) fn shows_gap(&mut self, now: Instant) -> bool {
        let gap = self.source == DataSource::Ibkr && self.series_gap_since_ms.is_some();
        self.marks.stale.show(gap, HOLDS, now)
    }

    /// The marks of delayed data and of a competing session: nothing is known of them while the
    /// link is down.
    pub(super) fn show_feed_marks(
        &mut self,
        market: &str,
        delayed: bool,
        taken: bool,
        now: Instant,
    ) {
        let delayed = self.marks.delayed.show(delayed, Duration::ZERO, now);
        self.chart
            .set_feed_delay(delayed.then(|| crate::service::ibkr::delay_of(market)));
        let taken = self.marks.taken.show(taken, Duration::ZERO, now);
        self.chart.set_feed_taken(taken);
    }

    /// Plans the reload for a link restored at `since`. The first goes out at once. On a link that
    /// keeps dropping they wait ever longer, and not all charts ask in the same moment.
    pub(super) fn plan_restore(&mut self, since: Instant) {
        let restores = &mut self.restores;
        if restores.last == Some(since) {
            return;
        }
        let soon = restores
            .last
            .replace(since)
            .is_some_and(|last| since.saturating_duration_since(last) < UNSTABLE);
        restores.soon = if soon { restores.soon + 1 } else { 0 };
        if soon && restores.due.is_none() {
            let pause = (Duration::from_millis(500) * (1 << restores.soon.min(4))).min(MOST_PAUSE);
            let spread = Duration::from_millis(self.id % 10 * 120);
            restores.due = Some(since + pause + spread);
        }
    }

    /// Whether the reload that is asked for may go out.
    pub(super) fn reload_is_due(&self, now: Instant) -> bool {
        match self.reload {
            Some(Reload::Restored(_)) => self.restores.due.is_none_or(|due| now >= due),
            reload => reload.is_some(),
        }
    }

    pub(super) fn reload_sent(&mut self) {
        self.restores.due = None;
    }

    /// The pause before a chart of the Gateway asks again after its last failures, 20 seconds at
    /// the most. A restored link does not wait for it.
    pub(super) fn retry_pause(&self, cadence: Duration) -> Duration {
        let twice = self.misses.saturating_sub(1).min(2);
        cadence * (1 << twice) + Duration::from_millis(u64::from(twice) * (self.id % 10) * 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::ibkr::ChartLink;
    use crate::workspace::chart::Fetched;
    use local_charts_market_core::{Kline, Timeframe};
    use std::sync::mpsc;

    const SYMBOL: &str = "MES@CME.USD.CONTFUT.711280073";
    const FRAME: Duration = Duration::from_millis(100);

    fn candles(count: i64) -> Vec<Kline> {
        (0..count)
            .map(|index| Kline {
                open_time: index * 60_000,
                close_time: index * 60_000 + 59_999,
                open: 1.0,
                high: 1.0,
                low: 1.0,
                close: 1.0,
                volume: 1.0,
            })
            .collect()
    }

    /// A chart on a link that is `down` and then `up` again, over and over for `minutes`, and then
    /// holds. The chart runs its own code; the program answers half a second after it is asked if
    /// the link was up all that time, else with whichever error the drop makes. Returns what was
    /// drawn while the link was unstable, in order, the same of the marks, and the chart.
    fn flap(held: i64, (down, up): (u64, u64), minutes: u64) -> ([Vec<String>; 2], Chart) {
        let mut chart = Chart::blank(3, SYMBOL, DataSource::Ibkr);
        let began = Instant::now();
        let at = |ms: u64| began + Duration::from_millis(ms);
        if held > 0 {
            chart.candles = candles(held);
            chart.last_data_ms = Some(1);
            chart.data_timeframe = Some(Timeframe::MINUTE_1);
            chart.last_fetch = began;
        } else {
            chart.history_pending = true;
        }
        let mut states: [Vec<String>; 2] = Default::default();
        let mut out: Option<(u64, mpsc::Sender<_>)> = None;
        let mut fails = 0;
        let ends = minutes * 60_000;
        for ms in (0..ends + 30_000).step_by(FRAME.as_millis() as usize) {
            let now = at(ms);
            let cycle = down + up;
            let is_down = |ms: u64| ms < ends && ms % cycle < down;
            let restored = (ms.min(ends) + up).checked_div(cycle).filter(|n| *n > 0);
            let link = ChartLink {
                offline: is_down(ms),
                restored: restored.map(|n| at((n - 1) * cycle + down)),
            };
            chart.observe_ibkr(link, 1_000 + ms as i64);
            if chart.inbox.is_none() {
                out = None;
            }
            if let Some((asked, sender)) = &out
                && (is_down(ms) || ms - asked >= 500)
            {
                let lost = (*asked..=ms).step_by(100).any(is_down);
                let answer = if lost {
                    fails += 1;
                    let kinds = [
                        ErrorKind::Interrupted,
                        ErrorKind::SignedOut,
                        ErrorKind::NotListening,
                    ];
                    Err(ProviderError::new(
                        DataSource::Ibkr,
                        kinds[fails % 3].clone(),
                    ))
                } else {
                    Ok(Fetched {
                        candles: candles(500),
                        bars: Default::default(),
                        series: Vec::new(),
                        opening: None,
                        borrowed: false,
                        provided_ms: 1_000 + ms as i64,
                    })
                };
                sender.send(answer).unwrap();
                out = None;
                chart.receive_fetch_at(Timeframe::MINUTE_1, now);
            }
            let due = if chart.reload.is_some() {
                chart.reload_is_due(now)
            } else {
                let pause = chart.refresh_after(crate::clock::now_ms());
                chart.history_pending || now.saturating_duration_since(chart.last_fetch) >= pause
            };
            if chart.inbox.is_none() && due {
                // As `Chart::fetch`, with the answer above for the worker's.
                chart.history_pending = false;
                chart.reload = None;
                chart.reload_sent();
                chart.wait_begins(now);
                let (sender, receiver) = mpsc::channel();
                chart.inbox = Some(receiver);
                chart.loading = true;
                chart.last_fetch = now;
                chart.fetch_began_ms = 1_000 + ms as i64;
                out = Some((ms, sender));
            }
            let up = !is_down(ms);
            chart.show_feed_marks(SYMBOL, up, false, now);
            let stale = chart.shows_gap(now);
            let (error, waited) = chart.shown_state(now);
            let drawn = match (chart.candles.is_empty(), error, waited) {
                (false, ..) => "candles".to_owned(),
                (true, Some(error), busy) => format!("{:?} {}", error.kind, busy.is_some()),
                (true, None, Some(waited)) if waited < crate::ui::kit::loading::SHOWN_AFTER => {
                    continue;
                }
                (true, None, Some(_)) => "loading".to_owned(),
                (true, None, None) => "nothing".to_owned(),
            };
            let marks = format!("stale {stale}, {:?}", chart.marks.delayed.shown);
            for (seen, state) in states.iter_mut().zip([drawn, marks]) {
                if ms < ends && seen.last() != Some(&state) && (ms >= down || !seen.is_empty()) {
                    seen.push(state);
                }
            }
        }
        (states, chart)
    }

    #[test]
    fn a_link_that_drops_thirty_times_a_minute_changes_the_chart_at_most_once() {
        for minutes in [1, 10] {
            for held in [0, 40] {
                for rhythm in [(1_000, 1_000), (300, 1_700), (1_700, 300)] {
                    let (states, mut chart) = flap(held, rhythm, minutes);
                    let case = format!("{held} held, {rhythm:?}, {minutes} min: {states:?}");
                    assert!(states.iter().all(|seen| seen.len() <= 2), "{case}");
                    // Once it holds, everything is there and nothing says otherwise.
                    assert_eq!(chart.candles.len(), 500, "{case}");
                    let later = Instant::now() + Duration::from_secs(3_600);
                    assert_eq!(chart.shown_state(later).0, None, "{case}");
                    assert!(chart.series_gap_since_ms.is_none(), "{case}");
                }
            }
        }
    }

    #[test]
    fn a_failure_is_drawn_once_it_has_lasted_and_a_definite_one_at_once() {
        let mut chart = Chart::blank(1, SYMBOL, DataSource::Ibkr);
        let began = Instant::now();
        let after = |secs| began + Duration::from_secs(secs);
        let fail = |chart: &mut Chart, kind: ErrorKind, now| {
            let error = ProviderError::new(DataSource::Ibkr, kind);
            chart.wait_begins(now);
            chart.wait_failed(&error, now);
            chart.error = Some(error);
        };
        let kind = |chart: &mut Chart, now| chart.shown_state(now).0.map(|error| error.kind);
        fail(&mut chart, ErrorKind::Interrupted, after(1));
        let (error, waited) = chart.shown_state(after(5));
        assert!(error.is_none() && waited.is_some(), "it goes on loading");
        assert_eq!(kind(&mut chart, after(22)), Some(ErrorKind::Interrupted));
        // A quiet attempt behind the card changes nothing on it, one that was asked for does.
        chart.loading = true;
        assert_eq!(chart.shown_state(after(23)).1, None);
        chart.retry_asked();
        assert!(chart.shown_state(after(23)).1.is_some());
        // Another passing failure takes its place only when it has lasted too.
        fail(&mut chart, ErrorKind::NotListening, after(24));
        assert_eq!(kind(&mut chart, after(25)), Some(ErrorKind::Interrupted));
        assert_eq!(kind(&mut chart, after(45)), Some(ErrorKind::NotListening));
        fail(&mut chart, ErrorKind::UnknownSymbol, after(46));
        assert_eq!(kind(&mut chart, after(46)), Some(ErrorKind::UnknownSymbol));

        let mut fresh = Chart::blank(2, "NOSUCH", DataSource::Ibkr);
        fail(&mut fresh, ErrorKind::UnknownSymbol, began);
        assert_eq!(kind(&mut fresh, began), Some(ErrorKind::UnknownSymbol));
    }

    #[test]
    fn charts_of_an_unstable_link_ask_again_ever_later_and_not_all_at_once() {
        let began = Instant::now();
        let mut charts: Vec<_> = (0..8)
            .map(|id| Chart::blank(id, SYMBOL, DataSource::Ibkr))
            .collect();
        let mut waits = Vec::new();
        for nth in 0..5 {
            let since = began + Duration::from_secs(10 * nth);
            let dues: Vec<_> = charts
                .iter_mut()
                .map(|chart| {
                    chart.plan_restore(since);
                    chart.reload = Some(Reload::Restored(since));
                    let due = (0..200)
                        .map(|tenth| since + FRAME * tenth)
                        .find(|now| chart.reload_is_due(*now))
                        .unwrap();
                    chart.reload_sent();
                    due - since
                })
                .collect();
            if nth > 0 {
                assert!(dues.iter().collect::<std::collections::HashSet<_>>().len() > 4);
            }
            waits.push(dues[0]);
        }
        assert_eq!(
            waits[0],
            Duration::ZERO,
            "the first restore is acted on at once"
        );
        assert!(waits.is_sorted() && waits[4] <= MOST_PAUSE, "{waits:?}");
        assert!(waits[4] > waits[1]);
    }
}
