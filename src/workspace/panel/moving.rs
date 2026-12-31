//! A content leaving its slot for a tab or window of its own, and coming back.
//!
//! The app does each move within one update, between two saves of the session, so what moves is
//! always in exactly one saved tab. It makes the place it goes to first and takes it out second.

use super::{ChartWorkspace, Home};
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::slot::{Content, SlotLink};
use crate::model::tab::link::LinkToggles;
use crate::model::watchlist::WatchlistInstrument;
use crate::workspace::chart::Chart;
use crate::workspace::{PersistedChart, WorkspaceAction};
use eframe::egui;
use local_charts_market_core::Timeframe;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Destination {
    /// A tab beside this one.
    Tab,
    Window,
    /// Back into the layout it left.
    Home,
}

/// What a tab asks of the app for its slots.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// The last content of a slot's own tab is gone.
    CloseTab,
    Move {
        content: u64,
        to: Destination,
    },
    /// This tab is ready for a content of the tab `from`.
    Receive {
        from: u64,
        content: u64,
    },
    /// A market picked in a tab without charts, for the chart tab used last.
    Show(WatchlistInstrument),
}

enum Packed {
    Chart(Box<PersistedChart>),
    Panel(Panel),
}

/// A content between two tabs, with everything it needs to be the same in the other.
pub struct Parcel {
    packed: Packed,
    link: SlotLink,
    home: Home,
    groups: BTreeMap<u32, LinkToggles>,
    timeframe: Timeframe,
}

impl ChartWorkspace {
    /// Files a request with the app, which looks at it after the frame.
    pub(super) fn ask_app(&mut self, request: Request) {
        self.error_outbox.push(WorkspaceAction::Panel(request));
    }

    pub(super) fn request_transfer(&mut self, from: u64, content: u64) {
        self.ask_app(Request::Receive { from, content });
    }

    /// Why a content has to stay where it is, if it has to.
    pub(super) fn bound_here(&self, content: u64) -> Option<&'static str> {
        let alerted = self.chart_index(content).is_some()
            && self.store.lock().is_ok_and(|store| {
                store
                    .pine_subscriptions()
                    .iter()
                    .any(|alert| alert.workspace_id == Some(self.id) && alert.chart_id == content)
            });
        alerted.then_some(tr!("A script alert runs on this chart, so it stays here."))
    }

    /// Takes a content out of the tab to move it. `None` when it is not here or must stay.
    pub fn give_up(&mut self, content: u64) -> Option<Parcel> {
        if self.bound_here(content).is_some() {
            return None;
        }
        if let Some((panel, link)) = self.detach_managed_panel(content) {
            return Some(Parcel {
                packed: Packed::Panel(panel),
                link,
                home: self.home_of_leaving(),
                groups: self.group_toggles(),
                timeframe: self.shared_timeframe,
            });
        }
        let link = self.panels.slots.link_of(content);
        let packed = if let Some(index) = self.chart_index(content) {
            let mut chart = self.charts[index].persisted();
            // Whatever the tab it goes to is on, it stays on its own interval.
            if self.charts[index].is_market() {
                chart.timeframe = Some(self.charts[index].timeframe_in(self.shared_timeframe));
            }
            Packed::Chart(Box::new(chart))
        } else {
            Packed::Panel(self.panel(content)?.clone())
        };
        let parcel = Parcel {
            packed,
            link,
            home: self.home_of_leaving(),
            groups: self.group_toggles(),
            timeframe: self.shared_timeframe,
        };
        if self.chart_index(content).is_some() {
            self.remove_chart(content);
        } else {
            self.lift(content);
            self.after_leaving();
        }
        Some(parcel)
    }

    /// Whether everything that was in this tab of its own has left.
    pub fn is_spent(&self) -> bool {
        self.panels.alone && self.is_blank()
    }

    /// Makes this blank tab the parcel's own.
    pub fn open_alone(&mut self, parcel: Parcel, ctx: &egui::Context) {
        self.panels.alone = true;
        self.panels.home = Some(parcel.home.clone());
        self.shared_timeframe = match &parcel.packed {
            Packed::Chart(chart) => chart.timeframe.unwrap_or(parcel.timeframe),
            Packed::Panel(_) => parcel.timeframe,
        };
        self.panels.slots.groups.clone_from(&parcel.groups);
        self.layout.set_start_blank(true);
        self.take_in(parcel, ctx);
        self.set_baseline();
    }

    /// Offers this tab a content of the tab `from`. It asks first if its layout has to change for
    /// that; until it is taken the content stays where it is.
    pub fn offer(&mut self, from: u64, content: u64, plain: bool, ctx: &egui::Context) {
        let change = super::change::SlotChange::Receive {
            from,
            content,
            plain,
        };
        self.change_slots(change, ctx);
    }

    /// Whether the content is a chart that needs no slot: linked as its tab is.
    pub fn is_plain_chart(&self, content: u64) -> bool {
        self.chart_index(content).is_some() && self.is_as_tab(content)
    }

    /// Takes the content that was offered.
    pub fn receive(&mut self, parcel: Parcel, ctx: &egui::Context) {
        self.adopt_group_toggles(&parcel.groups.clone());
        self.take_in(parcel, ctx);
    }

    /// Unpacks a parcel into the tab's charts and panels, and returns what to place. It keeps its
    /// id where nothing else has had it: alerts, undo steps and drawings name it.
    pub(super) fn unpack(&mut self, parcel: Parcel, ctx: &egui::Context) -> (Content, SlotLink) {
        let held = match &parcel.packed {
            Packed::Chart(chart) => chart.id,
            Packed::Panel(panel) => panel.id,
        };
        let taken = self.chart_index(held).is_some()
            || self.panels.slots.ids().any(|id| id == held)
            || self.columns.iter().any(|column| column.id == held);
        let returns = parcel.home.tab == self.id && !self.panels.alone;
        let id = if !taken && (returns || held >= self.next_id) {
            self.reserve_ids([held]);
            held
        } else {
            self.fresh_id()
        };
        let content = match parcel.packed {
            Packed::Chart(mut chart) => {
                chart.id = id;
                if chart.timeframe == Some(self.shared_timeframe) && parcel.link.is_as_tab() {
                    chart.timeframe = None;
                }
                self.charts
                    .push(Chart::restored(*chart, self.shared_timeframe, ctx));
                Content::Chart(id)
            }
            Packed::Panel(mut panel) => {
                panel.id = id;
                Content::Panel(panel)
            }
        };
        (content, parcel.link)
    }
}
