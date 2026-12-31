//! What the live chart adds to a frame on top of what a snapshot shows: everything the user can
//! point at.

use super::events::{self, Placed as PlacedEvent};
use super::frame::{FrameData, FrameLayout, Overlays, PaneSlot, Written};
use super::overlays::OverlayFrame;
use super::*;
use crate::ui::calendar::release_popover;
use crate::ui::chart::legend as legend_ui;
use crate::ui::chart::scale_menu;
use crate::ui::chart::session_menu;
use crate::ui::paper::chart_trading::{MarkerMenu, PaperOverlayAction};
use crate::ui::replay::overlay::PickTag;
use crate::ui::{kit, theme};

pub(super) struct LiveOverlays<'a> {
    /// A drawing or a measurement is being placed.
    pub placing: bool,
    pub ui: &'a mut egui::Ui,
    pub response: &'a Response,
    pub card: &'a ChartCard,
    pub replay: &'a mut ReplayChartFrame,
    /// The tag of a pick under the pointer, painted last.
    pub pick_tag: Option<PickTag>,
    pub chart_id: u64,
    pub chart_hovered: bool,
    pub pane_actions: Vec<(u64, PaneAction)>,
    pub alert_menu: Option<lines::LineMenu>,
    pub alert_moves: Vec<lines::AlertMove>,
    pub alert_toggled: Vec<crate::model::alert::AlertId>,
    pub alert_deleted: Vec<crate::model::alert::AlertId>,
    pub alert_edited: Option<crate::model::alert::AlertId>,
    /// The pointer is on an open alert's label or pill.
    pub on_alert: bool,
    /// The pointer is on an active position marker, label, or revealed control.
    pub on_position: bool,
    /// Escape was spent collapsing an active position inspection or drag.
    pub position_escape: bool,
    pub paper: (Vec<PaperOverlayAction>, Option<MarkerMenu>),
    pub live: Vec<crate::ui::broker::chart_trading::BrokerOverlayAction>,
    pub navigation: Option<buttons::NavAction>,
    pub scale_pick: Option<scale_menu::Pick>,
    pub session: Option<session_menu::Pick>,
    pub overlay_action: Option<indicator_action::Action>,
    /// What a click on an indicator asked for: to select it, or to take it off.
    pub indicator_clicked: Option<indicator_action::Action>,
    /// The indicator a right-click was on.
    pub indicator_menu: Option<IndicatorKey>,
    /// The source lifted to the front under the pointer, and what it was looked for in.
    pub raised: Option<Source>,
    pub looked: Option<Look>,
    pub on_overlay_card: bool,
    /// Where the navigation and pane buttons drawn this frame stand.
    pub controls: Vec<Rect>,
    pub events: events::PointerOutcome,
    /// Whether a press on an event marker is the marker's this frame.
    pub markers_enabled: bool,
    /// What the indicator legend asked for.
    pub legend: legend_ui::Outcome,
}

/// The widest a script tooltip gets before it wraps (inferred: TradingView does not document it).
const PINE_TOOLTIP_WIDTH: f32 = 320.0;

