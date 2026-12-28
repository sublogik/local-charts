//! Explicit daily candle definitions. Directional reversal shapes require a
//! preceding three-session move. A missing context returns no measurement.
use crate::Kline;
pub const PATTERNS: &[&str] = &[
    "Doji",
    "Dragonfly doji",
    "Gravestone doji",
    "Long-legged doji",
    "Spinning top",
    "Hammer",
    "Hanging man",
    "Inverted hammer",
    "Shooting star",
    "Bullish engulfing",
    "Bearish engulfing",
    "Bullish harami",
    "Bearish harami",
    "Inside bar",
    "Outside bar",
    "Bullish marubozu",
    "Bearish marubozu",
    "Morning star",
    "Evening star",
    "Three white soldiers",
    "Three black crows",
    "Piercing line",
    "Dark cloud cover",
    "Tweezer top",
    "Tweezer bottom",
    "Gap up",
    "Gap down",
    "Bullish harami cross",
    "Bearish harami cross",
    "Morning doji star",
    "Evening doji star",
    "Bullish kicker",
    "Bearish kicker",
];

/// Minimum matching shapes for the scanner's pattern picker, oldest first.
/// Each `[OPEN, HIGH, LOW, CLOSE]` is in drawing units. No timestamps, volume
/// or tradable prices exist here, so an example cannot become market data.
pub fn candle_example(index: usize) -> Option<&'static [[u8; 4]]> {
    const EXAMPLES: [&[[u8; 4]]; PATTERNS.len()] = [
        &[[13, 16, 4, 13]], // Doji
        &[[15, 16, 4, 15]], // Dragonfly doji
        &[[5, 16, 4, 5]],   // Gravestone doji
        &[[10, 20, 1, 10]], // Long-legged doji
        &[[9, 16, 4, 11]],  // Spinning top
        &[
            [19, 20, 15, 16],
            [16, 17, 12, 13],
            [13, 14, 9, 10],
            [10, 11, 7, 8],
            [7, 10, 1, 10],
        ], // Hammer
        &[
            [3, 7, 2, 6],
            [6, 10, 5, 9],
            [9, 13, 8, 12],
            [12, 17, 11, 16],
            [17, 18, 8, 15],
        ], // Hanging man
        &[
            [19, 20, 15, 16],
            [16, 17, 12, 13],
            [13, 14, 9, 10],
            [10, 11, 7, 8],
            [6, 15, 5, 8],
        ], // Inverted hammer
        &[
            [3, 7, 2, 6],
            [6, 10, 5, 9],
            [9, 13, 8, 12],
            [12, 17, 11, 16],
            [15, 21, 11, 12],
        ], // Shooting star
        &[[13, 15, 6, 8], [5, 19, 4, 17]], // Bullish engulfing
        &[[9, 16, 7, 14], [17, 18, 3, 5]], // Bearish engulfing
        &[[17, 19, 2, 4], [8, 14, 6, 12]], // Bullish harami
        &[[5, 20, 3, 18], [14, 16, 8, 10]], // Bearish harami
        &[[3, 19, 2, 16], [13, 15, 6, 8]], // Inside bar
        &[[6, 14, 4, 12], [17, 19, 2, 4]], // Outside bar
        &[[3, 20, 2, 19]],  // Bullish marubozu
        &[[19, 20, 2, 3]],  // Bearish marubozu
        &[[18, 20, 6, 8], [3, 7, 1, 5], [6, 18, 5, 16]], // Morning star
        &[[4, 16, 2, 14], [19, 21, 15, 17], [16, 17, 4, 6]], // Evening star
        &[[3, 9, 2, 8], [6, 13, 5, 12], [11, 18, 10, 17]], // Three white soldiers
        &[[19, 20, 13, 14], [16, 17, 9, 10], [11, 12, 4, 5]], // Three black crows
        &[[16, 17, 6, 7], [4, 16, 3, 13]], // Piercing line
        &[[6, 16, 5, 15], [18, 19, 6, 9]], // Dark cloud cover
        &[[5, 18, 3, 15], [14, 18, 5, 7]], // Tweezer top
        &[[17, 19, 4, 7], [8, 17, 4, 15]], // Tweezer bottom
        &[[8, 10, 2, 3], [12, 20, 11, 17]], // Gap up
        &[[14, 20, 12, 19], [10, 11, 2, 5]], // Gap down
        &[[17, 19, 2, 4], [10, 14, 6, 10]], // Bullish harami cross
        &[[5, 20, 3, 18], [12, 16, 8, 12]], // Bearish harami cross
        &[[18, 20, 6, 8], [4, 7, 1, 4], [6, 18, 5, 16]], // Morning doji star
        &[[4, 16, 2, 14], [18, 21, 15, 18], [16, 17, 4, 6]], // Evening doji star
        &[[10, 11, 2, 3], [13, 21, 12, 20]], // Bullish kicker
        &[[12, 20, 11, 19], [9, 10, 1, 2]], // Bearish kicker
    ];
    EXAMPLES.get(index).copied()
}

