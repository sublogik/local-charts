//! The drawings this tab shares between charts: those of every layout and those of the open one.
//!
//! They are read from the store whenever it changed, and an edit is written at once, whether the
//! layout saves itself or not. A tab with no saved layout keeps what is shared "in the layout"
//! itself, under [`UNSAVED`], until the first save gives the layout an id.

use crate::model::drawings::synced::{Reach, Scope, SyncedDrawing};
use crate::model::{Drawing, DrawingCommand};
use crate::workspace::ChartWorkspace;
use crate::workspace::chart::drawing_sets::{SharedChanges, is_shared};
use local_charts_market_core::InstrumentId;
use std::collections::{HashMap, HashSet};

/// The layout of a tab that has none saved.
pub(in crate::workspace) const UNSAVED: u64 = 0;

#[derive(Default)]
pub(in crate::workspace) struct SharedDrawings {
    /// Every row in the store, and the store's count of changes when they were read.
    stored: Vec<SyncedDrawing>,
    revision: Option<i64>,
    /// What is shared within the layout this tab has not saved.
    pub(in crate::workspace) unsaved: Vec<SyncedDrawing>,
    /// Opt-in projection only. No stored drawing key is ever changed by it.
    pub(in crate::workspace) match_us_stocks: bool,
    listing_revision: u64,
    /// Raised when either the rows or the rules for showing them change.
    generation: u64,
}

impl SharedDrawings {
    pub(in crate::workspace) fn with_unsaved(unsaved: Vec<SyncedDrawing>) -> Self {
        Self {
            unsaved,
            ..Self::default()
        }
    }

    /// A shared row can be hidden by the feed preference while still
    /// present and editable in another tab.
    pub(in crate::workspace) fn contains(&self, id: u64) -> bool {
        self.unsaved
            .iter()
            .chain(&self.stored)
            .any(|row| row.id == id)
    }

    fn changed(&mut self) {
        self.generation += 1;
    }
}

impl ChartWorkspace {
    /// Copy and paste can compare the same listings independently of sync.
    pub(in crate::workspace) fn same_drawing_listing(
        &self,
        a: &InstrumentId,
        b: &InstrumentId,
    ) -> bool {
        match self.store.lock() {
            Ok(store) => {
                a.is_same_market(b) || store.drawing_listings().matches(&a.key(), &b.key())
            }
            Err(_) => crate::model::drawings::listing::same_listing(a, b),
        }
    }

    pub(in crate::workspace) fn match_shared_stock_drawings(&mut self, enabled: bool) {
        let saved = self
            .store
            .lock()
            .is_ok_and(|store| store.set_match_drawings(enabled).is_ok());
        if !saved {
            self.layout
                .report(crate::i18n::tr!("Couldn’t save the drawing sync preference.").to_owned());
            return;
        }
        self.follow_shared_drawings();
    }

    /// Puts on every chart the shared drawings it shows now. Cheap when nothing changed.
    pub fn follow_shared_drawings(&mut self) {
        if let Some(gone) = self.read_shared_drawings() {
            // Deleted by another tab or Mac. Its rows went with it; this tab keeps copies of
            // those it had read, under ids of their own, as others may keep theirs too.
            let carried = self
                .shared
                .stored
                .iter()
                .filter(|row| row.scope == Scope::Layout(gone))
                .cloned()
                .collect();
            self.become_unnamed(copied(carried));
            self.read_shared_drawings();
        }
        let layout = self.layout.active_view_id();
        let here = Scope::Layout(layout.unwrap_or(UNSAVED));
        // How far a new drawing is shared is one choice for every tab.
        self.sync_drawing_prefs();
        let new_reach = self.tools.prefs.sync;
        let generation = self.shared.generation;
        for chart in self.charts.iter_mut().filter(|chart| chart.is_market()) {
            chart
                .drawings
                .share_as(layout.unwrap_or(UNSAVED), new_reach);
            let panes: Vec<u64> = chart
                .chart
                .pine_instances()
                .iter()
                .map(|instance| instance.id)
                .collect();
            chart.drawings.follow_panes(&chart.drawing_market(), &panes);
            let key = Some((generation, chart.drawing_market(), layout));
            if chart.drawings.fed == key {
                continue;
            }
            let market = chart.drawing_market();
            let verified = if self.shared.match_us_stocks {
                self.store
                    .lock()
                    .ok()
                    .and_then(|store| store.drawing_listings().verified(&market))
            } else {
                None
            };
            let unsaved = layout.is_none().then_some(&self.shared.unsaved);
            chart.drawings.set_shared(
                self.shared
                    .stored
                    .iter()
                    .chain(unsaved.into_iter().flatten())
                    .filter(|row| {
                        row.market == market
                            || (row.drawing.pane().is_none()
                                && row.drawing.tool().is_some()
                                && verified.is_some_and(|id| id.other_feed(&row.market)))
                    })
                    .filter(|row| row.scope == Scope::Global || row.scope == here),
            );
            chart.drawings.fed = key;
        }
    }

