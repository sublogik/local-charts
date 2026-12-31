//! General grid-slot panel replacement and multi-cell combining/splitting.
//!
//! Any cell in any grid can host any offered [`PanelKind`] (`News`, `Screener`, `Watchlist`,
//! `Performance`, …) in place of its chart, switch between tools or back to its chart, and combine
//! with adjacent cells (vertically within a column or horizontally across columns/bands) while
//! remembering every displaced chart and exact split ratio for Undo/Redo, splitting, closing,
//! saved layouts and restarts.

use super::change::SlotChange;
use super::view::news::NEWS_SETTINGS;
use crate::host::news::Saved;
use crate::model::panel::slot::{
    Absorbed, AbsorbedPlace, Content, Slot, SlotLink, SlotSpan, SpanDirection,
};
use crate::model::panel::{Panel, PanelKind, RightSlotSpan};
use crate::workspace::ChartWorkspace;
use eframe::egui;
use local_charts_chart_core::grid::{self, ChartColumn};

/// Column width shares when any column has a non-even width; empty for an even split.
fn column_widths_snapshot(columns: &[ChartColumn]) -> Vec<u32> {
    if grid::sizes(columns).iter().all(|size| size.width.is_none()) {
        Vec::new()
    } else {
        grid::column_shares(columns)
    }
}

/// Row height shares of `column` when non-even; empty for an even split.
fn row_heights_snapshot(column: &ChartColumn) -> Vec<u32> {
    let shares = column.row_shares();
    if shares.windows(2).all(|pair| pair[0] == pair[1]) {
        Vec::new()
    } else {
        shares
    }
}

impl ChartWorkspace {
    /// Whether the grid is laid out in horizontal bands rather than vertical columns.
    pub(in crate::workspace) fn is_horizontal_grid(&self) -> bool {
        self.columns
            .first()
            .is_some_and(ChartColumn::horizontal)
    }

    /// `(column_index, row_index)` of `place` in `self.columns`.
    pub(in crate::workspace) fn place_coords(&self, place: u64) -> Option<(usize, usize)> {
        self.columns.iter().enumerate().find_map(|(col, column)| {
            column
                .chart_ids()
                .iter()
                .position(|&id| id == place)
                .map(|row| (col, row))
        })
    }

    /// Combine directions currently valid for `place`.
    pub(in crate::workspace) fn available_spans(&self, place: u64) -> Vec<SpanDirection> {
        let Some((col, row)) = self.place_coords(place) else {
            return Vec::new();
        };
        let rows = self.columns[col].chart_ids().len();
        let mut dirs = Vec::new();
        if row + 1 < rows {
            dirs.push(SpanDirection::NextInColumn);
        }
        if row > 0 {
            dirs.push(SpanDirection::PrevInColumn);
        }
        if rows == 1 {
            if col + 1 < self.columns.len() {
                dirs.push(SpanDirection::NextColumn);
            }
            if col > 0 {
                dirs.push(SpanDirection::PrevColumn);
            }
        }
        dirs
    }

    /// Active [`SlotSpan`] on `place`, if it is a managed/combined slot.
    pub(in crate::workspace) fn slot_span_at(&self, place: u64) -> Option<&SlotSpan> {
        self.panels.slots.slot(place)?.span.as_ref()
    }

