//! Saved layouts: the workspace's persisted form, its dirty state, and opening, saving, renaming and deleting layouts.

pub(in crate::workspace) mod autosave;
pub(in crate::workspace) mod session;
mod switcher;
#[cfg(test)]
mod switcher_tests;

use super::chart::Chart;
use super::chart::collection::AddChartOutcome;
use super::drawing::merge_remote_markets;
use super::layout::autosave::AutosaveState;
use super::panel::Panels;
use crate::i18n::tr;

use super::{ChartWorkspace, PersistedWorkspace, UnsavedBase};
use crate::clock::now_ms;
use crate::model::chart::layout_merge;
use crate::model::drawings::market::MarketDrawings;
use crate::model::drawings::synced::SyncedDrawing;
use crate::model::panel::record::TabPanels;
use crate::model::watchlist::{WatchlistInstrument, new_id};
use crate::model::{ChartConfig, ChartStudies, ChartSyncSettings, LayoutSnapshot, SavedView};
use crate::ui::workspace::layout_prompts::{
    self, NameOutcome, NamePrompt, PendingLayout, UnsavedChoice,
};
use eframe::egui;
use local_charts_chart_core::grid;
use local_charts_market_core::{DataSource, InstrumentId, Timeframe};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SaveMode {
    Manual,
    Autosave,
}

impl ChartWorkspace {
    pub fn persisted(&self) -> PersistedWorkspace {
        PersistedWorkspace {
            id: self.id,
            timeframe: self.shared_timeframe,
            watchlist_visible: self.watchlist_pane.is_visible(),
            watchlist_shows_detail: self.watchlist_pane.shows_detail(),
            watchlist_selected_list: self.watchlist_pane.selected_list_id(),
            charts: self.charts.iter().map(Chart::persisted).collect(),
            columns: self.columns.clone(),
            focused: self.focused,
            next_id: self.next_id,
            sync: self.sync,
            active_view: self.layout.active_view_id,
            custom_title: self.custom_title.clone(),
            link: self.link,
            unsaved: self.unsaved_base(),
            shared: self.shared.persisted(),
            start_blank: self.layout.start_blank,
            panels: self.persisted_panels(),
        }
    }

    /// Duplicate the chart state the user sees, including unsaved edits, without
    /// inheriting autosave to the source layout or following its tab link group.
    pub(crate) fn duplicate_snapshot(&mut self) -> PersistedWorkspace {
        self.follow_shared_drawings();
        let mut saved = self.persisted();
        self.copy_layout_drawings(&mut saved);
        saved.active_view = None;
        // It is no slot of the layout the original left.
        if let Some(panels) = &mut saved.panels {
            (panels.home, panels.home_layout) = (None, None);
        }
        saved.link = None;
        saved.unsaved = None;
        saved.start_blank = true;
        saved
    }

    /// What the unsaved edits started from, for the session to keep; `None` when there are none.
    fn unsaved_base(&self) -> Option<UnsavedBase> {
        let layout = self
            .layout
            .baseline
            .as_ref()
            .filter(|_| self.fingerprint_changed())
            .cloned();
        // An absent chart cannot report a dirty drawing. A restart still
        // needs its original set to distinguish a concurrent edit from a close.
        let removed = layout.as_ref().is_some_and(|base| {
            base.configs
                .iter()
                .any(|old| self.charts.iter().all(|c| c.id != old.id))
        });
        let drawings = (removed || self.drawings_dirty()).then(|| {
            self.layout
                .saved_drawings
                .iter()
                .map(|(chart, drawings)| (*chart, drawings.clone()))
                .collect()
        });
        let opened = self.layout.opened.clone();
        let ids = self.layout.ids.clone();
        (layout.is_some() || drawings.is_some() || opened.is_some() || !ids.is_empty()).then_some(
            UnsavedBase {
                layout,
                drawings,
                opened,
                ids,
            },
        )
    }

    /// The baseline of a tab restored from the session. Edits that were not saved stay unsaved,
    /// and what the open layout has gained since (another Mac, another tab) is merged in.
    pub(super) fn restore_baseline(
        &mut self,
        unsaved: Option<UnsavedBase>,
        mut saved: Option<SavedView>,
    ) {
        self.layout.opened = None;
        self.layout.seen_stamp = None;
        let has_unsaved_layout = unsaved.as_ref().is_some_and(|u| u.layout.is_some());
        let has_unsaved_drawings = unsaved.as_ref().is_some_and(|u| u.drawings.is_some());
        if !has_unsaved_layout {
            self.layout.baseline = Some(self.layout_snapshot());
        }
        if !has_unsaved_drawings {
            self.layout.saved_drawings = self
                .charts
                .iter()
                .map(|chart| (chart.id, chart.stored_drawings()))
                .collect();
        }
        if let Some(UnsavedBase {
            layout,
            drawings,
            opened,
            ids,
        }) = unsaved
        {
            if let Some(view) = saved.as_mut() {
                ids.project(view);
                self.layout.ids = ids;
            }
            self.layout.opened = opened;
            if let Some(mut layout) = layout {
                self.complete_studies(&mut layout, saved.as_ref());
                self.layout.baseline = Some(layout);
            }
            if let Some(drawings) = drawings {
                self.layout.saved_drawings = drawings.into_iter().collect();
            }
        }
        if let Some(view) = saved.as_mut() {
            self.layout.ids.clone().separate_panes(self, view);
            self.merge_saved_panels(view);
            let _ = self.merge_saved_drawings(view);
        }
    }

    /// A base stored by a build that did not compare indicators and scripts holds none. They
    /// come from the saved layout's row, which is what was saved; for a chart it does not hold,
    /// or a tab with no layout, from the chart as it is now.
    fn complete_studies(&self, base: &mut LayoutSnapshot, saved: Option<&SavedView>) {
        if base.configs.iter().all(|config| config.studies.is_some()) {
            return;
        }
        let now = self.layout_snapshot();
        for config in base.configs.iter_mut().filter(|c| c.studies.is_none()) {
            let row = saved
                .iter()
                .flat_map(|view| &view.charts)
                .find(|chart| chart.id == config.id);
            config.studies = match row {
                Some(row) => {
                    let (indicators, scripts) = row.opened_studies();
                    Some(ChartStudies::new(indicators, &scripts))
                }
                None => now
                    .configs
                    .iter()
                    .find(|other| other.id == config.id)
                    .and_then(|other| other.studies.clone()),
            };
        }
    }

    pub fn layout_snapshot(&self) -> LayoutSnapshot {
        LayoutSnapshot {
            timeframe: self.shared_timeframe,
            configs: self
                .charts
                .iter()
                .map(|chart| ChartConfig {
                    id: chart.id,
                    symbol: chart.symbol.clone(),
                    source: chart.source,
                    timeframe: chart.own_timeframe,
                    scale_mode: chart.scale_mode,
                    scale_inverted: chart.scale_inverted,
                    price_bar_ratio: chart.chart.saved_viewport().price_bar_ratio,
                    session: chart.session,
                    dividend_adjusted: chart.adjustment.requested,
                    extended_days: chart.extended_days,
                    continuous_adjustment: chart.continuous_adjustment,
                    close_basis: chart.close_basis,
                    appearance: chart.chart.appearance(),
                    card: chart.card,
                    overlays: chart.overlays.clone(),
                    studies: Some(ChartStudies::new(
                        chart.indicators.clone(),
                        chart.chart.pine_instances(),
                    )),
                })
                .collect(),
            columns: self
                .columns
                .iter()
                .map(|column| column.chart_ids().to_vec())
                .collect(),
            sizes: grid::sizes(&self.columns),
            sync: self.sync,
            panels: self.panels.fingerprint(),
        }
    }

    /// Whether the tab holds anything the saved layout does not: what "(unsaved)" says, what the
    /// "save changes?" question asks about and what Autosave writes. Zoom, pane heights and
    /// folding, focus and watchlist edits do not count, nor do shared drawings, which are stored
    /// as they are made.
    pub fn is_dirty(&self) -> bool {
        self.fingerprint_changed() || self.drawings_dirty()
    }

    /// Whether the charts, their arrangement, settings or indicators differ from the last save.
    /// Compares in place without allocating a full `LayoutSnapshot` each frame.
    fn fingerprint_changed(&self) -> bool {
        self.layout
            .baseline
            .as_ref()
            .is_some_and(|baseline| !self.matches_snapshot(baseline))
    }

    pub(in crate::workspace) fn matches_snapshot(&self, baseline: &LayoutSnapshot) -> bool {
        if self.shared_timeframe != baseline.timeframe
            || self.sync != baseline.sync
            || self.charts.len() != baseline.configs.len()
            || self.columns.len() != baseline.columns.len()
        {
            return false;
        }
        for (chart, config) in self.charts.iter().zip(&baseline.configs) {
            let studies_match = config.studies.as_ref().is_some_and(|studies| {
                studies.matches(&chart.indicators, chart.chart.pine_instances())
            });
            if chart.id != config.id
                || chart.symbol != config.symbol
                || chart.source != config.source
                || chart.own_timeframe != config.timeframe
                || chart.scale_mode != config.scale_mode
                || chart.scale_inverted != config.scale_inverted
                || chart.chart.saved_viewport().price_bar_ratio != config.price_bar_ratio
                || chart.session != config.session
                || chart.adjustment.requested != config.dividend_adjusted
                || chart.extended_days != config.extended_days
                || chart.continuous_adjustment != config.continuous_adjustment
                || chart.close_basis != config.close_basis
                || chart.chart.appearance() != config.appearance
                || chart.card != config.card
                || chart.overlays != config.overlays
                || !studies_match
            {
                return false;
            }
        }
        for (column, saved_col) in self.columns.iter().zip(&baseline.columns) {
            if column.chart_ids() != saved_col.as_slice() {
                return false;
            }
        }
        if grid::sizes(&self.columns) != baseline.sizes {
            return false;
        }
        self.panels.fingerprint() == baseline.panels
    }

    pub fn mark_clean(&mut self) {
        self.set_baseline();
    }

    /// Records the layout as saved: its fingerprint, and the drawings it holds.
    pub(super) fn set_baseline(&mut self) {
        self.layout.opened = None;
        self.layout.baseline = Some(self.layout_snapshot());
        self.layout.seen_stamp = None;
        self.layout.saved_drawings = self
            .charts
            .iter()
            .map(|chart| (chart.id, chart.stored_drawings()))
            .collect();
    }

