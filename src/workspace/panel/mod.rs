//! The panels of a tab: what stands in its slots besides charts, how they are drawn and rest, what
//! they follow, and how a slot leaves for a tab or window of its own (`docs/panels.md`).
//!
//! A panel is one [`PanelView`], wherever it is: in a slot, alone in a tab, or alone in a window.
//! The last two are the first: a tab of one slot, whose charts' chrome is not drawn while it has
//! no chart. The tab keeps every chart itself; a slot names the charts stacked in it by id.

mod change;
mod desk;
mod draw;
mod home;
mod link;
mod moving;
mod rest;
mod span;
pub(in crate::workspace) mod view;

pub(in crate::workspace) use change::SlotChange;
pub(in crate::workspace) use draw::SlotAsk;
pub use moving::{Destination, Parcel, Request};
pub use rest::SharedLarder;
pub(super) use view::Snapshots;

use super::ChartWorkspace;
use super::tab_link::LinkState;
use crate::model::panel::record::TabPanels;
use crate::model::panel::sleep::{Kept, Wakefulness};
use crate::model::panel::slot::{Arrangement, Content};
use crate::model::panel::{Panel, PanelKind};
use crate::model::tab::link::LinkToggles;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use change::Asking;
use eframe::egui;
use home::{Home, Sitting};
use local_charts_chart_core::grid::{self, ChartColumn};
use rest::RestHost;
use std::collections::HashMap;
use view::PanelView;

/// One panel's view and where it is between being drawn and asleep.
struct Seat {
    view: Box<dyn PanelView>,
    state: Wakefulness,
    /// What it showed when it fell asleep, drawn until it has something newer.
    kept: Option<Kept>,
}

#[derive(Default)]
pub(super) struct Panels {
    pub(super) slots: Arrangement,
    /// The tab is one slot by itself: its bar shows whatever is in it.
    alone: bool,
    /// The layout the slot left, whose groups and shared drawings it is still in.
    home: Option<Home>,
    /// The stay of the tab's own layout, for the slots that leave it.
    sitting: Sitting,
    /// No other tab is in its window.
    own_window: bool,
    /// The views of the panels that have been drawn, by content id.
    seats: HashMap<u64, Seat>,
    /// Where the tab's charts are on their way to sleep, by id.
    charts: HashMap<u64, Wakefulness>,
    /// What each slot with a link of its own has to say, by slot id.
    pub(super) links: HashMap<u64, LinkState>,
    /// Which watchlist and which screener of the tab is live: only one of each can be drawn at a
    /// time, the sidebar's included (`draw`).
    front: HashMap<PanelKind, u64>,
    /// A change waiting for the person to say what becomes of the open layout.
    asking: Option<Asking>,
    /// Switches of a group edited here, for the other tabs of the layout.
    toggled: Vec<(u32, LinkToggles)>,
    rest: RestHost,
}

impl Panels {
    /// What the unsaved-changes check compares. Which content is in front is a view, like the
    /// focus, and does not count.
    pub(super) fn fingerprint(&self) -> Option<Arrangement> {
        Self::fingerprint_of(&self.slots)
    }

    pub(super) fn fingerprint_of(slots: &Arrangement) -> Option<Arrangement> {
        (!slots.is_plain()).then(|| {
            let mut slots = slots.clone();
            for slot in &mut slots.slots {
                slot.active = 0;
            }
            slots
        })
    }

    /// Whether the place has a bar: every slot does, and whatever is alone in its tab.
    pub(super) fn has_bar(&self, place: u64) -> bool {
        self.alone || self.slots.slot(place).is_some()
    }

    /// Retire both requests and sleeping rows when the layout or the whole tab goes away.
    pub(super) fn release_all(&mut self, tab: u64, quotes: &WatchlistQuoteCoordinator) {
        for (&content, seat) in &mut self.seats {
            seat.view.release(quotes);
            self.rest.forget((tab, content));
        }
    }
}

impl ChartWorkspace {
    pub fn has_panels(&self) -> bool {
        self.panels.slots.panels().next().is_some()
    }

    /// Nothing is in the tab: it shows the new-tab page.
    pub(in crate::workspace) fn is_blank(&self) -> bool {
        self.charts.is_empty() && self.panels.slots.slots.is_empty()
    }

    /// Whether the tab has anything worth reopening after it was closed.
    pub fn has_contents(&self) -> bool {
        !self.is_blank()
    }

    /// How many contents the tab has, charts and panels.
    pub fn content_count(&self) -> usize {
        self.charts.len() + self.panels.slots.panels().count()
    }