    /// Quick right-hand placement summary for grids with a two-row right-hand column (e.g. the
    /// ten-chart 5×2 grid, or any `N×2` grid). Returns:
    /// - `None`: right-hand column is not a 2-row column (or a combined 2-row right-hand slot).
    /// - `Some(None)`: right-hand column has 2 rows and no panel currently covers top-right.
    /// - `Some(Some((kind, TopRight)))`: `kind` covers the top-right cell (1 slot).
    /// - `Some(Some((kind, BothRight)))`: `kind` spans both right-hand cells (2 slots).
    pub fn right_slot_menu(&self) -> Option<Option<(PanelKind, RightSlotSpan)>> {
        if self.columns.len() < 2 || self.is_horizontal_grid() {
            return None;
        }
        let right = self.columns.last()?.chart_ids();
        match right {
            [top_place, _bottom_place] => {
                if let Some(slot) = self.panels.slots.slot(*top_place)
                    && let Some(span) = &slot.span
                    && span.panel_covering
                    && !span.is_combined()
                    && let Some(Content::Panel(panel)) = slot.front()
                {
                    return Some(Some((panel.kind.clone(), RightSlotSpan::TopRight)));
                }
                Some(None)
            }
            [right_place] => {
                let slot = self.panels.slots.slot(*right_place)?;
                let span = slot.span.as_ref()?;
                let single_vertical = span.absorbed.len() == 1
                    && matches!(
                        span.absorbed[0].direction,
                        SpanDirection::NextInColumn | SpanDirection::PrevInColumn
                    );
                if !single_vertical {
                    return None;
                }
                if span.panel_covering
                    && let Some(Content::Panel(panel)) = slot.front()
                {
                    Some(Some((panel.kind.clone(), RightSlotSpan::BothRight)))
                } else {
                    Some(None)
                }
            }
            _ => None,
        }
    }

    // MARK: Public / UI entry points

    /// Switches ANY cell `place` to display `kind` (`News`, `Screener`, `Watchlist`,
    /// `Performance`, …), preserving its displaced chart(s), any active multi-cell span, and
    /// exact split sizes.
    pub fn set_place_panel(
        &mut self,
        place: u64,
        kind: PanelKind,
        news_saved: Option<Saved>,
        ctx: &egui::Context,
    ) {
        let place = self.panels.slots.place_of(place);
        if self.place_coords(place).is_none() {
            return;
        }
        self.change_slots(
            SlotChange::SetPlacePanel {
                place,
                kind,
                news_saved,
            },
            ctx,
        );
    }

    /// Combines ANY cell `place` (chart or panel) with its neighbor in `direction`.
    pub fn expand_place(&mut self, place: u64, direction: SpanDirection, ctx: &egui::Context) {
        let place = self.panels.slots.place_of(place);
        if !self.available_spans(place).contains(&direction) {
            return;
        }
        self.change_slots(SlotChange::ExpandPlace { place, direction }, ctx);
    }

    /// Splits one combined step back out of `place`, restoring the displaced cell(s)/column and
    /// exact split ratio.
    pub fn shrink_place(&mut self, place: u64, ctx: &egui::Context) {
        let place = self.panels.slots.place_of(place);
        if !self.slot_span_at(place).is_some_and(SlotSpan::is_combined) {
            return;
        }
        let before = self.grid_snapshot();
        if self.unwind_one_step(place) {
            self.finish_span_mutation(before, Some(ctx));
        }
    }

    /// Switches a panel-covered cell back to its original chart (if combined, keeps the combined
    /// tall/wide span with the chart in front; if 1-cell, restores cleanly to a plain chart).
    pub fn switch_place_to_chart(&mut self, place: u64, ctx: &egui::Context) {
        let place = self.panels.slots.place_of(place);
        let Some(span) = self.slot_span_at(place) else {
            return;
        };
        if !span.panel_covering {
            return;
        }
        if !span.is_combined() {
            self.restore_place(place, Some(ctx));
            return;
        }
        let before = self.grid_snapshot();
        if let Some(slot) = self
            .panels
            .slots
            .slots
            .iter_mut()
            .find(|slot| slot.id == place)
            && let Some(span) = &mut slot.span
            && span.panel_covering
        {
            let parked = span.parked_count();
            if slot.tabs.len() > parked {
                slot.tabs.truncate(parked);
            }
            span.panel_covering = false;
            if let Some(active) = slot
                .tabs
                .get(span.original_active)
                .or_else(|| slot.tabs.first())
            {
                slot.active = active.id();
            }
            self.finish_span_mutation(before, Some(ctx));
        }
    }

    /// Closes any covering panel on `place`, unwinds ALL combined neighbors, and restores every
    /// displaced chart and exact split ratio. Returns `true` if `place` had a [`SlotSpan`].
    pub fn restore_place(&mut self, place: u64, ctx: Option<&egui::Context>) -> bool {
        let place = self.panels.slots.place_of(place);
        if self.slot_span_at(place).is_none() {
            return false;
        }
        let before = self.grid_snapshot();
        self.unwind_all_and_restore(place);
        self.finish_span_mutation(before, ctx);
        true
    }

