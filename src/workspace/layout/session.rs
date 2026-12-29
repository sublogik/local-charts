//! A tab's relation to the layout library: the layout it has open, what was last saved, the
//! prompts and alerts of saving and opening, and the autosave debounce. `layout` and `autosave`
//! act on it; the rest of the workspace asks it the open layout's name and notes drawing edits.

use super::autosave::AutosaveState;
use crate::model::LayoutSnapshot;
use crate::model::drawings::market::MarketDrawings;
use crate::store::chart::saved_view::LayoutsStamp;
use crate::ui::workspace::layout_prompts::{NamePrompt, PendingLayout};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub(in crate::workspace) struct LayoutSession {
    /// The layout's fingerprint as last saved or opened; `None` until the tab has one.
    pub(super) baseline: Option<LayoutSnapshot>,
    /// The layout as opened, when a market was put into it since: `baseline` counts that as clean,
    /// and the next save has to know that the stored layout does not have it.
    pub(super) opened: Option<LayoutSnapshot>,
    /// Each chart's own drawings as of the last save or open: what unsaved ones differ from, and
    /// the common ancestor when the stored layout was changed elsewhere (`merge_stored_layout`).
    pub(super) saved_drawings: HashMap<u64, MarketDrawings>,
    /// The saved layouts' state when the open one was last merged in (`follow_stored_layout`);
    /// `None` when it has yet to be, onto what `saved_drawings` holds now.
    pub(super) seen_stamp: Option<Arc<LayoutsStamp>>,
    /// Whether the open layout saves edits by itself, as of `seen_stamp`.
    pub(in crate::workspace) autosave_on: bool,
    pub(super) active_view_id: Option<u64>,
    pub(super) active_view_name: Option<String>,
    /// The name prompt that is open, if any, and the text in it.
    pub(super) prompt: Option<NamePrompt>,
    pub(super) prompt_name: String,
    pub(super) prompt_focus: bool,
    /// A layout switch or reset waiting for the "save changes?" answer.
    pub(super) pending: Option<PendingLayout>,
    /// The user explicitly asked for a fresh unnamed layout ("New layout"), so picking the next
    /// asset on an empty tab stays unnamed instead of reloading the last saved layout.
    pub(super) start_blank: bool,
    /// Why the last layout operation failed, until the alert is dismissed.
    pub(super) error: Option<String>,
    /// Why the tab could not save what Autosave held when it was closed, until the user answers.
    pub(super) close_failed: Option<String>,
    /// The answer was to close it all the same.
    pub(super) close_anyway: bool,
    pub(super) autosave: AutosaveState,
}

impl LayoutSession {
    /// The saved layout this tab has open, if any.
    pub(in crate::workspace) fn active_view_id(&self) -> Option<u64> {
        self.active_view_id
    }

    /// The open layout's name; `None` on a tab with no saved layout ("Unnamed").
    pub(in crate::workspace) fn active_view_name(&self) -> Option<&str> {
        self.active_view_name.as_deref()
    }

    /// The tab has saved layout `id`, called `name`, open.
    pub(in crate::workspace) fn set_active_view(&mut self, id: u64, name: String) {
        self.active_view_id = Some(id);
        self.active_view_name = Some(name);
    }

    /// Restores the tab's persisted "New layout" choice.
    pub(in crate::workspace) fn set_start_blank(&mut self, blank: bool) {
        self.start_blank = blank;
    }

    /// Something the user did could not be saved: the alert says what.
    pub(in crate::workspace) fn report(&mut self, error: String) {
        self.error = Some(error);
    }

    /// A name prompt is up, which takes the keyboard.
    pub(in crate::workspace) fn is_prompting(&self) -> bool {
        self.prompt.is_some()
    }

    /// One of the layout sheets is up: a prompt, a question or an alert.
    pub(in crate::workspace) fn is_asking(&self) -> bool {
        self.prompt.is_some()
            || self.pending.is_some()
            || self.error.is_some()
            || self.close_failed.is_some()
    }

    /// The last autosave did not reach disk.
    pub(in crate::workspace) fn autosave_failed(&self) -> bool {
        self.autosave.failed
    }
}