    /// Shows a market picked elsewhere, as the sidebar's rows do.
    pub fn show_market(&mut self, item: &WatchlistInstrument, ctx: &egui::Context) {
        self.open_watchlist_instrument(item, ctx);
    }

    /// What the tab's row says beside the workspace. `None` leaves the row what it always was.
    pub(super) fn persisted_panels(&self) -> Option<TabPanels> {
        let panels = &self.panels;
        let needed = !panels.slots.is_plain()
            || panels.alone
            || panels.home.is_some()
            || self.layout.holds_panels();
        needed.then(|| TabPanels {
            slots: panels.slots.clone(),
            alone: panels.alone,
            home: panels.home.as_ref().map(|home| home.tab),
            home_layout: panels.home.as_ref().and_then(|home| home.layout),
        })
    }

    /// Takes up stored slots beside the tab's `charts`, and returns the places of the grid.
    pub(super) fn take_panels(&mut self, stored: Option<TabPanels>, charts: &[u64]) -> Vec<u64> {
        let TabPanels {
            slots,
            alone,
            home,
            home_layout,
        } = stored.unwrap_or_default();
        self.panels.slots = slots;
        self.panels.alone = alone;
        self.panels.home = home.map(|tab| Home::new(tab, home_layout, None));
        let places = self.panels.slots.repair(charts);
        self.reserve_ids(self.panels.slots.ids().collect::<Vec<_>>());
        places
    }

    /// Puts the tab's charts into the slots another tab saved for the layout. A slot or panel whose
    /// id a chart made here has taken meanwhile gets another.
    pub(super) fn adopt_slots(&mut self, mut slots: Arrangement, columns: &[ChartColumn]) {
        let charts: Vec<u64> = self.charts.iter().map(|chart| chart.id).collect();
        let mut columns = columns.to_vec();
        self.reserve_ids(slots.ids().collect::<Vec<_>>());
        for slot in &mut slots.slots {
            if charts.contains(&slot.id) {
                let id = self.fresh_id();
                for column in &mut columns {
                    column.rename(slot.id, id);
                }
                slot.id = id;
            }
            for content in &mut slot.tabs {
                if let Content::Panel(panel) = content
                    && charts.contains(&panel.id)
                {
                    let id = self.fresh_id();
                    if slot.active == panel.id {
                        slot.active = id;
                    }
                    panel.id = id;
                }
            }
        }
        // An id identifies a place in the saved layout. Its running view can
        // only be reused while it describes the same panel and settings.
        for previous in self.panels.slots.panels() {
            if slots.panels().find(|panel| panel.id == previous.id) != Some(previous) {
                if let Some(mut seat) = self.panels.seats.remove(&previous.id) {
                    seat.view.release(&self.quote_coordinator);
                }
                self.panels.rest.forget((self.id, previous.id));
            }
        }
        let held = self.persisted_panels().unwrap_or_default();
        let places = self.take_panels(Some(TabPanels { slots, ..held }), &charts);
        self.columns = grid::resolved(Some(&columns), &places, &mut self.next_id);
        self.settle_slots();
        self.focus_in_view();
    }

    /// Drops every panel and slot: the tab is about to show another layout.
    pub(super) fn clear_panels(&mut self) {
        self.panels.release_all(self.id, &self.quote_coordinator);
        let rest = std::mem::take(&mut self.panels.rest);
        self.panels = Panels {
            alone: self.panels.alone,
            rest,
            ..Panels::default()
        };
    }

    /// Ends a change of the slots: a slot that is a plain chart again gives its place back, and
    /// what belonged to contents and slots that are gone goes.
    pub(super) fn settle_slots(&mut self) {
        self.panels.slots.settle(&mut self.columns);
        let slots = &self.panels.slots;
        self.panels
            .links
            .retain(|id, _| slots.slot(*id).is_some_and(|slot| !slot.link.is_as_tab()));
        let gone: Vec<u64> = self
            .panels
            .seats
            .keys()
            .copied()
            .filter(|id| slots.slot_of(*id).is_none())
            .collect();
        for id in gone {
            if let Some(mut seat) = self.panels.seats.remove(&id) {
                seat.view.release(&self.quote_coordinator);
            }
            self.panels.rest.forget((self.id, id));
        }
        self.panels
            .front
            .retain(|_, id| slots.slot_of(*id).is_some());
    }