    /// Quick right-hand placement for a multi-row grid (e.g. ten-chart 5×2 grid):
    /// - `Some((kind, TopRight))`: places `kind` in the top-right cell (1 slot)
    /// - `Some((kind, BothRight))`: places `kind` across both right-hand cells (2 slots)
    /// - `None`: restores the original right-hand chart(s) and exact sizes
    pub fn set_right_slot(
        &mut self,
        target: Option<(PanelKind, RightSlotSpan)>,
        news_saved: Option<Saved>,
        ctx: &egui::Context,
    ) {
        if self.right_slot_menu().is_none() {
            return;
        }
        match target {
            Some((kind, span)) => {
                self.change_slots(
                    SlotChange::SetRightSlot {
                        kind,
                        span,
                        news_saved,
                    },
                    ctx,
                );
            }
            None => {
                if let Some(&place) = self
                    .columns
                    .last()
                    .and_then(|column| column.chart_ids().first())
                {
                    self.restore_place(place, Some(ctx));
                }
            }
        }
    }

    // MARK: Internal SlotChange executors

    pub(super) fn apply_set_place_panel(
        &mut self,
        place: u64,
        kind: PanelKind,
        news_saved: Option<Saved>,
        ctx: &egui::Context,
    ) {
        let place = self.panels.slots.place_of(place);
        if self.place_coords(place).is_none() {
            return;
        }
        // No-op if this place is already showing this exact panel kind as its covering panel.
        if let Some(slot) = self.panels.slots.slot(place)
            && slot.span.as_ref().is_some_and(|s| s.panel_covering)
            && matches!(slot.front(), Some(Content::Panel(panel)) if panel.kind == kind)
        {
            return;
        }
        let before = self.grid_snapshot();
        if let Some(panel_id) = self.put_panel_on_place(place, kind.clone(), news_saved) {
            self.promote_panel_live(&kind, panel_id);
            self.finish_span_mutation(before, Some(ctx));
        }
    }

    pub(super) fn apply_expand_place(
        &mut self,
        place: u64,
        direction: SpanDirection,
        ctx: &egui::Context,
    ) {
        let place = self.panels.slots.place_of(place);
        if !self.available_spans(place).contains(&direction) {
            return;
        }
        let before = self.grid_snapshot();
        if self.combine_in_direction(place, direction).is_some() {
            self.finish_span_mutation(before, Some(ctx));
        }
    }

    pub(super) fn apply_set_right_slot(
        &mut self,
        kind: PanelKind,
        target_span: RightSlotSpan,
        news_saved: Option<Saved>,
        ctx: &egui::Context,
    ) {
        if self.right_slot_menu().is_none() {
            return;
        }
        let before = self.grid_snapshot();
        self.apply_set_right_slot_inner(kind, target_span, news_saved);
        if self.columns != before.columns || self.panels.slots != before.slots {
            self.finish_span_mutation(before, Some(ctx));
        }
    }

