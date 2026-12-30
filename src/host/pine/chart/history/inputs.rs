//! Charts need a contiguous slice for painting and for merging incoming
//! candles. Identical views publish the same buffer. A feed edit detaches
//! only when another chart or a running study still holds the old version.
use super::Key;
use local_charts_market_core::{Kline, Timeframe, lock::lock, market::bucket::Grid};
use local_charts_pine::runtime::bars::same_bars;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, Weak};

static INPUTS: Mutex<Vec<Input>> = Mutex::new(Vec::new());

#[derive(Clone, Debug, Default)]
pub(crate) struct ChartBars {
    data: Arc<Vec<Kline>>,
    published: Option<Key>,
}

impl ChartBars {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn publish(&mut self, ticker_id: &str, timeframe: Timeframe, grid: Grid) {
        if self.is_empty()
            || self.published.as_ref().is_some_and(|key| {
                key.ticker_id == ticker_id && key.timeframe == Some(timeframe) && key.grid == grid
            })
        {
            return;
        }
        let key = Key {
            ticker_id: ticker_id.into(),
            timeframe: Some(timeframe),
            grid,
        };
        let mut inputs = lock(&INPUTS);
        inputs.retain(|(_, bars)| bars.strong_count() > 0);
        if let Some(shared) = find(&inputs, &key, &self.data) {
            self.data = shared;
        } else {
            // These candles stay the base of every reader until the next one opens. A pushed
            // candle doubled the room, which nobody can use in a shared buffer.
            if let Some(own) = Arc::get_mut(&mut self.data) {
                own.shrink_to_fit();
            }
            inputs.push((key.clone(), Arc::downgrade(&self.data)));
        }
        self.published = Some(key);
    }

    pub(crate) fn shared(&self) -> &Arc<Vec<Kline>> {
        &self.data
    }
}

type Input = (Key, Weak<Vec<Kline>>);

fn find(inputs: &[Input], key: &Key, bars: &[Kline]) -> Option<Arc<Vec<Kline>>> {
    inputs
        .iter()
        .rev()
        .filter(|(k, _)| k == key)
        .filter_map(|(_, bars)| bars.upgrade())
        .find(|other| std::ptr::eq(other.as_slice(), bars) || same_bars(other, bars))
}

pub(super) fn current(key: &Key, bars: &[Kline]) -> Option<Arc<Vec<Kline>>> {
    find(&lock(&INPUTS), key, bars)
}

impl Deref for ChartBars {
    type Target = Vec<Kline>;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl DerefMut for ChartBars {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.published = None;
        Arc::make_mut(&mut self.data)
    }
}

impl From<Vec<Kline>> for ChartBars {
    fn from(bars: Vec<Kline>) -> Self {
        Self {
            data: Arc::new(bars),
            published: None,
        }
    }
}

impl FromIterator<Kline> for ChartBars {
    fn from_iter<I: IntoIterator<Item = Kline>>(bars: I) -> Self {
        Self::from(bars.into_iter().collect::<Vec<_>>())
    }
}

#[cfg(test)]
impl PartialEq<Vec<Kline>> for ChartBars {
    fn eq(&self, other: &Vec<Kline>) -> bool {
        self.data.as_slice() == other
    }
}

#[cfg(test)]
impl PartialEq for ChartBars {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}
