//! Immutable bars handed to a chart and its readers. On a tick only the
//! newest candle changes. Older workers keep seeing exactly what they were
//! given, even if the next tick arrives before they start.
use std::borrow::Cow;
use std::sync::Arc;

use crate::outputs::rebase::BarMap;
use local_charts_market_core::Kline;

#[derive(Debug, Default)]
pub struct BarSnapshot {
    base: Arc<Vec<Kline>>,
    replacement: Option<Kline>,
}

pub use local_charts_market_core::same_bars;

impl BarSnapshot {
    pub fn new(base: Arc<Vec<Kline>>) -> Self {
        Self {
            base,
            replacement: None,
        }
    }

    /// Reuse the immutable history even when the last candle has changed.
    /// A new open time or a correction anywhere earlier starts a new base.
    pub fn updated(self: &Arc<Self>, bars: &[Kline]) -> Arc<Self> {
        if let Some(next) = self.with_tail(bars) {
            return next;
        }
        Arc::new(Self::new(Arc::new(bars.to_vec())))
    }

    pub fn with_tail(self: &Arc<Self>, bars: &[Kline]) -> Option<Arc<Self>> {
        let (last, prefix) = bars.split_last()?;
        let old = self.last()?;
        if old.open_time != last.open_time || !same_bars(self.before_last(), prefix) {
            return None;
        }
        if old.is_same_bar(last) {
            return Some(Arc::clone(self));
        }
        Some(Arc::new(Self {
            base: Arc::clone(&self.base),
            replacement: Some(last.clone()),
        }))
    }

    pub fn matches(&self, bars: &[Kline]) -> bool {
        match (self.last(), bars.split_last()) {
            (Some(a), Some((b, prefix))) => {
                a.is_same_bar(b) && same_bars(self.before_last(), prefix)
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// Whether the contiguous input and this snapshot use the same allocation.
    pub fn shares_buffer(&self, input: &Arc<Vec<Kline>>) -> bool {
        Arc::ptr_eq(&self.base, input)
    }

    pub fn len(&self) -> usize {
        self.base.len()
    }
    pub fn is_empty(&self) -> bool {
        self.base.is_empty()
    }
    pub fn last(&self) -> Option<&Kline> {
        self.replacement.as_ref().or_else(|| self.base.last())
    }
    pub fn get(&self, index: usize) -> Option<&Kline> {
        if Some(index) == self.len().checked_sub(1) {
            self.last()
        } else {
            self.base.get(index)
        }
    }
    pub fn before_last(&self) -> &[Kline] {
        &self.base[..self.len().saturating_sub(1)]
    }

    /// Only open times are compared. A replacement has the same open time.
    pub fn map_to(&self, chart: &[Kline]) -> Option<BarMap> {
        BarMap::new(&self.base, chart)
    }

    pub(super) fn from_index(
        &self,
        index: usize,
    ) -> impl DoubleEndedIterator<Item = &Kline> + Clone {
        self.before_last()[index..].iter().chain(self.last())
    }

    /// Only a full replay ending on an already closed replacement needs a
    /// contiguous copy. A live replay runs its last tick separately.
    pub(super) fn history(&self, live: bool) -> Cow<'_, [Kline]> {
        if live {
            Cow::Borrowed(self.before_last())
        } else if self.replacement.is_some() {
            Cow::Owned(self.from_index(0).cloned().collect())
        } else {
            Cow::Borrowed(&self.base)
        }
    }

    #[cfg(all(feature = "test-support", feature = "alloc-count"))]
    pub fn buffer_bytes(&self) -> usize {
        self.base.capacity() * size_of::<Kline>()
    }
}

impl PartialEq for BarSnapshot {
    fn eq(&self, other: &Self) -> bool {
        match (self.last(), other.last()) {
            (Some(a), Some(b)) => {
                a.is_same_bar(b) && same_bars(self.before_last(), other.before_last())
            }
            (None, None) => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_keep_the_base_and_corrections_replace_it() {
        let mut data = crate::fixtures::bars(40, 60_000);
        data[3].low = 0.;
        let initial = Arc::new(BarSnapshot::new(Arc::new(data.clone())));
        assert!(Arc::ptr_eq(&initial, &initial.updated(&data)));
        data[39].close += 0.25;
        let tick = initial.updated(&data);
        assert!(Arc::ptr_eq(&initial.base, &tick.base));
        assert_ne!(initial.last(), tick.last());
        assert_eq!(tick.history(false).as_ref(), &data);
        assert_eq!(tick.history(true).as_ref(), &data[..39]);
        assert_eq!(tick.from_index(35).cloned().collect::<Vec<_>>(), data[35..]);
        assert!(tick.matches(&data));
        assert!(!initial.matches(&data));
        assert!(Arc::ptr_eq(&tick, &tick.updated(&data)));
        data[3].low = -0.;
        let corrected = tick.updated(&data);
        assert!(!Arc::ptr_eq(&tick.base, &corrected.base));
        assert_ne!(tick, corrected, "a script can observe the sign of zero");
        let mut no_volume = data.clone();
        no_volume[0].volume = f64::NAN;
        no_volume[39].volume = f64::NAN;
        let no_volume = corrected.updated(&no_volume);
        assert_eq!(no_volume.as_ref(), no_volume.as_ref());
        assert_eq!(corrected.get(3).unwrap().low.to_bits(), (-0.0f64).to_bits());
        data[39].open_time += 1;
        assert!(!Arc::ptr_eq(
            &corrected.base,
            &corrected.updated(&data).base
        ));
        assert!(tick.updated(&[]).is_empty());
    }
}