    pub(super) fn apply_set_right_slot_inner(
        &mut self,
        kind: PanelKind,
        target_span: RightSlotSpan,
        news_saved: Option<Saved>,
    ) {
        let Some(&top_place) = self
            .columns
            .last()
            .and_then(|column| column.chart_ids().first())
        else {
            return;
        };
        let currently_both = self
            .columns
            .last()
            .is_some_and(|column| column.chart_ids().len() == 1);
        let mut active_place = top_place;

        // Adjust span first if shrinking from BothRight -> TopRight, or expand after placing.
        match target_span {
            RightSlotSpan::TopRight => {
                if currently_both {
                    let absorbed_up = self.slot_span_at(active_place).is_some_and(|span| {
                        span.absorbed
                            .last()
                            .is_some_and(|step| step.direction == SpanDirection::PrevInColumn)
                    });
                    if absorbed_up {
                        // Bottom-up combine (`PrevInColumn`) parked the top chart while keeping the
                        // panel on the bottom slot: restore both slots first so top-right alone
                        // receives the panel without leaving a duplicate panel on bottom-right.
                        self.unwind_all_and_restore(active_place);
                    } else {
                        self.unwind_one_step(active_place);
                    }
                    // After unwinding, top-right is column.last()[0] (our slot or restored top).
                    if let Some(&new_top) = self
                        .columns
                        .last()
                        .and_then(|column| column.chart_ids().first())
                    {
                        active_place = new_top;
                    }
                }
                if let Some(panel_id) =
                    self.put_panel_on_place(active_place, kind.clone(), news_saved)
                {
                    self.promote_panel_live(&kind, panel_id);
                }
            }
            RightSlotSpan::BothRight => {
                if let Some(panel_id) =
                    self.put_panel_on_place(active_place, kind.clone(), news_saved)
                {
                    self.promote_panel_live(&kind, panel_id);
                    active_place = self.panels.slots.place_of(panel_id);
                }
                if !currently_both {
                    self.combine_in_direction(active_place, SpanDirection::NextInColumn);
                }
            }
        }
    }

    /// Restores a managed/spanned slot when its covering panel (or a content in a spanned slot)
    /// is closed via `close_content`. Returns `true` if handled.
    pub(super) fn restore_if_managed_panel(
        &mut self,
        content_id: u64,
        ctx: Option<&egui::Context>,
    ) -> bool {
        let Some(slot) = self.panels.slots.slot_of(content_id) else {
            return false;
        };
        let Some(span) = &slot.span else {
            return false;
        };
        if !span.panel_covering {
            return false;
        }
        let is_covering = slot
            .tabs
            .get(span.parked_count())
            .is_some_and(|tab| tab.id() == content_id);
        if !is_covering {
            return false;
        }
        let slot_id = slot.id;
        self.restore_place(slot_id, ctx)
    }

    /// Pops out the covering panel of a managed/spanned slot for [`Self::give_up`], restoring the
    /// original displaced charts and exact sizes in this tab while returning a clean [`Panel`].
    pub(super) fn detach_managed_panel(&mut self, content_id: u64) -> Option<(Panel, SlotLink)> {
        let slot = self.panels.slots.slot_of(content_id)?;
        let span = slot.span.as_ref()?;
        if !span.panel_covering {
            return None;
        }
        let is_covering = slot
            .tabs
            .get(span.parked_count())
            .is_some_and(|tab| tab.id() == content_id);
        if !is_covering {
            return None;
        }
        let slot_id = slot.id;
        let link = slot.link;
        let panel = self.panel(content_id)?.clone();
        let before = self.grid_snapshot();
        self.unwind_all_and_restore(slot_id);
        self.finish_span_mutation(before, None);
        Some((panel, link))
    }

    /// Unwinds any managed/combined span holding `chart_id` before `chart_id` is removed, popped
    /// out, or dragged out of the slot so every displaced cell and split ratio is restored cleanly
    /// and `SlotSpan` invariants are never corrupted.
    pub(in crate::workspace) fn unwind_managed_for_chart_leave(&mut self, chart_id: u64) -> bool {
        let Some(slot_id) = self
            .panels
            .slots
            .slot_of(chart_id)
            .filter(|slot| slot.span.is_some())
            .map(|slot| slot.id)
        else {
            return false;
        };
        self.unwind_all_and_restore(slot_id);
        self.settle_slots();
        self.rouse_charts();
        true
    }

    // MARK: Core slot & column mechanics

    fn finish_span_mutation(
        &mut self,
        before: crate::workspace::undo::GridSnapshot,
        ctx: Option<&egui::Context>,
    ) {
        self.leave_solo();
        self.settle_slots();
        self.rouse_charts();
        if let Some(ctx) = ctx {
            self.wake_empty_visible_charts(ctx);
            self.settle_intervals(ctx);
            ctx.request_repaint();
        }
        self.focus_in_view();
        self.history.record_grid(before);
    }

