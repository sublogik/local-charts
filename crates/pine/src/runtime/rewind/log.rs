//! A series that grows at its end, whose changes since a checkpoint can be taken back.

use std::ops::Deref;

use super::{Marks, Point};

/// A vector read as a slice and changed only at its end. A checkpoint costs nothing however long it
/// is: appending needs no record, and an element is copied only when one that was there at the
/// checkpoint is removed or replaced.
#[derive(Clone, Debug)]
pub struct Log<T> {
    items: Vec<T>,
    marks: Marks<Mark<T>>,
}

/// Where the log stood at a checkpoint: its first `kept` items are untouched since, and
/// `displaced` holds the ones that followed them then.
#[derive(Clone, Debug)]
struct Mark<T> {
    kept: usize,
    displaced: Vec<T>,
}

/// Appends to a series of a value per bar. A long one grows by an eighth instead of doubling: a
/// chart keeps many for as long as it is open, and what a doubled one has to spare is never used.
pub(crate) fn append<T>(items: &mut Vec<T>, value: T) {
    if items.len() == items.capacity() && items.len() >= 1_024 {
        items.reserve_exact(items.len() / 8);
    }
    items.push(value);
}

impl<T: Clone> Log<T> {
    pub fn push(&mut self, value: T) {
        append(&mut self.items, value);
    }

    pub fn pop(&mut self) -> Option<T> {
        self.preserve_from(self.items.len().checked_sub(1)?);
        self.items.pop()
    }

    pub fn truncate(&mut self, len: usize) {
        if len < self.items.len() {
            self.preserve_from(len);
            self.items.truncate(len);
        }
    }

    /// Replaces the newest value, or appends the first.
    pub fn replace_last(&mut self, value: T) {
        self.pop();
        self.items.push(value);
    }

    pub fn clear(&mut self) {
        self.truncate(0);
    }

    pub fn checkpoint(&mut self, point: Point) {
        let mark = Mark {
            kept: self.items.len(),
            displaced: Vec::new(),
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
        self.items.truncate(mark.kept);
        self.items.extend(mark.displaced);
        true
    }

    /// Called before the items from `index` on are removed or replaced.
    fn preserve_from(&mut self, index: usize) {
        for mark in self.marks.iter_mut() {
            if index < mark.kept {
                let mut displaced = self.items[index..mark.kept].to_vec();
                displaced.append(&mut mark.displaced);
                mark.displaced = displaced;
                mark.kept = index;
            }
        }
    }
}

impl<T> Log<T> {
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }
}

impl<T> Deref for Log<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T> Default for Log<T> {
    fn default() -> Self {
        Self::from(Vec::new())
    }
}

impl<T> From<Vec<T>> for Log<T> {
    fn from(items: Vec<T>) -> Self {
        Self {
            items,
            marks: Marks::default(),
        }
    }
}

impl<T> FromIterator<T> for Log<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self::from(items.into_iter().collect::<Vec<T>>())
    }
}

/// Two logs are equal when they read the same, whatever could still be taken back.
impl<T: PartialEq> PartialEq for Log<T> {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
    }
}
