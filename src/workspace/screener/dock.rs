//! The screener docked at the right of a chart tab, beside the charts or over them: its room, its
//! edge, which of the two has the keyboard, and what its rows do to the charts.
//!
//! The keyboard belongs to one side at a time. A press inside the dock, or opening it with the
//! shortcut, gives it the keys; a press elsewhere, hiding it, or Esc with nothing left to put
//! away gives them back. While the dock has them, the frame's key events are taken out of the
//! input before the charts and the sidebars are drawn, and are there only while the dock is: no
//! chart, drawing or list can act on a key meant for the screener, whatever it reads.
use super::{How, Outcome, Pick, Request, Screener, Seat};
use crate::i18n::tr;
use crate::model::screener::SOURCES;
use crate::model::screener::place::{self, Destination, Docked, Fit, Place};
use crate::model::tab::choice::ChartTab;
use crate::ui::kit::{focus, split};
use crate::ui::theme;
use crate::ui::workspace::screener::Spot;
use crate::workspace::{ChartWorkspace, WorkspaceAction};
use eframe::egui::{self, Event, Rect, Sense, Stroke, pos2, vec2};
use local_charts_market_core::{DataSource, InstrumentId};

#[derive(Default)]
pub(in crate::workspace) struct Dock {
    /// The field that had the focus a frame ago, here or anywhere else.
    field: Option<egui::Id>,
    /// The keys are the dock's, as far as the person's last press says.
    keys: bool,
    /// They reach it this frame: no dialog is up and no other field is being typed into.
    owns: bool,
    /// Esc was pressed for it this frame.
    escape: bool,
    /// This frame's key events, while they are out of the input.
    held: Vec<Event>,
    /// Where it was drawn last, and on which layer. What floats over it is on another.
    rect: Option<Rect>,
    layer: Option<egui::LayerId>,
    /// Its width while the edge is dragged; written down on release.
    dragged: Option<f32>,
    /// It covered a chart that a row was opened on: it leaves the charts in view until it is
    /// resized or shown anew.
    yields: bool,
}

impl Dock {
    pub(in crate::workspace) fn owns_keys(&self) -> bool {
        self.owns
    }

    /// Whether `at`, on `layer`, is the dock and not something floating over it.
    fn contains(&self, at: egui::Pos2, layer: Option<egui::LayerId>) -> bool {
        layer.is_some() && layer == self.layer && self.rect.is_some_and(|rect| rect.contains(at))
    }
}

/// How far one press of an arrow moves the edge.
const EDGE_STEP: f32 = 20.0;

fn edge_id() -> egui::Id {
    egui::Id::unique("screener-edge")
}

fn is_key(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { .. }
            | Event::Text(_)
            | Event::Ime(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::PasteImage(_)
    )
}

fn take_keys(ctx: &egui::Context) -> Vec<Event> {
    ctx.input_mut(|input| {
        let (keys, rest) = std::mem::take(&mut input.events)
            .into_iter()
            .partition(is_key);
        input.events = rest;
        keys
    })
}

impl ChartWorkspace {
    /// Hands the tab the app's screener. Cheap to call every frame.
    pub fn set_screener(&mut self, screener: &Screener) {
        self.screener = screener.clone();
    }

    /// What the menus of chart tabs say about this one. Its window is the caller's to add.
    pub fn tab_choice(&self) -> ChartTab {
        ChartTab {
            id: self.id,
            custom: self.custom_title.clone(),
            chart: (!self.charts.is_empty()).then(|| self.title()),
            layout: self.layout.active_view_name().map(str::to_owned),
            charts: self.charts.len(),
            ..ChartTab::default()
        }
    }

    /// The feed a first screen starts on: the focused chart's.
    pub(crate) fn screener_feed(&self) -> Option<DataSource> {
        self.focused_market_chart()
            .map(|chart| chart.source)
            .filter(|source| SOURCES.contains(source))
    }

    /// Right-rail icon: toggles this tab's Screener sidebar in place, reclaiming it from any
    /// other tab, Screener tab, or detached Screener window in one click.
    pub(in crate::workspace) fn dock_or_hide_screener(&mut self) {
        if self.screener.docked_in(self.id) {
            self.screener.hide();
        } else {
            let before = self.screener.placement();
            self.dock_screener(false);
            if before.last != Place::Docked
                || (before.open && before.dock_tab != Some(self.id))
            {
                self.ask_app_for_screener(Request::Move(Destination::Dock(Some(self.id))));
            }
        }
    }

