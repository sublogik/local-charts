//! Keyboard navigation shared by instrument tables and the alert center.
//! Rows are identified by stable keys. A live sort must never move a selection to a
//! different instrument. Navigation and range selection follow the order on screen.
use crate::ui::shortcut;
use egui::Ui;
use std::collections::HashSet;
use std::hash::Hash;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    Move { down: bool, extend: bool },
    All,
    Flag,
}

impl Intent {
    /// The owner has already excluded text editors, popups and other focused panels.
    pub(crate) fn take(ui: &Ui, active: bool, flags: bool) -> Option<Self> {
        use shortcut::*;
        let intent = ui.input_mut(|i| {
            if active && flags && FLAG_ROWS.consume_once(i) {
                return Some(Self::Flag);
            }
            if active && SELECT_ROWS.consume_once(i) {
                return Some(Self::All);
            }
            for (binding, down, extend) in [
                (NEXT_ROW, true, false),
                (PREVIOUS_ROW, false, false),
                (EXTEND_UP, false, true),
                (EXTEND_DOWN, true, true),
            ] {
                if (!extend || active) && binding.consume(i) {
                    return Some(Self::Move { down, extend });
                }
            }
            None
        });
        if matches!(intent, Some(Self::Move { .. })) {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        intent
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Selection<K> {
    // The host owns the current row. An empty set means only that row is highlighted.
    group: HashSet<K>,
    anchor: Option<K>,
}

impl<K> Default for Selection<K> {
    fn default() -> Self {
        Self {
            group: HashSet::new(),
            anchor: None,
        }
    }
}

impl<K: Clone + Eq + Hash> Selection<K> {
    pub(crate) fn clear(&mut self) {
        self.group.clear();
        self.anchor = None;
    }

    pub(crate) fn multiple(&self) -> bool {
        self.group.len() > 1
    }

    pub(crate) fn contains(&self, current: Option<&K>, id: &K) -> bool {
        current == Some(id) || self.group.contains(id)
    }

    /// Forget filtered-out rows. They cannot be flagged, deleted, or selected again
    /// by accident when a filter is later relaxed.
    pub(crate) fn retain<'a>(&mut self, visible: impl Iterator<Item = &'a K>)
    where
        K: 'a,
    {
        if self.group.is_empty() {
            return;
        }
        let visible: HashSet<_> = visible.collect();
        self.group.retain(|key| visible.contains(key));
        if self.anchor.as_ref().is_some_and(|id| !visible.contains(id)) {
            self.anchor = None;
        }
    }

    pub(crate) fn toggle(&mut self, current: &mut Option<K>, key: K) {
        if let Some(old) = current.as_ref() {
            self.group.insert(old.clone());
        }
        if self.group.remove(&key) {
            if current.as_ref() == Some(&key) {
                *current = self.group.iter().next().cloned();
            }
        } else {
            self.group.insert(key.clone());
            *current = Some(key);
        }
        self.anchor = current.clone();
    }

    pub(crate) fn apply(&mut self, intent: Intent, current: &mut Option<K>, order: &[K]) {
        if order.is_empty() {
            *current = None;
            self.clear();
            return;
        }
        let index = |key: &K| order.iter().position(|id| id == key);
        let previous = current.as_ref().and_then(index);
        match intent {
            Intent::All => {
                if previous.is_none() {
                    *current = Some(order[0].clone());
                }
                self.anchor = current.clone();
                self.group = order.iter().cloned().collect();
            }
            Intent::Move { down, extend } => {
                let last = order.len() - 1;
                let new = match previous {
                    Some(i) if down => (i + 1).min(last),
                    Some(i) => i.saturating_sub(1),
                    None if down => 0,
                    None => last,
                };
                if extend {
                    let base = self
                        .anchor
                        .as_ref()
                        .and_then(index)
                        .or(previous)
                        .unwrap_or(new);
                    self.anchor = Some(order[base].clone());
                    self.group = order[base.min(new)..=base.max(new)]
                        .iter()
                        .cloned()
                        .collect();
                } else {
                    self.clear();
                }
                *current = Some(order[new].clone());
            }
            Intent::Flag => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_shrink_reverse_and_follow_keys_across_a_sort() {
        let mut picked = Selection::default();
        let mut cursor = Some(12);
        let down = Intent::Move {
            down: true,
            extend: true,
        };
        let up = Intent::Move {
            down: false,
            extend: true,
        };
        let order = [5, 12, 8, 30];
        picked.apply(down, &mut cursor, &order);
        picked.apply(down, &mut cursor, &order);
        assert_eq!(cursor, Some(30));
        picked.apply(up, &mut cursor, &order);
        assert!(!picked.contains(cursor.as_ref(), &30));
        picked.apply(up, &mut cursor, &order);
        assert!(!picked.multiple());
        picked.apply(up, &mut cursor, &order);
        assert_eq!(cursor, Some(5));
        picked.apply(down, &mut cursor, &[12, 5, 30, 8]);
        assert_eq!(picked.group, HashSet::from([12, 5, 30]));
        picked.retain([5, 30].iter());
        assert!(!picked.contains(cursor.as_ref(), &12));
        picked.toggle(&mut cursor, 30);
        assert_eq!(cursor, Some(5));
        picked.toggle(&mut cursor, 5);
        assert_eq!(cursor, None);
        picked.apply(Intent::All, &mut cursor, &order);
        assert_eq!(picked.group.len(), 4);
        picked.apply(
            Intent::Move {
                down: false,
                extend: false,
            },
            &mut cursor,
            &order,
        );
        assert_eq!(cursor, Some(5));
        assert!(!picked.multiple());
    }
}