    /// Makes a newly placed Watchlist or Screener panel live immediately instead of showing
    /// "It is open at the side. [Show here]".
    pub(super) fn promote_panel_live(&mut self, kind: &PanelKind, panel_id: u64) {
        match kind {
            PanelKind::Watchlist => {
                self.watchlist_pane.set_visible(false);
                self.panels.front.insert(PanelKind::Watchlist, panel_id);
            }
            PanelKind::Screener => {
                if self.screener.docked_in(self.id) {
                    self.screener.hide();
                }
                self.panels.front.insert(PanelKind::Screener, panel_id);
            }
            _ => {}
        }
    }

    /// Ensures `place` is a `Slot` with `span: Some(...)` and returns its slot id.
    fn ensure_spanned_slot(&mut self, place: u64) -> Option<u64> {
        let (col_idx, _) = self.place_coords(place)?;
        let saved_widths = column_widths_snapshot(&self.columns);
        let saved_heights = row_heights_snapshot(&self.columns[col_idx]);
        let saved_column_count = self.columns.len();
        let saved_row_count = self.columns[col_idx].chart_ids().len();

        let next_id = &mut self.next_id;
        let slot = self.panels.slots.slot_at(&mut self.columns, place, || {
            *next_id += 1;
            *next_id - 1
        });
        if slot.span.is_none() {
            let original_active = slot
                .tabs
                .iter()
                .position(|tab| tab.id() == slot.active)
                .unwrap_or(0);
            slot.span = Some(SlotSpan {
                original_count: slot.tabs.len(),
                original_active,
                original_link: slot.link,
                panel_covering: false,
                saved_widths,
                saved_heights,
                saved_column_count,
                saved_row_count,
                absorbed: Vec::new(),
            });
        }
        Some(slot.id)
    }

    /// Places or replaces the covering panel on `place`, preserving any existing `SlotSpan`.
    fn put_panel_on_place(
        &mut self,
        place: u64,
        kind: PanelKind,
        news_saved: Option<Saved>,
    ) -> Option<u64> {
        let slot_id = self.ensure_spanned_slot(place)?;
        // Reuse an already-covering panel of the exact same kind (e.g. expanding TopRight -> BothRight).
        if let Some(slot) = self.panels.slots.slot(slot_id)
            && let Some(span) = &slot.span
            && span.panel_covering
            && let Some(Content::Panel(existing)) = slot.tabs.get(span.parked_count())
            && existing.kind == kind
        {
            let existing_id = existing.id;
            if let Some(saved) = news_saved
                && kind == PanelKind::News
                && let Some(panel) = self.panels.slots.panel_mut(existing_id)
            {
                panel.set(NEWS_SETTINGS, &saved);
            }
            if let Some(slot) = self
                .panels
                .slots
                .slots
                .iter_mut()
                .find(|s| s.id == slot_id)
            {
                slot.active = existing_id;
            }
            return Some(existing_id);
        }

        let mut panel = Panel::new(self.fresh_id(), kind.clone());
        if kind == PanelKind::News
            && let Some(saved) = news_saved
        {
            panel.set(NEWS_SETTINGS, &saved);
        }
        let panel_id = panel.id;
        let slot = self
            .panels
            .slots
            .slots
            .iter_mut()
            .find(|slot| slot.id == slot_id)?;
        let span = slot.span.as_mut()?;
        let parked = span.parked_count();
        if span.panel_covering && slot.tabs.len() > parked {
            slot.tabs[parked] = Content::Panel(panel);
        } else {
            slot.tabs.insert(parked.min(slot.tabs.len()), Content::Panel(panel));
            span.panel_covering = true;
        }
        slot.active = panel_id;
        Some(panel_id)
    }

    fn take_place_contents(&mut self, place: u64) -> (Vec<Content>, AbsorbedPlace) {
        if let Some(index) = self
            .panels
            .slots
            .slots
            .iter()
            .position(|slot| slot.id == place)
        {
            let slot = self.panels.slots.slots.remove(index);
            let active = slot
                .tabs
                .iter()
                .position(|tab| tab.id() == slot.active)
                .unwrap_or(0);
            let count = slot.tabs.len();
            (
                slot.tabs,
                AbsorbedPlace {
                    count,
                    active,
                    link: slot.link,
                    span: slot.span.map(Box::new),
                },
            )
        } else {
            (
                vec![Content::Chart(place)],
                AbsorbedPlace {
                    count: 1,
                    active: 0,
                    link: SlotLink::AsTab,
                    span: None,
                },
            )
        }
    }

