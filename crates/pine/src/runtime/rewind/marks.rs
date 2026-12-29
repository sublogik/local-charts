//! The checkpoints one part of a state remembers.

use super::Point;

/// The marks of the running trials, oldest first, and the anchor beneath them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Marks<M> {
    trials: Vec<M>,
    anchor: Option<Box<M>>,
}

impl<M> Marks<M> {
    pub(crate) fn set(&mut self, point: Point, mark: M) {
        match point {
            Point::Trial => self.trials.push(mark),
            Point::Anchor => self.anchor = Some(Box::new(mark)),
        }
    }

    pub(crate) fn take(&mut self, point: Point) -> Option<M> {
        match point {
            Point::Trial => self.trials.pop(),
            Point::Anchor => self.anchor.take().map(|mark| *mark),
        }
    }

    pub(crate) fn trials(&self) -> &[M] {
        &self.trials
    }

    /// Whether nothing could be taken back, so a change needs no record.
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.trials.is_empty() && self.anchor.is_none()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &M> {
        self.anchor.as_deref().into_iter().chain(&self.trials)
    }

    /// Every mark, the newest trial last.
    pub(super) fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut M> {
        self.anchor
            .as_deref_mut()
            .into_iter()
            .chain(&mut self.trials)
    }
}

impl<M> Default for Marks<M> {
    fn default() -> Self {
        Self {
            trials: Vec::new(),
            anchor: None,
        }
    }
}
