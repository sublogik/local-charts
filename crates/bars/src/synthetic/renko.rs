//! Renko: bricks of a fixed size that form when price moves a full brick beyond the last one.
//!
//! * A brick continues the trend when price travels one box past the last brick's close.
//! * It reverses only after price travels one box past the last brick's *open*, i.e. two boxes
//!   from the close, so small reversals do not draw.
//! * One source candle can form several bricks (a run) or none.
//!
//! The first brick is measured from the first price read (the first close, or the first open with
//! the high/low source). TradingView does not document how it aligns the first brick, so no
//! grid snapping is assumed. The size is resolved once from the whole series (see
//! [`SizeRule::resolve`](crate::kind::SizeRule::resolve)).
//!
//! The partly formed brick is not shown: only bricks price has completed exist, and the ones a
//! still-forming candle has completed so far are unconfirmed. With `wicks`, a brick's wick reaches
//! the highest high and lowest low of the candles since the previous brick.

use super::{BarShape, Pending, SyntheticBar, price_path, tolerance};
use crate::kind::ConstructionSource;
use local_charts_market_core::Kline;

/// `None` when the series would need more than [`super::MAX_BARS`] bricks.
pub(super) fn build(
    source: &[Kline],
    size: f64,
    price_source: ConstructionSource,
    wicks: bool,
    forming: Option<usize>,
) -> Option<Vec<SyntheticBar>> {
    let mut bars: Vec<SyntheticBar> = Vec::new();
    // The last brick, in boxes from the anchor. Adding the size to a rounded close thousands of
    // times would move every later close and lose a brick at a threshold.
    let (mut bottom, mut top) = (0_i32, 0_i32);
    let mut reference: Option<f64> = None;
    let mut pending: Option<Pending> = None;

    for (index, candle) in source.iter().enumerate() {
        match pending.as_mut() {
            Some(pending) => pending.absorb(candle),
            None => pending = Some(Pending::start(index, candle)),
        }
        let (path, count) = price_path(candle, price_source);
        for &price in &path[..count] {
            let slack = tolerance(size, price);
            let anchor = *reference.get_or_insert(price);
            let level = |step: i32| f64::from(step).mul_add(size, anchor);
            if super::run_too_long(bars.len(), (price - level(top)).abs(), size) {
                return None;
            }
            loop {
                // A continuation starts at the last brick's close, a reversal at its open.
                let (open, close) = if price >= level(top + 1) - slack {
                    bottom = top;
                    top += 1;
                    (level(bottom), level(top))
                } else if price <= level(bottom - 1) + slack {
                    top = bottom;
                    bottom -= 1;
                    (level(top), level(bottom))
                } else {
                    break;
                };
                if bars.len() == super::MAX_BARS {
                    return None;
                }
                let formed = pending.take().unwrap_or(Pending::start(index, candle));
                let (high, low) = (open.max(close), open.min(close));
                bars.push(SyntheticBar {
                    open,
                    high: if wicks { high.max(formed.high) } else { high },
                    low: if wicks { low.min(formed.low) } else { low },
                    close,
                    volume: formed.volume,
                    first_source: formed.first_source,
                    last_source: index,
                    open_time: candle.open_time,
                    close_time: candle.close_time,
                    confirmed: forming != Some(index),
                    shape: BarShape::Ohlc,
                });
                // A further brick of the same candle starts empty: its volume and extremes went
                // with the first.
                pending = Some(Pending {
                    first_source: index,
                    volume: 0.0,
                    high: close,
                    low: close,
                });
            }
        }
    }
    Some(bars)
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;

    fn run(values: &[f64], size: f64) -> Vec<(f64, f64)> {
        let source = closes(values);
        build(&source, size, ConstructionSource::Close, false, None)
            .unwrap()
            .iter()
            .map(|bar| (bar.open, bar.close))
            .collect()
    }

    #[test]
    fn a_trend_continues_one_box_at_a_time() {
        assert_eq!(
            run(&[10.0, 10.9, 11.0, 12.0], 1.0),
            vec![(10.0, 11.0), (11.0, 12.0)]
        );
    }

    #[test]
    fn touching_the_threshold_forms_a_brick() {
        // 0.1 + 0.2 sits a hair under 0.3 in binary; the slack still counts it.
        assert_eq!(run(&[0.1, 0.1 + 0.2], 0.2).len(), 1);
        // On a high price one binary step is more than a billionth of a small box.
        assert_eq!(run(&[60_000.0001, 59_999.9999], 0.0001).len(), 2);
        assert_eq!(run(&[60_000.0001, 59_999.999901], 0.0001).len(), 1);
        // Half a step is not a brick, even at the limit of a price's precision.
        assert!(run(&[1.0, 1.0 + f64::EPSILON], 2.0 * f64::EPSILON).is_empty());
        for sign in [1.0, -1.0] {
            let (start, end) = (60_000.0, 60_000.0 + sign);
            let bricks = run(&[start, end, start], 0.0001);
            assert_eq!(bricks.len(), 19_999);
            // Bricks that continue meet exactly, in the middle of a long run too.
            for run in [&bricks[..10_000], &bricks[10_000..]] {
                assert!(run.windows(2).all(|pair| pair[0].1 == pair[1].0));
            }
            assert_eq!((bricks[9_999].1, bricks[19_998].1), (end, start));
        }
    }

    #[test]
    fn a_reversal_needs_two_boxes_from_the_close() {
        // Up to 12 (bricks 10→11, 11→12). 11.0 is one box back: nothing. 10.0 is two: a down
        // brick opens at the last brick's open (11) and closes one box lower (10).
        assert_eq!(
            run(&[10.0, 12.0, 11.0], 1.0),
            vec![(10.0, 11.0), (11.0, 12.0)]
        );
        assert_eq!(
            run(&[10.0, 12.0, 11.0, 10.0], 1.0),
            vec![(10.0, 11.0), (11.0, 12.0), (11.0, 10.0)]
        );
    }

    #[test]
    fn one_candle_can_run_several_bricks_and_a_quiet_one_none() {
        let bricks = run(&[10.0, 10.2, 13.5, 13.6], 1.0);
        assert_eq!(bricks, vec![(10.0, 11.0), (11.0, 12.0), (12.0, 13.0)]);
    }

    /// A brick exists only once a candle completes it, so it carries that candle's time, as on
    /// TradingView; `first_source` still says where the price it covers began.
    #[test]
    fn a_brick_is_dated_by_the_candle_that_completes_it() {
        let source = closes(&[10.0, 10.2, 13.5, 13.6, 14.0]);
        let bars = build(&source, 1.0, ConstructionSource::Close, false, None).unwrap();
        assert_eq!(
            bars.iter()
                .map(|bar| (bar.open_time / STEP, bar.first_source))
                .collect::<Vec<_>>(),
            vec![(2, 0), (2, 2), (2, 2), (4, 2)]
        );
    }

    #[test]
    fn a_drop_builds_down_bricks_and_a_bounce_reverses_on_the_open() {
        let bricks = run(&[10.0, 8.0, 9.0, 10.0], 1.0);
        assert_eq!(
            bricks,
            vec![(10.0, 9.0), (9.0, 8.0), (9.0, 10.0)],
            "up brick opens at the last down brick's open (9) and closes at 10"
        );
    }

    #[test]
    fn the_high_low_source_reads_the_candles_path() {
        // A rising candle is read open, low, high, close: 10 → 9.5 → 12 → 11.5. Up bricks to 12.
        let source = vec![candle(0, 10.0, 12.0, 9.5, 11.5)];
        let bars = build(&source, 1.0, ConstructionSource::HighLow, false, None).unwrap();
        assert_eq!(
            bars.iter()
                .map(|bar| (bar.open, bar.close))
                .collect::<Vec<_>>(),
            vec![(10.0, 11.0), (11.0, 12.0)]
        );
        // The close source sees only 11.5: one brick.
        let closes_only = build(&source, 1.0, ConstructionSource::Close, false, None).unwrap();
        assert_eq!(
            closes_only.len(),
            0,
            "11.5 is under 10 + 1 from a first price of 11.5"
        );
    }

    #[test]
    fn wicks_reach_the_extremes_since_the_last_brick() {
        let source = vec![
            candle(0, 10.0, 10.0, 10.0, 10.0),
            candle(1, 10.0, 11.6, 9.4, 11.2),
        ];
        let plain = build(&source, 1.0, ConstructionSource::Close, false, None).unwrap();
        let wicked = build(&source, 1.0, ConstructionSource::Close, true, None).unwrap();
        assert_eq!((plain[0].high, plain[0].low), (11.0, 10.0));
        assert_eq!((wicked[0].high, wicked[0].low), (11.6, 9.4));
    }

    #[test]
    fn volume_goes_to_the_brick_the_candles_made() {
        let source = closes(&[10.0, 10.5, 12.5]);
        let bars = build(&source, 1.0, ConstructionSource::Close, false, None).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].volume, 30.0);
        assert_eq!(bars[1].volume, 0.0);
        assert_eq!((bars[0].first_source, bars[0].last_source), (0, 2));
        assert_eq!((bars[1].first_source, bars[1].last_source), (2, 2));
    }

    #[test]
    fn bricks_of_the_forming_candle_are_unconfirmed() {
        let source = closes(&[10.0, 11.0, 12.0]);
        let bars = build(&source, 1.0, ConstructionSource::Close, false, Some(2)).unwrap();
        assert_eq!(bars.len(), 2);
        assert!(bars[0].confirmed);
        assert!(!bars[1].confirmed);
    }

    #[test]
    fn a_prefix_of_the_candles_gives_a_prefix_of_the_bricks() {
        let values = [10.0, 12.5, 11.0, 9.0, 9.4, 12.0];
        let full = run(&values, 1.0);
        let prefix = run(&values[..4], 1.0);
        assert_eq!(&full[..prefix.len()], &prefix[..]);
    }
}