    /// The charts in the order of the grid, those stacked behind another content included.
    pub(in crate::workspace) fn charts_by_place(&self) -> Vec<u64> {
        self.columns
            .iter()
            .flat_map(|column| column.chart_ids())
            .flat_map(|place| match self.panels.slots.slot(*place) {
                Some(slot) => slot.charts().collect(),
                None => vec![*place],
            })
            .collect()
    }

    /// The first chart that is not behind another content, else the first there is.
    pub(super) fn first_shown(&self) -> Option<u64> {
        self.charts
            .iter()
            .find(|chart| !self.panels.slots.is_behind(chart.id))
            .or_else(|| self.charts.first())
            .map(|chart| chart.id)
    }

    /// Turns from a chart that went behind another content to one that is in view, if any is.
    pub(super) fn focus_in_view(&mut self) {
        if self
            .focused
            .is_none_or(|id| self.panels.slots.is_behind(id) || self.chart_index(id).is_none())
        {
            self.focused = self.first_shown();
        }
    }

    /// The name of what a content is.
    pub(super) fn content_title(&self, content: &Content) -> String {
        match content {
            Content::Chart(id) => self
                .charts
                .iter()
                .find(|chart| chart.id == *id)
                .map(|chart| chart.display_title())
                .unwrap_or_default(),
            Content::Panel(panel) => panel.kind.title().to_owned(),
        }
    }

    /// The same, by id.
    pub(in crate::workspace) fn name_of(&self, content: u64) -> String {
        match self.panel(content) {
            Some(panel) => self.content_title(&Content::Panel(panel.clone())),
            None => self.content_title(&Content::Chart(content)),
        }
    }

    /// What a place of the grid shows, by name.
    pub(super) fn place_title(&self, place: u64) -> String {
        match self.panels.slots.slot(place) {
            Some(slot) => slot
                .tabs
                .iter()
                .map(|content| self.content_title(content))
                .collect::<Vec<_>>()
                .join(", "),
            None => self.content_title(&Content::Chart(place)),
        }
    }

    /// The title of a tab with no chart but a panel.
    pub(super) fn panels_title(&self) -> Option<String> {
        let front = self.panels.slots.slots.first()?.front()?;
        Some(
            self.layout
                .active_view_name()
                .map_or_else(|| self.content_title(front), str::to_owned),
        )
    }

    /// Whether the tab shows charts, and so their toolbar, tools and sidebars. A panel in a tab of
    /// its own has none of them.
    pub(crate) fn shows_chart_tools(&self) -> bool {
        !self.panels.alone || !self.charts.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn set_alone_for_test(&mut self) {
        self.panels.alone = true;
    }

    /// The first panel of the tab, for its icon in the tab strip when it has no chart.
    pub fn leading_panel(&self) -> Option<PanelKind> {
        self.charts
            .is_empty()
            .then(|| self.panels.slots.panels().next())
            .flatten()
            .map(|panel| panel.kind.clone())
    }

    /// Notes whether the tab has its window to itself.
    pub fn note_own_window(&mut self, own: bool) {
        self.panels.own_window = own;
    }

    /// Whether the tab is a slot that left its layout, or was made on its own.
    pub fn is_alone(&self) -> bool {
        self.panels.alone
    }

    /// Whether charts opened from elsewhere belong here: not in a panel's own tab.
    pub fn takes_charts(&self) -> bool {
        self.shows_chart_tools()
    }

    fn panel(&self, id: u64) -> Option<&Panel> {
        self.panels.slots.panels().find(|panel| panel.id == id)
    }

    /// Keeps embedded grid `PanelKind::News` panels in sync with [`NewsHost`], putting hidden or
    /// occluded ones to sleep and returning the open `NewsHost` page ids held by this tab.
    pub fn keep_news(
        &mut self,
        host: &crate::host::news::NewsHost,
        now_ms: i64,
        tab_visible: bool,
    ) -> Vec<u64> {
        let mut open = Vec::new();
        for (&content_id, seat) in &mut self.panels.seats {
            let visible = tab_visible && !self.panels.slots.is_behind(content_id);
            if let Some(page_id) = seat.view.keep_news(host, now_ms, visible) {
                open.push(page_id);
            }
        }
        open
    }

    /// Delivers a headline click from elsewhere to a matching embedded `PanelKind::News` panel.
    pub fn read_news(&mut self, target: &crate::model::news::StoryTarget) -> bool {
        for (&content_id, seat) in &mut self.panels.seats {
            if seat.view.read_news(target) {
                self.panels.slots.bring_forward(content_id);
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod benchmarks_tests;
#[cfg(test)]
mod microstructure_tests;
#[cfg(test)]
mod options_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trading_tests;