    /// Combines `place` with its neighbor in `direction`, updating sizes cleanly and recording
    /// one [`Absorbed`] frame on its [`SlotSpan`]. Returns the slot id.
    fn combine_in_direction(&mut self, place: u64, direction: SpanDirection) -> Option<u64> {
        let (col_idx, row_idx) = self.place_coords(place)?;
        let col_id = self.columns[col_idx].id;
        let column_widths = column_widths_snapshot(&self.columns);
        let column_heights = row_heights_snapshot(&self.columns[col_idx]);

        match direction {
            SpanDirection::NextInColumn | SpanDirection::PrevInColumn => {
                let rows = self.columns[col_idx].chart_ids().len();
                let neighbor_row = match direction {
                    SpanDirection::NextInColumn if row_idx + 1 < rows => row_idx + 1,
                    SpanDirection::PrevInColumn if row_idx > 0 => row_idx - 1,
                    _ => return None,
                };
                let neighbor_place = self.columns[col_idx].chart_ids()[neighbor_row];
                let slot_id = self.ensure_spanned_slot(place)?;
                // Compute merged row heights so any third/other rows in the column stay put.
                let merged_heights = if rows > 2 {
                    let mut shares = self.columns[col_idx].row_shares();
                    let keep = row_idx.min(neighbor_row);
                    let drop = row_idx.max(neighbor_row);
                    shares[keep] = shares[keep].saturating_add(shares[drop]);
                    shares.remove(drop);
                    Some(shares)
                } else {
                    None
                };
                let (neighbor_tabs, absorbed_place) = self.take_place_contents(neighbor_place);
                grid::remove(&mut self.columns, neighbor_place);
                if let Some(shares) = merged_heights {
                    grid::set_row_heights(&mut self.columns, col_id, &shares);
                }
                let slot = self
                    .panels
                    .slots
                    .slots
                    .iter_mut()
                    .find(|slot| slot.id == slot_id)?;
                let span = slot.span.as_mut()?;
                let insert_at = span.parked_count().min(slot.tabs.len());
                slot.tabs.splice(insert_at..insert_at, neighbor_tabs);
                span.absorbed.push(Absorbed {
                    direction,
                    places: vec![absorbed_place],
                    column_heights,
                    absorbed_column_heights: Vec::new(),
                    absorbed_column_id: 0,
                    column_widths,
                });
                Some(slot_id)
            }
            SpanDirection::NextColumn | SpanDirection::PrevColumn => {
                if self.columns[col_idx].chart_ids().len() != 1 {
                    return None;
                }
                let neighbor_col = match direction {
                    SpanDirection::NextColumn if col_idx + 1 < self.columns.len() => col_idx + 1,
                    SpanDirection::PrevColumn if col_idx > 0 => col_idx - 1,
                    _ => return None,
                };
                let slot_id = self.ensure_spanned_slot(place)?;
                let absorbed_column_id = self.columns[neighbor_col].id;
                let absorbed_column_heights = row_heights_snapshot(&self.columns[neighbor_col]);
                // Combine the two columns' width shares so every other column stays put.
                let merged_widths = if self.columns.len() > 2 {
                    let mut shares = grid::column_shares(&self.columns);
                    let keep = col_idx.min(neighbor_col);
                    let drop = col_idx.max(neighbor_col);
                    shares[keep] = shares[keep].saturating_add(shares[drop]);
                    shares.remove(drop);
                    Some(shares)
                } else {
                    None
                };
                let neighbor_places: Vec<u64> =
                    self.columns[neighbor_col].chart_ids().to_vec();
                let mut absorbed_tabs = Vec::new();
                let mut absorbed_places = Vec::new();
                for neighbor_place in neighbor_places {
                    let (tabs, info) = self.take_place_contents(neighbor_place);
                    absorbed_tabs.extend(tabs);
                    absorbed_places.push(info);
                }
                grid::remove_column(&mut self.columns, neighbor_col);
                if let Some(shares) = merged_widths {
                    grid::set_widths(&mut self.columns, &shares);
                }
                let slot = self
                    .panels
                    .slots
                    .slots
                    .iter_mut()
                    .find(|slot| slot.id == slot_id)?;
                let span = slot.span.as_mut()?;
                let insert_at = span.parked_count().min(slot.tabs.len());
                slot.tabs.splice(insert_at..insert_at, absorbed_tabs);
                span.absorbed.push(Absorbed {
                    direction,
                    places: absorbed_places,
                    column_heights,
                    absorbed_column_heights,
                    absorbed_column_id,
                    column_widths,
                });
                Some(slot_id)
            }
        }
    }

