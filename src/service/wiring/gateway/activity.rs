//! Process-local Gateway activity. This counts calls from this adapter, never
//! positions, symbols, another application, Gateway RAM or billable lines.
use super::pacing::Pacing;
use local_charts_market::ports::gateway::{Error, is_history_pacing};
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long no quote is asked for once every market data line is taken.
const LINES_PAUSE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    pub connections: u64,
    pub live: u64,
    pub active_live: u64,
    pub reused: u64,
    pub pages: u64,
    pub quotes: u64,
    pub active_quotes: u64,
    pub peak_quotes: u64,
    pub scans: u64,
    pub searches: u64,
    pub refused: u64,
    pub last_code: Option<i32>,
    pub backed_off: u64,
    /// The figures above include what IBKR Desktop was asked, because it is set up.
    pub desktop: bool,
    /// Its history requests of the last minute, and for how long nothing is asked of it still.
    pub desktop_pages: u64,
    pub desktop_paused_seconds: u64,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Live,
    Quote,
    History,
    Scan,
    Lookup,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Quotes,
    History,
}

impl Scope {
    fn includes(self, kind: Kind) -> bool {
        match self {
            Self::All => true,
            Self::Quotes => matches!(kind, Kind::Quote),
            Self::History => matches!(kind, Kind::History | Kind::Live),
        }
    }
}

#[derive(Default)]
struct State {
    counts: Activity,
    paused: Vec<(Instant, Scope, Error)>,
}

#[derive(Default, Clone)]
pub(super) struct Meter {
    state: Arc<Mutex<State>>,
    /// The history queue, which a refusal slows down.
    pub(super) pace: Pacing,
}

/// Moves with a subscription, including when a receiving thread ends early.
pub(super) struct Request(Meter, Kind);
impl Drop for Request {
    fn drop(&mut self) {
        match self.1 {
            Kind::Live => lock(&self.0.state).counts.active_live -= 1,
            Kind::Quote => lock(&self.0.state).counts.active_quotes -= 1,
            _ => {}
        }
    }
}

impl Meter {
    pub(super) fn snapshot(&self) -> Activity {
        lock(&self.state).counts
    }

    pub(super) fn connected(&self) {
        let mut state = lock(&self.state);
        state.counts.connections += 1;
        drop(state);
        crate::service::diagnostics::record_provider(
            local_charts_market_core::DataSource::Ibkr,
            "gateway",
            "connected",
            "",
        );
    }

    pub(super) fn reused(&self) {
        lock(&self.state).counts.reused += 1;
    }

    pub(super) fn check(&self, kind: Kind) -> Result<(), Error> {
        let mut state = lock(&self.state);
        let now = Instant::now();
        state.paused.retain(|(until, ..)| *until > now);
        if let Some((_, _, error)) = state
            .paused
            .iter()
            .find(|(_, scope, _)| scope.includes(kind))
        {
            let reason = error.clone();
            state.counts.backed_off += 1;
            return Err(reason);
        }
        Ok(())
    }

    /// Lets `by` pass for the pauses, so that a test need not wait for them.
    #[cfg(test)]
    pub(super) fn pass(&self, by: Duration) {
        for (until, ..) in &mut lock(&self.state).paused {
            *until = until.checked_sub(by).unwrap();
        }
    }

    /// Called just before dispatch. A cached read never passes this point.
    pub(super) fn begin(&self, kind: Kind) -> Request {
        let c = &mut lock(&self.state).counts;
        match kind {
            Kind::Live => {
                c.live += 1;
                c.active_live += 1;
            }
            Kind::Quote => {
                c.quotes += 1;
                c.active_quotes += 1;
                c.peak_quotes = c.peak_quotes.max(c.active_quotes);
            }
            Kind::History => c.pages += 1,
            Kind::Lookup => c.searches += 1,
            Kind::Scan => c.scans += 1,
        }
        Request(self.clone(), kind)
    }

    /// A permission failure for one symbol must not block unrelated markets.
    /// Only pace/line refusals pause other calls. A historical 162 can also
    /// mean no data or no permission, so the reason matters. Too many open
    /// history requests are a refusal for pace as well.
    pub(super) fn refused(&self, code: i32, message: String) -> Error {
        let blocked = match code {
            100 => Some(Scope::All),
            101 => Some(Scope::Quotes),
            _ => is_history_pacing(code, &message).then_some(Scope::History),
        };
        let error = Error::Refused { code, message };
        let paused = blocked.map(|scope| {
            let until = match scope {
                // Lines are freed by whoever holds them, not by time.
                Scope::Quotes => Instant::now() + LINES_PAUSE,
                Scope::History => self.pace.refused(),
                Scope::All => self.pace.overloaded(),
            };
            (until, scope, error.clone())
        });
        let mut state = lock(&self.state);
        state.counts.refused += 1;
        state.counts.last_code = Some(code);
        if let Some(paused) = paused {
            state.paused.retain(|(_, scope, _)| *scope != paused.1);
            state.paused.push(paused);
        }
        drop(state);
        if let Error::Refused { code, message } = &error {
            crate::service::diagnostics::record_provider(
                local_charts_market_core::DataSource::Ibkr,
                "refused",
                &format!("code {code}"),
                message,
            );
        }
        error
    }

    pub(super) fn record(&self, error: Error) -> Error {
        match error {
            Error::Refused { code, message } => self.refused(code, message),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_affected_requests_back_off_and_no_cached_read_counts_as_a_wire_call() {
        let log = Meter::default();
        log.refused(162, "no data".into());
        assert!(log.check(Kind::Live).is_ok());
        log.refused(162, "Pacing violation".into());
        assert!(log.check(Kind::Live).is_err());
        assert!(log.check(Kind::History).is_err());
        assert!(log.check(Kind::Quote).is_ok());
        log.reused();
        let snap = log.snapshot();
        assert_eq!(
            (snap.live, snap.pages, snap.reused, snap.backed_off),
            (0, 0, 1, 2)
        );
        assert_eq!(snap.last_code, Some(162));
        log.refused(101, "market data lines".into());
        assert!(log.check(Kind::Quote).is_err());
        assert!(log.check(Kind::History).is_err());
        assert!(log.check(Kind::Lookup).is_ok());
        lock(&log.state)
            .paused
            .iter_mut()
            .for_each(|item| item.0 = Instant::now());
        assert!(log.check(Kind::History).is_ok());
        assert!(log.check(Kind::Quote).is_ok());
        log.refused(
            322,
            "Only 50 simultaneous API historical data requests".into(),
        );
        assert!(log.check(Kind::History).is_err());
        assert!(log.check(Kind::Quote).is_ok());
        let asked = Instant::now();
        log.refused(100, "slow down".into());
        let paused = |state: &State| state.paused.iter().map(|(until, ..)| *until).max();
        assert!(paused(&lock(&log.state)).unwrap() >= asked + Duration::from_secs(15));
        assert!(log.check(Kind::Scan).is_err());
        assert!(log.check(Kind::Lookup).is_err());
        assert!(log.check(Kind::Live).is_err());
    }
}
