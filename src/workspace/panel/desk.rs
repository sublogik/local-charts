//! Applies the four curated Trading Desk starting layouts ([`DeskPreset`]) with full,
//! lossless Undo/Redo support via [`crate::workspace::undo::GridSnapshot`].

use super::change::SlotChange;
use crate::model::ChartSyncSettings;
use crate::model::panel::desk::DeskPreset;
use crate::model::panel::slot::{Arrangement, Content, Slot};
use crate::model::panel::{Panel, PanelKind, RightSlotSpan};
use crate::workspace::ChartWorkspace;
use eframe::egui;
use local_charts_chart_core::grid::{self, ChartColumn};
use local_charts_market_core::DataSource;
use std::collections::HashSet;

impl ChartWorkspace {
    /// Applies one of the 4 curated Trading Desk starting layouts, prompting first if an open
    /// charts-only saved layout would gain panels, and recording a lossless Undo step.
    pub fn apply_desk_preset(&mut self, preset: DeskPreset, ctx: &egui::Context) {
        self.change_slots(SlotChange::ApplyDesk(preset), ctx);
    }

    pub(super) fn apply_desk_preset_now(&mut self, preset: DeskPreset, ctx: &egui::Context) {
        self.leave_solo();

        let mut before = self.grid_snapshot();
        before.sync = Some(self.sync);
        before.calendar_open = Some(self.calendar_panel.is_some());

        // Collect existing charts in grid order, prioritizing the focused chart first.
        let mut ordered_existing: Vec<u64> = Vec::new();
        if let Some(focused) = self.resolved_focused_id()
            && self.charts.iter().any(|c| c.id == focused)
        {
            ordered_existing.push(focused);
        }
        for col in &self.columns {
            for &place in col.chart_ids() {
                match self.panels.slots.slot(place) {
                    Some(slot) => {
                        for tab in &slot.tabs {
                            if let Content::Chart(cid) = tab
                                && !ordered_existing.contains(cid)
                                && self.charts.iter().any(|c| c.id == *cid)
                            {
                                ordered_existing.push(*cid);
                            }
                        }
                    }
                    None => {
                        if !ordered_existing.contains(&place)
                            && self.charts.iter().any(|c| c.id == place)
                        {
                            ordered_existing.push(place);
                        }
                    }
                }
            }
        }
        for chart in &self.charts {
            if !ordered_existing.contains(&chart.id) {
                ordered_existing.push(chart.id);
            }
        }

        let needed_charts = match preset {
            DeskPreset::OptionsDesk => 1,
            DeskPreset::ActiveTrading => 4,
            DeskPreset::FuturesMacro => 4,
            DeskPreset::MultiChartFocus => 10,
        };

        // Keep existing charts up to `needed_charts`; stash any excess charts in `before` for
        // lossless Undo!
        let kept_ids: Vec<u64> = ordered_existing
            .iter()
            .copied()
            .take(needed_charts)
            .collect();
        let kept_set: HashSet<u64> = kept_ids.iter().copied().collect();
        let mut remaining_charts = Vec::with_capacity(self.charts.len());
        let mut stashed_ids = Vec::new();
        for chart in std::mem::take(&mut self.charts) {
            if kept_set.contains(&chart.id) {
                remaining_charts.push(chart);
            } else {
                stashed_ids.push(chart.id);
                before.stashed_charts.push(chart);
            }
        }
        self.charts = remaining_charts;
        if !stashed_ids.is_empty() {
            self.prune_stale_chart_refs(&stashed_ids);
        }

        // Populate missing chart slots using the preset's curated starter symbols (skipping
        // symbols already open on the tab).
        let mut existing_symbols: HashSet<String> = self
            .charts
            .iter()
            .map(|c| c.symbol.to_ascii_uppercase())
            .collect();
        let mut active_ids = kept_ids;
        let starters = preset.starter_markets();
        let mut starter_idx = 0usize;
        while active_ids.len() < needed_charts {
            let (source, symbol) = pick_starter(starters, &mut starter_idx, &existing_symbols);
            existing_symbols.insert(symbol.to_ascii_uppercase());
            let id = self.fresh_id();
            let chart = self.new_chart(id, symbol, source, ctx);
            self.charts.push(chart);
            active_ids.push(id);
            before.added_charts.push(id);
        }

        // Build the preset's fresh columns & slots arrangement.
        self.panels.slots = Arrangement::default();
        self.grid_resize = None;

        match preset {
            DeskPreset::OptionsDesk => {
                let primary = active_ids[0];
                let opt_slot = self.make_panel_slot(PanelKind::OptionChain);
                let chains_slot = self.make_panel_slot(PanelKind::OrderChains);
                let left = ChartColumn::new(self.fresh_id(), vec![primary]);
                let right = ChartColumn::new(self.fresh_id(), vec![opt_slot, chains_slot]);
                self.columns = vec![left, right];
                grid::set_widths(&mut self.columns, &[55, 45]);
                self.focused = Some(primary);
            }
            DeskPreset::ActiveTrading => {
                let screener_slot = self.make_panel_slot(PanelKind::Screener);
                let news_slot = self.make_panel_slot(PanelKind::News);
                let col0 = ChartColumn::new(self.fresh_id(), vec![active_ids[0], active_ids[1]]);
                let col1 = ChartColumn::new(self.fresh_id(), vec![active_ids[2], active_ids[3]]);
                let col2 = ChartColumn::new(self.fresh_id(), vec![screener_slot, news_slot]);
                self.columns = vec![col0, col1, col2];
                grid::set_widths(&mut self.columns, &[36, 36, 28]);
                self.sync = ChartSyncSettings::default();
                self.focused = Some(active_ids[0]);
            }
            DeskPreset::FuturesMacro => {
                let col0 = ChartColumn::new(self.fresh_id(), vec![active_ids[0], active_ids[1]]);
                let col1 = ChartColumn::new(self.fresh_id(), vec![active_ids[2], active_ids[3]]);
                self.columns = vec![col0, col1];
                self.focused = Some(active_ids[0]);
                if self.calendar_panel.is_none() {
                    self.toggle_calendar();
                }
            }
            DeskPreset::MultiChartFocus => {
                let mut cols = Vec::with_capacity(5);
                for pair in active_ids.chunks(2) {
                    cols.push(ChartColumn::new(self.fresh_id(), pair.to_vec()));
                }
                self.columns = cols;
                self.focused = Some(active_ids[0]);
                // Combine the right-hand column across both rows into a swappable panel slot
                // (defaulting to News, with original charts 9 & 10 cleanly parked for restore).
                self.apply_set_right_slot_inner(PanelKind::News, RightSlotSpan::BothRight, None);
            }
        }

        self.history.record_grid(before);
        self.settle_slots();
        self.rouse_charts();
        self.wake_empty_visible_charts(ctx);
        self.settle_intervals(ctx);
        self.focus_in_view();
        self.follow_shared_drawings();
        ctx.request_repaint();
    }

