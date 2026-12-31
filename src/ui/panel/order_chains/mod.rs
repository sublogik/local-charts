//! Width-adaptive tastytrade-style Order Chains panel (`PanelKind::OrderChains`).
//!
//! Flat monochrome chrome (zero blue), semantic green/red exclusively for Gain/Loss P&L and
//! `BTO`/`STO`/`BTC`/`STC` badges, full privacy-mode masking (`••••`), and responsive layout
//! from Tier S (320px sidebar/grid cell) up to Tier L (wide detached window / 2-cell slot).

mod controls;
mod rows;
#[cfg(test)]
mod tests;

use crate::i18n::tr;
use crate::model::panel::order_chains::{
    ChainFilter, ChainSnapshot, ChainSummary, OrderChain, normalize_underlying,
};
use crate::ui::icons::Icon;
use crate::ui::kit;
use eframe::egui::{self, Ui, Vec2};
use std::collections::BTreeSet;

/// Width threshold between compact card rows (Tier S, sidebar / narrow grid cell) and full
/// multi-column tabular layout (Tier L, wide detached tab / 2-cell slot).
pub(super) const WIDE_MIN_WIDTH: f32 = 540.0;

/// Workspace context passed into [`OrderChainsView::show`] each frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct OrderChainsContext<'a> {
    /// Linked chart symbol, if this panel sits in a linked slot or follows the focused chart.
    pub linked_symbol: Option<&'a str>,
    /// Whether clicking an underlying can load it into a linked chart.
    pub linked: bool,
    /// Masks every money and account figure as `••••`.
    pub privacy_mode: bool,
    /// Current wall-clock timestamp (epoch ms) for timeframe filtering.
    pub now_ms: i64,
}

/// Actions emitted by [`OrderChainsView::show`] back to its workspace host.
#[derive(Clone, Debug, PartialEq)]
pub enum OrderChainsEvent {
    /// User clicked an underlying ticker to focus/load it on the linked chart.
    OpenUnderlying(String),
    /// User changed a persisted filter or timeframe setting.
    FilterChanged(ChainFilter),
}

/// Immediate-mode UI state for one Order Chains view (sidebar, grid slot, or detached window).
#[derive(Clone, Debug, Default)]
pub struct OrderChainsView {
    pub filter: ChainFilter,
    pub query: String,
    pub expanded: BTreeSet<String>,
}

impl OrderChainsView {
    pub fn with_filter(filter: ChainFilter) -> Self {
        Self {
            filter,
            query: String::new(),
            expanded: BTreeSet::new(),
        }
    }

    /// Expands `chain_id` (useful for tests and galleries).
    #[cfg(test)]
    pub fn expand(&mut self, chain_id: impl Into<String>) {
        self.expanded.insert(chain_id.into());
    }

    /// Draws the complete Order Chains panel into `ui` and returns user events.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: &ChainSnapshot,
        ctx: &OrderChainsContext<'_>,
    ) -> Vec<OrderChainsEvent> {
        let mut events = Vec::new();
        let before_filter = self.filter.clone();
        let linked_underlying = ctx.linked_symbol.map(normalize_underlying);
        let filtered: Vec<&OrderChain> = snapshot.filtered(
            &self.filter,
            ctx.now_ms,
            &self.query,
            linked_underlying.as_deref(),
        );
        let summary = ChainSummary::of(filtered.iter().copied());
        let wide = ui.available_width() >= WIDE_MIN_WIDTH;

        ui.spacing_mut().item_spacing = Vec2::ZERO;

        // Top search + KPI summary strip and tastytrade-style filter bar.
        controls::show_header(
            ui,
            &mut self.query,
            &mut self.filter,
            &summary,
            linked_underlying.as_deref(),
            ctx.privacy_mode,
            wide,
        );
        kit::panel_divider(ui);

        controls::show_filter_bar(ui, &mut self.filter, wide);
        kit::panel_divider(ui);

        if self.filter != before_filter {
            events.push(OrderChainsEvent::FilterChanged(self.filter.clone()));
        }

        // Empty states vs scrollable chain list.
        if snapshot.chains.is_empty() {
            let room = ui.available_rect_before_wrap();
            kit::empty_state(
                ui,
                room,
                Icon::Repeat,
                tr!("No order chains yet"),
                tr!(
                    "Trades from Paper Trading and connected read-only IBKR accounts group here automatically by underlying and roll lineage."
                ),
            );
            return events;
        }

        if filtered.is_empty() {
            let room = ui.available_rect_before_wrap();
            let label = tr!("Reset filters");
            let btn_w = kit::push_button_width(ui, None, label);
            let btn_h = 24.0;
            let btn_reserve = btn_h + 20.0;
            let empty_rect = egui::Rect::from_min_max(
                room.min,
                egui::pos2(room.right(), (room.bottom() - btn_reserve).max(room.top() + 40.0)),
            );
            kit::empty_state(
                ui,
                empty_rect,
                Icon::Filter,
                tr!("No matching chains"),
                tr!("Adjust your status, timeframe, or symbol filters to see other order chains."),
            );
            let center = egui::pos2(
                room.center().x,
                (empty_rect.bottom() + btn_reserve * 0.5).min(room.bottom() - btn_h * 0.5 - 6.0),
            );
            let btn_rect = egui::Rect::from_center_size(center, egui::vec2(btn_w, btn_h));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
            if kit::push_button(&mut child, None, label, true).clicked() {
                self.filter = ChainFilter::default();
                self.query.clear();
                events.push(OrderChainsEvent::FilterChanged(self.filter.clone()));
            }
            return events;
        }

        if wide {
            rows::show_table_header(ui);
            kit::panel_divider(ui);
        }

        egui::ScrollArea::vertical()
            .id_salt("order-chains-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for chain in filtered {
                    let is_open = self.expanded.contains(&chain.id);
                    let row_out = if wide {
                        rows::show_wide_row(ui, chain, is_open, ctx.privacy_mode, ctx.linked)
                    } else {
                        rows::show_narrow_row(ui, chain, is_open, ctx.privacy_mode, ctx.linked)
                    };
                    if row_out.toggled {
                        if is_open {
                            self.expanded.remove(&chain.id);
                        } else {
                            self.expanded.insert(chain.id.clone());
                        }
                    }
                    if row_out.open_underlying {
                        events.push(OrderChainsEvent::OpenUnderlying(chain.underlying.clone()));
                    }
                    if self.expanded.contains(&chain.id) {
                        rows::show_chain_detail(ui, chain, ctx.privacy_mode, wide);
                    }
                    kit::panel_divider(ui);
                }
            });

        events
    }
}
