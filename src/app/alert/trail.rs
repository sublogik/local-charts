//! The latest prices of the markets with an active alert, which an alert's card draws as a line.
//! Kept in memory while the app is open, and read from quotes it already has.

use std::collections::{HashMap, HashSet, VecDeque};

const EVERY_MS: i64 = 15_000;
/// A quarter of an hour.
const KEPT: usize = 60;

#[derive(Default)]
pub(super) struct PriceTrails {
    last_ms: Option<i64>,
    prices: HashMap<String, VecDeque<f64>>,
}

impl PriceTrails {
    pub(super) fn is_due(&self, now_ms: i64) -> bool {
        self.last_ms
            .is_none_or(|last| !(0..EVERY_MS).contains(&now_ms.saturating_sub(last)))
    }

    /// Adds the price of each watched market and forgets the markets no longer watched.
    pub(super) fn record(
        &mut self,
        now_ms: i64,
        watched: impl Iterator<Item = String>,
        price: impl Fn(&str) -> Option<f64>,
    ) {
        self.last_ms = Some(now_ms);
        let watched: HashSet<String> = watched.collect();
        self.prices.retain(|key, _| watched.contains(key));
        for key in watched {
            let Some(price) = price(&key).filter(|price| price.is_finite()) else {
                continue;
            };
            let trail = self.prices.entry(key).or_default();
            if trail.len() == KEPT {
                trail.pop_front();
            }
            trail.push_back(price);
        }
    }

    /// The prices of `key`, oldest first, ending on the one that fired the alert.
    pub(super) fn of(&self, key: &str, now: f64) -> Vec<f64> {
        self.prices
            .get(key)
            .into_iter()
            .flatten()
            .copied()
            .chain([now])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trail_keeps_the_latest_prices_of_watched_markets_only() {
        let mut trails = PriceTrails::default();
        assert!(trails.is_due(0));
        for turn in 0..70 {
            let watched = ["a".to_owned(), "b".to_owned()].into_iter();
            trails.record(turn * EVERY_MS, watched, |key| {
                (key == "a").then_some(turn as f64)
            });
        }
        assert!(!trails.is_due(69 * EVERY_MS + 1));
        assert!(trails.is_due(70 * EVERY_MS));
        let trail = trails.of("a", 99.5);
        assert_eq!((trail.len(), trail[0], trail[60]), (61, 10.0, 99.5));
        assert_eq!(trails.of("b", 5.0), [5.0], "no quote, no line");
        trails.record(80 * EVERY_MS, std::iter::empty(), |_| Some(1.0));
        assert_eq!(trails.of("a", 1.0), [1.0]);
    }
}