impl Overlays for LiveOverlays<'_> {
    fn after_drawings(
        &mut self,
        layer: &mut DrawingLayer,
        projection: &Projection,
        drawing: &mut DrawingFrame,
        layout: &FrameLayout,
    ) {
        let held = self
            .card
            .pointer_is_held(layout.main_visible, self.replay.selecting);
        let taken = self.replay.selecting || held;
        if layout.main_visible
            && !taken
            && !self.card.picking_point(drawing.tool, taken)
            && layer.overlay_pane(drawing).is_none()
        {
            layer.overlay(self.ui, projection, drawing);
        }
    }

    fn pane_overlay(
        &mut self,
        layer: &mut DrawingLayer,
        projection: &Projection,
        drawing: &mut DrawingFrame,
    ) {
        let held = self.card.pointer_is_held(true, self.replay.selecting);
        let taken = self.replay.selecting || held;
        if !taken
            && !self.card.picking_point(drawing.tool, taken)
            && layer.overlay_pane(drawing) == projection.pane
        {
            layer.overlay(self.ui, projection, drawing);
        }
    }

    fn after_tables(
        &mut self,
        main_painter: &egui::Painter,
        data: &FrameData,
        layout: &FrameLayout,
        view: &View,
    ) {
        if self.replay.selecting {
            let synthetic_bars = data.synthetic();
            let pick_time = |index: usize| {
                synthetic_bars
                    .and_then(|all| all.get(index))
                    .map_or(data.bars[index].open_time, |bar| bar.open_time)
            };
            self.pick_tag = self.card.handle_start_pick(
                self.ui,
                self.response,
                main_painter,
                layout.plot,
                &pick_time,
                view,
                data.source.market_grid(data.symbol),
                self.replay,
            );
        }
        if self.replay.active {
            overlay::paint_active(main_painter, self.card.below_header(layout.plot));
        }
        self.card.paint_zoom(self.ui, main_painter, layout.plot);
    }

    fn pointer(&self) -> Option<Pos2> {
        self.response.hover_pos()
    }

    fn selected_indicator(&self) -> Option<IndicatorKey> {
        self.card.selected_indicator()
    }

    fn raised(
        &mut self,
        stack: &Stack,
        painter: &egui::Painter,
        plot: Rect,
        prices: (f64, f64),
    ) -> Option<Source> {
        self.raised = match self.card.raising {
            Raising::Off => None,
            Raising::Held => self.card.raised,
            Raising::At(at) if plot.contains(at) => {
                let look = stack.look(at, prices);
                let raised = if self.card.looked.as_ref() == Some(&look) {
                    self.card.raised
                } else {
                    stack.under(painter, at, self.card.raised)
                };
                self.looked = Some(look);
                raised
            }
            Raising::At(_) => None,
        };
        self.raised
    }

    fn pane_hover(&self, source: Source) -> Option<PaneHover> {
        let Raising::At(at) = self.card.raising else {
            return None;
        };
        let last = self.card.looked.clone();
        Some(PaneHover {
            at,
            last: last.map(|look| (look, self.card.raised == Some(source))),
        })
    }

    fn hovered_in_pane(&mut self, source: Source, look: Look, hit: bool) {
        self.raised = hit.then_some(source);
        self.looked = Some(look);
    }

    fn indicator_click(&self) -> Option<(Pos2, Click)> {
        self.card.indicator_click
    }

    fn clicked_source(&mut self, source: Source, at: Pos2, click: Click) {
        use indicator_action::Action;
        // What opens points at the click.
        let anchor = Rect::from_min_size(at, Vec2::ZERO);
        self.indicator_clicked = match (click, source) {
            // The script Pine Studio previews is on no layout, which is what the menu acts on.
            (Click::Menu, Source::Indicator(IndicatorKey::Script(PREVIEW_INSTANCE))) => None,
            (Click::Menu, Source::Indicator(key)) => {
                // Selected too, so that its legend row says which one the menu is about.
                self.indicator_menu = Some(key);
                Some(Action::Select(key))
            }
            (Click::Select, Source::Indicator(key)) => Some(Action::Select(key)),
            (Click::Open, Source::Indicator(key)) => Some(Action::OpenSettings(key, anchor)),
            (Click::Remove, Source::Indicator(IndicatorKey::BuiltIn(kind))) => {
                Some(Action::Remove(kind))
            }
            (Click::Remove, Source::Indicator(IndicatorKey::Script(id))) => {
                Some(Action::RemoveScript(id))
            }
            (Click::Open, Source::Compared(id)) => Some(Action::ConfigureOverlay(id, anchor)),
            (_, Source::Compared(_) | Source::Series) => None,
        };
    }

    fn pine_tooltip(&mut self, target: &HoverTarget) {
        // The canvas is one response; the tooltip is asked of a copy that covers the label or
        // cell, so egui places it there and keeps its own delay and "only when still" rules.
        let mut over = self.response.clone();
        over.rect = target.rect;
        over.interact_rect = target.rect;
        over.on_hover_ui(|ui| {
            ui.set_max_width(PINE_TOOLTIP_WIDTH);
            ui.label(kit::text(
                target.text.clone(),
                12.0,
                kit::REGULAR,
                theme::text_primary(),
            ));
        });
    }

    fn legend(&mut self, painter: &egui::Painter, plan: &legend_ui::Plan, look: legend_ui::Look) {
        // A click that means something else, a drag begun on the plot, or a drawing that waits for
        // its next point passes the rows by.
        let interactive = !self.replay.selecting
            && !self.placing
            && !self.card.snapshot_select
            && self.card.setup.pick.is_none()
            && !self.response.dragged();
        let live = legend_ui::Live {
            selected: self.card.selected_indicator(),
            hovered: match self.raised {
                Some(Source::Indicator(key)) if self.card.offers_click => Some(key),
                _ => None,
            },
            open: self.card.configuring,
            preview: self.card.preview,
            interactive,
        };
        self.legend = legend_ui::show(self.ui, painter, self.chart_id, plan, look, live);
    }

    fn pane(&mut self, _painter: &egui::Painter, layout: &FrameLayout, slot: &PaneSlot) {
        // A script waiting for its inputs has nothing to act on yet.
        if self.card.pending_script(slot.id).is_some() {
            return;
        }
        let hovered = self.ui.rect_contains_pointer(slot.rect);
        // The panes of waiting scripts come last and there is nothing in them to trade places with.
        let waiting = self
            .card
            .setup
            .pending
            .iter()
            .filter(|p| !p.overlay)
            .count();
        if let Some(action) = buttons::pane(
            self.ui,
            egui::Id::unique(("pane-buttons", self.chart_id, slot.id)),
            Rect::from_x_y_ranges(layout.plot.x_range(), slot.rect.y_range()),
            layout.plot.right(),
            slot.legend,
            slot.tables,
            &layout.style,
            buttons::PaneState {
                can_move_up: slot.index > 0,
                can_move_down: slot.index + 1 + waiting < slot.count,
                collapsed: slot.collapsed,
                maximized: slot.maximized,
            },
            hovered,
            &mut self.controls,
        ) {
            self.pane_actions.push((slot.id, action));
        }
    }

    fn finish(
        &mut self,
        data: &FrameData,
        layout: &FrameLayout,
        view: &View,
        overlays: &OverlayFrame,
        markers: &[PlacedEvent],
        written: Written,
    ) {
        let (plot, scale) = (layout.plot, &view.scale);
        let symbol = data.source.display_symbol(data.symbol);
        let alerts = self.card.alert_chart(self.chart_id, &symbol, layout, scale);
        let below = self.card.below_header(plot);
        let include_broker = !self.replay.active;
        let (positions, consumed_paper_orders) = self.card.chart_positions(include_broker);
        let position_mode = self.card.effective_position_mode();
        // While a drawing waits for its next point, the lines and their tags only show: a click
        // on one is the drawing's, not a cancel or a delete.
        if self.placing {
            let text = self.ui.visuals().text_color();
            let open_alert_rects = lines::paint_open(self.ui.painter(), &alerts);
            let painter = self.ui.painter().with_clip_rect(below);
            let pos_input = crate::ui::chart::positions::Input {
                chart_id: self.chart_id,
                plot: below,
                rect: layout.rect,
                scale,
                style: &layout.style,
                format: self.card.price_format(),
                mode: position_mode,
                privacy: self.card.privacy_mode(),
                positions: &positions,
                latest_bar_span: written.latest_bar_span,
                open_alert_rects: &open_alert_rects,
            };
            crate::ui::chart::positions::paint_resting(&painter, &pos_input);
            self.card.paper.paint_orders_only(
                &painter,
                below,
                scale,
                text,
                &consumed_paper_orders,
            );
            self.card.live.paint_markers(&painter, below, scale, text);
        } else {
            let alerts = lines::show(self.ui, &alerts);
            if alerts.menu.is_some() {
                self.alert_menu = alerts.menu;
            }
            self.alert_moves.extend(alerts.moves);
            self.alert_toggled.extend(alerts.toggled);
            self.alert_deleted.extend(alerts.deleted);
            self.alert_edited = alerts.edited;
            self.on_alert = alerts.has_pointer;
            let pos_input = crate::ui::chart::positions::Input {
                chart_id: self.chart_id,
                plot: below,
                rect: layout.rect,
                scale,
                style: &layout.style,
                format: self.card.price_format(),
                mode: position_mode,
                privacy: self.card.privacy_mode(),
                positions: &positions,
                latest_bar_span: written.latest_bar_span,
                open_alert_rects: &alerts.open_rects,
            };
            let pos_shown = crate::ui::chart::positions::show(self.ui, &pos_input);
            self.on_position = pos_shown.has_pointer;
            self.position_escape = pos_shown.escape_consumed;
            let (mut paper_actions, mut paper_menu) = self.card.paper.show_orders_only(
                self.ui,
                self.chart_id,
                below,
                scale,
                &consumed_paper_orders,
            );
            paper_actions.extend(pos_shown.paper_actions);
            if pos_shown.menu.is_some() {
                paper_menu = pos_shown.menu;
            }
            self.paper = (paper_actions, paper_menu);
            self.live = self.card.live.show_markers(
                self.ui,
                self.chart_id,
                below,
                scale,
            );
        }
        // The foot of the lowest pane, as the DegenView mark's. Event markers never lift it.
        let foot = layout.foot(0.0);
        // What the frame wrote in the plot's corners: the scripts' tables and the DegenView mark,
        // which the navigation group keeps clear of.
        let taken: Vec<Rect> = written
            .tables
            .iter()
            .copied()
            .chain(written.brand_mark)
            .collect();
        if !self.replay.selecting
            && let Some(action) = buttons::navigation(
                self.ui,
                egui::Id::unique(("nav-buttons", self.chart_id)),
                foot,
                &taken,
                &layout.style,
                self.chart_hovered,
                &mut self.controls,
            )
        {
            self.navigation = Some(action);
        }
        if !self.replay.selecting
            && let Some(action) = buttons::latest(
                self.ui,
                egui::Id::unique(("latest-button", self.chart_id)),
                foot,
                written.tables,
                &layout.style,
                self.card.latest_is_away(),
                &mut self.controls,
            )
        {
            self.navigation = Some(action);
        }
        // After the other plot widgets: a marker is the smallest target, so it wins the pointer.
        if !markers.is_empty() {
            let releases = self.card.releases(data);
            self.events = events::pointer(
                self.ui,
                self.chart_id,
                plot,
                &self.controls,
                markers,
                &self.card.known_events(data.symbol, &releases),
                &release_popover::Known {
                    releases: self.card.known_releases(),
                    now_ms: self.card.now(data),
                    replay: self.card.series_cutoff.is_some(),
                    grid: self.card.grid(data.symbol, data.source),
                },
                self.card.today(data),
                self.card.event_pin,
                self.card.appearance.canvas.events,
                local_charts_calendar::concern::offered(data.source, data.symbol),
                self.markers_enabled,
            );
        }
        let card = self.card.overlay_card(
            self.ui,
            self.chart_id,
            self.card.below_header(plot),
            view,
            overlays,
            !self.placing,
        );
        self.overlay_action = card.action;
        self.on_overlay_card = card.on_card;
        self.card.readouts_bottom.set(written.readouts_bottom);
        // Under the status line, the legend and the compared markets, which share its corner.
        if let Some(tag) = self.pick_tag.take() {
            let readouts = written.readouts_bottom;
            let top = readouts.max(card.bottom.unwrap_or(readouts));
            let free = plot.with_min_y(top.min(plot.bottom()));
            tag.paint(&self.ui.painter().with_clip_rect(plot), free);
        }
        // The scale menu sits where the axes meet, which a chart with no plot to draw has not got.
        if layout.main_visible
            && self.card.scale_menu
            && let Some(mut cell) = scale_menu::corner(plot, layout.rect)
        {
            if let Some(button) = self.card.session_button(data.symbol, data.source) {
                let width = session_menu::width(self.ui.painter(), &button);
                // Keep the session beside the plot and the scale control
                // at the outer edge, independent of the chosen axis side.
                let left = if layout.style.scale_left {
                    cell.right() - 2.0 - width
                } else {
                    cell.left() + 2.0
                };
                if let Some(session) = session_menu::show(
                    self.ui,
                    session_menu::id(self.chart_id),
                    egui::pos2(left + width / 2.0, cell.center().y),
                    &button,
                ) {
                    self.session = Some(session);
                }
                if layout.style.scale_left {
                    cell.set_right(left);
                } else {
                    cell.set_left(left + width);
                }
            }
            let state = scale_menu::ScaleButton {
                mode: scale.mode,
                inverted: scale.inverted,
                logarithmic_drawn: scale.logarithmic,
            };
            self.scale_pick = scale_menu::show(
                self.ui,
                scale_menu::id(self.chart_id),
                cell,
                &state,
                layout.style.scale_left,
                self.card.prices_fit_screen(),
                self.card.appearance.canvas.always_free_pan,
            );
        }
    }
}
