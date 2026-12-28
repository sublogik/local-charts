//! Daily studies for the screener. Compute only requested series and keep
//! just their last value. No incomplete period or missing denominator becomes zero.
use super::{Metric, Metrics};
use crate::Kline;
use crate::calendar::{civil_from_days, days_from_civil};
use crate::market::session::bar_day;
use Metric::*;
mod candles;
pub use candles::{PATTERNS, candle_example};
fn tail<T>(v: &[T], n: usize) -> Option<&[T]> {
    v.get(v.len().checked_sub(n)?..)
}
fn ratio(a: f64, b: f64) -> Option<f64> {
    (b != 0.).then(|| a / b)
}
fn pct(v: f64, baseline: f64) -> Option<f64> {
    ratio((v - baseline) * 100., baseline)
}
fn mean(s: &[f64]) -> f64 {
    s.iter().sum::<f64>() / s.len() as f64
}
fn weighted(s: &[f64]) -> f64 {
    let n = s.len() as f64;
    s.iter()
        .enumerate()
        .map(|(i, v)| (i + 1) as f64 * v)
        .sum::<f64>()
        * 2.
        / (n * (n + 1.))
}
fn sigma(s: &[f64]) -> f64 {
    let m = mean(s);
    (s.iter().map(|v| (v - m).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
}
fn limits(s: &[Kline]) -> (f64, f64) {
    s.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
            (lo.min(b.low), hi.max(b.high))
        })
}
fn smooth(s: &[f64], n: usize, wilder: bool) -> Option<Vec<f64>> {
    if n == 0 || s.len() < n {
        return None;
    }
    let a = if wilder {
        1. / n as f64
    } else {
        2. / (n + 1) as f64
    };
    let mut value = mean(&s[..n]);
    let mut out = Vec::with_capacity(s.len() + 1 - n);
    out.push(value);
    for &v in &s[n..] {
        value += a * (v - value);
        out.push(value);
    }
    Some(out)
}
fn averaged(id: Metric, bars: &[Kline], n: usize) -> Option<f64> {
    let part = tail(bars, n)?;
    let values = bars.iter().map(|b| b.close).collect::<Vec<_>>();
    let end = tail(&values, n)?;
    let ema = || smooth(&values, n, false);
    Some(match id {
        Sma | VsSma | CrossSma => mean(end),
        Ema | VsEma | CrossEma => *ema()?.last()?,
        Wma | VsWma => weighted(end),
        Rma | VsRma => *smooth(&values, n, true)?.last()?,
        Vwma | VsVwma => ratio(
            part.iter().map(|b| b.close * b.volume).sum(),
            part.iter().map(|b| b.volume).sum(),
        )?,
        Hma | VsHma => {
            let root = (n as f64).sqrt().round() as usize;
            let horizon = tail(&values, n + root - 1)?;
            let h = horizon
                .windows(n)
                .map(|w| 2. * weighted(&w[n - (n / 2).max(1)..]) - weighted(w))
                .collect::<Vec<_>>();
            weighted(&h)
        }
        Dema | VsDema | Tema | VsTema => {
            let first = ema()?;
            let second = smooth(&first, n, false)?;
            if matches!(id, Dema | VsDema) {
                2. * first.last()? - second.last()?
            } else {
                3. * (first.last()? - second.last()?) + smooth(&second, n, false)?.last()?
            }
        }
        _ => return None,
    })
}
fn tr(bars: &[Kline]) -> Vec<f64> {
    bars.windows(2)
        .map(|p| p[1].high.max(p[0].close) - p[1].low.min(p[0].close))
        .collect()
}
fn direction(id: Metric, bars: &[Kline], n: usize) -> Option<f64> {
    let ranges = smooth(&tr(bars), n, true)?;
    let mut pos = vec![];
    let mut neg = vec![];
    for b in bars.windows(2) {
        let up = b[1].high - b[0].high;
        let down = b[0].low - b[1].low;
        pos.push(if up > down && up > 0. { up } else { 0. });
        neg.push(if down > up && down > 0. { down } else { 0. });
    }
    let p = smooth(&pos, n, true)?;
    let m = smooth(&neg, n, true)?;
    if id != Adx {
        return ratio(
            100. * if id == DiPlus { p.last()? } else { m.last()? },
            *ranges.last()?,
        );
    }
    let dx = p
        .iter()
        .zip(m)
        .map(|(u, d)| ratio(100. * (u - d).abs(), u + d).unwrap_or(0.))
        .collect::<Vec<_>>();
    smooth(&dx, n, true)?.last().copied()
}
fn oscillator(bars: &[Kline], n: usize) -> Option<f64> {
    let (lo, hi) = limits(tail(bars, n)?);
    ratio(100. * (bars.last()?.close - lo), hi - lo)
}
fn price(b: &Kline) -> f64 {
    (b.high + b.low + b.close) / 3.
}
pub(super) fn value(id: Metric, n: usize, bars: &[Kline], m: &Metrics) -> Option<f64> {
    if id.days() && n == 0 {
        return None;
    }
    let (bar, prior) = bars.split_last()?;
    let c = bar.close;
    let last = || prior.last().map(|v| v.close);
    let closes = || bars.iter().map(|b| b.close).collect::<Vec<_>>();
    let range = || Some(limits(tail(bars, n)?));
    let v = match id {
        Open => bar.open,
        High => bar.high,
        Low => bar.low,
        Previous => last()?,
        TrueRange => bar.high.max(last()?) - bar.low.min(last()?),
        ChangeUsd => c - last()?,
        VolumeChange => pct(bar.volume, prior.last()?.volume)?,
        HighN => range()?.1,
        LowN => range()?.0,
        FromLow => pct(c, range()?.0)?,
        Ytd => {
            let first = days_from_civil(civil_from_days(m.day).0, 1, 1);
            let prev = prior.iter().rev().find(|b| bar_day(b.open_time) < first)?;
            if first - bar_day(prev.open_time) > 7 {
                return None;
            }
            pct(c, prev.close)?
        }
        DistanceHigh52 | DistanceLow52 => {
            let cutoff = m.day - 364;
            if bar_day(bars.first()?.open_time) > cutoff {
                return None;
            }
            let (lo, hi) =
                limits(&bars[bars.partition_point(|b| bar_day(b.open_time) <= cutoff)..]);
            if id == DistanceHigh52 {
                -pct(c, hi)?
            } else {
                pct(c, lo)?
            }
        }
        Roc => pct(c, tail(prior, n)?.first()?.close)?,
        Momentum => c - tail(prior, n)?.first()?.close,
        AtrPercent => 100. * smooth(&tr(bars), n, true)?.last()? / c,
        Sma | Ema | Wma | Rma | Vwma | Hma | Dema | Tema => averaged(id, bars, n)?,
        VsSma | VsEma | VsWma | VsRma | VsVwma | VsHma | VsDema | VsTema => {
            pct(c, averaged(id, bars, n)?)?
        }
        CrossSma | CrossEma => {
            let was = last()? - averaged(id, prior, n)?;
            let now = c - averaged(id, bars, n)?;
            if was <= 0. && now > 0. {
                1.
            } else if was >= 0. && now < 0. {
                -1.
            } else {
                0.
            }
        }
        Macd | MacdSignal | MacdHist => {
            let v = closes();
            let fast = smooth(&v, 12, false)?;
            let slow = smooth(&v, 26, false)?;
            let line = fast[14..]
                .iter()
                .zip(slow)
                .map(|(a, b)| a - b)
                .collect::<Vec<_>>();
            let latest = *line.last()?;
            if id == Macd {
                latest
            } else {
                let sig = *smooth(&line, 9, false)?.last()?;
                if id == MacdSignal { sig } else { latest - sig }
            }
        }
        BbTop | BbBottom | BbPercent | BbWidth | StandardDeviation => {
            let values = closes();
            let t = tail(&values, n)?;
            let center = mean(t);
            let s = sigma(t);
            match id {
                BbTop => center + 2. * s,
                BbBottom => center - 2. * s,
                BbPercent => ratio(c - center + 2. * s, 4. * s)?,
                BbWidth => ratio(400. * s, center)?,
                _ => s,
            }
        }
        KcTop | KcBottom => {
            let center = averaged(Ema, bars, n)?;
            let width = 2. * smooth(&tr(bars), n, true)?.last()?;
            if id == KcTop {
                center + width
            } else {
                center - width
            }
        }
        Donchian | StochK => oscillator(bars, n)?,
        StochD => {
            let k = tail(bars, n + 2)?
                .windows(n)
                .map(|s| oscillator(s, n))
                .collect::<Option<Vec<_>>>()?;
            mean(&k)
        }
        StochRsi => {
            let delta = bars
                .windows(2)
                .map(|w| w[1].close - w[0].close)
                .collect::<Vec<_>>();
            let up = smooth(
                &delta.iter().map(|d| d.max(0.)).collect::<Vec<_>>(),
                n,
                true,
            )?;
            let down = smooth(
                &delta.iter().map(|d| (-d).max(0.)).collect::<Vec<_>>(),
                n,
                true,
            )?;
            let rsi = tail(&up, n)?
                .iter()
                .zip(tail(&down, n)?)
                .map(|(a, b)| ratio(*a, a + b))
                .collect::<Option<Vec<_>>>()?;
            let lo = rsi.iter().copied().reduce(f64::min)?;
            let hi = rsi.iter().copied().reduce(f64::max)?;
            ratio(100. * (rsi.last()? - lo), hi - lo)?
        }
        Volatility => {
            let changes = tail(bars, n + 1)?
                .windows(2)
                .map(|w| (w[1].close / w[0].close).ln())
                .collect::<Vec<_>>();
            sigma(&changes) * 252.0_f64.sqrt() * 100.
        }
        Cci => {
            let s = tail(bars, n)?.iter().map(price).collect::<Vec<_>>();
            let avg = mean(&s);
            let dev = s.iter().map(|v| (v - avg).abs()).sum::<f64>() / n as f64;
            ratio(price(bar) - avg, 0.015 * dev)?
        }
        Mfi => {
            let (mut pos, mut neg) = (0., 0.);
            for b in tail(bars, n + 1)?.windows(2) {
                let tp = price(&b[1]);
                let flow = tp * b[1].volume;
                if tp > price(&b[0]) {
                    pos += flow;
                } else if tp < price(&b[0]) {
                    neg += flow;
                }
            }
            ratio(100. * pos, pos + neg)?
        }
        Cmf => {
            let s = tail(bars, n)?;
            let flow = s
                .iter()
                .map(|b| {
                    ratio(2. * b.close - b.low - b.high, b.high - b.low).unwrap_or(0.) * b.volume
                })
                .sum();
            ratio(flow, s.iter().map(|b| b.volume).sum())?
        }
        Williams => oscillator(bars, n)? - 100.,
        AroonUp | AroonDown => {
            let w = tail(bars, n + 1)?;
            let peak = if id == AroonUp {
                w.iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.high.total_cmp(&b.high))
            } else {
                w.iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| b.low.total_cmp(&a.low))
            }?;
            100. * peak.0 as f64 / n as f64
        }
        Ao => {
            let w = tail(bars, 34)?
                .iter()
                .map(|b| (b.high + b.low) / 2.)
                .collect::<Vec<_>>();
            mean(tail(&w, 5)?) - mean(&w)
        }
        Uo => {
            let buying = |days: usize| {
                let subset = tail(bars, days + 1)?;
                ratio(
                    subset
                        .windows(2)
                        .map(|b| b[1].close - b[1].low.min(b[0].close))
                        .sum(),
                    tr(subset).iter().sum(),
                )
            };
            (4. * buying(7)? + 2. * buying(14)? + buying(28)?) * 100. / 7.
        }
        Adx | DiPlus | DiMinus => direction(id, bars, n)?,
        Bop => ratio(bar.close - bar.open, bar.high - bar.low)?,
        Candle => {
            if candles::matches(n, bars)? {
                1.
            } else {
                0.
            }
        }
        BullRun | BearRun => {
            last()?;
            bars.windows(2)
                .rev()
                .take_while(|w| {
                    if id == BullRun {
                        w[1].close > w[0].close
                    } else {
                        w[1].close < w[0].close
                    }
                })
                .count() as f64
        }
        _ => return None,
    };
    v.is_finite().then_some(v)
}
