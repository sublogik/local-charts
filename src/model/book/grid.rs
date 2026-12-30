use super::{Price, Side, valid_price};
use std::sync::Arc;

/// A price band from the market rule of the selected routing exchange.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Band {
    pub low: Price,
    pub tick: Price,
}

/// Count ticks across band changes, so scrolling and dragging count legal prices
/// even when the contract has a different increment above a threshold.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grid(Arc<[Band]>);

impl Grid {
    pub fn new(bands: &[Band]) -> Option<Self> {
        if bands.first()?.low != Price::ZERO
            || bands.len() > 128
            || bands.iter().any(|b| !valid_price(b.tick))
            || bands
                .windows(2)
                .any(|w| !valid_price(w[1].low) || w[1].low <= w[0].low)
        {
            return None;
        }
        Some(Self(bands.into()))
    }

    pub fn tick(&self, price: Price) -> Price {
        self.0[self.0.partition_point(|b| b.low <= price).saturating_sub(1)].tick
    }

    fn index(&self, price: Price) -> i128 {
        let mut n = 0;
        for (i, band) in self.0.iter().enumerate() {
            if let Some(next) = self.0.get(i + 1).filter(|next| next.low <= price) {
                n += steps(band, next);
            } else {
                return n + (price - band.low).units().div_euclid(band.tick.units());
            }
        }
        n
    }

    fn at(&self, mut n: i128) -> Option<Price> {
        if n < 1 {
            return None;
        }
        for (i, band) in self.0.iter().enumerate() {
            if let Some(next) = self.0.get(i + 1) {
                let count = steps(band, next);
                if n >= count {
                    n -= count;
                    continue;
                }
            }
            let p = band.low + Price::from_units(n.checked_mul(band.tick.units())?);
            return valid_price(p).then_some(p);
        }
        None
    }

    pub fn contains(&self, price: Price) -> bool {
        valid_price(price) && self.at(self.index(price)) == Some(price)
    }

    pub fn first(&self) -> Price {
        // A higher band can begin even before the first whole increment.
        self.at(1).expect("positive first tick")
    }

    pub fn shift(&self, from: Price, rows: i32, group: u32) -> Option<Price> {
        if group == 0 || !valid_price(from) {
            return None;
        }
        let g = i128::from(group);
        let index = self.index(from);
        if index == 0 {
            return self.shift(self.first(), rows.checked_sub(1)?, group);
        }
        let row = index / g + i128::from(rows);
        // Grouping leaves a short first bucket. Zero is never a valid order
        // price, but the first positive tick and its size must remain visible.
        self.at(if row == 0 && g > 1 { 1 } else { row * g })
    }

    pub fn bucket(&self, price: Price, side: Side, group: u32) -> Option<Price> {
        let down = self.shift(price, 0, group);
        if side == Side::Ask && down != Some(price) {
            self.shift(price, 1, group)
        } else {
            down
        }
    }
}

fn steps(b: &Band, next: &Band) -> i128 {
    ((next.low - b.low).units() - 1) / b.tick.units() + 1
}
