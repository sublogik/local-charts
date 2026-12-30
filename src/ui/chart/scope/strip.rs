//! Where an indicator's settings go: this chart, every chart that has it, or some of them. Both
//! settings windows show it above their buttons, on every page, and the button names the count,
//! so nothing reaches another chart unsaid. It can also put the indicator on charts without it,
//! which is a switch of its own and never part of "all charts".

use super::{Choice, Offer, Selection};
use crate::i18n::{tr, tr_c, tr_n};
use crate::ui::accessibility;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use eframe::egui::{Align, Label, Layout, Role, Ui, vec2};

/// One place the settings can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Destination {
    /// A copy a chart has. A chart holds one of each built-in indicator, whose `instance` is 0.
    Change { chart: u64, instance: u64 },
    /// A chart that does not have the indicator, which gets it.
    Add { chart: u64 },
}

impl Destination {
    pub fn chart(self) -> u64 {
        match self {
            Self::Change { chart, .. } | Self::Add { chart } => chart,
        }
    }

    fn adds(self) -> bool {
        matches!(self, Self::Add { .. })
    }
}

/// A destination as it is listed, and whether it can be chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub choice: Choice<Destination>,
    pub offer: Offer,
}

impl Place {
    /// Whether it still is the place it was, whatever its settings read now.
    fn is(&self, other: &Self) -> bool {
        let what = |place: &Self| {
            (
                place.choice.id,
                place.choice.index,
                place.choice.symbol.clone(),
                place.choice.interval.clone(),
                place.offer == Offer::Blocked,
            )
        };
        what(self) == what(other)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    /// The indicator being edited, alone.
    #[default]
    This,
    /// Its counterpart on every chart that has it.
    All,
    /// The ones ticked.
    Some,
}

/// What a tab remembers of the last Apply for the next indicator opened. It is never saved, and
/// adding to charts is not in it: that is asked for each time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    reach: Reach,
    /// What was ticked out of what there was, for the indicator `subject` names.
    some: Option<(String, Vec<Destination>, Vec<Destination>)>,
}

pub struct Strip {
    here: Destination,
    places: Vec<Place>,
    /// What `places` was read from, so that it is only read again when that changed.
    read_from: u64,
    reach: Reach,
    /// Also the charts without it.
    add: bool,
    /// Only what was edited since the window opened goes to the other charts, not every setting.
    pub only_changes: bool,
    /// The ticks behind [`Reach::Some`].
    some: Selection<Destination>,
    /// The chooser while it is open, which Back leaves without a trace.
    choosing: Option<Selection<Destination>>,
    /// The places changed under a choice made from them.
    changed: bool,
    /// Edits already reach the indicator being edited: it stays ticked.
    live: bool,
    /// It has settings that are never copied, which the chooser then says.
    pub keeps_own: bool,
    /// Only the members of one layout addition are offered. An unrelated
    /// copy must not become a target via scope memory or matching inputs.
    pub linked: bool,
    /// Pending until Apply, just like a change to the interval list.
    pub changing_link: bool,
    /// Entering whole-layout mode creates fresh script copies on other charts.
    /// Native indicators use their existing singleton or add it if missing.
    layout_targets: Vec<Destination>,
}

impl Strip {
    /// `here` is what is being edited, one of `places`.
    pub fn new(here: Destination, places: Vec<Place>, read_from: u64) -> Self {
        let mut strip = Self {
            here,
            places,
            read_from,
            reach: Reach::This,
            add: false,
            only_changes: true,
            some: Selection::new(Vec::new(), here),
            choosing: None,
            changed: false,
            live: false,
            keeps_own: false,
            linked: false,
            changing_link: false,
            layout_targets: Vec::new(),
        };
        strip.some = strip.ticks();
        strip
    }

    /// Starts where the last indicator of this tab was applied to. A choice of charts is only
    /// taken up for the same indicator (`subject`) while the same ones are there.
    pub fn recall(&mut self, memory: &Memory, subject: &str) {
        if self.linked {
            return;
        }
        match memory.reach {
            Reach::This => {}
            Reach::All if self.offers_all() => self.reach = Reach::All,
            Reach::All => {}
            Reach::Some => {
                if let Some((of, there, ticked)) = &memory.some
                    && of == subject
                    && *there == self.copies()
                    && ticked.contains(&self.here)
                {
                    self.some = self.ticks();
                    for id in there {
                        self.some.set_selected(*id, ticked.contains(id));
                    }
                    self.reach = Reach::Some;
                }
            }
        }
    }

