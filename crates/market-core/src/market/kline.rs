/// One candle. A market that reports no volume has `NaN` for it, so `==`, which goes by the numbers,
/// finds such a candle unequal to itself: whether data changed is asked of [`Kline::is_same_bar`]
/// or [`same_bars`].
#[derive(Clone, Debug, PartialEq)]
pub struct Kline {
    pub open_time: i64,
    pub close_time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl Kline {
    pub fn is_up(&self) -> bool {
        self.close >= self.open
    }

    /// Whether `other` is this bar unchanged: every field, bit for bit. Unlike with `==`, an unknown
    /// (`NaN`) volume is the same as itself. A negative zero is not the same as a zero: a script can
    /// tell them apart, so what was computed from one is not known to hold for the other.
    pub fn is_same_bar(&self, other: &Kline) -> bool {
        self.open_time == other.open_time
            && self.close_time == other.close_time
            && self.open.to_bits() == other.open.to_bits()
            && self.high.to_bits() == other.high.to_bits()
            && self.low.to_bits() == other.low.to_bits()
            && self.close.to_bits() == other.close.to_bits()
            && self.volume.to_bits() == other.volume.to_bits()
    }

    /// Takes in a later candle of the same bar: the range widens, the close moves to its close and
    /// the volumes add up.
    pub fn absorb(&mut self, later: &Kline) {
        self.high = self.high.max(later.high);
        self.low = self.low.min(later.low);
        self.close = later.close;
        let sum = self.volume + later.volume;
        self.volume = if sum.is_finite() || self.volume.is_nan() || later.volume.is_nan() {
            sum
        } else {
            f64::MAX
        };
    }
}

/// Whether two series are the same bars ([`Kline::is_same_bar`]): nothing changed from one to the
/// other. Newest first, where a live series changes.
pub fn same_bars(a: &[Kline], b: &[Kline]) -> bool {
    a.len() == b.len()
        && a.iter()
            .rev()
            .zip(b.iter().rev())
            .all(|(a, b)| a.is_same_bar(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_the_same_until_any_field_of_it_changes_volume_or_not() {
        for volume in [5.0, 0.0, f64::NAN] {
            let bar = Kline {
                open_time: 0,
                close_time: 59_999,
                open: 1.0,
                high: 3.0,
                low: 0.0,
                close: 2.0,
                volume,
            };
            let changes: [fn(&mut Kline); 8] = [
                |bar| bar.open_time += 1,
                |bar| bar.close_time += 1,
                |bar| bar.open += 0.5,
                |bar| bar.high += 0.5,
                |bar| bar.low = -0.0,
                |bar| bar.close += 0.5,
                |bar| bar.volume = 7.0,
                |bar| bar.volume = if bar.volume.is_nan() { 0.0 } else { f64::NAN },
            ];
            let series = vec![bar.clone(); 3];
            assert!(bar.is_same_bar(&bar.clone()));
            assert!(same_bars(&series, &series.clone()));
            assert!(!same_bars(&series, &series[1..]));
            for change in changes {
                for at in 0..series.len() {
                    let mut other = series.clone();
                    change(&mut other[at]);
                    assert!(!bar.is_same_bar(&other[at]), "{bar:?} {:?}", other[at]);
                    assert!(!same_bars(&series, &other));
                }
            }
        }
        assert!(same_bars(&[], &[]));
    }

    #[test]
    fn absorbing_large_volumes_clamps_instead_of_overflowing_and_keeps_nan() {
        let bar = |volume| Kline {
            open_time: 0,
            close_time: 59_999,
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume,
        };
        let mut big = bar(1e308);
        big.absorb(&bar(1e308));
        assert_eq!(big.volume, f64::MAX);
        let mut unknown = bar(f64::NAN);
        unknown.absorb(&bar(1.0));
        assert!(unknown.volume.is_nan());
        let mut known = bar(1.0);
        known.absorb(&bar(f64::NAN));
        assert!(known.volume.is_nan());
    }
}