#[derive(Clone, Copy)]
struct Shape {
    h: f64,
    l: f64,
    o: f64,
    c: f64,
    body: f64,
    len: f64,
    top: f64,
    bottom: f64,
}
impl Shape {
    fn of(b: &Kline) -> Self {
        Self {
            h: b.high,
            l: b.low,
            o: b.open,
            c: b.close,
            body: (b.close - b.open).abs(),
            len: b.high - b.low,
            top: b.high - b.open.max(b.close),
            bottom: b.open.min(b.close) - b.low,
        }
    }
    fn bull(self) -> bool {
        self.c > self.o
    }
    fn bear(self) -> bool {
        self.c < self.o
    }
    fn doji(self) -> bool {
        self.len > 0. && self.body <= self.len * 0.10
    }
    fn small(self) -> bool {
        self.len > 0. && self.body <= self.len * 0.35
    }
    fn long(self) -> bool {
        self.len > 0. && self.body >= self.len * 0.60
    }
    fn contains(self, b: Self) -> bool {
        self.o.max(self.c) >= b.o.max(b.c)
            && self.o.min(self.c) <= b.o.min(b.c)
            && self.body > b.body
    }
    fn midpoint(self) -> f64 {
        (self.c + self.o) / 2.
    }
}
pub(super) fn matches(id: usize, bars: &[Kline]) -> Option<bool> {
    let from_end = |n: usize| bars.get(bars.len().checked_sub(n)?).map(Shape::of);
    let a = from_end(1)?;
    let short = a.len * 0.10;
    if matches!(id, 13 | 25 | 26) {
        let b = from_end(2)?;
        return Some(match id {
            13 => a.h < b.h && a.l > b.l,
            25 => a.l > b.h,
            26 => a.h < b.l,
            _ => unreachable!(),
        });
    }
    if a.len == 0. {
        return None;
    }
    if id <= 8 || matches!(id, 15 | 16) {
        return Some(match id {
            0 => a.doji(),
            1 => a.doji() && a.top <= short && a.bottom >= a.len * 0.75,
            2 => a.doji() && a.bottom <= short && a.top >= a.len * 0.75,
            3 => a.doji() && a.top >= a.len * 0.35 && a.bottom >= a.len * 0.35,
            4 => a.small() && !a.doji() && a.top > a.body && a.bottom > a.body,
            5..=8 => {
                let down = from_end(2)?.c < from_end(5)?.c;
                let up = from_end(2)?.c > from_end(5)?.c;
                let trend = if matches!(id, 5 | 7) { down } else { up };
                let shape = if matches!(id, 5 | 6) {
                    a.bottom >= 2. * a.body && a.top <= short
                } else {
                    a.top >= 2. * a.body && a.bottom <= short
                };
                trend && !a.doji() && shape
            }
            _ => a.top <= short && a.bottom <= short && if id == 15 { a.bull() } else { a.bear() },
        });
    }
    let b = from_end(2)?;
    let bull = b.bear() && a.bull();
    let bear = b.bull() && a.bear();
    Some(match id {
        9 => bull && a.contains(b),
        10 => bear && a.contains(b),
        11 => bull && b.long() && b.contains(a),
        12 => bear && b.long() && b.contains(a),
        14 => a.h > b.h && a.l < b.l,
        17 | 18 | 29 | 30 => {
            let c = from_end(3)?;
            let up = matches!(id, 17 | 29);
            let reversal = if up {
                c.bear() && a.bull() && b.o.max(b.c) < c.c && a.c > c.midpoint()
            } else {
                c.bull() && a.bear() && b.o.min(b.c) > c.c && a.c < c.midpoint()
            };
            c.long() && b.small() && a.long() && reversal && (id < 29 || b.doji())
        }
        19 | 20 => {
            let c = from_end(3)?;
            let up = id == 19;
            let step = |early: Shape, late: Shape| {
                let opened_inside =
                    late.o >= early.o.min(early.c) && late.o <= early.o.max(early.c);
                opened_inside
                    && if up {
                        early.bull() && late.bull() && late.c > early.c
                    } else {
                        early.bear() && late.bear() && late.c < early.c
                    }
            };
            c.long() && b.long() && a.long() && step(c, b) && step(b, a)
        }
        21 => bull && b.long() && a.o < b.l && a.c > b.midpoint() && a.c < b.o,
        22 => bear && b.long() && a.o > b.h && a.c < b.midpoint() && a.c > b.o,
        23 => bear && (a.h - b.h).abs() <= 0.001 * b.h,
        24 => bull && (a.l - b.l).abs() <= 0.001 * b.l,
        27 => b.bear() && b.long() && b.contains(a) && a.doji(),
        28 => b.bull() && b.long() && b.contains(a) && a.doji(),
        31 => bull && b.long() && a.long() && a.o > b.o,
        32 => bear && b.long() && a.long() && a.o < b.o,
        _ => return None,
    })
}
