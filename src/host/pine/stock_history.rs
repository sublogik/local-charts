//! The fixed stock studies need a finite warm-up, not 500 additional
//! calendar months. Obtain regular-session daily rows once through the
//! stock adapter. A weekly candle can straddle a month, so never manufacture
//! a monthly close from the weekly bars currently on the screen.
use super::{ChartSpan, InputValue, Kline, ProviderError, Timeframe, VenueSymbol};
use local_charts_market::error::ErrorKind;
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::market::session;
use std::collections::HashMap;
use std::sync::LazyLock;
const DAY: i64 = 86_400_000;

pub(super) fn lookback(source: &str, inputs: &HashMap<String, InputValue>) -> Option<usize> {
    const TEMPLATE: &str = include_str!("../../model/chart/ib_desk/averages.pine");
    const ADR: &str = include_str!("../../model/chart/ib_desk/adr.pine");
    static AVERAGES: LazyLock<[String; 3]> =
        LazyLock::new(|| ["D", "W", "M"].map(|interval| TEMPLATE.replace("PERIOD", interval)));
    let canonical = |s: &str| s.trim().replace("\r\n", "\n");
    let matches = |text: &str| {
        source.trim() == text.trim()
            || (source.contains('\r') != text.contains('\r')
                && canonical(source) == canonical(text))
    };
    let initial = if matches(ADR) {
        20
    } else if AVERAGES.iter().any(|text| matches(text)) {
        200
    } else {
        return None;
    };
    Some(
        inputs
            .values()
            .filter_map(|v| match v {
                InputValue::Int(n) => usize::try_from(*n).ok(),
                _ => None,
            })
            .max()
            .unwrap_or(initial)
            .max(initial)
            .min(50_000),
    )
}

fn window(start: i64, end: i64, tf: Timeframe, period: usize) -> (i64, usize) {
    // Include the entire prior bucket even on month-end and a holiday-shortened week.
    let n = period as i64 + 2;
    let lead = if tf == Timeframe::DAY_1 {
        n * 3 / 2 + 20
    } else if tf == Timeframe::WEEK_1 {
        n * 7 + 7
    } else {
        n * 31 + 31
    };
    let from = start.saturating_sub(lead * DAY).max(0);
    // There are at most five US regular sessions per seven calendar days.
    let calendar = end.saturating_sub(from).max(0) / DAY;
    let max = ((calendar / 7 + 1) * 5 + 2).clamp(1, 50_000) as usize;
    (from, max)
}

// On a weekend or holiday different intraday charts may end at the last
// trade while the weekly chart ends later. Their regular closes are identical.
// An earlier cut within a trading session must retain its own exact boundary.
fn history_end(end: i64, now: i64) -> i64 {
    if end >= now {
        return now.saturating_add(1);
    }
    if now.saturating_sub(end) > 7 * DAY {
        return end;
    }
    let mut day = session::local_day(now);
    if now < session::open_ms(day) {
        day -= 1;
    }
    while !session::is_trading_day(day) {
        day -= 1;
    }
    if end >= session::close_ms(day) {
        now.saturating_add(1)
    } else {
        end
    }
}

pub(super) fn read(
    market: &VenueSymbol,
    tf: Timeframe,
    chart: ChartSpan,
    length: usize,
    now: i64,
) -> Result<Vec<Kline>, ProviderError> {
    let end = chart.end_ms.min(now.saturating_add(1));
    let (start, max) = window(chart.start_ms, end, tf, length);
    let missing = || ProviderError::new(market.source(), ErrorKind::NoData);
    if end <= start {
        return Err(missing());
    }
    let plan = market
        .plan(tf)
        .filter(|plan| plan.base() == Timeframe::DAY_1)
        .ok_or_else(missing)?;
    // A count already bounds the lookback. A simultaneous date bound makes
    // the pager ask again for each holiday it filtered out. Trim dates here
    // instead. Align long studies to the same Gateway page boundaries.
    const PAGE: usize = 2_000;
    let count = if max > PAGE {
        max.div_ceil(PAGE) * PAGE
    } else {
        max
    };
    let mut bars = crate::service::fetch_candles(&CandleRequest::between(
        market,
        Timeframe::DAY_1,
        0,
        history_end(end, now),
        count,
    ))?;
    bars.retain(|bar| bar.open_time >= start && bar.open_time < end);
    let bars = plan.shape_since(bars, max, start, max);
    if bars.is_empty() {
        return Err(missing());
    }
    Ok(bars)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_bundled_sources_only_and_respects_custom_lengths() {
        let src = include_str!("../../model/chart/ib_desk/averages.pine").replace("PERIOD", "M");
        assert_eq!(lookback(&src, &HashMap::new()), Some(200));
        assert_eq!(
            lookback(&src, &HashMap::from([("x".into(), InputValue::Int(350))])),
            Some(350)
        );
        assert_eq!(
            lookback(&format!("{src}\nplot(close)"), &HashMap::new()),
            None
        );
    }
    #[test]
    fn closed_market_shares_the_current_page_without_looking_ahead_in_replay() {
        let wednesday = 20_803;
        let close = session::close_ms(wednesday);
        let next = session::open_ms(wednesday + 1);
        assert_eq!(history_end(close, next - 1), next);
        assert_eq!(history_end(close - 1, next - 1), close - 1);
        assert_eq!(history_end(close, next), close);
        assert_eq!(history_end(close, next + DAY * 14), close);
    }

    #[test]
    fn a_weekly_view_has_a_bounded_calendar_warmup() {
        let start = 19_000 * DAY;
        let (from, count) = window(start, start + 500 * 7 * DAY, Timeframe::MONTH_1, 200);
        assert!(from < start - 200 * 31 * DAY);
        assert!((6800..7200).contains(&count));
    }
}
