//! Changes of the slots: adding, stacking, replacing, joining, linking and closing contents, and
//! the question asked before a saved layout of charts alone takes its first panel.
//!
//! Such a layout is stored where every version reads and rewrites it. One with a panel or a stack
//! is stored apart, so it becomes another kind of layout, and that is the person's to decide: a new
//! layout beside the old one, or the old one converted. Until they have, nothing changes.

use super::{ChartWorkspace, Parcel};
use crate::clock::now_ms;
use crate::host::news::Saved as SavedNews;
use crate::i18n::tr;
use crate::model::panel::desk::DeskPreset;
use crate::model::panel::slot::{Arrangement, Content, Slot, SlotLink, SpanDirection};
use crate::model::panel::{Panel, PanelKind, RightSlotSpan};
use crate::model::watchlist::new_id;
use crate::ui::panel::question::{self, Answer};
use crate::ui::workspace::layout_prompts::NamePrompt;
use eframe::egui;
use local_charts_chart_core::grid;

/// A change after which charts alone no longer describe the tab.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::workspace) enum SlotChange {
    /// A panel in a place of its own.
    Add(PanelKind),
    /// A panel on top of what stands at `place`.
    Stack {
        place: u64,
        kind: PanelKind,
    },
    /// A copy of the chart in use on top of what stands at `place`.
    StackChart {
        place: u64,
    },
    /// A content that stands elsewhere in the tab, on top of what stands at `place`.
    Join {
        content: u64,
        place: u64,
    },
    /// Another kind of panel where `content` is.
    Replace {
        content: u64,
        kind: PanelKind,
    },
    Link {
        place: u64,
        link: SlotLink,
    },
    /// A content that comes back from a tab of its own. It stays there until this is decided.
    Receive {
        from: u64,
        content: u64,
        /// A chart linked as its tab is: it takes a place as any chart does.
        plain: bool,
    },
    /// Switch any grid cell to display `kind`, preserving its displaced chart(s) and span.
    SetPlacePanel {
        place: u64,
        kind: PanelKind,
        news_saved: Option<SavedNews>,
    },
    /// Combine any grid cell with an adjacent cell or adjacent column.
    ExpandPlace {
        place: u64,
        direction: SpanDirection,
    },
    /// Quick right-hand placement for a multi-row grid (top-right or both right-hand slots).
    SetRightSlot {
        kind: PanelKind,
        span: RightSlotSpan,
        news_saved: Option<SavedNews>,
    },
    /// Apply one of the 4 curated Trading Desk starting layouts with lossless Undo/Redo.
    ApplyDesk(DeskPreset),
}

/// A change that waits for an answer.
pub(super) struct Asking {
    pub(super) change: SlotChange,
    /// The person chose a new layout and is naming it.
    naming: bool,
    /// The open layout may become one with panels itself.
    can_convert: bool,
}

impl ChartWorkspace {
    /// Makes `change`, once the person has said what becomes of a layout it does not fit.
    pub(in crate::workspace) fn change_slots(&mut self, change: SlotChange, ctx: &egui::Context) {
        if self.asks_before(&change) {
            let can_convert = self.layout.active_view_id().is_some_and(|id| {
                self.store
                    .lock()
                    .is_ok_and(|store| store.can_convert_layout(id).unwrap_or(false))
            });
            self.panels.asking = Some(Asking {
                change,
                naming: false,
                can_convert,
            });
            ctx.request_repaint();
        } else {
            self.apply_change(change, ctx);
        }
    }

    fn asks_before(&self, change: &SlotChange) -> bool {
        let keeps = match change {
            SlotChange::Link { link, .. } => link.is_as_tab(),
            SlotChange::Receive { plain, .. } => *plain,
            SlotChange::ApplyDesk(DeskPreset::FuturesMacro) => true,
            _ => false,
        };
        self.layout.is_charts_only() && self.panels.slots.is_plain() && !keeps
    }

