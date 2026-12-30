//! The same class and date can trade on multiple exchanges. Keep this
//! immutable index in the snapshot, even when only one expiry is loaded.

use super::*;
use std::cmp::Ordering;

#[derive(Clone, Debug, Default)]
pub struct Catalog(Arc<[Expiry]>);

impl std::ops::Deref for Catalog {
    type Target = [Expiry];

    fn deref(&self) -> &[Expiry] {
        &self.0
    }
}

fn series_order(a: &Series, b: &Series) -> Ordering {
    a.underlying
        .cmp(&b.underlying)
        .then_with(|| (a.exchange.as_ref() != "SMART").cmp(&(b.exchange.as_ref() != "SMART")))
        .then_with(|| a.exchange.cmp(&b.exchange))
        .then_with(|| a.class.cmp(&b.class))
        .then_with(|| a.multiplier.total_cmp(&b.multiplier))
}

fn order(a: &Expiry, b: &Expiry) -> Ordering {
    series_order(&a.series, &b.series).then_with(|| a.day.cmp(&b.day))
}

impl From<Vec<Expiry>> for Catalog {
    fn from(mut dates: Vec<Expiry>) -> Self {
        dates.retain(|e| {
            (0..=2_932_896).contains(&e.day)
                && e.series.multiplier.is_finite()
                && e.series.multiplier > 0.
        });
        dates.sort_unstable_by(order);
        dates.dedup();
        Self(dates.into())
    }
}

impl Snapshot {
    pub fn available(&self) -> impl Iterator<Item = &Expiry> {
        self.expiries
            .iter()
            .filter(|e| e.day >= self.today && e.series.underlying == self.underlying)
    }

    pub fn has_expiry(&self, e: &Expiry) -> bool {
        e.day >= self.today
            && e.series.underlying == self.underlying
            && self.expiries.binary_search_by(|d| order(d, e)).is_ok()
    }

    /// Just this listing's dates, starting at the trading day. Table
    /// checks, calendars, pickers and expiry chips all use the same order.
    pub fn dates(&self, series: &Series) -> &[Expiry] {
        if series.underlying != self.underlying {
            return &[];
        }
        let start = self
            .expiries
            .partition_point(|e| match series_order(&e.series, series) {
                Ordering::Less => true,
                Ordering::Greater => false,
                Ordering::Equal => e.day < self.today,
            });
        let later = &self.expiries[start..];
        let count = later.partition_point(|e| e.series.as_ref() == series);
        &later[..count]
    }
}
