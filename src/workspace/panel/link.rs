//! What each slot is linked to. A slot "as its tab" has no say of its own: its chart is one of the
//! tab's, linked by the layout's switches and the tab's colour. One in a group, or unlinked, is out
//! of both, and its content in front alone speaks for it and is told things.
//!
//! Groups are the layout's, numbered from 1. A slot in a tab of its own stays in the groups of the
//! layout it left: the app hands their switches from one tab to the other.

use super::ChartWorkspace;
use crate::model::panel::slot::{Content, SlotLink};
use crate::model::tab::link::{GroupKey, LinkSignal, LinkToggles, Member, MemberId};
use crate::model::watchlist::WatchlistInstrument;
use crate::workspace::chart::Chart;
use eframe::egui;
use local_charts_market_core::InstrumentId;
use std::collections::BTreeMap;

impl ChartWorkspace {
    /// Whether a chart is linked as the tab is, and so part of what the layout links.
    pub(in crate::workspace) fn is_as_tab(&self, chart: u64) -> bool {
        self.panels.slots.link_of(chart).is_as_tab()
    }

    /// Whether a chart is behind another content of its slot.
    pub(in crate::workspace) fn is_behind(&self, chart: u64) -> bool {
        self.panels.slots.is_behind(chart)
    }

    /// The slot and group a chart answers to on its own, while it is in front there.
    pub(in crate::workspace) fn own_group(&self, chart: u64) -> Option<(u64, u32)> {
        let slot = self.panels.slots.slot_of(chart)?;
        match slot.link {
            SlotLink::Group(number) if slot.active == chart => Some((slot.id, number)),
            SlotLink::Group(_) | SlotLink::AsTab | SlotLink::Unlinked => None,
        }
    }

    /// The chart that speaks for the tab: the focused one, unless its slot has a link of its own;
    /// then the first that has none.
    pub(in crate::workspace) fn chart_for_tab(&self) -> Option<&Chart> {
        let focused = self.resolved_focused_id()?;
        if self.is_as_tab(focused) {
            return self.focused_market_chart();
        }
        self.charts
            .iter()
            .find(|chart| chart.is_market() && self.is_as_tab(chart.id))
    }

    fn slot_member(&self, slot: u64) -> MemberId {
        if self.panels.alone {
            MemberId::Window(self.id)
        } else {
            MemberId::Slot { tab: self.id, slot }
        }
    }

    /// Everyone here who can be in a group: the tab, and each slot in one of its own.
    pub fn link_members(&self) -> Vec<Member> {
        let mut members = vec![self.link_member()];
        for slot in &self.panels.slots.slots {
            let SlotLink::Group(number) = slot.link else {
                continue;
            };
            let chart = slot.front().and_then(|front| match front {
                Content::Chart(id) => self
                    .charts
                    .iter()
                    .find(|chart| chart.id == *id && chart.is_market()),
                Content::Panel(_) => None,
            });
            members.push(Member {
                id: self.slot_member(slot.id),
                group: Some(GroupKey::Layout {
                    tab: self.link_home(),
                    number,
                }),
                market: chart.map(|chart| Box::new(self.favorite_item(chart))),
                timeframe: chart.map(|chart| chart.timeframe_in(self.shared_timeframe)),
            });
        }
        members
    }

    /// What the person did since the app last asked, by who did it.
    pub fn take_all_link_signals(&mut self) -> Vec<(MemberId, Vec<LinkSignal>)> {
        let mut said = Vec::new();
        let tab = self.take_link_signals();
        if !tab.is_empty() {
            said.push((MemberId::Tab(self.id), tab));
        }
        let slots: Vec<(u64, Vec<LinkSignal>)> = self
            .panels
            .links
            .iter_mut()
            .filter(|(_, state)| !state.outbox.is_empty())
            .map(|(slot, state)| (*slot, state.outbox.take()))
            .collect();
        said.extend(
            slots
                .into_iter()
                .map(|(slot, signals)| (self.slot_member(slot), signals)),
        );
        said
    }

    pub(in crate::workspace) fn slots_said_something(&self) -> bool {
        !self.panels.toggled.is_empty()
            || self
                .panels
                .links
                .values()
                .any(|state| !state.outbox.is_empty())
    }

