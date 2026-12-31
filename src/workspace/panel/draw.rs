//! Drawing the slots of the grid, and doing what the person did in them.
//!
//! The grid lays the slots out and draws the charts itself; it calls here for the bar over a slot
//! and for a panel. What is clicked is collected while drawing and applied after the pass.

use super::change::SlotChange;
use super::moving::{Destination, Request};
use super::view::{PanelAction, Snapshots};
use super::{ChartWorkspace, Seat, view};
use crate::i18n::tr;
use crate::model::panel::PanelKind;
use crate::model::panel::sleep::Wakefulness;
use crate::model::panel::slot::{Content, SlotLink};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, Tone};
use crate::ui::panel::{self as panel_ui, bar, kept, link};
use crate::workspace::WorkspaceAction;
use eframe::egui::{self, Rect, pos2};
use std::time::Duration;

/// What the person asked of the slots during a frame.
#[derive(Debug)]
pub(in crate::workspace) enum SlotAsk {
    Bar {
        place: u64,
        pick: bar::Pick,
    },
    /// A pick from a plain multi-cell chart card's corner "Slot options" menu.
    Cell {
        place: u64,
        pick: bar::CellPick,
    },
    /// A content was dropped on the bar of a place.
    Join {
        place: u64,
        content: u64,
    },
    Panel {
        id: u64,
        action: PanelAction,
    },
    /// Have this panel be the live one of its kind.
    Here {
        id: u64,
        kind: PanelKind,
    },
    /// Have a panel that waits fetch again.
    Run(u64),
}

/// How soon to look again at a panel whose data is on its way.
const WAITING: Duration = Duration::from_millis(100);

impl ChartWorkspace {
    /// The live watchlist among the panels, if one is in view.
    fn live_lists(&mut self) -> Option<&mut crate::workspace::watchlist::WatchlistPane> {
        let id = *self.panels.front.get(&PanelKind::Watchlist)?;
        if self.panels.slots.is_behind(id) || self.side_view_open(&PanelKind::Watchlist) {
            return None;
        }
        self.panels.seats.get_mut(&id)?.view.lists()
    }

    /// Whether the arrow keys may go through the rows of a watchlist panel.
    pub(in crate::workspace) fn allow_panel_browsing(&mut self, browse: bool) {
        if let Some(lists) = self.live_lists() {
            lists.allow_browsing(browse);
        }
    }

    /// Whether a watchlist, at the side or in a panel, has the keys its rows answer to.
    pub(in crate::workspace) fn lists_have_keys(&mut self) -> bool {
        self.watchlist_pane.list_keys() || self.live_lists().is_some_and(|lists| lists.panel_keys())
    }

    /// Draws the bar at the top of `rect` if the place has one, and returns the room under it.
    pub(in crate::workspace) fn draw_slot_bar(
        &mut self,
        ui: &mut egui::Ui,
        place: u64,
        rect: Rect,
        asks: &mut Vec<SlotAsk>,
    ) -> Rect {
        if !self.panels.has_bar(place) {
            return rect;
        }
        let slots = &self.panels.slots;
        let contents = match slots.slot(place) {
            Some(slot) => slot.tabs.clone(),
            None => vec![Content::Chart(place)],
        };
        let front = slots.shown_at(place);
        let titles: Vec<String> = contents
            .iter()
            .map(|content| self.content_title(content))
            .collect();
        let tabs: Vec<bar::Tab<'_>> = contents
            .iter()
            .zip(&titles)
            .map(|(content, title)| bar::Tab {
                id: content.id(),
                title,
                icon: match content {
                    Content::Chart(_) => Icon::ChartLine,
                    Content::Panel(panel) => panel_ui::icon(&panel.kind),
                },
            })
            .collect();
        let held = slots.slot(place).map_or(SlotLink::AsTab, |slot| slot.link);
        let toggles = match held {
            SlotLink::Group(number) => slots.toggles(number),
            SlotLink::AsTab | SlotLink::Unlinked => Default::default(),
        };
        let numbered: Vec<u32> = self
            .group_toggles()
            .into_keys()
            .filter(|group| *group > 9)
            .collect();
        let (front_panel, chart) = match &front {
            Content::Chart(_) => (None, true),
            Content::Panel(panel) => (Some(&panel.kind), false),
        };
        let others = self.contents_beside(place);
        let stays = || self.bound_here(front.id());
        let updating = self
            .panels
            .seats
            .get(&front.id())
            .is_some_and(|seat| seat.kept.is_some() && !seat.view.waits_to_run());
        let slot_span = self.slot_span_at(place);
        let expand = if self.panels.alone {
            Vec::new()
        } else {
            self.available_spans(place)
        };
        let span_controls = if self.panels.alone {
            None
        } else {
            let managed = slot_span.is_some();
            let panel_covering = slot_span.is_some_and(|s| s.panel_covering);
            let combined = slot_span.is_some_and(|s| s.is_combined());
            (managed || !expand.is_empty()).then_some(bar::SpanControls {
                horizontal: self.is_horizontal_grid(),
                managed,
                panel_covering,
                combined,
                expand,
            })
        };
        let shown = bar::Bar {
            place: bar::Place {
                alone: self.panels.alone,
                has_home: self.can_go_home(),
                own_window: self.panels.own_window && contents.len() == 1,
            },
            tabs: &tabs,
            front: front.id(),
            front_panel,
            stays: &stays,
            link: (chart || front_panel.is_some_and(PanelKind::has_market)).then_some(
                link::Badge {
                    link: held,
                    numbered: &numbered,
                    next: slots.next_group(),
                    toggles,
                    chart,
                },
            ),
            status: updating.then_some((tr!("Updating"), Tone::Neutral)),
            can_add_chart: self
                .resolved_focused_id()
                .is_some_and(|id| self.charts.iter().any(|c| c.id == id && c.can_copy())),
            others: &others,
            span: span_controls,
        };
        let (top, room) = rect.split_top_bottom_at_y(rect.top() + bar::HEIGHT);
        let id = egui::Id::unique(("slot-bar", self.id, place));
        if let Some(pick) = bar::show(ui, top, id, &shown) {
            asks.push(SlotAsk::Bar { place, pick });
        }
        room
    }