    /// Reads the rows again if the store's changed. Reads nothing, and returns the id, when the
    /// open layout is not stored any more: what is held of it is still wanted.
    fn read_shared_drawings(&mut self) -> Option<u64> {
        let store = self.store.lock().ok()?;
        if let Some(id) = self.layout.active_view_id()
            && matches!(store.has_saved_view(id), Ok(false))
        {
            return Some(id);
        }
        let enabled = store.match_drawings_cached();
        let listings = store.drawing_listings().revision();
        if self.shared.match_us_stocks != enabled
            || (enabled && self.shared.listing_revision != listings)
        {
            self.shared.match_us_stocks = enabled;
            self.shared.listing_revision = listings;
            self.shared.changed();
        }
        let revision = store.synced_revision().ok();
        if revision != self.shared.revision
            && let Ok(rows) = store.synced_drawings()
        {
            self.shared.stored = rows;
            self.shared.revision = revision;
            self.shared.changed();
        }
        None
    }

    /// Shares the drawings `ids` of a chart as far as `reach`, or makes them the chart's own: one
    /// undo step. A group is shared as one, so its other members go with them.
    pub(in crate::workspace) fn share_drawings(
        &mut self,
        chart_id: u64,
        ids: &[u64],
        reach: Option<Reach>,
    ) {
        self.follow_shared_drawings();
        let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id) else {
            return;
        };
        let group_of = |drawing: &Drawing| drawing.filing()?.groups.first().map(|group| group.id);
        let groups: HashSet<u64> = chart
            .drawings
            .iter()
            .filter(|drawing| ids.contains(&drawing.id()))
            .filter_map(group_of)
            .collect();
        let mut next = chart.drawings.own_next_id();
        let mut commands = Vec::new();
        let mut renamed = HashMap::new();
        for drawing in chart.drawings.iter() {
            let Some(filing) = drawing.filing() else {
                continue;
            };
            let id = drawing.id();
            let asked = ids.contains(&id) || group_of(drawing).is_some_and(|g| groups.contains(&g));
            if !asked || filing.reach == reach {
                continue;
            }
            // The chart's own drawings and the shared ones are numbered apart.
            let new_id = match (is_shared(drawing), reach) {
                (false, Some(_)) => SyncedDrawing::new_id(),
                (true, None) => {
                    next += 1;
                    next - 1
                }
                _ => id,
            };
            renamed.insert(id, new_id);
            commands.push(DrawingCommand::Share { id, new_id, reach });
        }
        chart.drawings.reserve_ids(next);
        let selected: Vec<u64> = self
            .tools
            .selected_on(chart_id)
            .iter()
            .map(|id| renamed.get(id).copied().unwrap_or(*id))
            .collect();
        self.apply_drawing_commands(chart_id, commands);
        if !selected.is_empty()
            && self.tools.pending_change.is_none()
            && self
                .charts
                .iter()
                .find(|c| c.id == chart_id)
                .is_some_and(|chart| {
                    selected
                        .iter()
                        .all(|id| chart.drawings.iter().any(|d| d.id() == *id))
                })
        {
            self.tools.select(chart_id, selected);
        }
    }

    /// Writes what an edit changed of the shared drawings, and shows it on the other charts.
    /// Failure leaves all shared rows untouched. The caller can still reverse the local edit.
    pub(in crate::workspace) fn publish_shared(&mut self, changes: SharedChanges) -> bool {
        if changes.is_empty() {
            return true;
        }
        let SharedChanges { put, remove, .. } = changes;
        let (unsaved, stored): (Vec<_>, Vec<_>) = put
            .into_iter()
            .partition(|row| row.scope == Scope::Layout(UNSAVED));
        // Promotion from an unnamed layout must not discard the only copy
        // before the write commits. A move in either direction is one edit.
        let gone: Vec<u64> = remove
            .iter()
            .copied()
            .chain(unsaved.iter().map(|row| row.id))
            .filter(|id| self.shared.stored.iter().any(|row| row.id == *id))
            .collect();
        if !stored.is_empty() || !gone.is_empty() {
            let result = {
                let store = local_charts_market_core::lock::lock(&self.store);
                match (stored.is_empty(), gone.is_empty()) {
                    (false, false) => store.in_transaction(|| {
                        store.put_synced_drawings(&stored)?;
                        store.remove_synced_drawings(&gone)
                    }),
                    (true, _) => store.remove_synced_drawings(&gone),
                    (_, true) => store.put_synced_drawings(&stored),
                }
            };
            if let Err(error) = result {
                self.layout.report(crate::i18n::tr!(
                    "Couldn’t save the drawing: {error}",
                    error = error
                ));
                return false;
            }
        }
        self.shared.unsaved.retain(|row| {
            !remove.contains(&row.id) && unsaved.iter().chain(&stored).all(|new| new.id != row.id)
        });
        self.shared.unsaved.extend(unsaved);
        self.shared.changed();
        self.follow_shared_drawings();
        true
    }

    /// Called inside the transaction that copies or removes a saved layout.
    /// A read failure must abort the change, not turn it into an empty copy.
    pub(in crate::workspace) fn shared_within(
        store: &crate::store::Store,
        id: u64,
    ) -> rusqlite::Result<Vec<SyncedDrawing>> {
        Ok(store
            .synced_drawings()?
            .into_iter()
            .filter(|row| row.scope == Scope::Layout(id))
            .collect())
    }

    /// Fork the layout-scoped rows for a new unnamed tab. Both ids have to
    /// change, or editing the copy could delete a drawing in the original.
    pub(in crate::workspace) fn copy_layout_drawings(
        &self,
        saved: &mut crate::workspace::PersistedWorkspace,
    ) {
        let rows = match saved.active_view {
            // Duplicate the tab as seen, including its last known drawings
            // if a transient read error prevented refreshing the cache.
            Some(id) => self
                .shared
                .stored
                .iter()
                .filter(|row| row.scope == Scope::Layout(id))
                .cloned()
                .collect(),
            None => std::mem::take(&mut saved.shared),
        };
        saved.shared = copied(rows);
        for row in &mut saved.shared {
            row.scope = Scope::Layout(UNSAVED);
        }
    }

    /// Called within the layout transaction. A first save keeps the original
    /// shared ids, while Save a Copy creates new ids. On failure the tab keeps
    /// every unsaved drawing until the user retries.
    pub(in crate::workspace) fn write_new_layout_drawings(
        &self,
        store: &crate::store::Store,
        id: u64,
    ) -> rusqlite::Result<()> {
        let mut rows = match self.layout.active_view_id() {
            Some(previous) => copied(Self::shared_within(store, previous)?),
            None => self.shared.unsaved.clone(),
        };
        for row in &mut rows {
            row.scope = Scope::Layout(id);
        }
        if !rows.is_empty() {
            store.put_synced_drawings(&rows)?;
        }
        Ok(())
    }

    /// The tab keeps what was shared within a layout that is going, as its own unsaved ones.
    pub(in crate::workspace) fn keep_as_unsaved(&mut self, rows: Vec<SyncedDrawing>) {
        self.shared.unsaved = rows
            .into_iter()
            .map(|mut row| {
                row.scope = Scope::Layout(UNSAVED);
                row
            })
            .collect();
        self.shared.changed();
    }

    /// Forgets the unnamed tab's shared drawings: the tab shows another layout now.
    pub(in crate::workspace) fn drop_unsaved_shared(&mut self) {
        self.shared.unsaved.clear();
        self.shared.changed();
    }
}

/// The drawings of `rows` again, under ids of their own. A newer version's drawing cannot be given
/// another id, and is left out.
fn copied(rows: Vec<SyncedDrawing>) -> Vec<SyncedDrawing> {
    rows.into_iter()
        .filter(|row| row.drawing.tool().is_some())
        .map(|mut row| {
            row.id = SyncedDrawing::new_id();
            row.drawing = row.drawing.with_id(row.id);
            row
        })
        .collect()
}

#[cfg(test)]
mod tests;
