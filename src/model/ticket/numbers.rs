//! Exact ticket arithmetic. The workspace already exposes rust_decimal through
//! the broker crate. A floating point value is used only at a chart boundary.
pub use degenview_brokers::Decimal as Number;

use super::{Contract, Number as D, Time};

pub fn fresh(at: Time, now: Time, age: Time) -> bool {
    at > 0 && at <= now && now - at <= age
}

/// Accept a decimal comma or point, never exponents, truncated precision or grouping.
pub fn positive(raw: &str) -> Option<Number> {
    let raw = raw.trim();
    if raw.len() > 32
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
    {
        return None;
    }
    let canonical;
    let raw = if raw.contains(',') {
        canonical = raw.replace(',', ".");
        &canonical
    } else {
        raw
    };
    let n = D::from_str_exact(raw).ok()?;
    valid_price(n).then_some(n)
}

pub fn valid_price(n: Number) -> bool {
    n > D::ZERO && n <= D::from(1_000_000_000_000u64) && n.normalize().scale() <= 10
}

pub fn whole(n: Number) -> Option<u32> {
    if n.fract() != D::ZERO || n <= D::ZERO || n > D::from(i32::MAX) {
        return None;
    }
    u32::try_from(n.normalize().mantissa()).ok()
}

impl Contract {
    pub fn value(&self, price: Number, units: u32) -> Option<Number> {
        if !valid_price(self.multiplier) || self.magnifier == 0 {
            return None;
        }
        price
            .checked_mul(self.multiplier)?
            .checked_mul(units.into())?
            .checked_div(self.magnifier.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub low: Number,
    pub tick: Number,
}

pub fn valid_bands(bands: &[Band]) -> bool {
    bands.first().is_some_and(|b| b.low.is_zero())
        && bands.iter().all(|b| {
            (b.low.is_zero() || valid_price(b.low))
                && valid_price(b.tick)
                && (b.low % b.tick).is_zero()
        })
        && bands.windows(2).all(|pair| pair[0].low < pair[1].low)
}

fn neighbors(bands: &[Band], price: Number) -> Option<(Number, Number)> {
    if !valid_price(price) || !valid_bands(bands) {
        return None;
    }
    let i = bands.partition_point(|b| b.low <= price).checked_sub(1)?;
    let band = bands[i];
    let lower = price - (price - band.low) % band.tick;
    let upper = bands
        .get(i + 1)
        .map_or(lower + band.tick, |next| (lower + band.tick).min(next.low));
    Some((lower, upper))
}

pub fn on_tick(bands: &[Band], price: Number) -> bool {
    neighbors(bands, price).is_some_and(|(lower, _)| lower == price)
}

pub fn snap(bands: &[Band], price: Number) -> Option<Number> {
    let (lower, upper) = neighbors(bands, price)?;
    let next = if lower.is_zero() || price - lower >= upper - price {
        upper
    } else {
        lower
    };
    valid_price(next).then_some(next)
}

pub fn step(bands: &[Band], price: Number, up: bool) -> Option<Number> {
    let (lower, upper) = neighbors(bands, price)?;
    let next = if up {
        upper
    } else if lower < price {
        lower
    } else {
        let band = bands.iter().rev().find(|b| b.low < price)?;
        let remainder = (price - band.low) % band.tick;
        price
            - if remainder.is_zero() {
                band.tick
            } else {
                remainder
            }
    };
    valid_price(next).then_some(next)
}