    pub fn remember(&self, subject: &str) -> Memory {
        let some = (self.reach == Reach::Some).then(|| {
            let mut ticked = self.some.selected();
            ticked.retain(|id| !id.adds());
            (subject.to_owned(), self.copies(), ticked)
        });
        Memory {
            reach: self.reach,
            some,
        }
    }

    fn copies(&self) -> Vec<Destination> {
        self.places
            .iter()
            .map(|place| place.choice.id)
            .filter(|id| !id.adds())
            .collect()
    }

    /// Whether another chart has the indicator and can take the settings.
    fn others(&self) -> bool {
        self.places.iter().any(|place| {
            place.offer != Offer::Blocked && !place.choice.id.adds() && place.choice.id != self.here
        })
    }

    /// Whether "all charts" is more than this one.
    fn offers_all(&self) -> bool {
        charts(&self.offered(Offer::Free)) > 1
    }

    /// Whether edits apply as they are made. Once they start to, they go to this chart alone
    /// until others are asked for: there is no button left to say how many.
    pub fn set_live(&mut self, live: bool) {
        if live == self.live {
            return;
        }
        self.live = live;
        if live {
            self.reach = Reach::This;
            self.add = false;
        }
        self.some = self.ticks();
    }

    /// The indicator being edited, as the chooser lists it.
    pub fn current(&self) -> Option<&Choice<Destination>> {
        let mut choices = self.places.iter().map(|place| &place.choice);
        choices.find(|choice| choice.id == self.here)
    }

    pub fn set_layout(&mut self, linked: bool, targets: Vec<Destination>) {
        if self.linked != linked {
            self.changing_link = false;
            self.reach = Reach::This;
            self.choosing = None;
        }
        self.linked = linked;
        self.layout_targets = targets;
    }

    pub fn layout_switch(&mut self, ui: &mut Ui, script: bool) {
        let mut whole = self.linked != self.changing_link;
        if super::intervals::toggle(ui, tr!("Whole layout"), &mut whole) {
            self.changing_link = whole != self.linked;
        }
        let hint = if self.linked {
            tr!("Turn off to unlink just this chart and keep its settings.")
        } else if script {
            tr!("Add a linked copy to each other compatible chart. Existing copies stay separate.")
        } else {
            tr!("Link settings, style and timeframes across compatible charts in this layout.")
        };
        super::intervals::note(ui, hint);
        ui.add_space(10.);
        kit::divider(ui);
        ui.add_space(10.);
    }