    /// Toolbar Screener button beside Templates: opens (or focuses) a Screener tab, preserving
    /// this tab as the source chart without mutating docked placement mid-frame.
    pub(in crate::workspace) fn open_screener_tab(&mut self) {
        self.ask_app_for_screener(Request::OpenTab { source: self.id });
    }

    #[cfg(test)]
    pub(crate) fn launch_tool_for_test(&mut self, tool: crate::ui::workspace::quick_access::Tool) {
        let mut actions = Vec::new();
        self.launch_tool(tool, &mut actions);
    }

    #[cfg(test)]
    pub(crate) fn open_screener_tab_for_test(&mut self) -> Option<Request> {
        self.error_outbox.clear();
        self.open_screener_tab();
        self.error_outbox.drain(..).find_map(|action| match action {
            WorkspaceAction::Screener(req) => Some(req),
            _ => None,
        })
    }

    /// Docks it here. `keys` gives it the keyboard.
    pub fn dock_screener(&mut self, keys: bool) {
        self.screener.dock_in(self.id, self.screener_feed());
        self.screener_dock.keys = keys;
    }

    /// The keyboard shortcut and Help action share the last placement.
    pub fn toggle_screener(&mut self, keys: bool) {
        if self.screener.placement().last != Place::Docked {
            self.ask_app_for_screener(Request::Toggle { keys });
        } else if self.screener.docked_in(self.id) {
            self.screener.hide();
        } else {
            self.dock_screener(keys);
        }
    }

    pub(in crate::workspace) fn open_screener(&mut self) {
        if !self.screener.docked_in(self.id) {
            self.toggle_screener(false);
        }
    }

    fn ask_app_for_screener(&mut self, request: Request) {
        self.error_outbox.push(WorkspaceAction::Screener(request));
    }

    /// Whether the docked screener has the keyboard, for File ▸ Save.
    pub fn screener_has_keys(&self) -> bool {
        self.screener_dock.keys && self.screener.docked_in(self.id)
    }

    /// Whether a dialog of the docked screener is up.
    pub(in crate::workspace) fn screener_prompting(&self) -> bool {
        self.screener.docked_in(self.id) && self.screener.prompting()
    }

    /// Starts a frame: whose keys these are.
    pub(in crate::workspace) fn settle_screener_keys(&mut self, ctx: &egui::Context) {
        if !self.screener.docked_in(self.id) {
            self.screener_dock = Dock::default();
            return;
        }
        let prompting = self.screener.prompting();
        let modal = ctx.memory(|memory| memory.top_modal_layer().is_some());
        // A press beside the dock while a menu is up is the menu's: it may hang out of the dock.
        // One on the dock itself reaches what it lands on, whatever it also shuts.
        let menu = self.over_charts.menu;
        let pressed = ctx.input(|input| {
            input
                .pointer
                .any_pressed()
                .then(|| input.pointer.interact_pos())
                .flatten()
        });
        if let Some(at) = pressed
            && !modal
        {
            let inside = self.screener_dock.contains(at, ctx.layer_id_at(at));
            self.screener_dock.keys = inside || (menu && self.screener_dock.keys);
        }
        // A field takes the keys when it gets the focus. One left by a press elsewhere keeps it
        // until the button is up again, and must not take them back.
        let field = ctx
            .text_edit_focused()
            .then(|| ctx.memory(|memory| memory.focused()))
            .flatten();
        let entered = field != std::mem::replace(&mut self.screener_dock.field, field);
        let mut typing_elsewhere = false;
        if let Some(field) = field
            && !menu
            && !modal
            && let Some(field) = ctx.read_response(field)
        {
            if self
                .screener_dock
                .contains(field.rect.center(), Some(field.layer_id))
            {
                self.screener_dock.keys |= entered;
            } else {
                typing_elsewhere = true;
            }
        }
        let covered = (modal && !prompting)
            || self.symbol_picker.is_open()
            || self.indicator_picker.is_open()
            || self.interval_jump.is_some();
        self.screener_dock.owns = self.screener_dock.keys && !covered && !typing_elsewhere;
        if self.screener_dock.owns {
            self.watchlist_pane.release_keys();
        }
        // Settings floating over the charts do not have the keys while the dock does.
        self.screener_dock.escape = self.screener_dock.owns
            && !prompting
            && !focus::was_typing(ctx, self.typing_id())
            && focus::escape_below_popups(ctx);
    }

