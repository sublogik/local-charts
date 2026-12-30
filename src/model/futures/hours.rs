use jiff::{Timestamp, civil::Date, tz::TimeZone};
use std::sync::Arc;

/// UTC instants, start inclusive and end exclusive. The session is named
/// for the exchange date it closes on, not the viewer's calendar date.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Session {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub session: Session,
    pub is_open: bool,
    /// The break in progress, or the one after this session. A weekend
    /// closure is not the daily maintenance break.
    pub pause: Option<Session>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hours {
    zone: Option<TimeZone>,
    sessions: Arc<[Session]>,
}

impl Hours {
    pub fn new(zone: TimeZone, mut sessions: Vec<Session>) -> Self {
        sessions.sort_unstable_by_key(|s| s.start_ms);
        sessions.dedup();
        // An incomplete schedule must not create a fictitious break.
        if sessions.iter().any(|s| {
            s.start_ms >= s.end_ms
                || Timestamp::from_millisecond(s.start_ms).is_err()
                || Timestamp::from_millisecond(s.end_ms).is_err()
        }) || sessions
            .windows(2)
            .any(|pair| pair[0].end_ms > pair[1].start_ms)
        {
            sessions.clear();
        }
        Self {
            zone: Some(zone),
            sessions: sessions.into(),
        }
    }

    pub fn date(&self, ms: i64) -> Option<Date> {
        Some(
            self.zone
                .as_ref()?
                .to_datetime(Timestamp::from_millisecond(ms).ok()?)
                .date(),
        )
    }

    /// Exclusive end of a trading date for a finite history request.
    pub fn day_end(&self, day: Date) -> Option<i64> {
        let midnight = day.tomorrow().ok()?.at(0, 0, 0, 0);
        Some(
            self.zone
                .as_ref()?
                .to_ambiguous_timestamp(midnight)
                .unambiguous()
                .ok()?
                .as_millisecond(),
        )
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn window(&self, ms: i64) -> Option<Window> {
        let index = self.sessions.partition_point(|s| s.end_ms <= ms);
        let session = *self.sessions.get(index)?;
        let is_open = ms >= session.start_ms;
        let next = if is_open { index + 1 } else { index };
        let pause = self.sessions.get(next).and_then(|s| {
            let start_ms = self.sessions.get(next.checked_sub(1)?)?.end_ms;
            let end_ms = s.start_ms;
            (1..86_400_000)
                .contains(&(end_ms - start_ms))
                .then_some(Session { start_ms, end_ms })
        });
        Some(Window {
            session,
            is_open,
            pause,
        })
    }

    /// A price outside the reported schedule cannot establish a trading day.
    pub fn trading_day(&self, ms: i64) -> Option<Date> {
        let window = self.window(ms)?;
        if !window.is_open {
            return None;
        }
        self.date(window.session.end_ms - 1)
    }

    /// Through a scheduled break keep the last session's figures, but
    /// never carry them into the following session or beyond the schedule.
    pub fn display_day(&self, ms: i64) -> Option<Date> {
        let index = self.sessions.partition_point(|s| s.start_ms <= ms);
        let session = self.sessions.get(index.checked_sub(1)?)?;
        if index == self.sessions.len() && ms >= session.end_ms {
            return None;
        }
        self.date(session.end_ms - 1)
    }

    pub(super) fn near(&self, now_ms: i64, deadline: Date) -> bool {
        let Some(today) = self.date(now_ms) else {
            return false;
        };
        if deadline <= today {
            return true;
        }
        let mut days = 0;
        let mut prev = None;
        for session in self.sessions.iter().filter(|s| s.end_ms > now_ms) {
            let Some(day) = self.date(session.end_ms - 1) else {
                return false;
            };
            if day > deadline {
                return days <= 5;
            }
            if day > today && prev != Some(day) {
                days += 1;
                prev = Some(day);
            }
            if day == deadline {
                return days <= 5;
            }
        }
        // IBKR sometimes supplies less than a week. Warn within a week
        // without presenting an estimated count as exchange sessions.
        (deadline - today).get_days() <= 7
    }
}
