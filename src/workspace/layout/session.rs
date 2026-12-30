//! A tab's relation to the layout library: the layout it has open, what was last saved, the
//! prompts and alerts of saving and opening, and the autosave debounce. `layout` and `autosave`
//! act on it; the rest of the workspace asks it the open layout's name and notes drawing edits.

use super::autosave::AutosaveState;
use super::switcher::Deletion;
use crate::model::drawings::market::MarketDrawings;
use crate::model::{LayoutSnapshot, SavedView};
use crate::store::chart::saved_view::LayoutsStamp;
use crate::ui::workspace::layout_prompts::{NamePrompt, PendingLayout};
use crate::ui::workspace::layout_switcher;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub(in crate::workspace) struct LayoutSession {
    /// The layout's fingerprint as last saved or opened; `None` until the tab has one.
    pub(super) baseline: Option<LayoutSnapshot>,
    /// The layout as opened, when a market was put into it since: `baseline` counts that as clean,
    /// and the next save has to know that the stored layout does not have it.
    pub(super) opened: Option<LayoutSnapshot>,
    pub(super) ids: LayoutIds,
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
    /// Selection and edits belong to this tab alone.
    pub(super) switcher: Option<layout_switcher::State>,
    pub(super) deleting: Option<Box<Deletion>>,
    /// The open layout is one that can hold panels (`model::panel::record`).
    pub(super) holds_panels: bool,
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

    /// The tab has this saved layout open.
    pub(in crate::workspace) fn set_active_view(&mut self, view: &SavedView) {
        self.ids = LayoutIds::default();
        self.active_view_id = Some(view.id);
        self.active_view_name = Some(view.name.clone());
        self.holds_panels = view.panels.is_some();
    }

    /// The open layout was made one that can hold panels.
    pub(in crate::workspace) fn now_holds_panels(&mut self) {
        self.holds_panels = self.active_view_id.is_some();
    }

    /// The tab has no saved layout open.
    pub(super) fn clear_active_view(&mut self) {
        self.ids = LayoutIds::default();
        self.active_view_id = None;
        self.active_view_name = None;
        self.holds_panels = false;
    }

    /// The open layout is a stored one of charts alone, which has to become another kind before
    /// it can hold a panel.
    pub(in crate::workspace) fn is_charts_only(&self) -> bool {
        self.active_view_id.is_some() && !self.holds_panels
    }

    /// The open layout, or what was last saved of the tab, is of the kind with panels.
    pub(in crate::workspace) fn holds_panels(&self) -> bool {
        self.holds_panels
            || self
                .baseline
                .as_ref()
                .is_some_and(|baseline| baseline.panels.is_some())
    }

    /// Restores the tab's persisted "New layout" choice.
    pub(in crate::workspace) fn set_start_blank(&mut self, blank: bool) {
        self.start_blank = blank;
    }

    /// Something the user did could not be saved: the alert says what.
    pub(in crate::workspace) fn report(&mut self, error: String) {
        self.error = Some(error);
    }

    /// A layout sheet owns the keyboard.
    pub(in crate::workspace) fn is_prompting(&self) -> bool {
        self.prompt.is_some()
            || self.switcher.is_some()
            || self.pending.is_some()
            || self.error.is_some()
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

/// A number already used by another tab stays with its stored chart. Each
/// disjoint pair translates between this tab's IDs and the saved row's IDs.
/// Runtime references, including active alerts, never change.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub(in crate::workspace) struct LayoutIds {
    charts: Vec<(u64, u64)>,
    /// (local chart, local script, stored script)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    panes: Vec<(u64, u64, u64)>,
}

impl LayoutIds {
    pub(in crate::workspace) fn is_empty(&self) -> bool {
        self.charts.is_empty() && self.panes.is_empty()
    }

    pub(super) fn project(&self, row: &mut SavedView) {
        for &(a, b) in &self.charts {
            swap_charts(row, a, b);
        }
        for &(chart, a, b) in &self.panes {
            swap_panes(row, chart, a, b);
        }
    }

    pub(super) fn unproject(&self, row: &mut SavedView) {
        for &(chart, a, b) in self.panes.iter().rev() {
            swap_panes(row, chart, a, b);
        }
        for &(a, b) in self.charts.iter().rev() {
            swap_charts(row, a, b);
        }
    }

    /// Project incoming drawings before they can enter this tab's drawing
    /// list. Only a successful save makes the provisional numbers permanent.
    pub(super) fn separate_panes(&mut self, tab: &super::ChartWorkspace, row: &mut SavedView) {
        let Some(base) = tab.layout.opened.as_ref().or(tab.layout.baseline.as_ref()) else {
            return;
        };
        for chart in &tab.charts {
            let id = chart.id;
            let Some(studies) = base
                .configs
                .iter()
                .find(|c| c.id == id)
                .and_then(|c| c.studies.as_ref())
            else {
                continue;
            };
            let Some(saved) = row.charts.iter().find(|c| c.id == id) else {
                continue;
            };
            let live = chart.chart.pine_instances();
            let mut next = live
                .iter()
                .chain(&saved.pine_instances)
                .chain(&studies.scripts)
                .map(|s| s.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let conflicts: Vec<_> = live
                .iter()
                .map(|s| s.id)
                .filter(|&pane| {
                    !studies.scripts.iter().any(|s| s.id == pane)
                        && saved.pine_instances.iter().any(|s| s.id == pane)
                })
                .collect();
            for pane in conflicts {
                swap_panes(row, id, pane, next);
                self.panes.push((id, pane, next));
                next = next.saturating_add(1);
            }
        }
    }

    /// Assign numbers only inside the save transaction, against the actual
    /// row being written. Another tab can have added more charts since a tick.
    pub(super) fn separate(&mut self, tab: &super::ChartWorkspace, row: &mut SavedView) {
        let Some(base) = tab.layout.opened.as_ref().or(tab.layout.baseline.as_ref()) else {
            return;
        };
        let mut next = row
            .charts
            .iter()
            .map(|c| c.id)
            .chain(row.columns.iter().flatten().map(|c| c.id))
            .chain(row.panels.iter().flat_map(|slots| slots.ids()))
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(tab.next_id);
        for chart in &tab.charts {
            let id = chart.id;
            if base.configs.iter().all(|old| old.id != id)
                && row.charts.iter().any(|other| other.id == id)
            {
                swap_charts(row, id, next);
                self.charts.push((id, next));
                next = next.saturating_add(1);
            }
        }
    }
}

fn swap_charts(row: &mut SavedView, a: u64, b: u64) {
    use crate::model::panel::slot::Content;
    let swap = |id: &mut u64| {
        if *id == a {
            *id = b;
        } else if *id == b {
            *id = a;
        }
    };
    for chart in &mut row.charts {
        swap(&mut chart.id);
    }
    for column in row.columns.iter_mut().flatten() {
        let spare = (0..)
            .find(|id| *id != a && *id != b && !column.chart_ids().contains(id))
            .unwrap();
        column.rename(a, spare);
        column.rename(b, a);
        column.rename(spare, b);
    }
    if let Some(slots) = &mut row.panels {
        for slot in &mut slots.slots {
            swap(&mut slot.active);
            for content in &mut slot.tabs {
                if let Content::Chart(id) = content {
                    swap(id);
                }
            }
        }
    }
}

/// Script IDs belong to one chart. Rows parked under a different market
/// still point to the same instance and must travel with it.
fn swap_panes(row: &mut SavedView, chart: u64, a: u64, b: u64) {
    let Some(chart) = row.charts.iter_mut().find(|c| c.id == chart) else {
        return;
    };
    let swap = |id| {
        if id == a {
            b
        } else if id == b {
            a
        } else {
            id
        }
    };
    for script in &mut chart.pine_instances {
        script.id = swap(script.id);
    }
    for market in chart.drawings.markets() {
        let mut set = chart.drawings.take(&market);
        for drawing in &mut set {
            if let Some(pane) = drawing.pane()
                && (pane == a || pane == b)
            {
                drawing.set_pane(Some(swap(pane)));
            }
        }
        chart.drawings.put(&market, set);
    }
}
