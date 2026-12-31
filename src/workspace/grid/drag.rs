//! A card being dragged over the grid: what is under it, the cue for that, and the move on release.

use super::ChartCommand;
use crate::model::watchlist::WatchlistInstrument;
use crate::ui::panel::options::DraggedOptionContract;
use crate::ui::workspace::grid::drop::{self, DropTarget};
use crate::workspace::ChartWorkspace;
use crate::workspace::panel::SlotAsk;
use eframe::egui;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::market::option;
use std::time::Instant;

impl ChartWorkspace {
    /// While a Call or Put contract row from an Option Chain is dragged over the grid: highlights
    /// the hovered market chart cell with a flat monochrome border + floating pill and loads the
    /// exact option contract into that chart cell on drop.
    pub(in crate::workspace) fn drive_option_contract_drop(
        &mut self,
        ctx: &egui::Context,
        chart_rects: &[(u64, egui::Rect)],
    ) -> bool {
        let Some(payload) = egui::DragAndDrop::payload::<DraggedOptionContract>(ctx) else {
            return false;
        };
        if crate::ui::kit::focus::take_escape(ctx) {
            egui::DragAndDrop::clear_payload(ctx);
            return true;
        }
        drop::drag_label(ctx, &payload.label);
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let hovered = ctx
            .pointer_latest_pos()
            .and_then(|pos| chart_rects.iter().find(|(_, r)| r.contains(pos)).copied());
        if let Some((chart_id, rect)) = hovered {
            let layer = egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("option-contract-drop-cue"),
            );
            let painter = ctx.layer_painter(layer);
            painter.rect_filled(rect, 0.0, crate::ui::theme::ink(14));
            painter.rect_stroke(
                rect.shrink(1.0),
                0.0,
                egui::Stroke::new(1.5, crate::ui::theme::text_primary()),
                egui::StrokeKind::Inside,
            );
            if ctx.input(|input| input.pointer.any_released()) {
                let instrument = InstrumentId::new(payload.source, &payload.symbol);
                let label = option::parse(&payload.symbol)
                    .map(|occ| occ.name())
                    .unwrap_or_else(|| payload.label.clone());
                let item = WatchlistInstrument::new(instrument, payload.symbol.clone(), label);
                egui::DragAndDrop::clear_payload(ctx);
                if self.replace_chart_market(chart_id, &item, None, ctx) {
                    self.focus_chart(chart_id);
                }
                ctx.request_repaint();
            }
        }
        true
    }
    /// While a content is dragged over the bar of another slot: marks the bar and, on release,
    /// stacks the content there. Returns whether the pointer is over one.
    pub(super) fn drive_drag_onto_bar(
        &mut self,
        ctx: &egui::Context,
        dragged: Option<u64>,
        bars: &[(u64, egui::Rect)],
        asks: &mut Vec<SlotAsk>,
    ) -> bool {
        let (Some(content), Some(pointer)) = (dragged, ctx.pointer_latest_pos()) else {
            return false;
        };
        let from = self.panels.slots.place_of(content);
        let Some((place, bar)) = bars.iter().find(|(place, bar)| {
            *place != from && self.slot_span_at(*place).is_none() && bar.contains(pointer)
        }) else {
            return false;
        };
        self.grid_drag.reset();
        let layer = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("slot-bar-drop-cue"),
        );
        ctx.layer_painter(layer)
            .rect_filled(*bar, 0.0, crate::ui::kit::primary(0.12));
        drop::drag_label(ctx, &self.name_of(content));
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if ctx.input(|input| input.pointer.any_released()) {
            asks.push(SlotAsk::Join {
                place: *place,
                content,
            });
        }
        true
    }

    /// While a chart is dragged: finds what is under the pointer, draws its cue (an insert
    /// line, or the new-column strip and its preview) and, on release, queues the move.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn drive_grid_drag(
        &mut self,
        ctx: &egui::Context,
        dragged: Option<u64>,
        grid_rect: egui::Rect,
        mut zones: drop::Zones,
        can_add_column: bool,
        previewed: Option<u64>,
        commands: &mut Vec<ChartCommand>,
    ) {
        let Some(content) = dragged else {
            return;
        };
        // What stands in the grid moves whole.
        let dragged = self.panels.slots.place_of(content);
        // The press is spent on the drag: nothing else answers it.
        if crate::ui::kit::focus::take_escape(ctx) {
            egui::DragAndDrop::clear_payload(ctx);
            self.grid_drag.reset();
            return;
        }
        let axes = crate::ui::workspace::grid::Axes::for_groups(&self.columns);
        let grid_rect = axes.rect(grid_rect);
        if can_add_column && zones.new_column.is_none() {
            zones.new_column = Some(egui::Rect::from_min_max(
                egui::pos2(
                    grid_rect.right() - drop::NEW_COLUMN_STRIP_WIDTH,
                    grid_rect.top(),
                ),
                grid_rect.right_bottom(),
            ));
        }
        let target = ctx
            .pointer_latest_pos()
            .and_then(|pos| zones.target_at(axes.point(pos)));
        if let Some(wait) = self.grid_drag.hover(dragged, target, Instant::now()) {
            ctx.request_repaint_after(wait);
        }

        // Cues sit above the cards, on the grid's own layer.
        let painter_ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("grid-drop-cues"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::unique("grid-drop-cues-layer"),
                ))
                .max_rect(axes.rect(grid_rect)),
        );
        if can_add_column
            && previewed.is_none()
            && let Some(strip) = zones.new_column
        {
            drop::new_column_strip(
                &painter_ui,
                axes.rect(strip),
                target == Some(DropTarget::NewColumn),
            );
        }
        // No line above the card in hand: dropping it there leaves it where it is.
        let over_itself =
            matches!(target, Some(DropTarget::Before { chart, .. }) if chart == dragged);
        if !over_itself
            && let Some((column, y)) = target.and_then(|target| zones.insert_line(target))
        {
            drop::insert_line(&painter_ui, column, y, axes);
        }
        let name = self.place_title(dragged);
        if !name.is_empty() {
            drop::drag_label(ctx, &name);
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

        if ctx.input(|input| input.pointer.any_released()) {
            match target {
                Some(DropTarget::Before { column, chart }) if chart != dragged => {
                    commands.push(ChartCommand::Move {
                        chart_id: dragged,
                        to_column: column,
                        before: Some(chart),
                    });
                }
                Some(DropTarget::Append { column }) => commands.push(ChartCommand::Move {
                    chart_id: dragged,
                    to_column: column,
                    before: None,
                }),
                Some(DropTarget::NewColumn) => commands.push(ChartCommand::NewColumn(dragged)),
                _ => {}
            }
            self.grid_drag.reset();
        }
    }
}
