//! What the phone and this computer say to each other, version 1: docs/phone-link-protocol.md is the
//! contract, and `fixtures.json` holds one of each message for the tests of both sides.
//!
//! There is no message for orders, accounts, positions, files, credentials or settings, and none may be
//! added.

pub(super) mod pc;
pub(super) mod phone;

use local_charts_market_core::Timeframe;
use local_charts_market_core::market::session::SessionMode;

/// The only version there is.
pub(super) const VERSION: u32 = 1;
/// The largest message a phone may send.
pub(super) const MAX_MESSAGE: usize = 4_096;
/// Charts one phone may subscribe to.
pub(super) const MAX_SUBS: usize = 8;
/// Candles in one page of history.
pub(super) const PAGE: usize = 1_000;
/// Hits in the answer to one search.
pub(super) const MAX_RESULTS: usize = 30;

/// The intervals a phone may ask for, as they are written.
const INTERVALS: [(&str, Timeframe); 14] = [
    ("1m", Timeframe::MINUTE_1),
    ("2m", Timeframe::MINUTE_2),
    ("3m", Timeframe::MINUTE_3),
    ("5m", Timeframe::MINUTE_5),
    ("10m", Timeframe::MINUTE_10),
    ("15m", Timeframe::MINUTE_15),
    ("30m", Timeframe::MINUTE_30),
    ("1h", Timeframe::HOUR_1),
    ("2h", Timeframe::HOUR_2),
    ("3h", Timeframe::HOUR_3),
    ("4h", Timeframe::HOUR_4),
    ("1d", Timeframe::DAY_1),
    ("1w", Timeframe::WEEK_1),
    ("1M", Timeframe::MONTH_1),
];

pub(super) fn timeframe(text: &str) -> Option<Timeframe> {
    INTERVALS
        .iter()
        .find(|(name, _)| *name == text)
        .map(|(_, timeframe)| *timeframe)
}

pub(super) fn interval(timeframe: Timeframe) -> &'static str {
    INTERVALS
        .iter()
        .find(|(_, of)| *of == timeframe)
        .map_or("", |(name, _)| name)
}

pub(super) fn session_mode(text: &str) -> Option<SessionMode> {
    Some(match text {
        "regular" => SessionMode::Regular,
        "extended" => SessionMode::Extended,
        "all" => SessionMode::Hours24,
        "23h" => SessionMode::Hours23,
        "extended_days" => SessionMode::ExtendedDays,
        _ => return None,
    })
}

pub(super) fn session(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::Regular => "regular",
        SessionMode::Extended => "extended",
        SessionMode::Hours24 => "all",
        SessionMode::Hours23 => "23h",
        SessionMode::ExtendedDays => "extended_days",
    }
}

#[cfg(test)]
mod tests;
