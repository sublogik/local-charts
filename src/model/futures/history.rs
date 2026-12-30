//! A tiny page of completed IBKR trading days. These are dated bars, not
//! timestamped trades, live open interest or certified settlement prices.
use super::{Contract, Trend, valid_price};
use jiff::civil::Date;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct HistoryKey {
    pub generation: u64,
    pub con_id: i32,
    pub through: Date,
    pub expired: bool,
}

impl HistoryKey {
    pub fn for_month(month: &Contract, generation: u64, now_ms: i64) -> Option<Self> {
        if !month.eligible_history(now_ms) {
            return None;
        }
        let today = month.hours.date(now_ms)?;
        let expired = month.expired(now_ms);
        let through = if expired {
            month.last_day()?.min(today)
        } else {
            // After the Sunday open Globex is already trading Monday's
            // session. A still-forming bar must not look like a close.
            let displayed = month.hours.display_day(now_ms);
            if let Some(day) = displayed
                && let Some(window) = month.hours.window(now_ms)
                && !window.is_open
                && month.hours.date(window.session.end_ms - 1)? > day
            {
                // The next session belongs to a later trading day.
                // Include Friday over the weekend, but never mistake
                // a pause within a split session for its closing bell.
                day
            } else {
                displayed.unwrap_or(today).yesterday().ok()?
            }
        };
        Some(Self {
            generation,
            con_id: month.con_id,
            through,
            expired,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DailyClose {
    pub day: Date,
    pub close: f64,
    pub volume: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub key: HistoryKey,
    pub at_ms: i64,
    days: Arc<[DailyClose]>,
}

impl History {
    /// A corrected day supersedes the earlier reading, even on sparse
    /// contracts. Keep the dates as IBKR gave them, including holidays.
    pub fn new(key: HistoryKey, at_ms: i64, mut days: Vec<DailyClose>) -> Self {
        days.retain(|p| p.day <= key.through && valid_price(p.close));
        days.sort_by_key(|p| p.day);
        days.dedup_by(|new, old| {
            if new.day != old.day {
                return false;
            }
            *old = *new;
            true
        });
        let first = days.len().saturating_sub(Trend::MAX);
        Self {
            key,
            at_ms,
            days: days[first..].into(),
        }
    }

    pub fn days(&self) -> &[DailyClose] {
        &self.days
    }
}