    fn apply_change(&mut self, change: SlotChange, ctx: &egui::Context) {
        match change {
            SlotChange::Add(kind) => {
                self.leave_solo();
                let slot = self.fresh_id();
                let panel = Panel::new(self.fresh_id(), kind);
                self.panels
                    .slots
                    .slots
                    .push(Slot::new(slot, Content::Panel(panel)));
                self.place_in_grid(slot);
            }
            SlotChange::Stack { place, kind } => {
                let panel = Panel::new(self.fresh_id(), kind);
                self.stack(place, Content::Panel(panel));
            }
            SlotChange::StackChart { place } => {
                let source = self
                    .resolved_focused_id()
                    .and_then(|chart| self.copy_chart(chart, ctx));
                if let Some(copy) = source {
                    self.stack(place, Content::Chart(copy));
                    self.focused = Some(copy);
                    self.follow_shared_drawings();
                }
            }
            SlotChange::Join { content, place } => self.join(content, place),
            SlotChange::Replace { content, kind } => {
                if let Some(slot) = self
                    .panels
                    .slots
                    .slots
                    .iter()
                    .position(|slot| slot.holds(content))
                {
                    let panel = Panel::new(self.fresh_id(), kind);
                    let slot = &mut self.panels.slots.slots[slot];
                    slot.active = panel.id;
                    for tab in &mut slot.tabs {
                        if tab.id() == content && matches!(tab, Content::Panel(_)) {
                            *tab = Content::Panel(panel);
                            break;
                        }
                    }
                }
            }
            SlotChange::Link { place, link } => self.link_slot(place, link, ctx),
            SlotChange::Receive { from, content, .. } => {
                self.request_transfer(from, content);
            }
            SlotChange::SetPlacePanel {
                place,
                kind,
                news_saved,
            } => {
                self.apply_set_place_panel(place, kind, news_saved, ctx);
                return;
            }
            SlotChange::ExpandPlace { place, direction } => {
                self.apply_expand_place(place, direction, ctx);
                return;
            }
            SlotChange::SetRightSlot {
                kind,
                span,
                news_saved,
            } => {
                self.apply_set_right_slot(kind, span, news_saved, ctx);
                return;
            }
            SlotChange::ApplyDesk(preset) => {
                self.apply_desk_preset_now(preset, ctx);
                return;
            }
        }
        self.settle_slots();
        self.settle_intervals(ctx);
        self.focus_in_view();
        ctx.request_repaint();
    }

    /// Puts `content` on top of what stands at `place`, making a slot of it if it is a chart by
    /// itself. A place that is gone meanwhile leaves the content one of its own.
    pub(super) fn stack(&mut self, place: u64, content: Content) {
        let id = content.id();
        let place = self.panels.slots.place_of(place);
        if self.slot_span_at(place).is_some() {
            return;
        }
        if !self.columns.iter().any(|c| c.chart_ids().contains(&place)) {
            let slot = self.fresh_id();
            self.panels.slots.slots.push(Slot::new(slot, content));
            self.place_in_grid(slot);
            return;
        }
        let next_id = &mut self.next_id;
        let slot = self.panels.slots.slot_at(&mut self.columns, place, || {
            *next_id += 1;
            *next_id - 1
        });
        slot.tabs.push(content);
        slot.active = id;
    }

    /// Moves a content of this tab onto what stands at `place`.
    fn join(&mut self, content: u64, place: u64) {
        let target_place = self.panels.slots.place_of(place);
        if self.panels.slots.place_of(content) == target_place {
            return;
        }
        if self.slot_span_at(target_place).is_some() {
            return;
        }
        if let Some((panel, _link)) = self.detach_managed_panel(content) {
            self.stack(target_place, Content::Panel(panel));
            return;
        }
        let before = self
            .panels
            .slots
            .slot_of(content)
            .is_some_and(|slot| slot.span.is_some())
            .then(|| self.grid_snapshot());
        self.unwind_managed_for_chart_leave(content);
        if let Some(taken) = self.lift(content) {
            self.stack(target_place, taken);
            if self.chart_index(content).is_some() {
                self.focused = Some(content);
            }
            if let Some(before) = before {
                self.history.record_grid(before);
            }
        }
    }

    /// Takes a content out of the grid. A chart stays one of the tab's.
    pub(in crate::workspace) fn lift(&mut self, content: u64) -> Option<Content> {
        match self.panels.slots.take(content) {
            Some((taken, emptied)) => {
                if let Some(slot) = emptied {
                    grid::remove(&mut self.columns, slot);
                }
                Some(taken)
            }
            None => {
                self.chart_index(content)?;
                grid::remove(&mut self.columns, content);
                Some(Content::Chart(content))
            }
        }
    }

    /// Closes a content: a chart asks first, as its own button does, a panel goes at once.
    /// Closing a covering panel on a managed/combined slot restores the original charts and sizes.
    pub(super) fn close_content(&mut self, content: u64) {
        if self.chart_index(content).is_some() {
            self.removing_chart = Some(content);
        } else if !self.restore_if_managed_panel(content, None) {
            self.lift(content);
            self.after_leaving();
        }
    }