    /// Unwinds the top [`Absorbed`] step of `slot_id` and restores its displaced cell(s) / column
    /// and split sizes. Returns `true` if a step was unwound.
    fn unwind_one_step(&mut self, slot_id: u64) -> bool {
        let Some((col_idx, row_idx)) = self.place_coords(slot_id) else {
            return false;
        };
        let col_id = self.columns[col_idx].id;
        let horizontal = self.columns[col_idx].horizontal();
        let (step, drained_tabs, clear_span) = {
            let Some(slot) = self
                .panels
                .slots
                .slots
                .iter_mut()
                .find(|slot| slot.id == slot_id)
            else {
                return false;
            };
            let Some(span) = slot.span.as_mut() else {
                return false;
            };
            let Some(step) = span.absorbed.pop() else {
                return false;
            };
            let start = span.parked_count().min(slot.tabs.len());
            let total: usize = step.places.iter().map(|place| place.count).sum();
            let end = (start + total).min(slot.tabs.len());
            let drained: Vec<Content> = slot.tabs.drain(start..end).collect();
            let clear = !span.panel_covering && span.absorbed.is_empty();
            (step, drained, clear)
        };

        // Reconstruct each absorbed place from `drained_tabs`.
        let mut cursor = drained_tabs.into_iter();
        let mut restored_places = Vec::with_capacity(step.places.len());
        for info in step.places {
            let tabs: Vec<Content> = cursor.by_ref().take(info.count).collect();
            if let Some(place_id) = self.recreate_place(tabs, info.active, info.link, info.span) {
                restored_places.push(place_id);
            }
        }

        match step.direction {
            SpanDirection::NextInColumn => {
                for (offset, place_id) in restored_places.into_iter().enumerate() {
                    grid::insert_in_column(&mut self.columns, col_id, row_idx + 1 + offset, place_id);
                }
                self.restore_column_heights(col_id, &step.column_heights);
            }
            SpanDirection::PrevInColumn => {
                for (offset, place_id) in restored_places.into_iter().enumerate() {
                    grid::insert_in_column(&mut self.columns, col_id, row_idx + offset, place_id);
                }
                self.restore_column_heights(col_id, &step.column_heights);
            }
            SpanDirection::NextColumn | SpanDirection::PrevColumn => {
                if !restored_places.is_empty() {
                    let reuse = step.absorbed_column_id != 0
                        && self
                            .columns
                            .iter()
                            .all(|column| column.id != step.absorbed_column_id);
                    let new_col_id = if reuse {
                        step.absorbed_column_id
                    } else {
                        self.fresh_id()
                    };
                    let column =
                        ChartColumn::with_orientation(new_col_id, restored_places, horizontal);
                    let at = match step.direction {
                        SpanDirection::NextColumn => col_idx + 1,
                        SpanDirection::PrevColumn => col_idx,
                        _ => col_idx,
                    };
                    grid::insert_column(&mut self.columns, at, column);
                    self.restore_column_heights(new_col_id, &step.absorbed_column_heights);
                }
                self.restore_grid_widths(&step.column_widths);
            }
        }

        if clear_span
            && let Some(slot) = self
                .panels
                .slots
                .slots
                .iter_mut()
                .find(|slot| slot.id == slot_id)
        {
            if let Some(span) = slot.span.take() {
                slot.link = span.original_link;
                if let Some(active) = slot
                    .tabs
                    .get(span.original_active)
                    .or_else(|| slot.tabs.first())
                {
                    slot.active = active.id();
                }
            }
        }
        true
    }