    pub fn timeframes(&self) -> impl Iterator<Item = local_charts_market_core::Timeframe> + '_ {
        self.places
            .iter()
            .filter_map(|place| place.choice.market.as_ref().map(|(_, tf)| *tf))
    }

    pub fn read_from(&self) -> u64 {
        self.read_from
    }

    /// Takes in the places as they are now. What a choice was made from is not what it was once
    /// one of them came, went or shows another market, so the choice falls back to this chart
    /// and says so. "All charts" follows by itself. Returns whether anything did change.
    pub fn refresh(&mut self, mut places: Vec<Place>, read_from: u64) -> bool {
        self.read_from = read_from;
        // The counterparts were found by the settings as they were before the edits. Edits already
        // sent out must not make another copy look like the one meant.
        for place in &mut places {
            if let Some(known) = self.places.iter().find(|known| known.is(place)) {
                place.offer = known.offer;
            }
        }
        let same = places.len() == self.places.len()
            && places.iter().zip(&self.places).all(|(a, b)| a.is(b));
        self.places = places;
        if same {
            return false;
        }
        self.changed = self.choosing.is_some() || self.reach == Reach::Some;
        if self.changed || !self.offers_all() {
            self.reach = Reach::This;
        }
        if self.missing() == 0 {
            self.add = false;
        }
        self.some = self.ticks();
        if self.choosing.is_some() {
            self.choosing = Some(self.some.clone());
        }
        true
    }

    /// The indicator now is on charts it was added to: later edits go to those copies too.
    pub fn adopt(&mut self, added: &[(u64, u64)]) {
        if added.is_empty() {
            return;
        }
        let mut ticked = self.targets();
        let become_copy = |id: &mut Destination| {
            if let Destination::Add { chart } = *id
                && let Some((_, instance)) = added.iter().find(|(to, _)| *to == chart)
            {
                *id = Destination::Change {
                    chart,
                    instance: *instance,
                };
            }
        };
        ticked.iter_mut().for_each(become_copy);
        for place in &mut self.places {
            become_copy(&mut place.choice.id);
        }
        self.add = false;
        self.some = self.ticks();
        if self.reach != Reach::All {
            self.reach = Reach::Some;
            for place in &self.places {
                let id = place.choice.id;
                self.some.set_selected(id, ticked.contains(&id));
            }
        }
    }

    /// The choice of charts as it starts: this one. The charts without the indicator are listed
    /// too, so that none seems to be missing, but the chooser's All leaves them out while there
    /// are others to change: a chart is only added to by name or by the switch.
    fn ticks(&self) -> Selection<Destination> {
        let others = self.others();
        let offers = self.places.iter().map(|place| {
            if place.choice.id.adds() && place.offer == Offer::Free && others {
                Offer::Extra
            } else {
                place.offer
            }
        });
        let choices = self.places.iter().map(|place| place.choice.clone());
        let ticks = Selection::new(choices.collect(), self.here).offering(offers.collect());
        if self.live {
            ticks.keep_current()
        } else {
            ticks
        }
    }

    /// How many charts could get the indicator.
    fn missing(&self) -> usize {
        self.places
            .iter()
            .filter(|place| place.choice.id.adds() && place.offer != Offer::Blocked)
            .count()
    }

    pub fn targets(&self) -> Vec<Destination> {
        if self.changing_link {
            if self.linked {
                return vec![self.here];
            }
            return self.layout_targets.clone();
        }
        if self.linked {
            return self
                .places
                .iter()
                .filter(|p| p.offer == Offer::Free && !p.choice.id.adds())
                .map(|p| p.choice.id)
                .collect();
        }
        if self.reach == Reach::Some {
            return self.some.selected();
        }
        self.places
            .iter()
            .filter(|place| {
                let id = place.choice.id;
                match (id.adds(), self.reach) {
                    (true, Reach::All) => self.add && place.offer != Offer::Blocked,
                    (true, _) => false,
                    (false, Reach::All) => place.offer == Offer::Free || id == self.here,
                    (false, _) => id == self.here,
                }
            })
            .map(|place| place.choice.id)
            .collect()
    }

    /// Whether anything but the indicator being edited is to be changed.
    pub fn reaches_others(&self) -> bool {
        self.targets().iter().any(|id| *id != self.here)
    }

    pub fn is_choosing(&self) -> bool {
        self.choosing.is_some()
    }

    /// Goes back from the chooser, as its Back does. Returns whether it was open.
    pub fn leave_chooser(&mut self) -> bool {
        self.choosing.take().is_some()
    }

    #[cfg(test)]
    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = reach;
        self.some = self.ticks();
    }

    #[cfg(test)]
    pub fn open_chooser_for_test(&mut self) {
        self.choose();
    }

    /// Ticks or unticks one place, as the chooser does.
    #[cfg(test)]
    pub fn tick(&mut self, id: Destination, on: bool) {
        if self.reach != Reach::Some {
            self.set_reach(Reach::Some);
        }
        self.some.set_selected(id, on);
    }

    /// Turns the switch under "all charts" on or off, which is the only place that has it.
    #[cfg(test)]
    pub fn set_add(&mut self, add: bool) {
        self.set_reach(Reach::All);
        self.add = add;
    }

    #[cfg(test)]
    pub fn places(&self) -> &[Place] {
        &self.places
    }

    /// What the button that applies says: with more than this chart, how many.
    pub fn apply_label(&self) -> String {
        let targets = self.targets();
        if targets == [self.here] || targets.is_empty() {
            return tr!("Apply").to_owned();
        }
        let charts = charts(&targets);
        if charts == targets.len() {
            tr_n!(charts, "Apply to {count} chart", "Apply to {count} charts")
        } else {
            let copies = targets.len();
            tr_n!(copies, "Apply to {count} copy", "Apply to {count} copies")
        }
    }

    /// Whether Apply would do anything: `edited` is whether something was changed in the window,
    /// `reusable` whether any of that can go to another chart.
    pub fn can_apply(&self, edited: bool, reusable: bool) -> bool {
        let targets = self.targets();
        if self.changing_link {
            return !targets.is_empty();
        }
        if targets.iter().all(|id| *id == self.here) {
            return !targets.is_empty();
        }
        !self.only_changes
            || reusable
            || targets.iter().any(|id| id.adds())
            || (edited && targets.contains(&self.here))
    }

    /// The strip itself; nothing in a tab where the settings have nowhere else to go. Returns
    /// whether where they go was changed.
    pub fn show(&mut self, ui: &mut Ui, reusable: bool) -> bool {
        if self.linked && self.changing_link {
            note(ui, tr!("This chart"));
            return false;
        }
        if self.linked || self.changing_link {
            let count = charts(&self.targets());
            note(
                ui,
                &tr_n!(
                    count,
                    "Whole layout · {count} linked chart",
                    "Whole layout · {count} linked charts"
                ),
            );
            return false;
        }
        let other_version = self.other_version();
        if !self.others() && self.missing() == 0 && other_version == 0 {
            return false;
        }
        let before = (self.targets(), self.only_changes);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            self.reach_row(ui);
            // While edits apply at once a switch would put copies on every chart there and then:
            // those are chosen by name.
            if self.reach == Reach::All && !self.live {
                self.add_row(ui);
            }
            let reached = charts(&self.targets());
            if self.live && reached > 1 {
                note(
                    ui,
                    &tr_n!(
                        reached,
                        "Changes apply at once to {count} chart.",
                        "Changes apply at once to {count} charts."
                    ),
                );
            }
            let others = self.targets().iter().any(|id| !id.adds() && *id != self.here);
            if others {
                self.what_row(ui);
            }
            if others && self.only_changes && !reusable {
                note(
                    ui,
                    tr!(
                        "No reusable changes yet. Choose All settings to copy the current inputs and style."
                    ),
                );
            }
            let unclear = self.unclear();
            if self.reach == Reach::All && unclear > 0 {
                note(
                    ui,
                    &tr_n!(
                        unclear,
                        "{count} chart has several copies and none clearly matches. Use Choose… to pick one.",
                        "{count} charts have several copies and none clearly matches. Use Choose… to pick them."
                    ),
                );
            }
            if other_version > 0 && (self.reach == Reach::All || !self.others()) {
                note(
                    ui,
                    &tr_n!(
                        other_version,
                        "{count} chart uses a different version of this script and will not change.",
                        "{count} charts use a different version of this script and will not change."
                    ),
                );
            }
            if self.changed {
                note(
                    ui,
                    tr!("The available indicators changed. Check your selection again."),
                );
            }
        });
        (self.targets(), self.only_changes) != before
    }

    /// The copies there are with this offer.
    fn offered(&self, offer: Offer) -> Vec<Destination> {
        self.places
            .iter()
            .filter(|place| place.offer == offer && !place.choice.id.adds())
            .map(|place| place.choice.id)
            .collect()
    }

    /// The charts with a copy offered as `offer` and none offered as one of `better`.
    fn charts_only(&self, offer: Offer, better: &[Offer]) -> usize {
        let better: Vec<_> = better.iter().flat_map(|o| self.offered(*o)).collect();
        let mut left = self.offered(offer);
        left.retain(|id| !better.iter().any(|other| other.chart() == id.chart()));
        charts(&left)
    }

    /// The charts "all charts" leaves out because none of their copies is clearly the one meant.
    fn unclear(&self) -> usize {
        self.charts_only(Offer::Extra, &[Offer::Free])
    }

    /// The charts it leaves out because all they have is another version of the script.
    fn other_version(&self) -> usize {
        self.charts_only(Offer::Blocked, &[Offer::Free, Offer::Extra])
    }

    fn reach_row(&mut self, ui: &mut Ui) {
        let mut labels = vec![(Reach::This, tr!("This chart").to_owned())];
        if self.offers_all() {
            let count = charts(&self.offered(Offer::Free));
            labels.push((
                Reach::All,
                tr_n!(count, "All {count} chart", "All {count} charts"),
            ));
        }
        if self.others() || self.missing() > 0 {
            let open = |place: &&Place| place.offer != Offer::Blocked;
            labels.push((
                Reach::Some,
                if self.reach == Reach::Some {
                    let ticked = self.some.selected();
                    tr!(
                        "{chosen} of {total}…",
                        chosen = ticked.len(),
                        total = self.places.iter().filter(open).count()
                    )
                } else {
                    tr!("Choose…").to_owned()
                },
            ));
        }
        let options: Vec<_> = labels
            .iter()
            .map(|(reach, label)| kit::Segment::new(*reach, label.as_str()))
            .collect();
        let id = ui.make_persistent_id("reach");
        let title = kit::text(
            tr!("Apply to"),
            size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
        );
        let mut picked = None;
        let fits = kit::segments_width(ui, &options) <= ui.available_width();
        if options.len() > 1 && !fits {
            // A long language in a narrow panel: the same choices, one under the other.
            ui.add(Label::new(title).selectable(false));
            for (reach, label) in &labels {
                let chosen = self.reach == *reach;
                let button = kit::push_button(ui, chosen.then_some(Icon::Check), label, true);
                let button =
                    accessibility::selected_as(button, Role::RadioButton, label.as_str(), chosen);
                if button.clicked() {
                    picked = Some(*reach);
                }
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.add(Label::new(title).selectable(false));
                if options.len() == 1 {
                    // Nothing to choose between: the note under it says why.
                    ui.add(
                        Label::new(kit::text(
                            &labels[0].1,
                            size::BODY,
                            kit::MEDIUM,
                            theme::text_primary(),
                        ))
                        .selectable(false),
                    );
                } else {
                    if kit::segments_width(ui, &options) > ui.available_size_before_wrap().x {
                        ui.end_row();
                    }
                    picked = kit::segments(ui, id, &options, self.reach, true);
                }
            });
        }
        match picked {
            Some(Reach::Some) => self.choose(),
            Some(reach) => {
                if reach == Reach::This {
                    self.add = false;
                }
                self.reach = reach;
                self.changed = false;
            }
            None => {}
        }
    }

    /// Opens the chooser on what is chosen now.
    fn choose(&mut self) {
        let targets = self.targets();
        let mut ticks = self.ticks();
        for place in &self.places {
            let id = place.choice.id;
            ticks.set_selected(id, targets.contains(&id));
        }
        self.choosing = Some(ticks);
        self.changed = false;
    }

    fn add_row(&mut self, ui: &mut Ui) {
        let missing = self.missing();
        if missing == 0 {
            return;
        }
        let label = tr_n!(
            missing,
            "Also add to {count} chart without it",
            "Also add to {count} charts without it"
        );
        kit::switch_row(ui, &label, &mut self.add);
    }

    /// What of the settings goes to the others.
    fn what_row(&mut self, ui: &mut Ui) {
        let labels = [
            tr!("Only the settings you changed").to_owned(),
            tr!("All settings").to_owned(),
        ];
        let title = kit::text(
            tr_c!("settings to other charts", "Copy"),
            size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
        );
        ui.horizontal_wrapped(|ui| {
            ui.add(Label::new(title).selectable(false));
            let width = kit::fitted_picker_width(ui, 120., &labels);
            if width > ui.available_size_before_wrap().x {
                ui.end_row();
            }
            let width = width.min(ui.available_width());
            let chosen = usize::from(!self.only_changes);
            if let Some(index) = kit::menu_picker(ui, width, &labels, chosen, true) {
                self.only_changes = index == 0;
            }
        });
    }

    /// The chooser's page, in place of the settings while [`Self::is_choosing`]. The settings
    /// stay as they are in the window.
    pub fn show_chooser(&mut self, ui: &mut Ui) {
        let Some(mut ticks) = self.choosing.take() else {
            return;
        };
        ui.spacing_mut().item_spacing = vec2(8., 8.);
        let back = ui
            .horizontal_wrapped(|ui| {
                let back = kit::push_button(ui, Some(Icon::ChevronLeft), tr!("Back"), true);
                ui.label(kit::text(
                    tr!("Choose charts"),
                    size::BODY,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
                back.clicked()
            })
            .inner;
        if self.keeps_own {
            note(
                ui,
                tr!("Each chart keeps its symbol, points and confirmed inputs."),
            );
        }
        if self.changed {
            note(
                ui,
                tr!("The available indicators changed. Check your selection again."),
            );
        }
        let footer = 44.;
        let room = (ui.available_height() - footer).max(96.);
        ui.scope(|ui| {
            ui.set_max_height(room);
            ticks.show(ui);
        });
        ui.add_space(4.);
        let count = charts(&ticks.selected());
        let label = tr_n!(count, "Select {count} chart", "Select {count} charts");
        let done = ui
            .horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    kit::sheet_button(ui, &label, true, !ticks.is_empty()).clicked()
                        && !ticks.is_empty()
                })
                .inner
            })
            .inner;
        if done {
            self.reach = if ticks.selected() == [self.here] {
                Reach::This
            } else {
                Reach::Some
            };
            // The ticks say what is added from here on.
            self.add = false;
            self.some = ticks;
            self.changed = false;
        } else if !back {
            self.choosing = Some(ticks);
        }
        if done || back {
            ui.ctx().request_repaint();
        }
    }
}

