//! A draft belongs to a single editor. When another tab asks for its script it
//! switches to the owner instead, including during a restore before the first paint.
use super::{PineStudio, PineStudioAction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Document {
    Library,
    Script(String),
}

#[derive(Default, Clone)]
pub(crate) struct Editors(Arc<Mutex<BTreeMap<String, u64>>>);

impl Editors {
    pub(crate) fn owner(&self, id: &str) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(id)
            .copied()
    }
}

#[derive(Default)]
pub(super) struct Membership {
    editors: Editors,
    tab: u64,
    script: Option<String>,
}

impl Membership {
    pub(super) fn other(&self, id: &str) -> Option<u64> {
        self.editors.owner(id).filter(|owner| *owner != self.tab)
    }

    pub(super) fn select(&mut self, next: Option<&str>) -> Result<(), u64> {
        if self.script.as_deref() == next {
            return Ok(());
        }
        let mut assignments = self.editors.0.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(id) = next
            && let Some(owner) = assignments.get(id)
            && *owner != self.tab
        {
            return Err(*owner);
        }
        if let Some(prev) = self.script.take() {
            assignments.remove(&prev);
        }
        if let Some(next) = next {
            assignments.insert(next.to_owned(), self.tab);
            self.script = Some(next.to_owned());
        }
        Ok(())
    }
}

impl Drop for Membership {
    fn drop(&mut self) {
        let _ = self.select(None);
    }
}

impl PineStudio {
    pub(crate) fn in_tabs(mut self, editors: &Editors, document: Option<Document>) -> Self {
        self.membership.editors = editors.clone();
        self.membership.tab = self.id;
        // Only old sessions have no document. Preserve their single-editor preference.
        if let Some(document) = document {
            self.prefs.selected_script_id = match document {
                Document::Library => None,
                Document::Script(id) => Some(id),
            };
        }
        if self
            .membership
            .select(self.prefs.selected_script_id.as_deref())
            .is_err()
        {
            self.prefs.selected_script_id = None;
        }
        self
    }

    pub(crate) fn document(&self) -> Document {
        let script = if self.loaded {
            self.open.as_ref().map(|open| &open.id)
        } else {
            self.prefs.selected_script_id.as_ref()
        };
        script.cloned().map_or(Document::Library, Document::Script)
    }

    pub(super) fn focus_other_editor(&mut self, id: &str) -> bool {
        if let Some(tab) = self.membership.other(id) {
            self.actions.push(PineStudioAction::FocusEditor(tab));
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_hidden_editors_keep_their_drafts_and_failed_switches_keep_the_old_one() {
        let editors = Editors::default();
        let member = |tab| Membership {
            tab,
            editors: editors.clone(),
            script: None,
        };
        let mut first = member(1);
        let mut second = member(2);
        first.select(Some("A")).unwrap();
        second.select(Some("B")).unwrap();
        assert_eq!(second.select(Some("A")), Err(1));
        assert_eq!(first.other("B"), Some(2));
        drop(first);
        second.select(Some("A")).unwrap();
        assert_eq!(member(3).other("B"), None);
        assert_eq!(member(3).other("A"), Some(2));
    }
}
