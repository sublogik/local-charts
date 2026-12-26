//! The arrangement of tab windows lives alongside, never inside, the tab documents.
//! Restoring a layout must never open a second copy of a tab or drop a new one.

use super::saved_window::SavedWindow;
use super::windows::TabId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const KEY: &str = "session.windows.v1";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Desktop {
    pub windows: Vec<Strip>,
    /// The active tab in the front window. Native window IDs last only one run.
    pub focused: Option<TabId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Strip {
    pub tabs: Vec<TabId>,
    pub active: TabId,
    #[serde(default)]
    pub frame: Option<SavedWindow>,
}

impl Desktop {
    /// Tab documents are authoritative. Ignore unknown and repeated ids, then
    /// attach any ungrouped tabs to the first surviving window in document order.
    /// A session from before grouping is a single strip with its first tab showing.
    pub fn reconcile(&mut self, ids: impl IntoIterator<Item = TabId>) {
        let ids: Vec<_> = ids.into_iter().collect();
        let mut remaining: HashSet<_> = ids.iter().copied().collect();
        self.windows.retain_mut(|window| {
            window.tabs.retain(|id| remaining.remove(id));
            let Some(&first) = window.tabs.first() else {
                return false;
            };
            if !window.tabs.contains(&window.active) {
                window.active = first;
            }
            true
        });
        for id in ids.into_iter().filter(|id| remaining.remove(id)) {
            match self.windows.first_mut() {
                Some(window) => window.tabs.push(id),
                None => self.windows.push(Strip {
                    tabs: vec![id],
                    active: id,
                    frame: None,
                }),
            }
        }
        self.focused = self
            .focused
            .and_then(|id| self.windows.iter().find(|w| w.tabs.contains(&id)))
            .or_else(|| self.windows.first())
            .map(|w| w.active);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(tabs: &[TabId], active: TabId) -> Strip {
        Strip {
            tabs: tabs.to_vec(),
            active,
            frame: None,
        }
    }

    #[test]
    fn legacy_desktops_open_in_document_order() {
        let mut d = Desktop::default();
        d.reconcile([2, 10, 7]);
        assert_eq!(d.windows, [strip(&[2, 10, 7], 2)]);
        assert_eq!(d.focused, Some(2));
        d.reconcile([]);
        assert_eq!(d, Desktop::default());
    }

    #[test]
    fn stale_metadata_neither_hides_nor_duplicates_tabs() {
        let mut d = Desktop {
            windows: vec![strip(&[99], 99), strip(&[4, 3, 4], 3), strip(&[2, 3, 7], 5)],
            focused: Some(7),
        };
        d.reconcile([1, 2, 3, 4, 7, 8, 8]);
        assert_eq!(d.windows, [strip(&[4, 3, 1, 8], 3), strip(&[2, 7], 2)]);
        assert_eq!(d.focused, Some(2));
    }
}