    fn make_panel_slot(&mut self, kind: PanelKind) -> u64 {
        let slot_id = self.fresh_id();
        let panel_id = self.fresh_id();
        let panel = Panel::new(panel_id, kind.clone());
        self.panels
            .slots
            .slots
            .push(Slot::new(slot_id, Content::Panel(panel)));
        self.promote_panel_live(&kind, panel_id);
        slot_id
    }

    /// Clears transient per-chart hub, context-panel, popover, and replay references whenever
    /// charts are stashed out of `self.charts` by a desk transition or Undo/Redo step.
    pub(in crate::workspace) fn prune_stale_chart_refs(&mut self, removed_ids: &[u64]) {
        for &chart_id in removed_ids {
            self.sync_hub.forget(chart_id);
            self.overlay_hub.forget_chart(chart_id);
            self.script_setups.forget_chart(chart_id);
            if self.context.tree_chart == Some(chart_id) {
                self.context.tree_chart = None;
            }
            if self.context.stats_chart == Some(chart_id) {
                self.context.stats_chart = None;
            }
            if self.context.logs.chart == Some(chart_id) {
                self.context.logs.chart = None;
            }
            if self.context.table_chart == Some(chart_id) {
                self.context.table_chart = None;
            }
            if self.settings_chart == Some(chart_id) {
                self.settings_chart = None;
            }
            if self.removing_chart == Some(chart_id) {
                self.removing_chart = None;
            }
            if self.selected_indicator.is_some_and(|(id, _)| id == chart_id) {
                self.selected_indicator = None;
            }
            if self.replay.steps_through(chart_id) {
                self.replay.rebase_on_new_bars(None);
                self.replay.forget_source_chart();
            }
        }
        self.reconcile_selection();
    }
}