    /// Merges the stored layout in when a saved layout has been written since this tab last looked.
    /// Merging the same row again changes nothing, so no other write needs it.
    pub(super) fn follow_stored_layout(&mut self) {
        let stamp = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.layouts_stamp());
        if stamp.is_none() || stamp != self.layout.seen_stamp {
            let view = self.active_view();
            self.layout.autosave_on = view.as_ref().is_some_and(|v| v.autosave == Some(true));
            if let Some(mut view) = view {
                self.layout.ids.project(&mut view);
                self.layout.ids.clone().separate_panes(self, &mut view);
                self.merge_saved_panels(&view);
                let _ = self.merge_saved_drawings(&view);
                self.layout.active_view_name = Some(view.name);
            }
            self.layout.seen_stamp = stamp;
        }
    }

    /// Brings what the open layout's stored row holds into the live charts: another tab on the
    /// layout saved it, or iCloud Sync merged another Mac's edit into it. Loses nothing drawn here
    /// since the last save, and writes nothing back. A save does this first: a tab that wrote its
    /// own lists over the row would delete what it never saw, and sync would carry that on.
    pub fn merge_stored_layout(&mut self) {
        if let Some(mut view) = self.active_view() {
            self.layout.ids.project(&mut view);
            self.layout.ids.clone().separate_panes(self, &mut view);
            self.merge_saved_panels(&view);
            let _ = self.merge_saved_drawings(&view);
            self.layout.active_view_name = Some(view.name);
        }
    }

    /// Takes the slots another tab on the layout saved, unless this one changed its own since: a
    /// tab that opened the layout before it had panels would save it without them.
    fn merge_saved_panels(&mut self, view: &SavedView) {
        let Some(stored) = &view.panels else {
            return;
        };
        self.layout.now_holds_panels();
        let theirs = Panels::fingerprint_of(stored);
        let base = self.layout.baseline.as_ref().and_then(|b| b.panels.clone());
        if theirs == base || self.panels.fingerprint() != base {
            return;
        }
        let clean = !self.fingerprint_changed();
        let columns = view.columns.as_deref().unwrap_or_default();
        self.adopt_slots(stored.clone(), columns);
        if let Some(baseline) = &mut self.layout.baseline {
            baseline.panels = theirs;
        }
        if clean {
            self.layout.baseline = Some(self.layout_snapshot());
        }
    }

    /// Rows on panes that only the other tab knows must stay in the layout,
    /// outside this chart's live drawings and its script-removal undo buffer.
    /// A manual Save still writes exactly what this tab shows.
    fn merge_saved_drawings(&mut self, view: &SavedView) -> Vec<(u64, MarketDrawings)> {
        let mut unseen = Vec::new();
        // What this tab adds from now on takes no number another tab's additions have.
        self.reserve_ids(view.charts.iter().map(|chart| chart.id));
        self.reserve_ids(view.columns.iter().flatten().map(|column| column.id));
        for saved in &view.charts {
            // Added here and added elsewhere under the same number: two charts.
            let added_here = self
                .layout
                .baseline
                .as_ref()
                .is_some_and(|base| base.configs.iter().all(|config| config.id != saved.id));
            if added_here {
                continue;
            }
            let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == saved.id) else {
                continue;
            };
            let scripts = saved.pine_instances.iter().map(|script| script.id).max();
            chart.chart.skip_instance_ids(scripts.unwrap_or(0));
            let live = chart.chart.pine_instances();
            let missing = |drawing: &crate::model::Drawing| {
                drawing.pane().is_some_and(|pane| {
                    !live.iter().any(|script| script.id == pane)
                        && saved.pine_instances.iter().any(|script| script.id == pane)
                })
            };
            let detached = saved.drawings.all().any(missing);
            let empty = MarketDrawings::default();
            let base = self.layout.saved_drawings.get(&chart.id).unwrap_or(&empty);
            if !detached && *base == saved.drawings {
                continue;
            }
            let mut remote = saved.drawings.clone();
            // As the chart will hold them, or rows merged elsewhere would read as an edit here.
            remote.normalize();
            if *base == remote && !detached {
                continue;
            }
            let local = chart.stored_drawings();
            // Resolve new drawing id collisions against the whole row first.
            let mut merged = merge_remote_markets(base, &local, &remote);
            if detached {
                let mut kept = MarketDrawings::default();
                for market in remote.markets() {
                    let (hidden, shown) = remote.take(&market).into_iter().partition(missing);
                    kept.put(&market, hidden);
                    remote.put(&market, shown);
                }
                for market in merged.markets() {
                    let mut rows = merged.take(&market);
                    rows.retain(|d| !missing(d));
                    merged.put(&market, rows);
                }
                unseen.push((chart.id, kept));
            }
            if merged != local {
                chart.set_stored_drawings(merged);
            }
            self.layout.saved_drawings.insert(chart.id, remote);
        }
        unseen
    }

    /// Whether a drawing only this tab holds differs from the last save: one of a chart's own, or,
    /// on a tab with no saved layout, one shared within it.
    fn drawings_dirty(&self) -> bool {
        let own = self.charts.iter().any(|chart| self.redrawn(chart));
        own || (self.layout.active_view_id.is_none()
            && !self.shared.unsaved.is_empty()
            && !self.drawings_are_at_home())
    }

    /// Whether `chart`'s own drawings differ from the last save.
    fn redrawn(&self, chart: &Chart) -> bool {
        let none = MarketDrawings::default();
        let saved = self.layout.saved_drawings.get(&chart.id).unwrap_or(&none);
        !chart.stored_drawings_are(saved)
    }

    pub(super) fn load_saved_views(&self) -> Vec<SavedView> {
        self.store
            .lock()
            .map(|store| store.layouts())
            .unwrap_or_default()
    }

    /// Read the cached previews only while the saved layout switcher is open.
    pub(super) fn layout_index(
        &self,
    ) -> std::sync::Arc<crate::store::chart::saved_view::LayoutIndex> {
        self.store
            .lock()
            .map(|store| store.layout_index())
            .unwrap_or_default()
    }

    pub(super) fn active_view(&self) -> Option<SavedView> {
        let id = self.layout.active_view_id?;
        self.store.lock().ok()?.saved_view(id)
    }

    /// The most recently opened (or saved) layout, or the newest one when none has been opened on
    /// this device yet (e.g. freshly imported or synced from another Mac).
    fn last_saved_view(&self) -> Option<SavedView> {
        self.load_saved_views().into_iter().max_by_key(|view| {
            (
                view.last_opened_at_ms.is_some(),
                view.last_opened_at_ms.unwrap_or(view.created_at_ms),
                view.created_at_ms,
            )
        })
    }

    /// When a market is opened into an empty unnamed tab, loads it into the last-used saved layout
    /// (mirroring TradingView) instead of a blank unnamed workspace. Returns `None` when the tab
    /// already has charts/a layout or no saved layouts exist.
    pub(in crate::workspace) fn open_in_last_layout(
        &mut self,
        instrument: &InstrumentId,
        ctx: &egui::Context,
    ) -> Option<AddChartOutcome> {
        if !self.is_blank() || self.layout.active_view_id.is_some() || self.layout.start_blank {
            return None;
        }
        let view = self.last_saved_view()?;
        self.restore_saved_view(&view, ctx);
        let opened = self.layout_snapshot();
        let retarget = if instrument.source == DataSource::CoinMarketCap {
            // CoinMarketCap gauges neither lead nor follow normal price charts: only retarget an
            // existing gauge in the layout, never displace a price pane.
            self.charts
                .iter()
                .find(|chart| chart.is_market() && chart.source == DataSource::CoinMarketCap)
                .map(|chart| chart.id)
        } else {
            self.linked_target(instrument.source)
                .or_else(|| self.symbol_leader())
        };
        let chart_id =
            if let Some(existing) = self.charts.iter().find(|chart| {
                InstrumentId::new(chart.source, &chart.symbol).is_same_market(instrument)
            }) {
                let id = existing.id;
                self.focus_chart(id);
                if self.sync.symbol && instrument.source != DataSource::CoinMarketCap {
                    self.follow_symbol(id, ctx);
                }
                id
            } else if let Some(target_id) = retarget {
                let item = WatchlistInstrument::from_market(
                    instrument.source,
                    &instrument.symbol,
                    &instrument.symbol,
                );
                if let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == target_id) {
                    chart.replace_market(&item);
                }
                self.market_changed(target_id, ctx);
                if self.sync.symbol && instrument.source != DataSource::CoinMarketCap {
                    self.follow_symbol(target_id, ctx);
                }
                target_id
            } else {
                self.add_chart_with_symbol(&instrument.symbol, instrument.source, ctx);
                self.charts.last().map_or(0, |chart| chart.id)
            };
        // Clean baseline so opening an asset in the last layout does not look unsaved or trigger
        // Autosave to overwrite the layout's saved symbol until the user makes a change.
        self.set_baseline();
        if self.layout.baseline.as_ref() != Some(&opened) {
            self.layout.opened = Some(opened);
        }
        self.layout.autosave = AutosaveState::default();
        Some(AddChartOutcome {
            chart_id,
            created: true,
        })
    }

    /// The toolbar menu's "Save": save in place, or ask for a name the first time.
    pub(super) fn request_save(&mut self, ctx: &egui::Context) {
        if self.layout.active_view_id.is_some() {
            self.save_active(SaveMode::Manual);
        } else {
            self.open_name_prompt(NamePrompt::Save { then: None }, ctx);
        }
    }

    /// The Save shortcut (⌘S / Ctrl+S) and any app-level save.
    pub fn save_layout(&mut self, ctx: &egui::Context) {
        self.request_save(ctx);
    }

    pub(super) fn open_name_prompt(&mut self, prompt: NamePrompt, ctx: &egui::Context) {
        let base = self.layout.active_view_name.clone();
        self.layout.prompt_name = match &prompt {
            NamePrompt::Copy | NamePrompt::Panels => tr!(
                "{name} copy",
                name = base.as_deref().unwrap_or(tr!("My Chart"))
            ),
            NamePrompt::Rename { original, .. } => original.clone(),
            NamePrompt::Template => base.unwrap_or_default(),
            NamePrompt::Save { .. } => String::new(),
        };
        self.layout.prompt_focus = true;
        self.layout.prompt = Some(prompt);
        ctx.request_repaint();
    }

    fn close_name_prompt(&mut self) {
        self.layout.prompt = None;
        self.layout.prompt_name.clear();
    }

    /// A save requested by the user or before changing layouts reports a failure in the tab.
    pub(super) fn save_active(&mut self, mode: SaveMode) -> bool {
        let written = self.write_active(mode);
        if let Err(error) = &written {
            self.report_unsaved(error);
        }
        written.is_ok()
    }

    /// Manual saves write what the user sees. Autosave only writes what this tab changed,
    /// including when a close or quit forces it to run before the debounce expires.
    fn write_active(&mut self, mode: SaveMode) -> Result<(), String> {
        let autosave = mode == SaveMode::Autosave;
        if autosave {
            self.layout.autosave.due = None;
            if self.layout.active_view_id.is_none() || !self.is_dirty() {
                return Ok(());
            }
        }
        let mut ids = self.layout.ids.clone();
        let written = self.edit_view(autosave, |tab, stored| {
            ids.project(stored);
            if autosave {
                ids.separate(tab, stored);
                ids.separate_panes(tab, stored);
            }
            tab.layout.active_view_name = Some(stored.name.clone());
            tab.merge_saved_panels(stored);
            let unseen = tab.merge_saved_drawings(stored);
            let mut view = tab.build_view(
                stored.id,
                stored.name.clone(),
                stored.created_at_ms,
                Some(now_ms()),
                stored.autosave,
            );
            if autosave
                && let Some(base) = tab.layout.opened.as_ref().or(tab.layout.baseline.as_ref())
            {
                view = layout_merge::merged(
                    base,
                    &tab.layout_snapshot(),
                    view,
                    stored,
                    &tab.layout.saved_drawings,
                );
                for (id, mut kept) in unseen {
                    let Some(chart) = view.charts.iter_mut().find(|c| c.id == id) else {
                        continue;
                    };
                    for market in kept.markets() {
                        let mut rows = chart.drawings.take(&market);
                        rows.extend(kept.take(&market).into_iter().filter(|d| {
                            chart.pine_instances.iter().any(|s| Some(s.id) == d.pane())
                        }));
                        chart.drawings.put(&market, rows);
                    }
                }
            }
            ids.unproject(&mut view);
            *stored = view;
        });
        if autosave {
            self.layout.autosave.failed = written.is_err();
        }
        // Autosave may have been switched off while waiting. Keep the manual edits dirty.
        if written? {
            self.layout.ids = ids;
            self.mark_clean();
            self.layout.autosave = AutosaveState::default();
        }
        Ok(())
    }

    /// The alert that the open layout could not be saved.
    fn report_unsaved(&mut self, error: &str) {
        self.layout.error = Some(tr!(
            "Couldn’t save “{layout}”: {error}",
            layout = self.shown_layout_name(),
            error = error
        ));
    }

    fn shown_layout_name(&self) -> String {
        self.layout
            .active_view_name
            .clone()
            .unwrap_or_else(|| tr!("Unnamed").to_owned())
    }

    /// First save of an unnamed layout (or a copy): mints a new identity.
    pub(super) fn save_named(&mut self, name: String, autosave: Option<bool>) -> bool {
        let view = self.build_view(new_id(), name, now_ms(), Some(now_ms()), autosave);
        self.save_new(view)
    }

    /// Saves `view`, a new layout made of what the tab shows, and has the tab be on it.
    pub(super) fn save_new(&mut self, view: SavedView) -> bool {
        let (id, name, holds_panels) = (view.id, view.name.clone(), view.panels.is_some());
        match self.insert_view(view) {
            Ok(()) => {
                self.empty_page.data = None;
                self.layout.ids = Default::default();
                self.layout.active_view_id = Some(id);
                self.layout.active_view_name = Some(name);
                self.layout.holds_panels = holds_panels;
                self.layout.start_blank = false;
                self.settle_as_own_layout();
                self.drop_unsaved_shared();
                self.follow_shared_drawings();
                self.mark_clean();
                self.layout.autosave = AutosaveState::default();
                true
            }
            Err(error) => {
                self.layout.error = Some(tr!("Couldn’t save the layout: {error}", error = error));
                false
            }
        }
    }

    /// Captures the live layout into a `SavedView` (without persisting it).
    pub(super) fn build_view(
        &self,
        id: u64,
        name: String,
        created_at_ms: i64,
        last_opened_at_ms: Option<i64>,
        autosave: Option<bool>,
    ) -> SavedView {
        let persisted = self.persisted();
        SavedView {
            id,
            name,
            timeframe: persisted.timeframe,
            created_at_ms,
            charts: persisted.charts,
            columns: Some(persisted.columns),
            candle_count: self
                .resolved_focused_id()
                .and_then(|id| self.charts.iter().find(|chart| chart.id == id))
                .map_or(0, |chart| chart.chart.visible_candles() as i64),
            last_opened_at_ms,
            autosave,
            sync: persisted.sync,
            panels: (!self.panels.slots.is_plain()).then(|| self.panels.slots.clone()),
        }
    }

    fn insert_view(&self, view: SavedView) -> Result<(), String> {
        let store = self.store.lock().map_err(|error| error.to_string())?;
        let id = view.id;
        // Never commit a named layout without its drawings. The first save
        // and Save a Copy must leave the previous tab usable on any failure.
        store
            .in_transaction(|| {
                store.put_layout(view)?;
                self.write_new_layout_drawings(&store, id, self.sharing_layout())
            })
            .map_err(|error: rusqlite::Error| error.to_string())
    }

    /// Edits the open layout's stored row.
    pub(super) fn update_active_view(
        &mut self,
        edit: impl FnOnce(&mut SavedView),
    ) -> Result<(), String> {
        self.edit_view(false, |_, view| edit(view)).map(|_| ())
    }

    /// Read the name, Autosave choice, drawings and chart settings under the write lock.
    /// Another writer can still change any of them while this tab waits for the lock.
    fn edit_view(
        &mut self,
        autosave_only: bool,
        edit: impl FnOnce(&mut Self, &mut SavedView),
    ) -> Result<bool, String> {
        let id = self.layout.active_view_id;
        let shared = self.store.clone();
        let store = shared.lock().map_err(|error| error.to_string())?;
        store
            .in_transaction(|| -> rusqlite::Result<bool> {
                let id = id.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                let mut view = store.saved_view_for_edit(id)?;
                if autosave_only && view.autosave != Some(true) {
                    return Ok(false);
                }
                edit(self, &mut view);
                store.put_layout(view)?;
                Ok(true)
            })
            .map_err(|error| error.to_string())
    }

    /// The menu's "open": write an autosave layout first, ask over unsaved changes, or apply.
    pub(super) fn request_open_saved_view(&mut self, id: u64, ctx: &egui::Context) {
        self.request_pending_layout(PendingLayout::Open(id), ctx);
    }

    /// The menu's "New layout": flush autosave or ask over unsaved changes, then start a clean
    /// unnamed layout on the focused market (or empty if none).
    pub(super) fn request_new_layout(&mut self, ctx: &egui::Context) {
        self.request_pending_layout(PendingLayout::New, ctx);
    }

    fn request_pending_layout(&mut self, pending: PendingLayout, ctx: &egui::Context) {
        if !self.flush_autosave() {
            return;
        }
        // Autosave may have been switched off while we waited to write.
        if self.is_dirty() {
            self.layout.pending = Some(pending);
            ctx.request_repaint();
        } else {
            self.apply_pending_layout(pending, ctx);
        }
    }

    fn apply_pending_layout(&mut self, pending: PendingLayout, ctx: &egui::Context) {
        match pending {
            PendingLayout::Open(id) => self.apply_saved_view_by_id(id, ctx),
            PendingLayout::New => self.reset_to_new_layout(ctx),
            PendingLayout::Template(id) => self.apply_template(id, ctx),
        }
    }

    fn reset_to_new_layout(&mut self, ctx: &egui::Context) {
        let kept = self.focused_market_chart().map(Chart::market_state);
        self.charts.clear();
        self.columns.clear();
        self.clear_panels();
        self.shared_timeframe = Timeframe::DAY_1;
        self.focused = None;
        self.replay.forget_source_chart();
        self.sync = ChartSyncSettings::default();
        self.sync_hub.reset();
        self.drop_rulers();
        self.forget_replaced_charts();
        self.layout.clear_active_view();
        self.layout.start_blank = true;
        self.drop_unsaved_shared();
        if let Some(market) = kept {
            let id = self.fresh_id();
            let mut chart = self.new_chart(id, market.symbol, market.source, ctx);
            chart.chart.set_title(market.title);
            chart.image_url = market.image_url;
            chart.pm_series = market.pm_series;
            if !chart.pm_series.is_empty() {
                chart.fetch(Timeframe::DAY_1, ctx);
            }
            self.charts.push(chart);
            self.place_in_grid(id);
            self.focused = Some(id);
        }
        self.follow_shared_drawings();
        self.set_baseline();
        self.layout.autosave = AutosaveState::default();
    }

    fn apply_saved_view_by_id(&mut self, id: u64, ctx: &egui::Context) {
        let Some(view) = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.saved_view(id))
        else {
            self.layout.report(switcher::unavailable());
            return;
        };
        self.apply_saved_view(&view, ctx);
    }

    /// Copies the current layout (unsaved changes included) under a new identity; the original
    /// stays as it was saved.
    fn copy_layout(&mut self, name: String) {
        let autosave = self.active_view().and_then(|view| view.autosave);
        self.save_named(name, autosave);
    }

    /// The open layout is no more: the tab keeps its charts, and what was shared within the
    /// layout, and is one with no saved layout.
    pub(in crate::workspace) fn become_unnamed(&mut self, carried: Vec<SyncedDrawing>) {
        self.layout.clear_active_view();
        self.layout.autosave = AutosaveState::default();
        self.keep_as_unsaved(carried);
    }

    /// Drops everything that refers to a chart or its drawings by id. A layout's ids start over,
    /// so a selection, a pending question or an open dialog would land on another chart's.
    fn forget_replaced_charts(&mut self) {
        self.tools.forget_charts();
        self.context.forget_charts();
        self.history.clear();
        self.script_setups.clear();
        self.selected_indicator = None;
        self.settings_chart = None;
        self.script_popover = None;
        self.scope_memory = Default::default();
        self.overlay_popover = None;
        self.removing_chart = None;
        self.applying_preset = None;
        self.grid_resize = None;
    }

    /// Rebuilds the workspace's charts, grid and active-layout identity from `view`, without
    /// setting the dirty baseline or touching `last_opened_at_ms`.
    fn restore_saved_view(&mut self, view: &SavedView, ctx: &egui::Context) {
        self.charts.clear();
        for saved in &view.charts {
            self.charts
                .push(Chart::from_session(saved.clone(), view.timeframe));
        }
        self.shared_timeframe = view.timeframe;
        let chart_ids: Vec<u64> = self.charts.iter().map(|chart| chart.id).collect();
        self.reserve_ids(chart_ids.iter().copied());
        self.clear_panels();
        let panels = view.panels.clone().map(|slots| TabPanels {
            slots,
            ..TabPanels::default()
        });
        let places = self.take_panels(panels, &chart_ids);
        self.columns = grid::resolved(view.columns.as_deref(), &places, &mut self.next_id);
        self.settle_slots();
        // A stack can cover a market from the first frame. Keep its history pending
        // until it is revealed, just as a restored session does for a hidden tab.
        self.rouse_charts();
        for chart in self.charts.iter_mut().filter(|chart| !chart.resting) {
            chart.fetch(chart.timeframe_in(view.timeframe), ctx);
        }
        self.focused = self.first_shown();
        self.replay.forget_source_chart();
        // The saved charts already carry the timeframes that go with these settings.
        self.sync = view.sync;
        self.sync_hub.reset();
        self.drop_rulers();
        self.forget_replaced_charts();
        self.layout.set_active_view(view);
        self.layout.start_blank = false;
        self.drop_unsaved_shared();
        self.follow_shared_drawings();
        self.take_library_scripts();
    }

    /// Rebuilds the workspace from a saved layout; the one place a layout is applied.
    fn apply_saved_view(&mut self, view: &SavedView, ctx: &egui::Context) {
        self.restore_saved_view(view, ctx);
        self.set_baseline();
        self.layout.autosave = AutosaveState::default();
        let _ = self.update_active_view(|opened| opened.last_opened_at_ms = Some(now_ms()));
    }

    /// What the toolbar does for the open layout each frame, for a tab that has no toolbar.
    pub(super) fn tend_layout(&mut self, ctx: &egui::Context) {
        self.follow_stored_layout();
        self.follow_shared_drawings();
        self.show_layout_sheets(ctx);
    }

    // MARK: Templates

    /// Keeps what the tab shows as a template: a start for other layouts, without drawings, which
    /// are about the markets of this one.
    pub(super) fn save_as_template(&mut self, name: String) {
        let mut view = self.build_view(new_id(), name, now_ms(), None, None);
        for chart in &mut view.charts {
            chart.drawings = Default::default();
        }
        let saved = self
            .store
            .lock()
            .map_err(|error| error.to_string())
            .and_then(|store| {
                store
                    .put_layout_template(&view)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = saved {
            self.layout
                .report(tr!("Couldn’t save the template: {error}", error = error));
        } else if self.layout.switcher.is_some() {
            self.layout.switcher = Some(crate::ui::workspace::layout_switcher::State::templates(
                Some(view.id),
            ));
        }
    }

    pub(super) fn request_template(&mut self, id: u64, ctx: &egui::Context) {
        self.request_pending_layout(PendingLayout::Template(id), ctx);
    }

    /// Fills the tab from a template, as a new layout with no name yet.
    fn apply_template(&mut self, id: u64, ctx: &egui::Context) {
        let template = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.layout_template(id));
        let Some(template) = template else {
            self.layout.report(switcher::unavailable());
            return;
        };
        self.restore_saved_view(&template, ctx);
        self.layout.clear_active_view();
        self.layout.start_blank = true;
        self.layout.autosave = AutosaveState::default();
        self.drop_unsaved_shared();
        self.follow_shared_drawings();
        self.set_baseline();
    }

    fn delete_template(&mut self, confirmed: &SavedView) {
        let deleted = self
            .store
            .lock()
            .map_err(|error| error.to_string())
            .and_then(|store| {
                store
                    .in_transaction(|| {
                        let id = confirmed.id;
                        if store.layout_template(id).as_ref() != Some(confirmed) {
                            return Err(rusqlite::Error::QueryReturnedNoRows);
                        }
                        store.delete_layout_template(id)
                    })
                    .map_err(|error| match error {
                        rusqlite::Error::QueryReturnedNoRows => switcher::unavailable(),
                        error => error.to_string(),
                    })
            });
        if let Err(error) = deleted {
            self.layout
                .report(tr!("Couldn’t delete the template: {error}", error = error));
        } else if let Some(state) = &mut self.layout.switcher {
            *state = crate::ui::workspace::layout_switcher::State::templates(None);
        }
    }

    /// The question of a tab that could not save before closing, the error alert, the name prompt
    /// and the "save changes?" question, one at a time.
    pub(super) fn show_layout_sheets(&mut self, ctx: &egui::Context) {
        if let Some(error) = &self.layout.close_failed {
            let answer = layout_prompts::show_close_failed(ctx, &self.shown_layout_name(), error);
            if let Some(close) = answer {
                self.layout.close_failed = None;
                self.layout.close_anyway = close;
            }
            return;
        }
        if let Some(message) = self.layout.error.clone() {
            if layout_prompts::show_error(ctx, &message) {
                self.layout.error = None;
            }
            return;
        }
        if let Some(prompt) = self.layout.prompt.as_ref() {
            let mut focus = std::mem::take(&mut self.layout.prompt_focus);
            let mut name = std::mem::take(&mut self.layout.prompt_name);
            let outcome = layout_prompts::show_name(ctx, prompt, &mut name, &mut focus);
            self.layout.prompt_name = name;
            self.layout.prompt_focus = focus;
            match outcome {
                Some(NameOutcome::Confirm(name)) => {
                    let prompt = prompt.clone();
                    self.close_name_prompt();
                    match prompt {
                        NamePrompt::Save { then } => {
                            if self.save_named(name, None)
                                && let Some(pending) = then
                            {
                                self.layout.pending = None;
                                self.apply_pending_layout(pending, ctx);
                            }
                        }
                        NamePrompt::Panels => self.save_apart_and_change(name, ctx),
                        NamePrompt::Template => self.save_as_template(name),
                        NamePrompt::Copy => self.copy_layout(name),
                        NamePrompt::Rename { id, original } => {
                            self.rename_layout(id, &original, name)
                        }
                    }
                }
                Some(NameOutcome::Cancel) => {
                    self.close_name_prompt();
                    self.drop_panel_question();
                    self.layout.pending = None;
                }
                None => {}
            }
            return;
        }
        let Some(pending) = self.layout.pending else {
            self.show_layout_switcher(ctx);
            return;
        };
        let name = self.shown_layout_name();
        match layout_prompts::show_unsaved(ctx, &name) {
            Some(UnsavedChoice::Save) => {
                if self.layout.active_view_id.is_none() {
                    // The first save needs a name; switching follows it.
                    self.open_name_prompt(
                        NamePrompt::Save {
                            then: Some(pending),
                        },
                        ctx,
                    );
                } else if self.save_active(SaveMode::Manual) {
                    self.layout.pending = None;
                    self.apply_pending_layout(pending, ctx);
                }
            }
            Some(UnsavedChoice::Discard) => {
                self.layout.pending = None;
                self.apply_pending_layout(pending, ctx);
            }
            Some(UnsavedChoice::Cancel) => self.layout.pending = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::pine::PineAlertSubscription;
    use crate::model::{Drawing, DrawingCommand};
    use crate::workspace::test_support::{
        chart_with_drawings, drawing_ids, empty_workspace, rectangle, unreadable,
    };
    use local_charts_market_core::lock::lock;
    use local_charts_market_core::{DataSource, InstrumentId};

    /// What another Mac's edit looks like once iCloud Sync has stored it: the saved layout's
    /// drawings for one chart replaced.
    fn store_remote_drawings(workspace: &ChartWorkspace, chart: u64, drawings: Vec<Drawing>) {
        let mut views = workspace.load_saved_views();
        for view in &mut views {
            for saved in view.charts.iter_mut().filter(|saved| saved.id == chart) {
                let market = InstrumentId::new(saved.source, &saved.symbol).key();
                saved.drawings.put(&market, drawings.clone());
            }
        }
        workspace
            .store
            .lock()
            .unwrap()
            .replace_saved_views(&views)
            .unwrap();
    }

    fn live_ids(workspace: &ChartWorkspace, chart: u64) -> Vec<u64> {
        drawing_ids(workspace, chart)
    }

    #[test]
    fn unreadable_drawings_arriving_in_an_open_layout_survive_the_next_autosave() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        store_remote_drawings(
            &workspace,
            chart,
            vec![rectangle(1, 100), unreadable(50), unreadable(51)],
        );
        workspace.merge_stored_layout();
        store_remote_drawings(
            &workspace,
            chart,
            vec![
                rectangle(1, 100),
                unreadable(50),
                unreadable(51),
                unreadable(52),
            ],
        );
        workspace.merge_stored_layout();

        let stored_ids = |drawings: &[Drawing]| -> Vec<u64> {
            drawings.iter().map(Drawing::stored_id).collect()
        };
        let live = &workspace
            .charts
            .iter()
            .find(|c| c.id == chart)
            .unwrap()
            .drawings;
        assert_eq!(stored_ids(live), [1, 50, 51, 52]);
        // Whatever the next write is, nothing the other Mac drew is dropped.
        workspace.flush_autosave();
        let saved = workspace.load_saved_views();
        let market = workspace.charts[0].drawing_market();
        assert_eq!(
            stored_ids(saved[0].charts[0].drawings.get(&market)),
            [1, 50, 51, 52]
        );
        assert!(
            workspace.chart_data(chart).unwrap().next_drawing_id > 52,
            "new drawings never reuse an id a newer build stored"
        );
    }

    #[test]
    fn a_drawing_another_mac_made_appears_in_the_open_autosave_layout_without_a_write_back() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        assert!(!workspace.drawings_dirty());

        store_remote_drawings(
            &workspace,
            chart,
            vec![rectangle(1, 100), rectangle(7, 700)],
        );
        workspace.merge_stored_layout();

        assert_eq!(live_ids(&workspace, chart), [1, 7]);
        assert!(
            !workspace.drawings_dirty(),
            "it is already stored: nothing to save"
        );
        // The old behaviour: the next autosave wrote the tab's stale list over the other Mac's.
        assert!(workspace.flush_autosave());
        let saved = workspace.load_saved_views();
        assert_eq!(saved[0].charts[0].drawings.count(), 2);
        // The counter moved past the arrived drawing.
        assert!(workspace.chart_data(chart).unwrap().next_drawing_id > 7);
    }

    #[test]
    fn unsaved_local_drawings_survive_an_incoming_layout_and_still_get_saved() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1, 2]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(3, 300))]);
        assert!(workspace.drawings_dirty());

        // Meanwhile the other Mac deleted 2 and drew 7.
        store_remote_drawings(
            &workspace,
            chart,
            vec![rectangle(1, 100), rectangle(7, 700)],
        );
        workspace.merge_stored_layout();

        assert_eq!(live_ids(&workspace, chart), [1, 3, 7]);
        assert!(
            workspace.drawings_dirty(),
            "the drawing made here is still unsaved"
        );
        assert!(workspace.flush_autosave());
        let ids: Vec<u64> = workspace.load_saved_views()[0].charts[0]
            .drawings
            .all()
            .map(Drawing::id)
            .collect();
        assert_eq!(ids, [1, 3, 7]);
    }

    fn chart_on(workspace: &mut ChartWorkspace, symbol: &str) -> u64 {
        let market = InstrumentId::new(DataSource::Binance, symbol);
        workspace
            .add_chart_for(&market, &eframe::egui::Context::default())
            .chart_id
    }

    /// A tab with a chart removed: the id it had.
    fn tab_with_a_removed_chart() -> (ChartWorkspace, u64) {
        let mut workspace = empty_workspace(8);
        chart_on(&mut workspace, "BTCUSDT");
        let removed = chart_on(&mut workspace, "ETHUSDT");
        workspace.remove_chart(removed);
        (workspace, removed)
    }

    #[test]
    fn a_restart_does_not_hand_out_a_removed_charts_id_again() {
        let (workspace, removed) = tab_with_a_removed_chart();

        let mut restored = restart(&workspace);

        assert!(chart_on(&mut restored, "SOLUSDT") > removed);
    }

    #[test]
    fn an_old_tab_row_does_not_hand_out_an_id_a_script_alert_still_names() {
        let (workspace, removed) = tab_with_a_removed_chart();
        let alert: PineAlertSubscription = serde_json::from_value(serde_json::json!({
            "id": 1, "workspace_id": 8, "chart_id": removed, "instance_id": 1,
            "script_name": "S", "symbol_key": "binance:ETHUSDT", "timeframe": "1h",
            "source_hash": "h", "created_at_ms": 0,
        }))
        .expect("an alert");
        lock(&workspace.store)
            .replace_pine_subscriptions(&[alert])
            .expect("stored");
        let mut row = serde_json::to_value(workspace.persisted()).expect("encode");
        row.as_object_mut().expect("a tab row").remove("next_id");

        let mut restored = reopen(&workspace, &row.to_string());

        assert!(chart_on(&mut restored, "SOLUSDT") > removed);
    }

    #[test]
    fn opening_a_layout_does_not_hand_out_an_id_the_tab_has_used() {
        let mut workspace = empty_workspace(8);
        chart_on(&mut workspace, "BTCUSDT");
        assert!(workspace.save_named("One".to_owned(), None));
        let layout = workspace.load_saved_views()[0].clone();
        let removed = chart_on(&mut workspace, "ETHUSDT");

        workspace.apply_saved_view(&layout, &eframe::egui::Context::default());

        assert!(chart_on(&mut workspace, "SOLUSDT") > removed);
    }

    /// What a restart does: the tab row is written, read back and restored over the same store.
    fn restart(workspace: &ChartWorkspace) -> ChartWorkspace {
        let row = serde_json::to_string(&workspace.persisted()).expect("encode");
        reopen(workspace, &row)
    }

    /// Restarts from the row a build that compared no indicators or scripts would have stored.
    fn restart_from_a_base_without_studies(workspace: &ChartWorkspace) -> ChartWorkspace {
        let mut row = serde_json::to_value(workspace.persisted()).expect("encode");
        let configs = row["unsaved"]["layout"]["configs"]
            .as_array_mut()
            .expect("an unsaved layout base");
        for config in configs {
            let config = config.as_object_mut().expect("a chart config");
            config.remove("studies").expect("compared now");
        }
        reopen(workspace, &row.to_string())
    }

    fn reopen(workspace: &ChartWorkspace, row: &str) -> ChartWorkspace {
        ChartWorkspace::restored(
            serde_json::from_str(row).expect("decode"),
            workspace.watchlist.clone(),
            workspace.quote_book.clone(),
            workspace.quote_coordinator.clone(),
            workspace.store.clone(),
            &eframe::egui::Context::default(),
        )
    }

    #[test]
    fn drawings_not_saved_before_a_restart_are_still_unsaved_after_it() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1, 2]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(3, 300))]);

        let mut restored = restart(&workspace);

        assert_eq!(live_ids(&restored, chart), [1, 2, 3]);
        assert!(restored.drawings_dirty());
        assert!(
            !restored.fingerprint_changed(),
            "the layout itself was saved"
        );
        assert!(restored.flush_autosave());
        assert_eq!(restored.load_saved_views()[0].charts[0].drawings.count(), 3);
    }

    #[test]
    fn a_restart_merges_unsaved_drawings_with_what_the_layout_gained_meanwhile() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1, 2]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(3, 300))]);
        // While the app was closed, as far as this tab knows: 2 deleted and 7 drawn.
        store_remote_drawings(
            &workspace,
            chart,
            vec![rectangle(1, 100), rectangle(7, 700)],
        );

        let restored = restart(&workspace);

        assert_eq!(live_ids(&restored, chart), [1, 3, 7]);
        assert!(restored.drawings_dirty());
    }

    #[test]
    fn a_clean_tab_restores_what_the_layout_holds_now() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        store_remote_drawings(
            &workspace,
            chart,
            vec![rectangle(1, 100), rectangle(7, 700)],
        );

        let restored = restart(&workspace);

        assert_eq!(live_ids(&restored, chart), [1, 7]);
        assert!(!restored.drawings_dirty());
        assert!(restored.persisted().unsaved.is_none());
    }

    #[test]
    fn a_layout_change_not_saved_before_a_restart_still_asks_after_it() {
        let mut workspace = empty_workspace(8);
        chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Nico".to_owned(), None));
        chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        assert!(workspace.is_dirty());

        let restored = restart(&workspace);

        assert!(restored.is_dirty());
    }

    fn rectangle_priced(id: u64, price: f64) -> Drawing {
        let anchors = [
            crate::model::Anchor {
                time_ms: 100,
                price,
            },
            crate::model::Anchor {
                time_ms: 110,
                price: price * 1.000_37,
            },
        ];
        let tool = crate::model::Tool::Rectangle;
        Drawing::build(tool, id, &anchors, tool.default_style()).expect("rectangle")
    }

    fn draw(workspace: &mut ChartWorkspace, chart: u64, id: u64) {
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(id, 300))]);
    }

    fn draw_at(workspace: &mut ChartWorkspace, chart: u64, id: u64, left: i64) {
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(id, left))]);
    }

    /// A second tab on the layout the first has open.
    fn two_tabs() -> (ChartWorkspace, ChartWorkspace, u64) {
        let mut first = empty_workspace(8);
        let chart = chart_with_drawings(&mut first, "BTCUSDT", &[1]);
        assert!(first.save_named("Nico".to_owned(), Some(true)));
        let second = restart(&first);
        (first, second, chart)
    }

    #[test]
    fn autosave_merges_what_committed_while_it_waited_for_the_write_lock() {
        use crate::store::other_writer::{database, while_another_writes};
        let path = database("autosave-during-rename");
        let mut tab = empty_workspace(8);
        *lock(&tab.store) = crate::store::Store::open(&path).unwrap();
        let chart = chart_with_drawings(&mut tab, "BTCUSDT", &[1]);
        assert!(tab.save_named("First".into(), Some(true)));
        draw(&mut tab, chart, 2);
        let sql = "UPDATE saved_view SET payload = json_set(payload, '$.name', 'Renamed',
                   '$.charts[0].scale_inverted', json('true'))";
        assert!(while_another_writes(&path, sql, || tab.flush_autosave()));
        let saved = tab.active_view().unwrap();
        assert_eq!(saved.name, "Renamed");
        assert!(saved.charts[0].scale_inverted);
        assert_eq!(saved.charts[0].drawings.count(), 2);
        draw(&mut tab, chart, 3);
        let sql = "UPDATE saved_view SET payload = json_set(payload, '$.autosave', json('false'))";
        while_another_writes(&path, sql, || {
            tab.request_new_layout(&egui::Context::default())
        });
        assert!(matches!(tab.layout.pending, Some(PendingLayout::New)));
        let saved = tab.active_view().unwrap();
        assert_ne!(saved.autosave, Some(true));
        assert_eq!(saved.charts[0].drawings.count(), 2);
        assert!(tab.is_dirty());
        drop(tab);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn idle_autosave_keeps_the_drawing_on_another_tabs_new_script_pane() {
        use std::time::{Duration, Instant};
        let (mut first, mut idle, chart) = two_tabs();
        let pane = first.charts[0]
            .chart
            .add_pine_instance(None, "High", "plot(high)");
        let mut drawing = rectangle(2, 400);
        drawing.set_pane(Some(pane));
        first.apply_drawing_commands(chart, vec![DrawingCommand::Add(drawing)]);
        assert!(first.flush_autosave());
        let from = Instant::now();
        let ctx = egui::Context::default();
        for seconds in [0, 1, 3, 5] {
            // Match the order for every tab in TabState::tick_layouts.
            idle.follow_shared_drawings();
            idle.tick_autosave(&ctx, from + Duration::from_secs(seconds));
        }
        let check = |tab: &ChartWorkspace| {
            let row = tab.active_view().unwrap();
            let saved = &row.charts[0];
            assert_eq!(saved.pine_instances.len(), 1);
            assert_eq!(
                saved
                    .drawings
                    .all()
                    .find(|d| d.id() == 2)
                    .and_then(Drawing::pane),
                Some(saved.pine_instances[0].id),
                "a tab without that script must not delete its pane drawing"
            );
        };
        check(&idle);
        assert!(!idle.is_dirty());
        assert!(idle.charts[0].chart.pine_instances().is_empty());
        idle.set_scale_inverted(chart, true);
        assert!(idle.flush_autosave());
        check(&idle);
        assert!(idle.active_view().unwrap().charts[0].scale_inverted);
    }

    #[test]
    fn each_drawing_edit_restarts_the_autosave_countdown() {
        use std::time::{Duration, Instant};
        let (mut tab, _, chart) = two_tabs();
        let ctx = egui::Context::default();
        let start = Instant::now();
        draw(&mut tab, chart, 2);
        tab.tick_autosave(&ctx, start);
        draw(&mut tab, chart, 3);
        for seconds in [1, 2] {
            tab.tick_autosave(&ctx, start + Duration::from_secs(seconds));
            assert_eq!(tab.active_view().unwrap().charts[0].drawings.count(), 1);
        }
        tab.tick_autosave(&ctx, start + Duration::from_secs(3));
        assert_eq!(tab.active_view().unwrap().charts[0].drawings.count(), 3);
    }

    #[test]
    fn an_unreadable_active_layout_does_not_pass_for_autosave_off() {
        let (mut tab, _, chart) = two_tabs();
        draw(&mut tab, chart, 2);
        lock(&tab.store)
            .raw_connection()
            .execute("UPDATE saved_view SET payload = '{}'", [])
            .unwrap();
        assert!(tab.flush_for_exit().is_err());
        assert!(!tab.begin_close());
        assert!(tab.layout.error.is_none());
        assert!(!tab.flush_autosave());
        assert!(tab.layout.error.is_some());
        assert!(tab.is_dirty());
    }

    #[test]
    fn script_pane_drawings_stay_with_their_own_instances_after_concurrent_additions() {
        let (mut first, mut second, chart) = two_tabs();
        let add = |tab: &mut ChartWorkspace, name: &str, source: &str, id: u64| {
            let pane = tab.charts[0].chart.add_pine_instance(None, name, source);
            let mut drawing = rectangle(id, id as i64 * 100);
            drawing.set_pane(Some(pane));
            tab.apply_drawing_commands(chart, vec![DrawingCommand::Add(drawing)]);
            pane
        };
        let high = add(&mut first, "High", "plot(high)", 2);
        let low = add(&mut second, "Low", "plot(low)", 3);
        assert_eq!(high, low);
        assert!(first.flush_autosave());
        second.follow_stored_layout();
        second.follow_shared_drawings();
        assert!(
            !live_ids(&second, chart).contains(&2),
            "High appeared on Low"
        );
        assert!(second.flush_autosave());
        let check = |tab: &ChartWorkspace| {
            let row = tab.active_view().unwrap();
            let saved = &row.charts[0];
            assert_eq!(saved.pine_instances.len(), 2);
            for (drawing, name) in [(2, "High"), (3, "Low")] {
                let pane = saved
                    .pine_instances
                    .iter()
                    .find(|s| s.name == name)
                    .unwrap()
                    .id;
                assert_eq!(
                    saved
                        .drawings
                        .all()
                        .find(|d| d.id() == drawing)
                        .and_then(Drawing::pane),
                    Some(pane),
                    "{name} must keep its own drawing"
                );
            }
        };
        check(&first);
        first.follow_stored_layout();
        first.follow_shared_drawings();
        first.set_scale_inverted(chart, true);
        assert!(first.flush_autosave());
        check(&first);
        let mut second = restart(&second);
        assert!(!live_ids(&second, chart).contains(&2));
        let mut drawing = rectangle(4, 700);
        drawing.set_pane(Some(low));
        second.apply_drawing_commands(chart, vec![DrawingCommand::Add(drawing)]);
        assert!(second.flush_autosave());
        check(&second);
        let saved = second.active_view().unwrap();
        let row = &saved.charts[0];
        let low = row
            .pine_instances
            .iter()
            .find(|s| s.name == "Low")
            .unwrap()
            .id;
        assert_eq!(
            row.drawings
                .all()
                .find(|d| d.id() == 4)
                .and_then(Drawing::pane),
            Some(low)
        );
    }

    #[test]
    fn autosave_keeps_panels_added_independently_in_two_tabs() {
        for same_ids in [true, false] {
            independently_added_panels(same_ids);
        }
    }

    fn independently_added_panels(same_ids: bool) {
        use crate::model::panel::PanelKind;
        let (mut first, mut second, chart) = two_tabs();
        let ctx = egui::Context::default();
        first.stack_panel(chart, PanelKind::Watchlist, &ctx);
        first.answer_with_conversion(&ctx);
        assert!(first.flush_autosave());
        second.merge_stored_layout();
        assert_eq!(second.panel_ids(), first.panel_ids());

        if !same_ids {
            second.reserve_ids([100]);
        }
        first.add_panel(PanelKind::Performance, &ctx);
        second.add_panel(PanelKind::Screener, &ctx);
        assert!(first.flush_autosave());
        assert!(second.flush_autosave());

        let slots = second.active_view().unwrap().panels.unwrap();
        let kinds: Vec<_> = slots.panels().map(|panel| panel.kind.clone()).collect();
        let ids: Vec<_> = slots.ids().collect();
        assert_eq!(
            ids.iter().collect::<std::collections::HashSet<_>>().len(),
            ids.len()
        );
        assert_eq!(kinds.len(), 3);
        for kind in [
            PanelKind::Watchlist,
            PanelKind::Performance,
            PanelKind::Screener,
        ] {
            assert!(kinds.contains(&kind), "missing {kind:?} in {kinds:?}");
        }
    }

    #[test]
    fn autosave_keeps_a_stack_created_in_another_tab_and_its_chart_edits() {
        use crate::model::panel::PanelKind;
        let (mut first, mut second, chart) = two_tabs();
        let ctx = egui::Context::default();
        first.stack_panel(chart, PanelKind::Watchlist, &ctx);
        first.answer_with_conversion(&ctx);
        first.charts[0].indicators.show_ema = true;
        assert!(first.flush_autosave());

        // The second tab last saw a chart on its own, before the conversion.
        draw(&mut second, chart, 2);
        assert!(second.flush_autosave());
        let saved = second.active_view().unwrap();
        let slots = saved.panels.unwrap();
        let stack = slots.slot_of(chart).expect("the chart is in a stack");
        assert_eq!(stack.panels().count(), 1);
        let places: Vec<_> = saved
            .columns
            .unwrap()
            .iter()
            .flat_map(|column| column.chart_ids().iter().copied())
            .collect();
        assert_eq!(places, [stack.id]);
        assert!(saved.charts[0].indicators.show_ema);
        assert_eq!(saved.charts[0].drawings.count(), 2);
    }

    #[test]
    fn a_tab_never_saves_over_what_another_tab_saved_to_the_layout() {
        let (mut first, mut second, chart) = two_tabs();
        // Each tab hands its new drawing the next number it knows of: the same one.
        draw(&mut first, chart, 2);
        assert!(first.flush_autosave());
        draw_at(&mut second, chart, 2, 600);
        second.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(3, 900))]);

        assert!(second.flush_autosave());

        let stored = second.load_saved_views()[0].charts[0].drawings.clone();
        let mut ids: Vec<u64> = stored.all().map(Drawing::id).collect();
        ids.sort_unstable();
        assert_eq!(ids.len(), 4, "the first and the three new ones: {ids:?}");
        ids.dedup();
        assert_eq!(ids.len(), 4, "each under an id of its own: {ids:?}");
    }

    /// Each tab changes something else about the layout, and the one that writes last has not seen
    /// what the other saved. Whole layouts used to be written, so the last one won everything.
    #[test]
    fn a_closing_tab_keeps_what_another_tab_changed_in_the_layout() {
        let (mut first, mut second, chart) = two_tabs();
        first.charts[0].indicators.show_ema = true;
        let script = first.charts[0]
            .chart
            .add_pine_instance(None, "Mine", "plot(close)");
        first.shared_timeframe = Timeframe::HOUR_4;
        let ctx = egui::Context::default();
        let added = first
            .add_chart_for(&InstrumentId::new(DataSource::Binance, "ETHUSDT"), &ctx)
            .chart_id;
        assert!(first.flush_autosave());

        second.set_scale_inverted(chart, true);
        draw(&mut second, chart, 2);
        assert!(second.begin_close());

        let stored = second.load_saved_views().remove(0);
        assert!(stored.charts[0].scale_inverted, "its own edit is written");
        assert_eq!(stored.charts[0].drawings.count(), 2);
        assert!(stored.charts[0].indicators.show_ema);
        assert_eq!(stored.charts[0].pine_instances[0].id, script);
        assert_eq!(stored.timeframe, Timeframe::HOUR_4);
        assert_eq!(stored.charts[1].id, added);
        let columns = stored.columns.unwrap();
        assert!(columns.iter().any(|c| c.chart_ids().contains(&added)));

        // The first tab still shows its own, and its next edit takes nothing of the second's away.
        first.charts[0].indicators.show_volume = !first.charts[0].indicators.show_volume;
        assert!(first.flush_autosave());
        let stored = first.load_saved_views().remove(0);
        assert!(stored.charts[0].scale_inverted && stored.charts[0].indicators.show_ema);
    }

    fn add_chart(workspace: &mut ChartWorkspace, symbol: &str) -> u64 {
        let market = InstrumentId::new(DataSource::Binance, symbol);
        workspace
            .add_chart_for(&market, &egui::Context::default())
            .chart_id
    }

    #[test]
    fn charts_two_tabs_added_under_one_number_are_both_kept_with_their_drawings() {
        let (mut first, mut second, _) = two_tabs();
        let theirs = add_chart(&mut first, "ETHUSDT");
        draw(&mut first, theirs, 1);
        let ours = add_chart(&mut second, "SOLUSDT");
        assert_eq!(ours, theirs, "neither knew of the other");
        draw_at(&mut second, ours, 1, 600);
        draw_at(&mut second, ours, 2, 900);
        assert!(first.flush_autosave() && second.flush_autosave());

        let stored = second.load_saved_views().remove(0);
        let mut charts: Vec<(&str, usize)> = stored
            .charts
            .iter()
            .map(|chart| (chart.symbol.as_str(), chart.drawings.count()))
            .collect();
        charts.sort_unstable();
        assert_eq!(charts, [("BTCUSDT", 1), ("ETHUSDT", 1), ("SOLUSDT", 2)]);
        assert_eq!(live_ids(&second, ours).len(), 2, "nothing came into it");

        // A tab that has seen the row numbers what it adds after everything in it.
        first.follow_stored_layout();
        first.set_scale_inverted(theirs, true);
        assert!(first.flush_autosave());
        let saved = first.active_view().unwrap();
        for (symbol, inverted, count) in [("ETHUSDT", true, 1), ("SOLUSDT", false, 2)] {
            let row = saved.charts.iter().find(|c| c.symbol == symbol).unwrap();
            assert_eq!(
                row.scale_inverted, inverted,
                "setting applied to the wrong market: {symbol}"
            );
            assert_eq!(
                row.drawings.count(),
                count,
                "drawings crossed markets: {symbol}"
            );
        }
        let mut second = restart(&second);
        second.follow_stored_layout();
        draw_at(&mut second, ours, 3, 1200);
        assert!(second.flush_autosave());
        let saved = second.active_view().unwrap();
        for (symbol, inverted, count) in [("ETHUSDT", true, 1), ("SOLUSDT", false, 3)] {
            let row = saved.charts.iter().find(|c| c.symbol == symbol).unwrap();
            assert_eq!(row.scale_inverted, inverted, "{symbol}");
            assert_eq!(row.drawings.count(), count, "{symbol}");
        }

        let next = add_chart(&mut first, "XRPUSDT");
        assert!(stored.charts.iter().all(|chart| chart.id != next));
    }

    #[test]
    fn a_chart_closed_in_one_tab_stays_closed_unless_the_other_edited_it() {
        let (mut first, _, chart) = two_tabs();
        let other = add_chart(&mut first, "ETHUSDT");
        assert!(first.flush_autosave());
        let mut second = restart(&first);
        let mut third = restart(&first);
        first.remove_chart(other);
        assert!(first.flush_autosave());

        second.set_scale_inverted(chart, true);
        assert!(second.flush_autosave());
        assert_eq!(second.load_saved_views()[0].charts.len(), 1);

        third.set_scale_inverted(other, true);
        assert!(third.flush_autosave());
        let stored = third.load_saved_views().remove(0);
        assert_eq!(stored.charts.len(), 2);
        assert!(stored.charts.iter().all(|chart| chart.scale_inverted));

        // Save the edit first and the removal second. A drawing counts as
        // an edit even though chart fingerprints do not include drawings.
        for drawing in [true, false] {
            let (mut writer, _, _) = two_tabs();
            let other = add_chart(&mut writer, "ETHUSDT");
            assert!(writer.flush_autosave());
            let mut closing = restart(&writer);
            closing.remove_chart(other);
            if drawing {
                draw(&mut writer, other, 7);
            } else {
                writer.set_scale_inverted(other, true);
            }
            assert!(writer.flush_autosave());
            closing.follow_stored_layout();
            assert!(closing.flush_autosave());
            let stored = closing.active_view().unwrap();
            let kept = stored
                .charts
                .iter()
                .find(|c| c.id == other)
                .expect("a more recent chart edit must win over its removal");
            assert_eq!(kept.scale_inverted, !drawing);
            assert_eq!(kept.drawings.count(), usize::from(drawing));
        }

        let (mut tab, _, _) = two_tabs();
        let other = add_chart(&mut tab, "ETHUSDT");
        draw(&mut tab, other, 8);
        assert!(tab.flush_autosave());
        tab.remove_chart(other);
        let mut tab = restart(&tab);
        assert!(tab.flush_autosave());
        assert_eq!(
            tab.active_view().unwrap().charts.len(),
            1,
            "an unchanged chart stays closed"
        );
    }

    /// Opening a market into the last layout is no edit to ask about, but the next one saves it.
    #[test]
    fn a_market_opened_into_the_last_layout_is_saved_with_the_next_edit() {
        let mut first = empty_workspace(8);
        chart_with_drawings(&mut first, "BTCUSDT", &[]);
        assert!(first.save_named("Desk".to_owned(), Some(true)));
        let mut second = empty_workspace(9);
        second.store = first.store.clone();
        let chart = add_chart(&mut second, "ETHUSDT");
        assert!(!second.is_dirty());

        let mut second = restart(&second);
        assert!(!second.is_dirty());
        second.set_scale_inverted(chart, true);
        assert!(second.flush_autosave());
        let stored = second.load_saved_views().remove(0);
        assert_eq!(stored.charts[0].symbol, "ETHUSDT");
        assert!(stored.charts[0].scale_inverted);
    }

    #[test]
    fn a_tab_shows_what_another_tab_saved_to_the_layout() {
        let (mut first, mut second, chart) = two_tabs();
        draw(&mut first, chart, 2);
        assert!(first.flush_autosave());

        second.follow_stored_layout();

        assert_eq!(live_ids(&second, chart), [1, 2]);
        assert!(!second.drawings_dirty());
    }

    /// Looking at the layout only when one was written shows what merging it in on every frame
    /// would, whatever two tabs, another Mac and unrelated writes do.
    #[test]
    fn following_the_saved_layouts_alone_misses_nothing() {
        let ctx = egui::Context::default();
        let state = |tab: &ChartWorkspace| {
            let live: Vec<_> = tab
                .charts
                .iter()
                .map(|chart| (chart.id, chart.stored_drawings()))
                .collect();
            (live, tab.layout.saved_drawings.clone())
        };
        let mut merged = 0;
        for seed in 1..=40u64 {
            let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut roll = |sides: u64| {
                // xorshift64*
                random ^= random >> 12;
                random ^= random << 25;
                random ^= random >> 27;
                (random.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % sides
            };
            let (first, second, chart) = two_tabs();
            let mut tabs = [first, second];
            for step in 0..60i64 {
                let tab = &mut tabs[roll(2) as usize];
                let has_chart = tab.charts.iter().any(|c| c.id == chart);
                let kind = roll(14);
                match kind {
                    0..=2 if has_chart => {
                        draw_at(tab, chart, roll(6) + 1, step * 100);
                    }
                    // What the user asks to save, and what Autosave writes by itself.
                    3 => {
                        tab.save_active(SaveMode::Manual);
                    }
                    4 => {
                        tab.flush_autosave();
                    }
                    5 => tab.undo(&ctx),
                    6 => tab.redo(&ctx),
                    7 | 8 => {
                        let store = tab.store.lock().unwrap();
                        store.set_setting("unrelated", &step).unwrap();
                    }
                    9 | 10 => {
                        let drawings = (0..roll(4)).map(|n| rectangle(n * 2 + 1, step * 100));
                        store_remote_drawings(tab, chart, drawings.collect());
                    }
                    11 => {
                        let stored = tab.load_saved_views();
                        if !stored.is_empty() {
                            let pick = &stored[roll(stored.len() as u64) as usize];
                            tab.apply_saved_view_by_id(pick.id, &ctx);
                        }
                    }
                    12 => assert!(tab.save_named(format!("Copy {step}"), None)),
                    13 if roll(4) == 0 => {
                        if let Some(id) = tab.layout.active_view_id {
                            tab.delete_saved_view(id);
                        }
                    }
                    13 if roll(4) == 0 => tab.remove_chart(chart),
                    13 => tab.set_autosave(roll(2) == 0),
                    _ => {}
                }
                for tab in &mut tabs {
                    let before = state(tab);
                    tab.follow_stored_layout();
                    let shown = state(tab);
                    assert_eq!(tab.layout.autosave_on, tab.autosave_enabled());
                    merged += usize::from(before != shown);
                    tab.merge_stored_layout();
                    assert_eq!(state(tab), shown, "seed {seed}, step {step}, action {kind}");
                }
            }
        }
        assert!(merged > 100, "the tabs had something to follow: {merged}");
    }

    #[test]
    fn undo_still_works_after_another_tab_saves_and_leaves_its_drawings() {
        let (mut first, mut second, chart) = two_tabs();
        draw(&mut second, chart, 2);
        draw_at(&mut first, chart, 3, 900);
        assert!(first.flush_autosave());
        second.follow_stored_layout();

        second.undo(&eframe::egui::Context::default());

        let mut ids = drawing_ids(&second, chart);
        ids.sort_unstable();
        assert_eq!(ids, [1, 3], "its own drawing went, the other tab's stayed");
    }

    #[test]
    fn a_tabs_own_save_is_not_a_change_to_merge_back() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        // Prices as a pointer gives them: all of a double's digits.
        for step in 0..64u32 {
            let price = 48_123.456_789 + f64::from(step) * 0.000_137_913_7;
            let command = DrawingCommand::Add(rectangle_priced(u64::from(step) + 1, price));
            workspace.apply_drawing_commands(chart, vec![command]);
        }
        assert!(workspace.flush_autosave());

        workspace.follow_stored_layout();

        assert!(workspace.history.can_undo(), "the undo steps stay");
        assert!(!workspace.drawings_dirty());
    }

    #[test]
    fn showing_another_market_is_not_a_drawing_edit() {
        use crate::model::watchlist::WatchlistInstrument;
        let ctx = eframe::egui::Context::default();
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1, 2]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        assert!(!workspace.drawings_dirty());

        let other = WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT");
        workspace.switch_chart(chart, &other, &ctx);
        assert!(!workspace.drawings_dirty(), "the sets moved, none changed");
        workspace.merge_stored_layout();
        assert!(!workspace.drawings_dirty());
        assert!(drawing_ids(&workspace, chart).is_empty());
    }

    #[test]
    fn a_drawing_another_mac_made_on_a_market_the_chart_is_not_showing_waits_for_it() {
        use crate::model::watchlist::WatchlistInstrument;
        let ctx = eframe::egui::Context::default();
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        let other = WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT");
        workspace.switch_chart(chart, &other, &ctx);

        // The other Mac drew 7 on ETHUSDT, the market this chart now shows, and 8 on BTCUSDT.
        let mut views = workspace.load_saved_views();
        let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT").key();
        let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT").key();
        views[0].charts[0]
            .drawings
            .put(&btc, vec![rectangle(1, 100), rectangle(8, 800)]);
        views[0].charts[0]
            .drawings
            .put(&eth, vec![rectangle(7, 700)]);
        workspace
            .store
            .lock()
            .unwrap()
            .replace_saved_views(&views)
            .unwrap();
        workspace.merge_stored_layout();

        assert_eq!(live_ids(&workspace, chart), [7]);
        workspace.switch_chart(
            chart,
            &WatchlistInstrument::from_market(DataSource::Binance, "BTCUSDT", "BTCUSDT"),
            &ctx,
        );
        assert_eq!(live_ids(&workspace, chart), [1, 8]);
    }

    #[test]
    fn a_drawing_made_here_and_one_that_arrived_for_another_market_never_share_an_id() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(1, 100))]);

        // Meanwhile the other Mac drew its own number 1, on ETHUSDT.
        let mut views = workspace.load_saved_views();
        let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT").key();
        views[0].charts[0]
            .drawings
            .put(&eth, vec![rectangle(1, 900)]);
        workspace
            .store
            .lock()
            .unwrap()
            .replace_saved_views(&views)
            .unwrap();
        workspace.merge_stored_layout();

        assert!(workspace.flush_autosave());
        let saved = workspace.load_saved_views();
        let drawings = &saved[0].charts[0].drawings;
        let mut ids: Vec<u64> = drawings.all().map(Drawing::stored_id).collect();
        ids.sort_unstable();
        assert_eq!(drawings.count(), 2, "both survive the write");
        ids.dedup();
        assert_eq!(ids.len(), 2, "and each has its own id: {ids:?}");
        assert!(workspace.chart_data(chart).unwrap().next_drawing_id > *ids.last().unwrap());
    }

    #[test]
    fn a_layout_nobody_changed_is_left_alone() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1, 2]);
        assert!(workspace.save_named("Nico".to_owned(), Some(true)));
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Remove(1)]);
        workspace.merge_stored_layout();
        assert_eq!(
            live_ids(&workspace, chart),
            [2],
            "an unsynced local edit stays"
        );
        assert!(workspace.drawings_dirty());
    }

    #[test]
    fn drawing_edits_mark_the_layout_unsaved_until_they_are_saved_or_taken_back() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        workspace.mark_clean();
        assert!(!workspace.drawings_dirty());

        let ctx = eframe::egui::Context::default();
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(2, 500))]);
        assert!(workspace.is_dirty());
        assert!(!workspace.fingerprint_changed());
        workspace.undo(&ctx);
        assert!(!workspace.is_dirty(), "back to what is saved");
        workspace.redo(&ctx);
        assert!(workspace.is_dirty());
        workspace.mark_clean();
        assert!(!workspace.is_dirty(), "saving takes them in");

        workspace.undo(&ctx);
        assert!(workspace.is_dirty(), "undo changes drawings too");
    }

    #[test]
    fn a_command_that_changes_nothing_leaves_drawings_clean() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        workspace.mark_clean();
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Remove(999)]);
        assert!(!workspace.drawings_dirty());
        workspace.apply_drawing_commands(chart, Vec::new());
        assert!(!workspace.drawings_dirty());
    }

    #[test]
    fn an_autosave_layout_writes_a_drawing_only_edit_and_a_manual_one_does_not() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        assert!(workspace.save_named("Auto".to_owned(), Some(true)));
        assert!(workspace.autosave_enabled());
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(1, 100))]);
        assert!(workspace.drawings_dirty());

        assert!(workspace.flush_autosave());
        let saved = workspace.load_saved_views();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].charts[0].drawings.count(),
            1,
            "the drawing reached the saved layout"
        );
        assert!(!workspace.drawings_dirty());

        // A layout with Autosave off writes nothing, and stays unsaved.
        let mut manual = empty_workspace(9);
        let chart = chart_with_drawings(&mut manual, "ETHUSDT", &[]);
        assert!(manual.save_named("Manual".to_owned(), Some(false)));
        manual.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(1, 100))]);
        assert!(manual.flush_autosave());
        assert_eq!(manual.load_saved_views()[0].charts[0].drawings.count(), 0);
        assert!(manual.is_dirty());
    }

    #[test]
    fn a_drawing_marks_a_manual_layout_unsaved_and_asks_before_another_opens() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        assert!(workspace.save_named("Other".to_owned(), None));
        let other = workspace.layout.active_view_id.unwrap();
        assert!(workspace.save_named("Nico".to_owned(), None));
        assert!(!workspace.is_dirty());

        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Add(rectangle(2, 500))]);
        assert!(workspace.is_dirty(), "the drawing is only in this tab");

        workspace.request_open_saved_view(other, &eframe::egui::Context::default());
        assert_eq!(
            workspace.layout.pending,
            Some(PendingLayout::Open(other)),
            "it asks first"
        );
        assert_eq!(live_ids(&workspace, chart), [1, 2], "nothing is dropped");
        assert!(
            restart(&workspace).is_dirty(),
            "still unsaved after a restart"
        );

        assert!(workspace.save_active(SaveMode::Manual));
        assert!(!workspace.is_dirty());
        assert_eq!(
            workspace.load_saved_views()[1].charts[0].drawings.count(),
            2
        );
    }

    #[test]
    fn indicators_and_scripts_mark_the_layout_unsaved_until_taken_back() {
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        assert!(workspace.save_named("Nico".to_owned(), None));

        workspace.charts[0].indicators.show_ema = true;
        assert!(workspace.is_dirty(), "a built-in indicator was added");
        workspace.charts[0].indicators.show_ema = false;
        assert!(!workspace.is_dirty());

        let card = &mut workspace.charts[0].chart;
        let script = card.add_pine_instance(None, "Mine", "plot(close)");
        assert!(workspace.is_dirty(), "a script was added");
        assert!(workspace.save_active(SaveMode::Manual));

        let card = &mut workspace.charts[0].chart;
        card.set_pine_visible(script, false);
        assert!(workspace.is_dirty(), "its settings changed");
        assert!(
            restart(&workspace).is_dirty(),
            "still unsaved after a restart"
        );
        workspace.charts[0].chart.set_pine_visible(script, true);
        assert!(!workspace.is_dirty());

        workspace.charts[0].chart.remove_pine_instance(script);
        assert!(workspace.is_dirty(), "a script was removed");
        assert_eq!(live_ids(&workspace, chart), Vec::<u64>::new());
    }

    /// A base without them, taken as "no indicators", would match no chart that has any, and the
    /// tab would stay unsaved for good. What was saved is in the layout's row.
    #[test]
    fn a_base_stored_without_studies_takes_them_from_the_saved_layout() {
        use crate::model::chart::price_scale::PriceScaleMode;
        let mut workspace = empty_workspace(8);
        chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.charts[0].indicators.show_ema = true;
        let card = &mut workspace.charts[0].chart;
        card.add_pine_instance(None, "Mine", "plot(close)");
        assert!(workspace.save_named("Nico".to_owned(), None));
        let saved_mode = workspace.charts[0].scale_mode;

        workspace.charts[0].scale_mode = PriceScaleMode::Logarithmic;
        let mut restored = restart_from_a_base_without_studies(&workspace);
        assert!(restored.is_dirty());
        restored.charts[0].scale_mode = saved_mode;
        assert!(!restored.is_dirty(), "the only edit was taken back");

        // An indicator the older build changed without marking it is still not in the layout.
        workspace.charts[0].indicators.show_volume = true;
        let mut restored = restart_from_a_base_without_studies(&workspace);
        restored.charts[0].scale_mode = saved_mode;
        assert!(restored.is_dirty());
        restored.charts[0].indicators.show_volume = false;
        assert!(!restored.is_dirty());
    }

    #[test]
    fn folding_or_resizing_a_script_pane_is_not_an_edit() {
        let mut workspace = empty_workspace(8);
        chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let card = &mut workspace.charts[0].chart;
        card.add_pine_instance(None, "Mine", "plot(close)");
        assert!(workspace.save_named("Nico".to_owned(), None));

        let card = &mut workspace.charts[0].chart;
        let mut instances = card.pine_instances().to_vec();
        instances[0].pane.collapsed = true;
        instances[0].pane.share = Some(0.3);
        card.set_pine_instances(instances);

        assert!(!workspace.is_dirty());
    }

    #[test]
    fn the_session_saves_every_drawing_and_restores_the_same_ones() {
        let mut workspace = empty_workspace(14);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[1, 2, 3]);
        let mut locked = rectangle(2, 200);
        locked.set_locked(true);
        workspace.apply_drawing_commands(
            chart,
            vec![DrawingCommand::Replace {
                id: 2,
                drawing: locked,
            }],
        );
        let saved = workspace.persisted();
        let json = serde_json::to_string(&saved).unwrap();
        let reopened: PersistedWorkspace = serde_json::from_str(&json).unwrap();
        assert_eq!(reopened, saved);
        let market = workspace.charts[0].drawing_market();
        assert_eq!(reopened.charts[0].drawings.count(), 3);
        assert!(reopened.charts[0].drawings.get(&market)[1].locked());
    }

    #[test]
    fn watchlist_shows_detail_defaults_to_visible_for_old_tabs() {
        let workspace = empty_workspace(42);
        let row = r#"{"id":42,"timeframe":"Hour","watchlist_visible":true,"charts":[],"columns":[],"focused":null}"#;

        let restored = reopen(&workspace, row);

        assert!(restored.watchlist_pane.shows_detail());
        assert_eq!(restored.watchlist_pane.selected_list_id(), None);
        assert_eq!(restart(&restored).persisted(), restored.persisted());
    }

    #[test]
    fn watchlist_picks_persist_independently_across_restart_and_rename() {
        let mut first = empty_workspace(42);
        chart_with_drawings(&mut first, "BTCUSDT", &[]);
        assert!(first.save_named("Named".to_owned(), None));
        let saved_views = first.load_saved_views();
        let mut second = ChartWorkspace::empty(
            43,
            first.timeframe(),
            first.watchlist.clone(),
            first.quote_book.clone(),
            first.quote_coordinator.clone(),
            first.store.clone(),
        );
        first.watchlist_pane.set_visible(true);
        second.watchlist_pane.set_visible(false);
        let (first_id, second_id) = {
            let mut store = lock(&first.watchlist);
            let first_id = store.create_list("First", None).unwrap();
            let second_id = store.create_list("Second", None).unwrap();
            first.watchlist_pane.select_list(first_id);
            second.watchlist_pane.select_list(second_id);
            store.rename_list(first_id, "Renamed").unwrap();
            (first_id, second_id)
        };

        assert!(!first.is_dirty());
        assert_eq!(first.persisted().watchlist_selected_list, Some(first_id));
        assert_eq!(second.persisted().watchlist_selected_list, Some(second_id));
        let first = restart(&first);
        let second = restart(&second);

        assert_eq!(first.watchlist_pane.selected_list_id(), Some(first_id));
        assert_eq!(second.watchlist_pane.selected_list_id(), Some(second_id));
        assert!(first.watchlist_pane.is_visible());
        assert!(!second.watchlist_pane.is_visible());
        assert!(!first.is_dirty());
        assert_eq!(first.load_saved_views(), saved_views);
    }

    #[test]
    fn a_tab_whose_picked_watchlist_is_gone_shows_favorites_and_keeps_the_pick() {
        let mut workspace = empty_workspace(42);
        let (selected, favorites) = {
            let mut store = lock(&workspace.watchlist);
            let selected = store.create_list("Selected", None).unwrap();
            let favorites = store
                .lists()
                .iter()
                .find(|list| list.is_favorites)
                .unwrap()
                .id;
            workspace.watchlist_pane.select_list(selected);
            (selected, favorites)
        };
        let row = serde_json::to_string(&workspace.persisted()).unwrap();
        assert!(lock(&workspace.watchlist).delete_list(selected).unwrap());

        let restored = reopen(&workspace, &row);

        let store = lock(&restored.watchlist);
        let shown = restored.watchlist_pane.shown_list(store.lists());
        assert_eq!(shown.map(|list| list.id), Some(favorites));
        assert_eq!(restored.persisted().watchlist_selected_list, Some(selected));
    }

    #[test]
    fn watchlist_shows_detail_persists_across_restart() {
        for shows_detail in [true, false] {
            let mut workspace = empty_workspace(42);
            workspace.watchlist_pane.set_visible(true);
            workspace.watchlist_pane.set_shows_detail(shows_detail);

            let restored = restart(&workspace);

            assert_eq!(restored.watchlist_pane.shows_detail(), shows_detail);
            assert!(restored.watchlist_pane.is_visible());
        }
    }

    #[test]
    fn opening_an_asset_on_an_empty_tab_loads_into_the_last_used_layout() {
        let ctx = egui::Context::default();
        let mut first_tab = empty_workspace(1);
        first_tab.shared_timeframe = Timeframe::HOUR_4;
        let btc = chart_with_drawings(&mut first_tab, "BTCUSDT", &[]);
        first_tab.charts[0].indicators.show_ema = true;
        assert!(first_tab.save_named("Older".to_owned(), None));
        let older_id = first_tab.layout.active_view_id.unwrap();

        // Save a second layout, then bump the first layout's last_opened_at_ms so it is newest.
        first_tab.shared_timeframe = Timeframe::MINUTE_15;
        first_tab.charts[0].indicators.show_ema = false;
        assert!(first_tab.save_named("Newer".to_owned(), Some(true)));
        let newer_id = first_tab.layout.active_view_id.unwrap();
        {
            let store = lock(&first_tab.store);
            let mut views = store.saved_views();
            for view in &mut views {
                if view.id == older_id {
                    view.last_opened_at_ms = Some(5_000);
                } else if view.id == newer_id {
                    view.last_opened_at_ms = Some(1_000);
                }
            }
            store.replace_saved_views(&views).unwrap();
        }

        // Open a fresh empty tab sharing the same store and pick SOLUSDT.
        let mut fresh = ChartWorkspace::empty(
            2,
            Timeframe::DAY_1,
            std::sync::Arc::clone(&first_tab.watchlist),
            first_tab.quote_book.clone(),
            first_tab.quote_coordinator.clone(),
            first_tab.store.clone(),
        );
        let outcome = fresh.add_chart_for(&InstrumentId::new(DataSource::Binance, "SOLUSDT"), &ctx);
        assert!(outcome.created);
        assert_eq!(fresh.layout.active_view_id, Some(older_id));
        assert_eq!(fresh.layout.active_view_name.as_deref(), Some("Older"));
        assert_eq!(fresh.shared_timeframe, Timeframe::HOUR_4);
        assert_eq!(fresh.charts.len(), 1);
        assert_eq!(fresh.charts[0].symbol, "SOLUSDT");
        assert!(fresh.charts[0].indicators.show_ema);
        assert!(
            !fresh.is_dirty(),
            "opening into the last layout starts clean"
        );
        // The stored layout keeps its saved symbol until the user edits and saves.
        let stored_older = first_tab
            .load_saved_views()
            .into_iter()
            .find(|view| view.id == older_id)
            .unwrap();
        assert_eq!(stored_older.charts[0].symbol, "BTCUSDT");
        assert_eq!(btc, 1);
    }

    #[test]
    fn opening_an_asset_falls_back_to_most_recently_created_when_none_was_opened() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        tab.shared_timeframe = Timeframe::HOUR_1;
        assert!(tab.save_named("Imported A".to_owned(), None));
        let a_id = tab.layout.active_view_id.unwrap();
        tab.shared_timeframe = Timeframe::HOUR_4;
        assert!(tab.save_named("Imported B".to_owned(), None));
        let b_id = tab.layout.active_view_id.unwrap();
        {
            let store = lock(&tab.store);
            let mut views = store.saved_views();
            for view in &mut views {
                view.last_opened_at_ms = None;
                view.created_at_ms = if view.id == a_id { 100 } else { 200 };
            }
            store.replace_saved_views(&views).unwrap();
        }

        let mut fresh = ChartWorkspace::empty(
            2,
            Timeframe::DAY_1,
            std::sync::Arc::clone(&tab.watchlist),
            tab.quote_book.clone(),
            tab.quote_coordinator.clone(),
            tab.store.clone(),
        );
        fresh.add_chart_for(&InstrumentId::new(DataSource::Binance, "ETHUSDT"), &ctx);
        assert_eq!(fresh.layout.active_view_id, Some(b_id));
        assert_eq!(fresh.shared_timeframe, Timeframe::HOUR_4);
        assert_eq!(fresh.charts[0].symbol, "ETHUSDT");
    }

    #[test]
    fn opening_an_asset_into_a_linked_multi_chart_layout_updates_every_linked_pane() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        tab.sync.symbol = true;
        assert!(tab.save_named("Multi".to_owned(), None));

        let mut fresh = ChartWorkspace::empty(
            2,
            Timeframe::DAY_1,
            std::sync::Arc::clone(&tab.watchlist),
            tab.quote_book.clone(),
            tab.quote_coordinator.clone(),
            tab.store.clone(),
        );
        fresh.add_chart_for(&InstrumentId::new(DataSource::Binance, "SOLUSDT"), &ctx);
        assert_eq!(fresh.charts.len(), 2);
        assert_eq!(fresh.charts[0].symbol, "SOLUSDT");
        assert_eq!(fresh.charts[1].symbol, "SOLUSDT");
        assert!(!fresh.is_dirty());
    }

    #[test]
    fn opening_a_watchlist_item_in_a_new_tab_uses_the_last_layout() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        tab.shared_timeframe = Timeframe::HOUR_4;
        chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        tab.charts[0].indicators.show_ema = true;
        tab.charts[0]
            .chart
            .add_pine_instance(None, "My Script", "plot(close)");
        assert!(tab.save_named("Swing".to_owned(), None));
        let swing_id = tab.layout.active_view_id.unwrap();

        let item = WatchlistInstrument::from_market(DataSource::Binance, "SOLUSDT", "SOLUSDT");
        let opened = ChartWorkspace::new_for_watchlist(
            2,
            &item,
            std::sync::Arc::clone(&tab.watchlist),
            tab.quote_book.clone(),
            tab.quote_coordinator.clone(),
            tab.store.clone(),
            &ctx,
        );
        assert_eq!(opened.layout.active_view_id, Some(swing_id));
        assert_eq!(opened.shared_timeframe, Timeframe::HOUR_4);
        assert_eq!(opened.charts.len(), 1);
        assert_eq!(opened.charts[0].symbol, "SOLUSDT");
        assert!(opened.charts[0].indicators.show_ema);
        assert_eq!(opened.charts[0].chart.pine_instances().len(), 1);
        assert!(!opened.is_dirty());
    }

    #[test]
    fn new_layout_resets_to_an_unnamed_clean_chart_on_the_focused_market() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(8);
        workspace.shared_timeframe = Timeframe::HOUR_4;
        let btc = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let eth = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        workspace.charts[0].indicators.show_ema = true;
        workspace.focused = Some(eth);
        assert!(workspace.save_named("Busy".to_owned(), None));
        assert_eq!(btc, 1);

        workspace.request_new_layout(&ctx);
        assert_eq!(workspace.layout.active_view_id, None);
        assert_eq!(workspace.layout.active_view_name, None);
        assert_eq!(workspace.shared_timeframe, Timeframe::DAY_1);
        assert_eq!(workspace.charts.len(), 1);
        assert_eq!(workspace.charts[0].symbol, "ETHUSDT");
        assert!(!workspace.charts[0].indicators.show_ema);
        assert!(!workspace.is_dirty());
    }

    #[test]
    fn new_layout_asks_before_discarding_unsaved_changes() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(8);
        chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        assert!(workspace.save_named("Manual".to_owned(), None));
        workspace.charts[0].indicators.show_ema = true;
        assert!(workspace.is_dirty());

        workspace.request_new_layout(&ctx);
        assert_eq!(workspace.layout.pending, Some(PendingLayout::New));
        assert!(workspace.layout.active_view_id.is_some());
    }

    #[test]
    fn new_layout_with_no_focused_market_keeps_the_next_asset_unnamed() {
        let ctx = egui::Context::default();
        let mut saved = empty_workspace(1);
        saved.shared_timeframe = Timeframe::HOUR_4;
        chart_with_drawings(&mut saved, "BTCUSDT", &[]);
        saved.charts[0].indicators.show_ema = true;
        assert!(saved.save_named("Swing".to_owned(), None));

        // On an empty tab (no focused market), choosing New layout opts out of the last layout
        // so the next picked asset starts in a clean unnamed workspace instead of reloading Swing.
        let mut fresh = ChartWorkspace::empty(
            2,
            Timeframe::DAY_1,
            std::sync::Arc::clone(&saved.watchlist),
            saved.quote_book.clone(),
            saved.quote_coordinator.clone(),
            saved.store.clone(),
        );
        fresh.request_new_layout(&ctx);
        fresh.add_chart_for(&InstrumentId::new(DataSource::Binance, "SOLUSDT"), &ctx);
        assert_eq!(fresh.layout.active_view_id, None);
        assert_eq!(fresh.layout.active_view_name, None);
        assert_eq!(fresh.shared_timeframe, Timeframe::DAY_1);
        assert_eq!(fresh.charts.len(), 1);
        assert_eq!(fresh.charts[0].symbol, "SOLUSDT");
        assert!(!fresh.charts[0].indicators.show_ema);
    }

    #[test]
    fn new_layout_choice_on_an_empty_tab_survives_a_restart() {
        let ctx = egui::Context::default();
        let mut saved = empty_workspace(1);
        saved.shared_timeframe = Timeframe::HOUR_4;
        chart_with_drawings(&mut saved, "BTCUSDT", &[]);
        saved.charts[0].indicators.show_ema = true;
        assert!(saved.save_named("Swing".to_owned(), None));

        let mut fresh = ChartWorkspace::empty(
            2,
            Timeframe::DAY_1,
            std::sync::Arc::clone(&saved.watchlist),
            saved.quote_book.clone(),
            saved.quote_coordinator.clone(),
            saved.store.clone(),
        );
        fresh.request_new_layout(&ctx);
        let mut restored = restart(&fresh);
        restored.add_chart_for(&InstrumentId::new(DataSource::Binance, "SOLUSDT"), &ctx);
        assert_eq!(restored.layout.active_view_id, None);
        assert_eq!(restored.shared_timeframe, Timeframe::DAY_1);
        assert_eq!(restored.charts.len(), 1);
        assert_eq!(restored.charts[0].symbol, "SOLUSDT");
        assert!(!restored.charts[0].indicators.show_ema);
    }

    #[test]
    fn adding_a_chart_to_a_linked_workspace_leaves_existing_panes_alone() {
        use local_charts_market::venue::search::SearchResult;
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        workspace.add_chart_with_symbol("BTCUSDT", DataSource::Binance, &ctx);
        workspace.add_chart_with_symbol("BTCUSDT", DataSource::Binance, &ctx);
        workspace.sync.symbol = true;
        assert!(workspace.save_named("Linked".to_owned(), None));

        workspace.add_from_search(
            &SearchResult::new(DataSource::Binance, "ETHUSDT", "ETHUSDT"),
            &ctx,
        );
        let symbols: Vec<&str> = workspace.charts.iter().map(|c| c.symbol.as_str()).collect();
        assert_eq!(symbols, ["BTCUSDT", "BTCUSDT", "ETHUSDT"]);

        let sol = WatchlistInstrument::from_market(DataSource::Binance, "SOLUSDT", "SOLUSDT");
        workspace.add_chart_from_instrument(&sol, &ctx);
        let symbols: Vec<&str> = workspace.charts.iter().map(|c| c.symbol.as_str()).collect();
        assert_eq!(symbols, ["BTCUSDT", "BTCUSDT", "ETHUSDT", "SOLUSDT"]);
    }

    #[test]
    fn opening_a_coinmarketcap_gauge_on_an_empty_tab_keeps_linked_price_panes() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        tab.sync.symbol = true;
        assert!(tab.save_named("Linked".to_owned(), None));

        let mut fresh = ChartWorkspace::empty(
            2,
            Timeframe::DAY_1,
            std::sync::Arc::clone(&tab.watchlist),
            tab.quote_book.clone(),
            tab.quote_coordinator.clone(),
            tab.store.clone(),
        );
        let gauge = InstrumentId::new(DataSource::CoinMarketCap, "fear-greed");
        let outcome = fresh.add_chart_for(&gauge, &ctx);
        assert!(outcome.created);
        assert_eq!(fresh.charts.len(), 3);
        assert_eq!(fresh.charts[0].symbol, "BTCUSDT");
        assert_eq!(fresh.charts[1].symbol, "ETHUSDT");
        assert_eq!(fresh.charts[2].source, DataSource::CoinMarketCap);
        assert_eq!(fresh.charts[2].symbol, "fear-greed");
        assert_eq!(fresh.focused, Some(outcome.chart_id));
        assert!(!fresh.is_dirty());
    }
}

#[cfg(test)]
mod timeframe_fuzz;