    /// Applies what a group says to whoever it is for. Returns whether anything changed.
    pub fn deliver_link(
        &mut self,
        target: MemberId,
        sequence: u64,
        signal: &LinkSignal,
        ctx: &egui::Context,
    ) -> bool {
        match target {
            MemberId::Tab(_) => self.apply_link(sequence, signal, ctx),
            MemberId::Slot { slot, .. } => self.apply_link_to_slot(slot, sequence, signal, ctx),
            MemberId::Window(_) => {
                let Some(slot) = self.panels.slots.slots.first().map(|slot| slot.id) else {
                    return false;
                };
                self.apply_link_to_slot(slot, sequence, signal, ctx)
            }
        }
    }

    fn apply_link_to_slot(
        &mut self,
        id: u64,
        sequence: u64,
        signal: &LinkSignal,
        ctx: &egui::Context,
    ) -> bool {
        let Some(slot) = self.panels.slots.slot(id) else {
            return false;
        };
        let SlotLink::Group(number) = slot.link else {
            return false;
        };
        let front = slot.front().cloned();
        let state = self.panels.links.entry(id).or_default();
        if state.is_stale(sequence, signal.kind()) {
            return false;
        }
        let busy = self.replay.is_bar_visible();
        let changed = match (signal, front) {
            (_, None) => false,
            (LinkSignal::Market(item), Some(Content::Panel(_))) => {
                state.followed = Some(item.instrument.clone());
                true
            }
            (LinkSignal::Timeframe(_) | LinkSignal::View(_), Some(Content::Panel(_))) => false,
            // It catches up with the group's next change.
            (LinkSignal::Market(_) | LinkSignal::Timeframe(_), Some(Content::Chart(_))) if busy => {
                return false;
            }
            (LinkSignal::Market(item), Some(Content::Chart(chart))) => {
                state.followed = Some(item.instrument.clone());
                let (changed, probation) = self.show_linked_market(chart, item, ctx);
                if let (Some(probation), Some(state)) = (probation, self.panels.links.get_mut(&id))
                {
                    state.probation = Some(probation);
                }
                changed
            }
            (LinkSignal::Timeframe(timeframe), Some(Content::Chart(chart))) => {
                let shared = self.shared_timeframe;
                let differs = self.charts.iter().any(|held| {
                    held.id == chart && held.is_market() && held.timeframe_in(shared) != *timeframe
                });
                if differs {
                    self.reload_chart_timeframe(chart, *timeframe, ctx);
                }
                differs
            }
            (LinkSignal::View(change), Some(Content::Chart(_))) => {
                let settings = self.panels.slots.toggles(number).viewport();
                state.carry_view(settings, *change);
                true
            }
        };
        if let Some(state) = self.panels.links.get_mut(&id) {
            state.note_applied(sequence, signal.kind());
        }
        if changed {
            ctx.request_repaint();
        }
        changed
    }

    /// Changes what a slot is linked to. Its charts keep what they show: out of the tab's links
    /// they hold their interval themselves, and back in them they take the tab's.
    pub(super) fn link_slot(&mut self, place: u64, link: SlotLink, ctx: &egui::Context) {
        let slots = &self.panels.slots;
        let place = slots.place_of(place);
        if slots.slot(place).is_none() && link.is_as_tab() {
            return;
        }
        let next_id = &mut self.next_id;
        let slot = self.panels.slots.slot_at(&mut self.columns, place, || {
            *next_id += 1;
            *next_id - 1
        });
        slot.link = link;
        let id = slot.id;
        // It joins afresh: nothing it was told before counts.
        self.panels.links.remove(&id);
        self.settle_intervals(ctx);
        self.sync_hub.reset();
    }

    /// Has every chart hold its interval where its link says: a chart with a link of its own
    /// itself, any other the tab's while the layout links them.
    pub(in crate::workspace) fn settle_intervals(&mut self, ctx: &egui::Context) {
        let shared = self.shared_timeframe;
        let mut back = Vec::new();
        for chart in self.charts.iter_mut().filter(|chart| chart.is_market()) {
            let as_tab = self.panels.slots.link_of(chart.id).is_as_tab();
            if !as_tab {
                chart.own_timeframe = Some(chart.timeframe_in(shared));
            } else if chart.own_timeframe == Some(shared) {
                chart.own_timeframe = None;
            } else if self.sync.timeframe && chart.own_timeframe.is_some() {
                back.push(chart.id);
            }
        }
        for chart in back {
            self.reload_chart_timeframe(chart, shared, ctx);
        }
    }