    /// Unwinds every [`Absorbed`] step, removes any covering panel, and restores original sizes.
    fn unwind_all_and_restore(&mut self, slot_id: u64) {
        while self
            .slot_span_at(slot_id)
            .is_some_and(SlotSpan::is_combined)
        {
            if !self.unwind_one_step(slot_id) {
                break;
            }
        }
        let saved = {
            let Some(slot_index) = self
                .panels
                .slots
                .slots
                .iter()
                .position(|slot| slot.id == slot_id)
            else {
                return;
            };
            let slot = &mut self.panels.slots.slots[slot_index];
            let Some(span) = slot.span.take() else {
                return;
            };
            if span.panel_covering {
                let parked = span.parked_count().min(slot.tabs.len());
                if slot.tabs.len() > parked {
                    slot.tabs.remove(parked);
                }
            }
            slot.link = span.original_link;
            if let Some(active) = slot
                .tabs
                .get(span.original_active)
                .or_else(|| slot.tabs.first())
            {
                slot.active = active.id();
            }
            let emptied = slot.tabs.is_empty();
            if emptied {
                self.panels.slots.slots.remove(slot_index);
                grid::remove(&mut self.columns, slot_id);
            }
            span
        };
        if let Some((col_idx, _)) = self.place_coords(slot_id) {
            let col_id = self.columns[col_idx].id;
            if self.columns[col_idx].chart_ids().len() == saved.saved_row_count {
                self.restore_column_heights(col_id, &saved.saved_heights);
            }
        }
        if self.columns.len() == saved.saved_column_count {
            self.restore_grid_widths(&saved.saved_widths);
        }
    }

    fn restore_column_heights(&mut self, col_id: u64, heights: &[u32]) {
        let Some(rows) = self
            .columns
            .iter()
            .find(|column| column.id == col_id)
            .map(|column| column.chart_ids().len())
        else {
            return;
        };
        if heights.len() == rows {
            grid::set_row_heights(&mut self.columns, col_id, heights);
        } else if heights.is_empty() && rows > 1 {
            grid::set_row_heights(&mut self.columns, col_id, &vec![1; rows]);
        }
    }

    fn restore_grid_widths(&mut self, widths: &[u32]) {
        let count = self.columns.len();
        if widths.len() == count {
            grid::set_widths(&mut self.columns, widths);
        } else if widths.is_empty() && count > 1 {
            grid::set_widths(&mut self.columns, &vec![1; count]);
        }
    }

    fn recreate_place(
        &mut self,
        tabs: Vec<Content>,
        active_index: usize,
        link: SlotLink,
        span: Option<Box<SlotSpan>>,
    ) -> Option<u64> {
        let span = span.map(|s| *s).filter(|s| s.is_consistent(&tabs));
        match tabs.as_slice() {
            [] => None,
            [Content::Chart(chart)] if link.is_as_tab() && span.is_none() => Some(*chart),
            _ => {
                let id = self.fresh_id();
                let active = tabs[active_index.min(tabs.len() - 1)].id();
                let mut slot = Slot::new(id, tabs[0].clone());
                slot.tabs = tabs;
                slot.active = active;
                slot.link = link;
                slot.span = span;
                self.panels.slots.slots.push(slot);
                Some(id)
            }
        }
    }

    /// Triggers initial history fetch for any newly revealed market chart whose candles were
    /// deferred while it sat behind a panel (for example after restoring a saved layout or session).
    pub(in crate::workspace) fn wake_empty_visible_charts(&mut self, ctx: &egui::Context) {
        let shared = self.shared_timeframe;
        for chart in self
            .charts
            .iter_mut()
            .filter(|chart| !chart.resting && chart.is_market() && chart.candles.is_empty())
        {
            chart.fetch(chart.timeframe_in(shared), ctx);
        }
    }
}
