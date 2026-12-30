//! A chart, a worker result and the running script can all hold the same plot.
//! Rewind changes the length. Appending to a published page copies just that
//! page and the small directory, leaving every earlier snapshot unchanged.
use std::fmt;
use std::sync::Arc;

const PAGE: usize = 256;

#[derive(Clone)]
struct Page<T> {
    data: [T; PAGE],
    valid: [u64; PAGE / 64],
}

/// An initial run of one value needs no allocation (in particular, a fixed
/// colour). After the first change, store samples in pages with one validity
/// bit each. There is no reserved colour or floating-point bit pattern.
#[derive(Clone, Default)]
pub struct Column<T> {
    first: Option<T>,
    prefix: usize,
    len: usize,
    offset: i64,
    pages: Option<Arc<Vec<Arc<Page<T>>>>>,
}

impl<T: Copy> Column<T> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// A missing sample or an index outside the column gives no value.
    pub fn at(&self, index: usize) -> Option<T> {
        if index >= self.len {
            return None;
        }
        let index = usize::try_from((index as i64).checked_sub(self.offset)?).ok()?;
        if index < self.prefix {
            return self.first;
        }
        if index >= self.len {
            return None;
        }
        let i = index - self.prefix;
        let page = &self.pages.as_ref()?[i / PAGE];
        let slot = i % PAGE;
        (page.valid[slot / 64] & (1 << (slot % 64)) != 0).then(|| page.data[slot])
    }

    /// Offset is a read-time view. Only samples beyond the chart need their own slots.
    pub(super) fn shift(&mut self, offset: i64) -> Vec<Option<T>> {
        if offset == 0 || self.is_empty() {
            return Vec::new();
        }
        let count = offset.clamp(0, super::MAXIMUM_AHEAD) as usize;
        let ahead = (0..count)
            .map(|i| {
                let source = (self.len + i) as i64 - offset;
                self.at(usize::try_from(source).ok()?)
            })
            .collect();
        self.offset = offset;
        ahead
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Option<T>> + ExactSizeIterator + '_ {
        (0..self.len).map(|i| self.at(i))
    }

    pub fn to_vec(&self) -> Vec<Option<T>> {
        self.iter().collect()
    }

    #[cfg(test)]
    pub(crate) fn first_page_ptr(&self) -> Option<*const T> {
        self.pages.as_ref()?.first().map(|page| page.data.as_ptr())
    }

    #[cfg(all(feature = "test-support", feature = "alloc-count"))]
    pub(crate) fn private_bytes(&self) -> usize {
        if self
            .pages
            .as_ref()
            .is_some_and(|pages| Arc::strong_count(pages) > 1)
        {
            0
        } else {
            self.buffer_bytes()
        }
    }

    #[cfg(all(feature = "test-support", feature = "alloc-count"))]
    pub(crate) fn buffer_bytes(&self) -> usize {
        self.pages.as_ref().map_or(0, |pages| {
            let header = 2 * size_of::<usize>();
            header
                + size_of_val(&**pages)
                + pages.capacity() * size_of::<Arc<Page<T>>>()
                + pages.len() * (header + size_of::<Page<T>>())
        })
    }
}

impl<T: Copy + Default> Column<T> {
    pub(crate) fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        self.len = len;
        if len <= self.prefix {
            self.prefix = len;
            self.pages = None;
        } else if let Some(pages) = &mut self.pages {
            let keep = (len - self.prefix).div_ceil(PAGE);
            if keep < pages.len() {
                Arc::make_mut(pages).truncate(keep);
            }
        }
    }

    fn append(&mut self, value: Option<T>, same: bool) {
        if self.len == 0 {
            self.first = value;
        }
        if self.len == self.prefix && (self.len == 0 || same) {
            self.prefix += 1;
        } else {
            let pages = Arc::make_mut(self.pages.get_or_insert_with(Arc::default));
            let i = (self.len - self.prefix) % PAGE;
            if i == 0 {
                pages.push(Arc::new(Page {
                    data: [T::default(); PAGE],
                    valid: [0; PAGE / 64],
                }));
            }
            let page = Arc::make_mut(pages.last_mut().unwrap());
            let mask = 1 << (i % 64);
            if let Some(value) = value {
                page.data[i] = value;
                page.valid[i / 64] |= mask;
            } else {
                page.valid[i / 64] &= !mask;
            }
        }
        self.len += 1;
    }
}

impl Column<f64> {
    pub(crate) fn push(&mut self, value: Option<f64>) {
        self.append(
            value,
            self.first.map(f64::to_bits) == value.map(f64::to_bits),
        );
    }
}

impl Column<u32> {
    pub(crate) fn push(&mut self, value: Option<u32>) {
        self.append(value, self.first == value);
    }
}

macro_rules! from_samples {
    ($t:ty) => {
        impl FromIterator<Option<$t>> for Column<$t> {
            fn from_iter<I: IntoIterator<Item = Option<$t>>>(iter: I) -> Self {
                let mut column = Self::default();
                for value in iter {
                    column.push(value);
                }
                column
            }
        }
        impl From<Vec<Option<$t>>> for Column<$t> {
            fn from(values: Vec<Option<$t>>) -> Self {
                values.into_iter().collect()
            }
        }
    };
}
from_samples!(f64);
from_samples!(u32);

impl<T: Copy + PartialEq> PartialEq for Column<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl<T: Copy + fmt::Debug> fmt::Debug for Column<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewind_keeps_published_pages_and_overwrites_validity() {
        let mut values: Column<f64> = (0..520).map(|i| Some(i as f64)).collect();
        let published = values.clone();
        values.truncate(519);
        values.push(None);
        let pages = |c: &Column<f64>| c.pages.clone().unwrap();
        assert!(Arc::ptr_eq(&pages(&values)[0], &pages(&published)[0]));
        assert_eq!(published.at(519), Some(519.0));
        assert_eq!(values.at(519), None);
        values.truncate(257);
        values.push(Some(-0.0));
        assert_eq!(values.at(257).unwrap().to_bits(), (-0.0f64).to_bits());
        assert_eq!(published.at(257), Some(257.0));
        values.truncate(1);
        values.push(Some(-0.0));
        assert_eq!(values.at(1).unwrap().to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn fixed_colour_costs_no_pages_even_after_a_rolled_back_change() {
        let mut colours: Column<u32> = vec![Some(0); 5000].into();
        assert!(colours.pages.is_none());
        colours.push(Some(u32::MAX));
        colours.push(None);
        assert_eq!(colours.at(4999), Some(0));
        assert_eq!(colours.at(5000), Some(u32::MAX));
        assert_eq!(colours.at(5001), None);
        colours.truncate(5000);
        assert!(colours.pages.is_none());
    }
}
