//! Calendar days as UTC milliseconds and `YYYY-MM-DD` keys.

use local_charts_market_core::calendar::civil_from_days;

pub(super) const DAY_MS: i64 = 86_400_000;

/// `YYYY-MM-DD` of the UTC day containing `epoch_ms`.
pub fn day_key(epoch_ms: i64) -> String {
    let (year, month, day) = civil_from_days(epoch_ms.div_euclid(DAY_MS));
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn start_of_day(epoch_ms: i64) -> i64 {
    epoch_ms.div_euclid(DAY_MS) * DAY_MS
}

/// The day `day_key` names, as its first millisecond.
pub(super) fn parse_day(key: &str) -> Option<i64> {
    if key.len() != 10 || !key.is_ascii() {
        return None;
    }
    let mut parts = key.split('-');
    let (year, month, day) = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let value = local_charts_market_core::calendar::days_from_civil(year, month, day) * DAY_MS;
    (day_key(value) == key).then_some(value)
}