    /// What stands in the other places of the tab, for the plus menu to bring here.
    pub(super) fn contents_beside(&self, place: u64) -> Vec<(u64, String)> {
        let places = self.columns.iter().flat_map(|column| column.chart_ids());
        places
            .filter(|other| **other != place)
            .flat_map(|other| match self.panels.slots.slot(*other) {
                Some(slot) if slot.span.is_some() => Vec::new(),
                Some(slot) => slot.tabs.clone(),
                None => vec![Content::Chart(*other)],
            })
            .map(|content| (content.id(), self.content_title(&content)))
            .collect()
    }

    /// Draws a panel over all the room of `ui`.
    pub(in crate::workspace) fn draw_panel(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        paper: Option<(&crate::model::paper::PaperTradingSnapshot, u64)>,
        asks: &mut Vec<SlotAsk>,
    ) {
        let Some(kind) = self.panel(id).map(|panel| panel.kind.clone()) else {
            return;
        };
        if !kind.is_offered() {
            self.say_unsupported(ui, &kind);
            return;
        }
        if !self.is_live(&kind, id) {
            self.offer_to_show_here(ui, id, kind, asks);
            return;
        }
        let Some(mut seat) = self.take_seat(id) else {
            return;
        };
        self.note_drawn(id);
        self.wake(id, &mut seat);
        let ctx = ui.ctx().clone();
        let mut run = false;
        let actions = self.with_shots_paper(id, paper, |shots| {
            if seat.kept.is_some() && seat.view.is_ready(shots, &ctx) {
                seat.kept = None;
            }
            let Some(kept) = &mut seat.kept else {
                return seat.view.show(ui, shots);
            };
            seat.view.censor(kept, shots);
            let button = seat.view.waits_to_run().then_some(tr!("Run again"));
            run = kept::show(ui, egui::Id::unique(("kept", id)), kept, button);
            if button.is_none() {
                ctx.request_repaint_after(WAITING);
            }
            Vec::new()
        });
        // A live watchlist sends its visible, ranked and retained pages while drawing.
        // Only a waking panel still showing its saved rows needs the old page here.
        if seat.kept.is_some()
            && let Some(owner) = seat.view.quote_owner()
        {
            let wants = seat.view.wants();
            self.quote_coordinator
                .set_sidebar_demand(owner, wants.quotes, true);
            self.quote_coordinator.set_sidebar_focus(owner, wants.focus);
        }
        self.panels.seats.insert(id, seat);
        if run {
            asks.push(SlotAsk::Run(id));
        }
        asks.extend(
            actions
                .into_iter()
                .map(|action| SlotAsk::Panel { id, action }),
        );
    }

    /// The panel's view, made the first time it is drawn.
    fn take_seat(&mut self, id: u64) -> Option<Seat> {
        if let Some(seat) = self.panels.seats.remove(&id) {
            return Some(seat);
        }
        let view = view::open(self.panel(id)?, &self.store, &self.watchlist)?;
        Some(Seat {
            view,
            state: Wakefulness::Live,
            kept: None,
        })
    }

