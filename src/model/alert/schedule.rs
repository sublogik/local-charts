//! Per-alert notification hours. Evaluation, the once-only ledger and history remain active.
//! The zone belongs to the rule and is independent of the selected chart and system clock.

use crate::model::timezone::ChartTimezone;
use serde::{Deserialize, Serialize};

const DAY: i64 = 1_440;

/// One window starting on this weekday. Equal times mean the whole calendar day.
/// A window ending earlier than it starts carries into the next day.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DayWindow {
    pub enabled: bool,
    pub start: u16,
    pub end: u16,
}

impl DayWindow {
    fn active(self) -> bool {
        self.enabled && self.start < DAY as u16 && self.end < DAY as u16
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NotificationSchedule {
    pub zone: ChartTimezone,
    /// Monday through Sunday, in the rule's own local time.
    pub days: [DayWindow; 7],
}

impl Default for NotificationSchedule {
    fn default() -> Self {
        Self {
            zone: ChartTimezone::NewYork,
            days: std::array::from_fn(|index| DayWindow {
                enabled: index < 5,
                start: 9 * 60 + 30,
                end: 16 * 60,
            }),
        }
    }
}

impl NotificationSchedule {
    /// Inclusive start, exclusive end. Convert the trigger instant, rather than applying
    /// today's offset to every date. Both occurrences of a repeated local minute count.
    pub fn allows(&self, epoch_ms: i64) -> bool {
        // Only named zones and UTC can be saved. A missing zone must not silently
        // turn an explicitly limited schedule into unrestricted notifications.
        let Some(offset) = self.zone.offset_at(epoch_ms) else {
            return false;
        };
        let local = (epoch_ms.div_euclid(1_000) + offset).div_euclid(60);
        // 1 January 1970 was Thursday.
        let weekday = (local.div_euclid(DAY) + 3).rem_euclid(7) as usize;
        let minute = local.rem_euclid(DAY) as u16;
        let today = self.days[weekday];
        let previous = self.days[(weekday + 6) % 7];
        let overnight = previous.active() && previous.start > previous.end && minute < previous.end;
        overnight
            || (today.active()
                && match today.start.cmp(&today.end) {
                    std::cmp::Ordering::Equal => true,
                    std::cmp::Ordering::Less => (today.start..today.end).contains(&minute),
                    std::cmp::Ordering::Greater => minute >= today.start,
                })
    }
}

/// A trigger outside the window stays in history without a deferred notification.
/// Retries and late banners must also be inside the window when they are dispatched.
pub fn may_notify(schedule: Option<&NotificationSchedule>, fired_ms: i64, now_ms: i64) -> bool {
    schedule.is_none_or(|schedule| {
        schedule.allows(fired_ms) && (now_ms == fired_ms || schedule.allows(now_ms))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::calendar::days_from_civil;

    fn at(month: i64, day: i64, hour: i64, minute: i64) -> i64 {
        ((days_from_civil(2024, month, day) * DAY + hour * 60 + minute) * 60) * 1_000
    }

    #[test]
    fn new_york_weekdays_follow_dst_and_never_queue_outside_hours() {
        let schedule = NotificationSchedule::default();
        let winter = at(3, 8, 14, 30);
        let summer = at(3, 11, 13, 30);
        for open in [winter, summer] {
            assert!(!schedule.allows(open - 1));
            assert!(schedule.allows(open));
            let close = open + 390 * 60_000;
            assert!(schedule.allows(close - 1));
            assert!(!schedule.allows(close));
            assert!(!may_notify(Some(&schedule), open - 1, open));
            assert!(!may_notify(Some(&schedule), close - 1, close));
            assert!(may_notify(None, close, close));
        }
        assert!(!schedule.allows(at(3, 10, 14, 30)));
    }

    #[test]
    fn overnight_uses_the_starting_weekday_and_wraps_sunday_to_monday() {
        let mut schedule = NotificationSchedule {
            zone: ChartTimezone::Utc,
            days: [DayWindow {
                enabled: false,
                start: 20 * 60,
                end: 4 * 60,
            }; 7],
        };
        schedule.days[6].enabled = true;
        assert!(!schedule.allows(at(1, 7, 1, 0)));
        assert!(schedule.allows(at(1, 7, 20, 0)));
        assert!(schedule.allows(at(1, 8, 3, 59)));
        assert!(!schedule.allows(at(1, 8, 4, 0)));
        schedule.days[6].end = 20 * 60;
        assert!(schedule.allows(at(1, 7, 0, 0)));
        assert!(!schedule.allows(at(1, 8, 0, 0)));
        schedule.days[6].end = u16::MAX;
        assert!(!schedule.allows(at(1, 7, 21, 0)));
    }

    #[test]
    fn repeated_autumn_minutes_honor_the_same_wall_clock_rule() {
        let mut schedule = NotificationSchedule::default();
        schedule.days[6] = DayWindow {
            enabled: true,
            start: 90,
            end: 100,
        };
        for hour in [5, 6] {
            assert!(schedule.allows(at(11, 3, hour, 31)));
            assert!(!schedule.allows(at(11, 3, hour, 40)));
        }
    }
}
