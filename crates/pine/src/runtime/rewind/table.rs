//! Objects by handle, whose changes since a checkpoint can be taken back.

use std::ops::{Deref, DerefMut};

use super::{Marks, Point};
use crate::runtime::fast_hash::FastMap;

/// An entry out of its table (`Table::lend`), or a value that stands in for one (`Lent::copy`).
#[derive(Debug)]
pub struct Lent<V> {
    value: V,
    /// The value as it was lent, kept from the first mutable borrow on.
    before: Option<V>,
    wanted: bool,
}

impl<V> Lent<V> {
    /// A copy to work on while the entry stays in the table; put it back with `Table::insert`.
    pub fn copy(value: V) -> Self {
        Self {
            value,
            before: None,
            wanted: false,
        }
    }

    pub fn into_inner(self) -> V {
        self.value
    }
}

impl<V> Deref for Lent<V> {
    type Target = V;

    fn deref(&self) -> &V {
        &self.value
    }
}

impl<V: Clone> DerefMut for Lent<V> {
    fn deref_mut(&mut self) -> &mut V {
        if self.wanted && self.before.is_none() {
            self.before = Some(self.value.clone());
        }
        &mut self.value
    }
}

/// A map read as a `FastMap` and changed through its own methods. A checkpoint costs nothing
/// however many entries there are: an entry is copied the first time it changes after one.
#[derive(Clone, Debug)]
pub struct Table<V> {
    entries: FastMap<usize, V>,
    marks: Marks<Mark<V>>,
}

/// What a checkpoint found.
#[derive(Clone, Debug)]
struct Mark<V> {
    /// The keys an entry of `changed` is kept for: all of them for a trial. Bars run on from an
    /// anchor for hours and may make objects on each, so it records no key above the last handle
    /// given out before it. None of those was there, and a rewind drops them all.
    recorded_to: usize,
    /// What the keys changed since then held at it (`None`: nothing).
    changed: FastMap<usize, Option<V>>,
}

impl<V> Mark<V> {
    fn needs(&self, key: usize) -> bool {
        key <= self.recorded_to && !self.changed.contains_key(&key)
    }
}

impl<V: Clone> Table<V> {
    pub fn insert(&mut self, key: usize, value: V) -> Option<V> {
        self.preserve(key);
        self.entries.insert(key, value)
    }

    pub fn remove(&mut self, key: &usize) -> Option<V> {
        self.preserve(*key);
        self.entries.remove(key)
    }

    pub fn get_mut(&mut self, key: &usize) -> Option<&mut V> {
        self.preserve(*key);
        self.entries.get_mut(key)
    }

    /// Takes `key`'s entry out, to work on while the rest of the state is borrowed. It copies
    /// itself the first time it is borrowed mutably, if a checkpoint still needs it as it was, so
    /// reading it costs nothing. `give_back` returns it.
    pub fn lend(&mut self, key: &usize) -> Option<Lent<V>> {
        let wanted = self.marks.iter().any(|mark| mark.needs(*key));
        self.entries.remove(key).map(|value| Lent {
            value,
            before: None,
            wanted,
        })
    }

    /// Returns an entry `lend` took out.
    pub fn give_back(&mut self, key: usize, lent: Lent<V>) {
        if let Some(before) = lent.before {
            self.displace(key, before);
        }
        self.entries.insert(key, lent.value);
    }

    /// Hands `key`'s value, which the table no longer has, to the marks that want it.
    fn displace(&mut self, key: usize, value: V) {
        let mut needing = self.marks.iter_mut().filter(|mark| mark.needs(key));
        // The newest mark takes the value itself; older ones, if any, copies of it.
        if let Some(newest) = needing.next_back() {
            for mark in needing {
                mark.changed.insert(key, Some(value.clone()));
            }
            newest.changed.insert(key, Some(value));
        }
    }

    /// Whether a running trial's `rewind` would change `key`: it was written since that began.
    pub fn changed(&self, key: usize) -> bool {
        self.marks
            .trials()
            .iter()
            .any(|mark| mark.changed.contains_key(&key))
    }

    /// Drops the entries `keep` refuses.
    pub fn retain(&mut self, keep: impl Fn(&usize, &V) -> bool) {
        if self.marks.is_empty() {
            self.entries.retain(|key, value| keep(key, value));
            return;
        }
        let dropped: Vec<usize> = self
            .entries
            .iter()
            .filter(|(key, value)| !keep(key, value))
            .map(|(key, _)| *key)
            .collect();
        for key in dropped {
            if let Some(value) = self.entries.remove(&key) {
                self.displace(key, value);
            }
        }
    }

    /// Marks the table, whose last handle given out is `newest`.
    pub fn checkpoint(&mut self, point: Point, newest: usize) {
        let mark = Mark {
            recorded_to: match point {
                Point::Trial => usize::MAX,
                Point::Anchor => newest,
            },
            changed: FastMap::default(),
        };
        self.marks.set(point, mark);
    }

    /// Keeps what changed since the newest checkpoint and forgets it.
    pub fn release(&mut self, point: Point) {
        self.marks.take(point);
    }

    /// Goes back to the newest checkpoint; false when there is none.
    pub fn rewind(&mut self, point: Point) -> bool {
        let Some(mark) = self.marks.take(point) else {
            return false;
        };
        if mark.recorded_to != usize::MAX {
            self.entries.retain(|key, _| *key <= mark.recorded_to);
        }
        for (key, value) in mark.changed {
            match value {
                Some(value) => self.entries.insert(key, value),
                None => self.entries.remove(&key),
            };
        }
        true
    }

    /// Called before `key` changes. Every write to a collection asks, and outside a request's
    /// throw-away evaluations there is nothing to record: the answer to that stays inline.
    #[inline]
    fn preserve(&mut self, key: usize) {
        if !self.marks.is_empty() {
            self.record(key);
        }
    }

    #[inline(never)]
    fn record(&mut self, key: usize) {
        for mark in self.marks.iter_mut() {
            if key <= mark.recorded_to {
                mark.changed
                    .entry(key)
                    .or_insert_with(|| self.entries.get(&key).cloned());
            }
        }
    }
}

impl<V> Deref for Table<V> {
    type Target = FastMap<usize, V>;

    fn deref(&self) -> &FastMap<usize, V> {
        &self.entries
    }
}

impl<V> Default for Table<V> {
    fn default() -> Self {
        Self {
            entries: FastMap::default(),
            marks: Marks::default(),
        }
    }
}

/// Two tables are equal when they read the same, whatever could still be taken back.
impl<V: PartialEq> PartialEq for Table<V> {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl<'a, V> IntoIterator for &'a Table<V> {
    type Item = (&'a usize, &'a V);
    type IntoIter = std::collections::hash_map::Iter<'a, usize, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}