    pub(super) fn with_shots<R>(&self, panel: u64, f: impl FnOnce(&Snapshots<'_>) -> R) -> R {
        self.with_shots_paper(panel, None, f)
    }

    pub(super) fn with_shots_paper<R>(
        &self,
        panel: u64,
        paper: Option<(&crate::model::paper::PaperTradingSnapshot, u64)>,
        f: impl FnOnce(&Snapshots<'_>) -> R,
    ) -> R {
        let market = self.market_for(panel);
        let is_news = self
            .panel(panel)
            .is_some_and(|panel| panel.kind == PanelKind::News);
        let news_prices = is_news
            .then(|| self.news_prices(crate::clock::now_ms()))
            .flatten();
        f(&Snapshots {
            watchlist: &self.watchlist,
            quotes: &self.quote_book,
            coordinator: &self.quote_coordinator,
            account: self.ibkr.as_ref(),
            paper,
            alerts: &self.context.alerts,
            rates: self.alerts.fx_rates(),
            news: self.news.as_ref(),
            news_prices: news_prices.as_ref(),
            depth: self.market_flow.depth_host(),
            replaying: self.replay.is_engaged(),
            charts: &self.charts,
            shared_timeframe: self.shared_timeframe,
            screener: &self.screener,
            fundamentals: self.fundamentals.as_ref(),
            cards: self.card_env.as_ref(),
            store: &self.store,
            market: market.as_ref(),
            linked: self.panels.slots.link_of(panel) != SlotLink::Unlinked,
            keys: !self.shows_chart_tools(),
        })
    }

    fn say_unsupported(&self, ui: &egui::Ui, kind: &PanelKind) {
        kit::empty_state(
            ui,
            ui.max_rect(),
            panel_ui::icon(kind),
            tr!("Unsupported panel"),
            tr!("A newer version of the app made this panel. It is kept as it is."),
        );
    }

    /// The lists and the screener are drawn once in a tab: their fields and menus are one set. The
    /// sidebar's and the docked one come first, then the panel that was asked for last.
    fn is_live(&mut self, kind: &PanelKind, id: u64) -> bool {
        if self.side_view_open(kind) {
            return false;
        }
        if !matches!(kind, PanelKind::Watchlist | PanelKind::Screener) {
            return true;
        }
        let held = self
            .panels
            .front
            .get(kind)
            .copied()
            .filter(|held| self.panels.slots.slot_of(*held).is_some())
            .filter(|held| !self.panels.slots.is_behind(*held));
        *self
            .panels
            .front
            .entry(kind.clone())
            .insert_entry(held.unwrap_or(id))
            .get()
            == id
    }

    fn side_view_open(&self, kind: &PanelKind) -> bool {
        match kind {
            PanelKind::Watchlist => self.shows_chart_tools() && self.watchlist_pane.is_visible(),
            PanelKind::Screener => self.shows_chart_tools() && self.screener.docked_in(self.id),
            _ => false,
        }
    }

    fn offer_to_show_here(
        &self,
        ui: &mut egui::Ui,
        id: u64,
        kind: PanelKind,
        asks: &mut Vec<SlotAsk>,
    ) {
        let detail = if self.side_view_open(&kind) {
            tr!("It is open at the side.")
        } else {
            tr!("It is open in another slot of this tab.")
        };
        let room = ui.max_rect();
        kit::empty_state(ui, room, panel_ui::icon(&kind), kind.title(), detail);
        let label = tr!("Show here");
        let width = kit::push_button_width(ui, None, label);
        let at = pos2(
            room.center().x,
            (room.center().y + 70.0).min(room.bottom() - 16.0),
        );
        let button = Rect::from_center_size(at, egui::vec2(width, 24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
        if kit::push_button(&mut child, None, label, true).clicked() {
            asks.push(SlotAsk::Here { id, kind });
        }
    }

    /// Does what the person asked of the slots, once the grid is drawn.
    pub(in crate::workspace) fn apply_slot_asks(
        &mut self,
        asks: Vec<SlotAsk>,
        ctx: &egui::Context,
    ) {
        for ask in asks {
            match ask {
                SlotAsk::Bar { place, pick } => self.apply_bar_pick(place, pick, ctx),
                SlotAsk::Cell { place, pick } => match pick {
                    bar::CellPick::OpenPanel(kind) => self.set_place_panel(place, kind, None, ctx),
                    bar::CellPick::Expand(direction) => self.expand_place(place, direction, ctx),
                },
                SlotAsk::Join { place, content } => {
                    self.change_slots(SlotChange::Join { content, place }, ctx);
                }
                SlotAsk::Panel { id, action } => self.apply_panel_action(id, action, ctx),
                SlotAsk::Here { id, kind } => {
                    match kind {
                        PanelKind::Watchlist => self.watchlist_pane.set_visible(false),
                        PanelKind::Screener if self.screener.docked_in(self.id) => {
                            self.screener.hide();
                        }
                        _ => {}
                    }
                    self.panels.front.insert(kind, id);
                    ctx.request_repaint();
                }
                SlotAsk::Run(id) => {
                    if let Some(seat) = self.panels.seats.get_mut(&id) {
                        seat.kept = None;
                        seat.view.run(ctx);
                    }
                    ctx.request_repaint();
                }
            }
        }
    }

    fn apply_bar_pick(&mut self, place: u64, pick: bar::Pick, ctx: &egui::Context) {
        let front = self.panels.slots.shown_at(place).id();
        let mut move_to = None;
        match pick {
            bar::Pick::Front(content) => {
                self.panels.slots.bring_forward(content);
                if self.chart_index(content).is_some() {
                    self.focused = Some(content);
                }
                self.focus_in_view();
                ctx.request_repaint();
            }
            bar::Pick::Close(content) => {
                if !self.restore_if_managed_panel(content, Some(ctx)) {
                    self.close_content(content);
                }
            }
            bar::Pick::SwitchPanel(kind) => self.set_place_panel(place, kind, None, ctx),
            bar::Pick::SwitchToChart => self.switch_place_to_chart(place, ctx),
            bar::Pick::Expand(direction) => self.expand_place(place, direction, ctx),
            bar::Pick::Shrink => self.shrink_place(place, ctx),
            bar::Pick::Restore => {
                self.restore_place(place, Some(ctx));
            }
            bar::Pick::Add(kind) => self.change_slots(SlotChange::Stack { place, kind }, ctx),
            bar::Pick::AddChart => self.change_slots(SlotChange::StackChart { place }, ctx),
            bar::Pick::Join(content) => {
                self.change_slots(SlotChange::Join { content, place }, ctx);
            }
            bar::Pick::Replace(kind) => self.change_slots(
                SlotChange::Replace {
                    content: front,
                    kind,
                },
                ctx,
            ),
            bar::Pick::PopOut => move_to = Some(Destination::Window),
            bar::Pick::ToTab => move_to = Some(Destination::Tab),
            bar::Pick::PutBack => move_to = Some(Destination::Home),
            bar::Pick::Link(link) => self.change_slots(SlotChange::Link { place, link }, ctx),
            bar::Pick::Toggles(group, toggles) => self.set_group_toggles(group, toggles),
        }
        if let Some(to) = move_to {
            self.ask_app(Request::Move { content: front, to });
        }
    }

    fn apply_panel_action(&mut self, id: u64, action: PanelAction, ctx: &egui::Context) {
        match action {
            PanelAction::Open(item) => self.open_from_panel(id, item, ctx),
            PanelAction::OpenInChart { chart_id, item } => {
                if self.replace_chart_market(chart_id, &item, None, ctx) {
                    self.focus_chart(chart_id);
                }
            }
            PanelAction::OpenInNewTab(item) => self
                .error_outbox
                .push(WorkspaceAction::OpenWatchlistInNewTab(item)),
            PanelAction::AddChart(item) => {
                if self.shows_chart_tools() {
                    self.add_chart_from_instrument(&item, ctx);
                } else {
                    self.ask_app(Request::Show(item));
                }
            }
            PanelAction::AddToWatchlist(item) => {
                let favorites = local_charts_market_core::lock::lock(&self.watchlist).favorites();
                let requests = self.apply_watchlist_actions(
                    vec![crate::ui::watchlist::sidebar::WatchlistAction::AddToList {
                        list: favorites,
                        item,
                    }],
                    ctx,
                );
                self.error_outbox.extend(requests);
            }
            PanelAction::Lists(actions) => {
                // The edits are the sidebar's own: they run on the panel's lists in its place.
                let Some(mut seat) = self.panels.seats.remove(&id) else {
                    return;
                };
                if let Some(lists) = seat.view.lists() {
                    std::mem::swap(&mut self.watchlist_pane, lists);
                    let requests = self.apply_watchlist_actions(actions, ctx);
                    std::mem::swap(&mut self.watchlist_pane, lists);
                    lists.pass_requests_to(&mut self.watchlist_pane);
                    self.error_outbox.extend(requests);
                }
                self.panels.seats.insert(id, seat);
            }
            PanelAction::Keep { key, value } => {
                if let Some(panel) = self.panels.slots.panel_mut(id) {
                    panel.set(key, value);
                }
            }
            PanelAction::SecSettings => self.error_outbox.push(WorkspaceAction::OpenSecSettings),
            PanelAction::FinnhubSettings => {
                self.error_outbox.push(WorkspaceAction::OpenFinnhubSettings)
            }
            PanelAction::Say(text, error) => self.announce(text, error),
        }
    }
}