    /// Closes every content of a place without asking.
    pub(in crate::workspace) fn close_place(&mut self, place: u64) {
        let contents: Vec<u64> = match self.panels.slots.slot(place) {
            Some(slot) => slot.tabs.iter().map(Content::id).collect(),
            None => vec![place],
        };
        for content in contents {
            if self.chart_index(content).is_some() {
                self.remove_chart(content);
            } else {
                self.lift(content);
            }
        }
        self.after_leaving();
    }

    /// Something left the tab: the slots settle, and a tab made for one slot closes with the last
    /// of it.
    pub(in crate::workspace) fn after_leaving(&mut self) {
        self.settle_slots();
        self.focus_in_view();
        if self.panels.alone && self.is_blank() {
            self.ask_app(super::Request::CloseTab);
        }
    }

    pub(super) fn leave_solo(&mut self) {
        self.solo_chart = false;
    }

    // MARK: The question

    /// Asks what becomes of the open layout, and does what is answered.
    pub(in crate::workspace) fn show_panel_question(&mut self, ctx: &egui::Context) {
        let Some(asking) = &self.panels.asking else {
            return;
        };
        if asking.naming || self.layout.is_prompting() {
            return;
        }
        let name = self
            .layout
            .active_view_name()
            .unwrap_or_default()
            .to_owned();
        // Looked at when the question comes up, not while it is drawn.
        let can_convert = asking.can_convert;
        match question::show(ctx, &name, can_convert) {
            Some(Answer::SaveAsNew) => {
                if let Some(asking) = &mut self.panels.asking {
                    asking.naming = true;
                }
                self.open_name_prompt(NamePrompt::Panels, ctx);
            }
            Some(Answer::Convert) => self.convert_and_change(ctx),
            Some(Answer::Cancel) => self.panels.asking = None,
            None => {}
        }
    }

    /// The person gave up naming the new layout: nothing changes.
    pub(in crate::workspace) fn drop_panel_question(&mut self) {
        self.panels.asking = None;
    }

    /// The person named the new layout: it is saved as the tab is, then takes the change. The old
    /// one stays as it was last saved. Nothing changes if it cannot be saved.
    pub(in crate::workspace) fn save_apart_and_change(
        &mut self,
        name: String,
        ctx: &egui::Context,
    ) {
        let Some(Asking { change, .. }) = self.panels.asking.take() else {
            return;
        };
        let autosave = self.active_view().and_then(|view| view.autosave);
        let mut view = self.build_view(new_id(), name, now_ms(), Some(now_ms()), autosave);
        view.panels = Some(Arrangement::default());
        if self.save_new(view) {
            self.apply_change(change, ctx);
            self.save_active(crate::workspace::layout::SaveMode::Manual);
        }
    }

    /// The person wants the open layout itself to hold panels.
    pub(super) fn convert_and_change(&mut self, ctx: &egui::Context) {
        let Some(Asking { change, .. }) = self.panels.asking.take() else {
            return;
        };
        let Some(id) = self.layout.active_view_id() else {
            return;
        };
        let converted = self
            .store
            .lock()
            .map_err(|error| error.to_string())
            .and_then(|store| store.convert_layout(id).map_err(|error| error.to_string()));
        match converted {
            Ok(()) => {
                self.layout.now_holds_panels();
                self.follow_shared_drawings();
                self.apply_change(change, ctx);
            }
            Err(error) => self
                .layout
                .report(tr!("Couldn’t save the layout: {error}", error = error)),
        }
    }

    /// Puts a content that came from another tab into this one: on top of `place`, or in a place
    /// of its own.
    pub(super) fn take_in(&mut self, parcel: Parcel, ctx: &egui::Context) {
        let (content, link) = self.unpack(parcel, ctx);
        let id = content.id();
        match content {
            Content::Chart(chart) if link.is_as_tab() => self.place_in_grid(chart),
            content => {
                let slot = self.fresh_id();
                let mut made = Slot::new(slot, content);
                made.link = link;
                self.panels.slots.slots.push(made);
                self.place_in_grid(slot);
            }
        }
        if self.chart_index(id).is_some() {
            self.focused = Some(id);
        }
        self.settle_slots();
        self.settle_intervals(ctx);
        self.focus_in_view();
        self.follow_shared_drawings();
        ctx.request_repaint();
    }
}