    // MARK: The switches of the groups

    /// The switches of a group, for everyone in it.
    pub(super) fn set_group_toggles(&mut self, group: u32, toggles: LinkToggles) {
        self.panels.slots.groups.insert(group, toggles);
        self.panels.toggled.push((group, toggles));
        for (slot, state) in &mut self.panels.links {
            let here = self
                .panels
                .slots
                .slot(*slot)
                .is_some_and(|slot| slot.link == SlotLink::Group(group));
            if here {
                state.hub.reset();
            }
        }
    }

    /// Switches edited here since the app last asked.
    pub fn take_group_edits(&mut self) -> Vec<(u32, LinkToggles)> {
        std::mem::take(&mut self.panels.toggled)
    }

    /// The switches of every group in use here.
    pub fn group_toggles(&self) -> BTreeMap<u32, LinkToggles> {
        let slots = &self.panels.slots;
        let mut groups = slots.groups.clone();
        for slot in &slots.slots {
            if let SlotLink::Group(number) = slot.link {
                groups.entry(number).or_default();
            }
        }
        groups
    }

    /// Takes over switches of the layout's groups that were set in another tab.
    pub fn adopt_group_toggles(&mut self, groups: &BTreeMap<u32, LinkToggles>) -> bool {
        let mut changed = false;
        for (group, toggles) in groups {
            if self.panels.slots.toggles(*group) != *toggles
                || (self.panels.alone && !self.panels.slots.groups.contains_key(group))
            {
                self.panels.slots.groups.insert(*group, *toggles);
                changed = true;
            }
        }
        changed
    }

    // MARK: Panels and the market they are on

    /// The market of what a panel is linked to, for its rows to mark.
    pub(super) fn market_for(&self, panel: u64) -> Option<InstrumentId> {
        let market = |chart: &Chart| InstrumentId::new(chart.source, &chart.symbol);
        let slot = self.panels.slots.slot_of(panel)?;
        match slot.link {
            SlotLink::Unlinked => None,
            SlotLink::AsTab => self
                .chart_for_tab()
                .map(market)
                .or_else(|| self.link_state.followed.clone()),
            SlotLink::Group(number) => self
                .panels
                .links
                .get(&slot.id)
                .and_then(|state| state.followed.clone())
                .or_else(|| {
                    self.charts
                        .iter()
                        .filter(|chart| chart.is_market())
                        .find(|chart| self.own_group(chart.id).is_some_and(|(_, n)| n == number))
                        .map(market)
                }),
        }
    }

    /// The person picked a market in a panel: whatever the panel is linked to goes there.
    pub(super) fn open_from_panel(
        &mut self,
        panel: u64,
        item: WatchlistInstrument,
        ctx: &egui::Context,
    ) {
        let Some(slot) = self.panels.slots.slot_of(panel) else {
            return;
        };
        let (slot, link) = (slot.id, slot.link);
        match link {
            SlotLink::Unlinked => {}
            // A portfolio card is no market a group could go to.
            _ if item.card.is_some() => {
                if self.shows_chart_tools() {
                    self.open_watchlist_instrument(&item, ctx);
                } else {
                    self.ask_app(super::Request::Show(item));
                }
            }
            SlotLink::Group(_) => {
                let state = self.panels.links.entry(slot).or_default();
                state.followed = Some(item.instrument.clone());
                state.outbox.push(LinkSignal::Market(Box::new(item)));
            }
            SlotLink::AsTab => {
                if let Some(leader) = self.chart_for_tab().map(|chart| chart.id) {
                    self.focus_chart(leader);
                    self.open_watchlist_instrument(&item, ctx);
                } else if self.link.is_some() {
                    self.link_state.followed = Some(item.instrument.clone());
                    self.link_state
                        .outbox
                        .push(LinkSignal::Market(Box::new(item)));
                } else {
                    self.ask_app(super::Request::Show(item));
                }
            }
        }
        ctx.request_repaint();
    }
}