fn pick_starter<'a>(
    starters: &'a [(DataSource, &'a str)],
    cursor: &mut usize,
    used: &HashSet<String>,
) -> (DataSource, &'a str) {
    for offset in 0..starters.len() {
        let idx = (*cursor + offset) % starters.len();
        let candidate = starters[idx];
        if !used.contains(&candidate.1.to_ascii_uppercase()) {
            *cursor = (idx + 1) % starters.len();
            return candidate;
        }
    }
    let fallback = starters[*cursor % starters.len()];
    *cursor = (*cursor + 1) % starters.len();
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::paper::PaperHost;
    use crate::ui::render_tests::{Screen, gallery_dir};
    use crate::ui::theme::{self, AppTheme};
    use crate::workspace::test_support::empty_workspace;
    use std::sync::{Arc, Mutex};

    #[test]
    fn options_desk_builds_chart_plus_option_chain_and_order_chains_and_undoes_losslessly() {
        let ctx = egui::Context::default();
        let mut ws = empty_workspace(1);
        ws.add_chart_with_symbol("NVDA", DataSource::Yahoo, &ctx);
        let original_id = ws.charts[0].id;
        assert_eq!(ws.charts.len(), 1);

        ws.apply_desk_preset(DeskPreset::OptionsDesk, &ctx);
        assert_eq!(ws.charts.len(), 1);
        assert_eq!(ws.charts[0].id, original_id);
        assert_eq!(ws.columns.len(), 2);
        assert_eq!(ws.columns[0].chart_ids(), &[original_id]);
        assert_eq!(ws.columns[1].chart_ids().len(), 2);

        let right_kinds: Vec<PanelKind> = ws.columns[1]
            .chart_ids()
            .iter()
            .filter_map(|&place| match ws.panels.slots.shown_at(place) {
                Content::Panel(p) => Some(p.kind),
                Content::Chart(_) => None,
            })
            .collect();
        assert_eq!(
            right_kinds,
            vec![PanelKind::OptionChain, PanelKind::OrderChains]
        );

        // Undo restores the original single chart cleanly.
        assert!(ws.history.can_undo());
        ws.undo(&ctx);
        assert_eq!(ws.charts.len(), 1);
        assert_eq!(ws.charts[0].id, original_id);
        assert!(ws.panels.slots.is_plain());
        assert_eq!(ws.columns.len(), 1);

        // Redo brings Options Desk right back.
        ws.redo(&ctx);
        assert_eq!(ws.columns.len(), 2);
        assert_eq!(ws.columns[1].chart_ids().len(), 2);
    }

    #[test]
    fn active_trading_desk_builds_2x2_charts_plus_screener_and_news_and_undoes_to_blank() {
        let ctx = egui::Context::default();
        let mut ws = empty_workspace(1);
        assert!(ws.is_blank());

        ws.apply_desk_preset(DeskPreset::ActiveTrading, &ctx);
        assert_eq!(ws.charts.len(), 4);
        assert_eq!(ws.columns.len(), 3);
        assert_eq!(ws.columns[0].chart_ids().len(), 2);
        assert_eq!(ws.columns[1].chart_ids().len(), 2);
        assert_eq!(ws.columns[2].chart_ids().len(), 2);
        let right_kinds: Vec<PanelKind> = ws.columns[2]
            .chart_ids()
            .iter()
            .filter_map(|&place| match ws.panels.slots.shown_at(place) {
                Content::Panel(p) => Some(p.kind),
                Content::Chart(_) => None,
            })
            .collect();
        assert_eq!(right_kinds, vec![PanelKind::Screener, PanelKind::News]);

        ws.undo(&ctx);
        assert!(ws.is_blank(), "undo from blank tab restores blank tab");
    }

    #[test]
    fn futures_macro_desk_loads_macro_futures_and_opens_calendar_and_undoes() {
        let ctx = egui::Context::default();
        let mut ws = empty_workspace(1);
        assert!(ws.calendar_panel.is_none());

        ws.apply_desk_preset(DeskPreset::FuturesMacro, &ctx);
        assert_eq!(ws.charts.len(), 4);
        let syms: Vec<&str> = ws.charts.iter().map(|c| c.symbol.as_str()).collect();
        assert_eq!(syms, vec!["ES=F", "NQ=F", "CL=F", "GC=F"]);
        assert!(ws.calendar_panel.is_some());

        ws.undo(&ctx);
        assert!(ws.is_blank());
        assert!(ws.calendar_panel.is_none());
    }

    #[test]
    fn multi_chart_focus_creates_10_slot_grid_with_combined_right_column_and_undoes() {
        let ctx = egui::Context::default();
        let mut ws = empty_workspace(1);
        ws.add_chart_with_symbol("AAPL", DataSource::Yahoo, &ctx);
        let orig = ws.charts[0].id;

        ws.apply_desk_preset(DeskPreset::MultiChartFocus, &ctx);
        assert_eq!(ws.charts.len(), 10);
        assert_eq!(ws.columns.len(), 5);
        assert_eq!(
            ws.right_slot_menu(),
            Some(Some((PanelKind::News, RightSlotSpan::BothRight)))
        );

        ws.undo(&ctx);
        assert_eq!(ws.charts.len(), 1);
        assert_eq!(ws.charts[0].id, orig);
        assert!(ws.panels.slots.is_plain());
    }

    #[test]
    #[ignore = "writes gallery PNGs when DEGENVIEW_GALLERY_DIR is set"]
    fn gallery_of_desk_layouts() {
        if gallery_dir().is_none() {
            return;
        }
        let _theme = theme::RestoreDefaultTheme;
        for (preset, slug) in [
            (DeskPreset::OptionsDesk, "desk-options"),
            (DeskPreset::ActiveTrading, "desk-active-trading"),
        ] {
            for (look, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
                let mut screen = Screen::new(egui::vec2(1280.0, 760.0));
                theme::apply(&screen.ctx, app_theme);
                let mut ws = empty_workspace(1);
                ws.apply_desk_preset(preset, &screen.ctx);
                let paper = Arc::new(Mutex::new(PaperHost::load(Arc::clone(&ws.store))));
                let mut last = None;
                for _ in 0..3 {
                    last = Some(screen.run(vec![], |ui| {
                        let _ = ws.ui(ui, &paper);
                    }));
                }
                screen.save(&format!("{slug}-{look}"), last.unwrap());
            }
        }
    }
}
