//! Background release checks are independent of downloads and installation.
//! Wall time is used across launches, monotonic timers within a session.
use crate::store::Store;
use std::time::{Duration, Instant};

const LEGACY: &str = "localCharts.frequentUpdates";
const LIVE: &str = "localCharts.releaseNotices";
const FAST: &str = "localCharts.fastUpdates";
const MINUTE: i64 = 60_000;
pub(super) const FIVE_MINUTES: i64 = 5 * MINUTE;
pub(super) const HALF_HOUR: i64 = 30 * MINUTE;
pub(super) const DAY: i64 = 24 * 60 * MINUTE;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    Live,
    Fast,
    HalfHour,
    #[default]
    Daily,
}
impl Cadence {
    pub(super) fn read(db: &Store, fresh: bool) -> Self {
        let flag = |key| db.setting_strict::<bool>(key).unwrap_or(Some(false));
        if !flag(LEGACY).unwrap_or(fresh) {
            Self::Daily
        } else if flag(FAST) == Some(true) && flag(LIVE) == Some(true) {
            Self::Live
        } else if flag(FAST).unwrap_or(false) {
            Self::Fast
        } else {
            Self::HalfHour
        }
    }

    pub(super) fn write(self, db: &Store) -> rusqlite::Result<()> {
        // Older builds keep their closest supported interval.
        db.set_setting(LEGACY, &(self != Self::Daily))?;
        db.set_setting(FAST, &self.fast())?;
        db.set_setting(LIVE, &(self == Self::Live))
    }
    pub(super) fn fast(self) -> bool {
        matches!(self, Self::Fast | Self::Live)
    }
    pub(super) fn interval(self) -> i64 {
        match self {
            Self::Fast | Self::Live => FIVE_MINUTES,
            Self::HalfHour => HALF_HOUR,
            Self::Daily => DAY,
        }
    }
    pub(super) fn after_failure(self, failures: u8) -> Duration {
        let multiplier = if self.fast() {
            1_i64 << failures.min(3)
        } else {
            1
        };
        Duration::from_millis((self.interval() * multiplier) as u64)
    }
}

/// Shared across viewports. Switching from the desk to a menu or another
/// window is not an excuse to contact the release server again.
#[derive(Default)]
pub(super) struct ReturnCheck {
    away_since: Option<Instant>,
    previous: Option<Instant>,
}
impl ReturnCheck {
    pub(super) fn due(&mut self, now: Instant, focused: bool) -> bool {
        const AWAY: Duration = Duration::from_secs(120);
        let resumed = self
            .previous
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) >= AWAY);
        if focused {
            let returned = self
                .away_since
                .take()
                .is_some_and(|left| now.saturating_duration_since(left) >= AWAY);
            returned || resumed
        } else {
            self.away_since.get_or_insert(now);
            false
        }
    }
}

// Keep all scheduling in the root updater. Settings viewports only read its
// display state, even if several of them are opened during a download.
impl super::State {
    pub(super) fn stop_listening(&mut self) {
        self.listener = None;
        self.hint = None;
        self.connected = false;
    }

    pub(super) fn schedule(&mut self, ctx: &eframe::egui::Context, focused: bool) -> bool {
        use crate::service::update::desktop::{notices::Listener, stable_is_newer};
        let now = Instant::now();
        let resumed = self.returns.due(now, focused);
        let connected = self.connected;
        if self.plan.enabled && self.plan.cadence == Cadence::Live {
            // The opt-in must commit before we open a new network connection.
            if self.pending_plan.is_none() && self.listener.is_none() {
                self.listener = Some(Listener::start(ctx.into()));
            }
            if let Some(listener) = &self.listener {
                self.connected = listener.connected();
                if let Some(version) = listener.take() {
                    self.hint = Some(version);
                }
            }
        } else {
            self.stop_listening();
        }

        if self.plan.enabled
            && self.pending_plan.is_none()
            && self.check.is_none()
            && self.download.is_none()
        {
            if resumed
                && self.plan.cadence.fast()
                && self.failures == 0
                && crate::clock::now_ms().saturating_sub(self.last) >= 2 * MINUTE
            {
                self.next = Some(now);
            }
            // A version may arrive during an existing check. Drop an obsolete
            // notice, including when this version has already been dismissed.
            if let Some(hint) = &self.hint {
                if self
                    .release
                    .as_ref()
                    .is_some_and(|known| stable_is_newer(hint, &known.version) != Ok(true))
                {
                    self.hint = None;
                } else if self.failures == 0 {
                    // At most one extra listing check per minute. A failed
                    // listing still backs off on the normal schedule.
                    let due = self.next_hint.unwrap_or(now).max(now);
                    self.next = Some(self.next.map_or(due, |old| old.min(due)));
                }
            }
        }
        self.connected != connected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_and_pause_survive_restart_without_upgrading_existing_users() {
        let db = Store::open_in_memory().unwrap();
        assert_eq!(Cadence::read(&db, false), Cadence::Daily);
        assert_eq!(Cadence::read(&db, true), Cadence::HalfHour);
        db.set_setting(LEGACY, &true).unwrap();
        assert_eq!(Cadence::read(&db, false), Cadence::HalfHour);
        for choice in [
            Cadence::Live,
            Cadence::Fast,
            Cadence::HalfHour,
            Cadence::Daily,
        ] {
            choice.write(&db).unwrap();
            assert_eq!(Cadence::read(&db, false), choice);
        }
        db.set_setting(LIVE, &true).unwrap();
        assert_eq!(Cadence::read(&db, false), Cadence::Daily);
        assert_eq!(Cadence::Fast.after_failure(1), Duration::from_secs(600));
        assert_eq!(Cadence::Live.after_failure(9), Duration::from_secs(2400));
        assert_eq!(
            Cadence::HalfHour.after_failure(1),
            Duration::from_secs(1800)
        );
    }

    #[test]
    fn short_focus_switches_dont_trigger_checks_but_waking_from_sleep_does() {
        let mut gate = ReturnCheck::default();
        let now = Instant::now();
        let at = |n| now + Duration::from_secs(n);
        assert!(!gate.due(at(0), true));
        assert!(!gate.due(at(1), false));
        assert!(!gate.due(at(20), true));
        assert!(gate.due(at(141), true));
        assert!(!gate.due(at(142), false));
        assert!(!gate.due(at(222), false));
        assert!(gate.due(at(270), true));
        assert!(!gate.due(at(271), true));
    }
}
