//! The reader publishes all rows for one account and contract together. A
//! shared immutable index keeps permission checks independent of list length.
//! Never choose one occurrence of a duplicate permanent id.

use super::*;
use std::{collections::HashMap, ops::Deref};

#[derive(Clone, Debug, Default)]
pub struct Orders(Arc<Index>);

#[derive(Debug, Default)]
struct Index {
    rows: Box<[Working]>,
    by_id: HashMap<i64, usize>,
    buys: usize,
    unconfirmed: bool,
}

impl From<Vec<Working>> for Orders {
    fn from(rows: Vec<Working>) -> Self {
        let mut by_id = HashMap::with_capacity(rows.len());
        let mut buys = 0;
        let mut unconfirmed = false;
        for (i, o) in rows.iter().enumerate() {
            by_id
                .entry(o.permanent_id)
                .and_modify(|slot| *slot = usize::MAX)
                .or_insert(i);
            buys += usize::from(o.side == Side::Buy);
            unconfirmed |= o.status == Status::Unconfirmed;
        }
        Self(Arc::new(Index {
            rows: rows.into_boxed_slice(),
            by_id,
            buys,
            unconfirmed,
        }))
    }
}

impl FromIterator<Working> for Orders {
    fn from_iter<T: IntoIterator<Item = Working>>(rows: T) -> Self {
        rows.into_iter().collect::<Vec<_>>().into()
    }
}

impl Deref for Orders {
    type Target = [Working];
    fn deref(&self) -> &Self::Target {
        &self.0.rows
    }
}

impl PartialEq for Orders {
    fn eq(&self, other: &Self) -> bool {
        self.shared(other) || self.0.rows == other.0.rows
    }
}
impl Eq for Orders {}

impl Orders {
    pub fn shared(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(super) fn unique(&self, id: i64) -> Option<&Working> {
        self.get(*self.0.by_id.get(&id)?)
    }
    pub(super) fn on_side(&self, side: Side) -> usize {
        match side {
            Side::Buy => self.0.buys,
            Side::Sell => self.len() - self.0.buys,
        }
    }
    pub(super) fn unconfirmed(&self) -> bool {
        self.0.unconfirmed
    }

    #[cfg(test)]
    pub fn update(&mut self, f: impl FnOnce(&mut [Working])) {
        let mut rows = self.to_vec();
        f(&mut rows);
        *self = rows.into();
    }

    #[cfg(test)]
    pub fn readers(&self) -> usize {
        Arc::strong_count(&self.0)
    }
}