    /// Takes the keys out of the input if they are the dock's, once the shortcuts that work from
    /// anywhere have had them.
    pub(in crate::workspace) fn hold_screener_keys(&mut self, ctx: &egui::Context) {
        if self.screener_dock.owns {
            self.screener_dock.held = take_keys(ctx);
        }
    }

    /// Ends a frame: what the dock left of its keys is back for whatever runs after the tab.
    pub(in crate::workspace) fn release_screener_keys(&mut self, ctx: &egui::Context) {
        let held = std::mem::take(&mut self.screener_dock.held);
        if !held.is_empty() {
            ctx.input_mut(|input| input.events.extend(held));
        }
    }

    /// How the dock is laid out in the room the other panels left, if it is in this tab.
    pub(in crate::workspace) fn lay_out_screener(&self, room: Rect) -> Option<(Rect, Docked)> {
        let placement = self.screener.placement();
        placement.docked_in(self.id).then(|| {
            let mut width = self.screener_dock.dragged.unwrap_or(placement.width);
            if self.screener_dock.yields
                && let Some(most) = place::yielding(room.width())
            {
                width = width.min(most);
            }
            let laid = place::dock(room.width(), width, placement.fit, self.screener.expanded());
            (room, laid)
        })
    }

    /// Beside the charts, as the innermost panel at the right.
    pub(in crate::workspace) fn show_screener_beside(
        &mut self,
        ui: &mut egui::Ui,
        dock: Option<(Rect, Docked)>,
    ) {
        let Some((room, laid)) = dock.filter(|(_, laid)| laid.fit == Fit::Beside) else {
            return;
        };
        egui::Panel::right(egui::Id::unique(("screener-beside", self.id)))
            .exact_size(laid.width)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.show_docked_screener(ui, room, laid));
    }

    /// Over the charts, once they are drawn. It is a layer of its own, so nothing under it is
    /// hovered, clicked or scrolled through it, and part of the page all the same: a press on it
    /// never brings it in front of a window floating over it.
    pub(in crate::workspace) fn show_screener_over(
        &mut self,
        ctx: &egui::Context,
        dock: Option<(Rect, Docked)>,
    ) {
        let Some((room, laid)) = dock.filter(|(_, laid)| laid.fit == Fit::Over) else {
            return;
        };
        let rect = Rect::from_min_max(pos2(room.right() - laid.width, room.top()), room.max);
        egui::Area::new(egui::Id::unique(("screener-over", self.id)))
            .order(egui::Order::Background)
            .fixed_pos(rect.min)
            .default_size(rect.size())
            .constrain(false)
            .movable(false)
            .show(ctx, |ui| {
                ui.allocate_rect(rect, Sense::click_and_drag());
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                ui.set_clip_rect(rect);
                self.show_docked_screener(&mut ui, room, laid);
            });
    }

    fn show_docked_screener(&mut self, ui: &mut egui::Ui, room: Rect, laid: Docked) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        self.screener_dock.rect = Some(rect);
        self.screener_dock.layer = Some(ui.layer_id());
        let held = std::mem::take(&mut self.screener_dock.held);
        ctx.input_mut(|input| input.events.extend(held));
        if !self.screener.expanded() {
            // Before the rows, which walk with some of the same keys.
            self.resize_screener_by_keys(&ctx, room, laid);
        }
        let outcome = self.screener.show(
            ui,
            Seat {
                spot: Spot {
                    place: Place::Docked,
                    fit: self.screener.placement().fit,
                    crowded: !laid.beside_fits,
                    ..Spot::default()
                },
                preferred_watchlist: self.watchlist_pane.selected_list_id(),
                quiet: !self.screener_dock.owns,
                escape: self.screener_dock.escape,
                follow: place::shows_charts(room.width(), laid.width)
                    && self.symbol_leader().is_some(),
                feed: self.screener_feed(),
            },
        );
        if self.screener_dock.owns {
            self.screener_dock.held = take_keys(&ctx);
        }
        ui.painter().vline(
            rect.left() + 0.5,
            rect.y_range(),
            Stroke::new(1.0, theme::border()),
        );
        if !self.screener.expanded() {
            self.screener_edge(ui, room, laid);
        }
        match outcome {
            Some(Outcome::Close) => self.screener.hide(),
            Some(Outcome::Release) => self.screener_dock.keys = false,
            Some(Outcome::Ask(Request::Open(pick))) => {
                if matches!(pick.how, How::Show | How::Add) {
                    self.uncover_charts(room, laid);
                }
                self.open_screened(pick, &ctx);
            }
            Some(Outcome::Ask(Request::SecSettings)) => {
                self.error_outbox.push(WorkspaceAction::OpenSecSettings);
            }
            Some(Outcome::Ask(request)) => self.ask_app_for_screener(request),
            None => {}
        }
    }

    /// Makes room for the chart a row is about to open on, where the screener covers it: back
    /// from all of the charts, then as narrow as it takes, and put away where even that is not
    /// enough.
    fn uncover_charts(&mut self, room: Rect, laid: Docked) {
        if place::shows_charts(room.width(), laid.width) {
            return;
        }
        self.screener.leave_expanded();
        let covers = self
            .lay_out_screener(room)
            .is_some_and(|(_, laid)| !place::shows_charts(room.width(), laid.width));
        if covers {
            self.screener_dock.yields = true;
            if place::yielding(room.width()).is_none() {
                self.screener.hide();
            }
        }
    }

    fn resize_screener(&mut self, width: f32) {
        self.screener_dock.yields = false;
        self.screener.set_width(width);
    }

    /// The arrows move the edge while it has the focus.
    fn resize_screener_by_keys(&mut self, ctx: &egui::Context, room: Rect, laid: Docked) {
        let id = edge_id();
        if !ctx.memory(|memory| memory.has_focus(id)) {
            return;
        }
        ctx.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
        let presses = ctx.input_mut(|input| {
            let mut count = |key| input.count_and_consume_key(egui::Modifiers::NONE, key) as f32;
            count(egui::Key::ArrowLeft) - count(egui::Key::ArrowRight)
        });
        if presses != 0.0 {
            let wanted = laid.width + presses * EDGE_STEP;
            self.resize_screener(place::dock(room.width(), wanted, laid.fit, false).width);
        }
    }

    /// The edge that resizes it, the same whichever way it shares the room. A double-click gives
    /// it its usual width.
    fn screener_edge(&mut self, ui: &egui::Ui, room: Rect, laid: Docked) {
        let rect = ui.max_rect();
        // All of it inside: beside the dock is a chart, which has uses of its own for a drag.
        let strip = Rect::from_min_size(rect.min, vec2(split::HIT_THICKNESS, rect.height()));
        let edge = ui
            .interact(strip, edge_id(), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text(tr!("Drag to resize. Double-click for the usual width."));
        let edge = crate::ui::accessibility::label(edge, tr!("Resize the screener"));
        if edge.hovered() || edge.dragged() || edge.has_focus() {
            ui.painter().vline(
                rect.left() + 1.0,
                rect.y_range(),
                Stroke::new(2.0, theme::ink(90)),
            );
        }
        if edge.double_clicked() {
            self.resize_screener(place::DEFAULT);
        } else if edge.dragged()
            && let Some(at) = edge.interact_pointer_pos()
        {
            // What it can be here and now, so that the edge stays under the pointer.
            let wanted = place::dock(room.width(), room.right() - at.x, laid.fit, false);
            self.screener_dock.dragged = Some(wanted.width);
            ui.ctx().request_repaint();
        }
        if edge.drag_stopped()
            && let Some(width) = self.screener_dock.dragged.take()
        {
            self.resize_screener(width);
        }
    }

    /// Opens a row of the results in this tab: on the chart a change of the symbol is made on,
    /// so linked charts and linked tabs follow, or as one more chart.
    pub fn open_screened(&mut self, pick: Pick, ctx: &egui::Context) {
        let item = pick.item;
        match pick.how {
            How::NewTab => {
                self.error_outbox
                    .push(WorkspaceAction::OpenWatchlistInNewTab(item));
            }
            How::Add => self.add_chart_from_instrument(&item, ctx),
            How::Show | How::Browse => {
                if let Some(id) = self.symbol_leader() {
                    self.replace_chart_market(id, &item, None, ctx);
                } else {
                    let instrument =
                        InstrumentId::new(item.instrument.source, &item.instrument.symbol);
                    self.add_chart_for(&instrument, ctx);
                }
                self.announce_market(&item);
            }
        }
    }
}

#[cfg(test)]
#[path = "dock_settings_tests.rs"]
mod settings_tests;
#[cfg(test)]
#[path = "dock_tests.rs"]
mod tests;
