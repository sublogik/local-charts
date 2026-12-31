//! What a chart shows of its connection. A link that comes and goes many times a minute changes the
//! answer to every request, and a chart that showed each of them would flicker: loading, an error,
//! loading again, a mark on and off. The chart shows a settled state instead. Nothing here holds
//! back a request, candles or prices, and alerts and scripts read the chart's real state, not this one.

use super::Chart;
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
    /// Whether the mark is still shown though its cause is gone.
    pub(super) fn is_ending(&self) -> bool {
        self.shown && self.differs.is_some()
    }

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
    pub(super) delayed: Mark,
    taken: Mark,
}

/// The wait for a chart's first candles, over however many requests.
#[derive(Default)]
pub(super) struct Wait {
    /// When the first request went out.
    since: Option<Instant>,
    /// Since when requests have failed in another way than the error shown.
    failing: Option<Instant>,
    /// The error the chart shows, once it shows one.
    shown: Option<ProviderError>,
    /// The person asked for the request that is out.
    asked: bool,
    /// When the link to the program was last up.
    up: Option<Instant>,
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
        // What the person did about the error shown was tried: it no longer tells the state.
        if std::mem::take(&mut self.wait.asked) {
            self.wait.shown = None;
        }
        if self
            .wait
            .shown
            .as_ref()
            .is_some_and(|shown| is_like(shown, error))
        {
            self.wait.failing = None;
        } else {
            self.wait.failing.get_or_insert(now);
        }
    }

    pub(super) fn wait_over(&mut self) {
        self.wait = Wait::default();
    }

    pub(super) fn link_seen(&mut self, up: Option<Instant>) {
        self.wait.up = self.wait.up.max(up);
    }

    /// The link came back and the request that was out is asked again. For a chart without candles
    /// that is a failure, though its answer never came: it must not go on loading for good.
    pub(super) fn answer_lost(&mut self, now: Instant) {
        if self.inbox.is_some() && self.candles.is_empty() && self.error.is_none() {
            let error = ProviderError::interrupted(self.source);
            self.wait_failed(&error, now);
            self.error = Some(error);
        }
    }

    /// Whether `error` may be gone with an attempt that is made soon. A program that is not there
    /// or not signed in is one for the person, unless its link was up a moment ago.
    fn can_pass(&self, error: &ProviderError, now: Instant) -> bool {
        let passes = match error.kind {
            ErrorKind::Interrupted => true,
            ErrorKind::NotListening | ErrorKind::SignedOut => self
                .wait
                .up
                .is_some_and(|up| now.saturating_duration_since(up) < LASTING),
            _ => error.is_transient(),
        };
        passes && (self.loading || self.refresh_after(crate::clock::now_ms()) < LASTING)
    }

    /// The person asked for the candles again.
    pub(in crate::workspace) fn retry_asked(&mut self) {
        self.wait.asked = true;
    }

    /// How long the chart has waited for the first answer to what it shows now, `None` when it is
    /// not waiting. A refresh is no wait: a market that answered with no candles has answered,
    /// however often it is asked again. The requests that follow a failure go on with the same
    /// wait, and a change of market or timeframe begins another.
    #[cfg(test)]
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
        let replaces = !self.can_pass(error, now)
            || match &self.wait.shown {
                Some(shown) => is_like(shown, error) || lasted(self.wait.failing),
                None => lasted(self.wait.since),
            };
        if replaces && self.wait.shown.as_ref() != Some(error) {
            self.wait.shown = Some(error.clone());
            self.wait.failing = None;
        }
        if self.wait.shown.is_none() {
            return (None, waited);
        }
        let busy = self.loading && self.wait.asked;
        (self.wait.shown.clone(), waited.filter(|_| busy))
    }

    /// Whether another session currently holds live data (ignoring the UI calm-down window).
    pub(super) fn feed_taken(&self) -> bool {
        self.chart.shows_taken() && !self.marks.taken.is_ending()
    }

    /// Marks the chart stale only while its connection has been away for a moment.
    pub(super) fn shows_gap(&mut self, now: Instant) -> bool {
        let gap = self.series_gap_since_ms.is_some()
            && self.source.draws_on(DataSource::Ibkr, &self.symbol);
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
            chart.candles = candles(held).into();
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
                up: (!is_down(ms)).then_some(now),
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
                        stale: false,
                    })
                };
                sender.send(answer).unwrap();
                out = None;
                chart.receive_fetch_at(Timeframe::MINUTE_1, now);
            }
            let due = if chart.reload.is_some() {
                // A restored link is asked in the same moment.
                true
            } else {
                let pause = chart.refresh_after(crate::clock::now_ms());
                chart.history_pending || now.saturating_duration_since(chart.last_fetch) >= pause
            };
            if chart.inbox.is_none() && due {
                // As `Chart::fetch`, with the answer above for the worker's.
                chart.history_pending = false;
                chart.reload = None;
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
    fn a_formula_with_a_leg_of_interactive_brokers_tells_of_its_gap() {
        for (symbol, says) in [
            (format!("IBKR:{SYMBOL}/BINANCE:BTCUSDT"), true),
            ("BINANCE:ETHUSDT/BINANCE:BTCUSDT".to_owned(), false),
        ] {
            let mut chart = Chart::blank(1, symbol.clone(), DataSource::Formula);
            chart.series_gap_since_ms = Some(1);
            let now = Instant::now();
            chart.shows_gap(now);
            assert_eq!(chart.shows_gap(now + HOLDS), says, "{symbol}");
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
        chart.wait.asked = false;
        // Other passing failures take its place only when they have lasted too, though they take
        // turns.
        chart.link_seen(Some(after(24)));
        fail(&mut chart, ErrorKind::NotListening, after(24));
        assert_eq!(kind(&mut chart, after(25)), Some(ErrorKind::Interrupted));
        fail(&mut chart, ErrorKind::RateLimited, after(35));
        chart.link_seen(Some(after(43)));
        fail(&mut chart, ErrorKind::NotListening, after(43));
        assert_eq!(kind(&mut chart, after(45)), Some(ErrorKind::NotListening));
        // What the person tried again is told as it is now.
        chart.retry_asked();
        fail(&mut chart, ErrorKind::RateLimited, after(46));
        assert_eq!(kind(&mut chart, after(46)), Some(ErrorKind::RateLimited));
        fail(&mut chart, ErrorKind::UnknownSymbol, after(46));
        assert_eq!(kind(&mut chart, after(46)), Some(ErrorKind::UnknownSymbol));

        let mut fresh = Chart::blank(2, "NOSUCH", DataSource::Ibkr);
        fail(&mut fresh, ErrorKind::UnknownSymbol, began);
        assert_eq!(kind(&mut fresh, began), Some(ErrorKind::UnknownSymbol));
    }

    #[test]
    fn what_the_person_has_to_act_on_is_drawn_at_once() {
        use local_charts_market::ports::http;
        let now = Instant::now();
        let shown = |symbol: &str, source, kind: ErrorKind, up| {
            let mut chart = Chart::blank(1, symbol, source);
            let error = ProviderError::new(source, kind);
            chart.link_seen(up);
            chart.wait_begins(now);
            chart.wait_failed(&error, now);
            chart.error = Some(error);
            chart.shown_state(now).0.is_some()
        };
        for kind in [ErrorKind::NotListening, ErrorKind::SignedOut] {
            // The program is not there, or was there a moment ago.
            assert!(shown(SYMBOL, DataSource::Ibkr, kind.clone(), None));
            assert!(!shown(SYMBOL, DataSource::Ibkr, kind, Some(now)));
        }
        let status = |code| ErrorKind::Transport(http::Error::Status(code));
        assert!(shown("BTCUSDT", DataSource::Binance, status(404), None));
        assert!(!shown("BTCUSDT", DataSource::Binance, status(503), None));
        // The next attempt is far away: it is not loading.
        let rationed = ErrorKind::RateLimited;
        assert!(shown("bitcoin", DataSource::CoinGecko, rationed, None));
    }

    #[test]
    fn a_first_answer_that_a_flapping_link_always_takes_ends_in_an_error() {
        let mut chart = Chart::blank(1, SYMBOL, DataSource::Ibkr);
        let began = Instant::now() + Duration::from_secs(1);
        for second in 0..25 {
            let now = began + Duration::from_secs(second);
            let link = ChartLink {
                offline: false,
                restored: Some(now),
                up: Some(now),
            };
            chart.observe_ibkr(link, 1_000);
            assert!(chart.inbox.is_none() && chart.refresh_due());
            chart.reload = None;
            chart.wait_begins(now);
            chart.inbox = Some(mpsc::channel().1);
            chart.last_fetch = now;
            let drawn = chart.shown_state(now);
            assert_eq!(drawn.0.is_some(), second >= 20, "{second}: {drawn:?}");
        }
    }

    #[test]
    fn a_countdown_does_not_wait_for_the_delay_mark_to_go() {
        let mut chart = Chart::blank(1, SYMBOL, DataSource::Ibkr);
        let now_ms = 1_797_435_000_000 + 60_000;
        chart.candles = candles(1).into();
        chart.candles[0].open_time = 1_797_435_000_000;
        chart.candles[0].close_time = 1_797_435_000_000 + 1_799_999;
        chart.data_timeframe = Some(Timeframe::MINUTE_30);
        chart.last_data_ms = Some(now_ms);
        let now = Instant::now();
        let counts = |chart: &Chart| {
            let left = chart.bar_countdown(Timeframe::MINUTE_30, false, now_ms);
            left.is_some()
        };
        chart.show_feed_marks(SYMBOL, true, false, now);
        assert!(!counts(&chart), "the feed is ten minutes behind this bar");
        chart.show_feed_marks(SYMBOL, false, false, now);
        assert!(chart.chart.shown_delay(SYMBOL, DataSource::Ibkr).is_some());
        assert!(counts(&chart));
    }

    #[test]
    fn a_reload_lets_older_candles_be_asked_for_again() {
        let mut chart = Chart::blank(1, SYMBOL, DataSource::Ibkr);
        chart.candles = candles(40).into();
        chart.older.started();
        chart.older_inbox = Some(crate::workspace::chart::OlderRequest {
            receiver: mpsc::channel().1,
            source: DataSource::Ibkr,
            symbol: SYMBOL.into(),
            session: Default::default(),
            timeframe: Timeframe::MINUTE_1,
        });
        let link = ChartLink {
            restored: Some(Instant::now() + Duration::from_secs(1)),
            ..ChartLink::default()
        };
        chart.observe_ibkr(link, 1_000);
        assert!(!chart.older.is_loading());
    }
}