/// How many charts `ids` are on.
pub fn charts(ids: &[Destination]) -> usize {
    ids.iter()
        .map(|id| id.chart())
        .collect::<std::collections::HashSet<_>>()
        .len()
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(
        Label::new(kit::text(
            text,
            size::CALLOUT,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Destination = Destination::Change {
        chart: 1,
        instance: 11,
    };

    fn copy(chart: u64, instance: u64) -> Destination {
        Destination::Change { chart, instance }
    }

    fn place(id: Destination, offer: Offer) -> Place {
        Place {
            choice: Choice {
                market: None,
                id,
                index: id.chart() as usize,
                symbol: format!("S{}", id.chart()),
                interval: "1D".into(),
                detail: String::new(),
            },
            offer,
        }
    }

    /// This one with a second copy beside it, two charts that have it, one of them in an older
    /// version, and two that do not.
    fn places() -> Vec<Place> {
        vec![
            place(HERE, Offer::Free),
            place(copy(1, 12), Offer::Extra),
            place(copy(2, 21), Offer::Free),
            place(copy(3, 31), Offer::Blocked),
            place(Destination::Add { chart: 4 }, Offer::Free),
            place(Destination::Add { chart: 5 }, Offer::Blocked),
        ]
    }

    fn strip() -> Strip {
        Strip::new(HERE, places(), 0)
    }

    #[test]
    fn all_takes_one_copy_a_chart_and_adds_nothing_unasked() {
        let mut strip = strip();
        assert_eq!(strip.targets(), [HERE]);
        strip.set_reach(Reach::All);
        assert_eq!(strip.targets(), [HERE, copy(2, 21)]);
        strip.set_add(true);
        assert_eq!(
            strip.targets(),
            [HERE, copy(2, 21), Destination::Add { chart: 4 }]
        );
        strip.set_reach(Reach::This);
        assert_eq!(strip.targets(), [HERE], "this chart is this chart alone");
        // What cannot be chosen is not chosen by hand either.
        strip.tick(copy(3, 31), true);
        assert!(!strip.targets().contains(&copy(3, 31)));
    }

    /// Every chart is in the chooser, one without the indicator unticked: leaving it out would
    /// not say why. Its All takes the counterparts and adds nothing, unless adding is all there
    /// is to do.
    #[test]
    fn the_chooser_lists_the_charts_without_it_and_adds_only_the_ones_ticked() {
        let mut strip = strip();
        let lacking = Destination::Add { chart: 4 };
        strip.set_reach(Reach::Some);
        assert_eq!(strip.some.choices().len(), places().len());
        strip.some.select_all();
        assert_eq!(strip.targets(), [HERE, copy(2, 21)]);
        strip.tick(lacking, true);
        assert_eq!(strip.targets(), [HERE, copy(2, 21), lacking]);

        let alone = [0, 4, 5].map(|index| places()[index].clone());
        let mut strip = Strip::new(HERE, alone.to_vec(), 0);
        strip.set_reach(Reach::Some);
        strip.some.select_all();
        assert_eq!(strip.targets(), [HERE, lacking]);
    }

    #[test]
    fn all_says_how_many_charts_it_leaves_out_and_why() {
        let strip = strip();
        assert_eq!((strip.unclear(), strip.other_version()), (0, 1));
        let mut places = places();
        // Beside a copy that can be changed another version is no reason to say anything.
        places.push(place(copy(3, 32), Offer::Free));
        places.push(place(copy(6, 61), Offer::Extra));
        places.push(place(copy(6, 62), Offer::Extra));
        let strip = Strip::new(HERE, places, 0);
        assert_eq!((strip.unclear(), strip.other_version()), (1, 0));
    }

    #[test]
    fn all_carries_over_to_the_next_indicator_but_a_choice_and_adding_do_not() {
        let mut first = strip();
        first.set_reach(Reach::All);
        first.set_add(true);
        let mut next = strip();
        next.recall(&first.remember("ema"), "volume");
        assert_eq!(next.targets(), [HERE, copy(2, 21)]);

        let mut first = strip();
        first.tick(copy(1, 12), true);
        let memory = first.remember("ema");
        let mut other = strip();
        other.recall(&memory, "volume");
        assert_eq!(other.targets(), [HERE]);
        let mut same = strip();
        same.recall(&memory, "ema");
        assert_eq!(same.targets(), [HERE, copy(1, 12)]);
        // A chart that has gone since is a different choice.
        let mut fewer = Strip::new(HERE, places()[..2].to_vec(), 0);
        fewer.recall(&memory, "ema");
        assert_eq!(fewer.targets(), [HERE]);
    }

    #[test]
    fn a_choice_falls_back_to_this_chart_when_the_charts_change_and_all_follows() {
        let mut chosen = strip();
        chosen.tick(copy(2, 21), true);
        assert!(!chosen.refresh(places(), 1));
        assert_eq!(chosen.targets(), [HERE, copy(2, 21)]);
        let mut now = places();
        now.push(place(copy(6, 61), Offer::Free));
        assert!(chosen.refresh(now.clone(), 2));
        assert!(chosen.changed);
        assert_eq!(chosen.targets(), [HERE]);

        let mut all = strip();
        all.set_reach(Reach::All);
        all.refresh(now, 2);
        assert_eq!(all.targets(), [HERE, copy(2, 21), copy(6, 61)]);
        assert!(!all.changed);
    }

    /// Live edits make the counterpart's settings differ from what it was found by, so reading
    /// the charts again must not hand the part to another copy.
    #[test]
    fn a_counterpart_once_found_stays_the_one() {
        let mut strip = strip();
        strip.set_reach(Reach::All);
        let mut read_again = places();
        read_again[2].offer = Offer::Extra;
        read_again[1].offer = Offer::Free;
        assert!(!strip.refresh(read_again, 1));
        assert_eq!(strip.targets(), [HERE, copy(2, 21)]);
    }

    #[test]
    fn charts_it_was_added_to_follow_the_edits_that_come_after() {
        let mut strip = strip();
        strip.set_live(true);
        strip.tick(Destination::Add { chart: 4 }, true);
        strip.adopt(&[(4, 41)]);
        assert_eq!(strip.targets(), [HERE, copy(4, 41)]);
        assert_eq!(strip.missing(), 0);
    }

    #[test]
    fn the_button_counts_charts_and_is_off_while_it_would_do_nothing() {
        let mut strip = strip();
        assert_eq!(strip.apply_label(), "Apply");
        assert!(strip.can_apply(false, false));
        strip.set_reach(Reach::All);
        assert_eq!(strip.apply_label(), "Apply to 2 charts");
        assert!(!strip.can_apply(false, false));
        // A symbol was changed: this chart takes it, the others do not.
        assert!(strip.can_apply(true, false));
        assert!(strip.can_apply(true, true));
        strip.only_changes = false;
        assert!(strip.can_apply(false, false));
        strip.tick(copy(1, 12), true);
        strip.tick(copy(2, 21), true);
        assert_eq!(strip.apply_label(), "Apply to 3 copies");
    }
}
