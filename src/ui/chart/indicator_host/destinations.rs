//! Chart selection lives only as long as the picker or template editor.
//! These commands run on Apply, so unlike a live edit the source is optional.
use super::super::scope::Selection;
use crate::i18n::tr;
use crate::model::indicators::intervals::Intervals;
use crate::ui::chart::scope::intervals;
use crate::ui::kit::{self, dialog};
use crate::ui::{icons::Icon, theme};
use eframe::egui::{self, Id, Ui};

pub(crate) struct Destinations {
    chosen: Selection,
    grid: Option<u64>,
    draft: Option<Selection>,
    pub whole_layout: bool,
    pub intervals: Intervals,
    interval_draft: Option<(bool, Intervals)>,
}

impl Destinations {
    pub fn new(chosen: Selection) -> Self {
        Self {
            chosen,
            grid: None,
            draft: None,
            whole_layout: false,
            intervals: Intervals::default(),
            interval_draft: None,
        }
    }

    /// A market, timeframe or the set of eligible charts can change while
    /// the picker is open. Preserve explicit ticks by id and let a whole
    /// layout selection see every current chart, including a new one.
    pub fn refresh(&mut self, grid: u64, choices: impl FnOnce() -> Selection) {
        if self.grid.replace(grid).is_none_or(|was| was == grid) {
            return;
        }
        let new = choices();
        let update = |selected: &mut Selection| {
            let mut next = new.clone();
            for row in new.choices() {
                next.set_selected(row.id, selected.contains(row.id));
            }
            *selected = next;
        };
        update(&mut self.chosen);
        if let Some(draft) = &mut self.draft {
            update(draft);
        }
    }

    pub fn selected(&self) -> Vec<u64> {
        if self.whole_layout {
            return self.chosen.choices().iter().map(|row| row.id).collect();
        }
        self.chosen.selected()
    }

    pub fn is_empty(&self) -> bool {
        self.chosen.is_empty()
    }

    pub fn has_choices(&self) -> bool {
        !self.chosen.choices().is_empty()
    }

    pub fn multiple(&self) -> bool {
        self.chosen.choices().len() > 1 || self.chosen.is_empty()
    }

    /// How many charts are chosen, which opens the chooser, and beside it one click for all of them
    /// or back to the current one.
    pub fn button(&mut self, ui: &mut Ui) {
        if self.multiple() && self.has_choices() {
            ui.horizontal(|ui| self.buttons(ui, 0.));
        }
    }

    fn buttons(&mut self, ui: &mut Ui, reserve: f32) {
        let count = tr!(
            "Charts ({selected}/{total})",
            selected = self.chosen.len(),
            total = self.chosen.choices().len()
        );
        if kit::sheet_button(ui, &count, false, true)
            .on_hover_text(tr!("Choose destination charts"))
            .clicked()
        {
            self.draft = Some(self.chosen.clone());
        }
        // All and Current only also live inside Charts. On a narrow footer
        // leave the layout and timeframe control where it can be found.
        if reserve > 0. {
            let shortcut = if self.chosen.all_selected() {
                tr!("Current only")
            } else {
                tr!("All")
            };
            if kit::sheet_button_width(ui, shortcut, false) + ui.spacing().item_spacing.x + reserve
                > ui.available_width()
            {
                return;
            }
        }
        if !self.chosen.all_selected() {
            if kit::sheet_button(ui, tr!("All"), false, true)
                .on_hover_text(tr!("Select all"))
                .clicked()
            {
                self.chosen.select_all();
                ui.ctx().request_repaint();
            }
        } else if self.chosen.has_current()
            && kit::sheet_button(ui, tr!("Current only"), false, true).clicked()
        {
            self.chosen.select_current();
            ui.ctx().request_repaint();
        }
    }

    /// The template chooser shares the chart buttons but never creates a layout link.
    pub fn picker_buttons(&mut self, ui: &mut Ui) {
        let label = if self.whole_layout {
            tr!("Whole layout")
        } else {
            tr!("Layout & timeframes")
        };
        let filtered = self.intervals != Intervals::default();
        let icon = if filtered { Icon::Check } else { Icon::Clock };
        let width = kit::push_button_width(ui, Some(icon), label);
        if !self.whole_layout && self.multiple() {
            self.buttons(ui, width);
        }
        let label = if width <= ui.available_width() {
            label
        } else {
            tr!("Timeframes")
        };
        if kit::push_button_width(ui, Some(icon), label) <= ui.available_width() {
            if kit::push_button(ui, Some(icon), label, true).clicked() {
                self.interval_draft = Some((self.whole_layout, self.intervals.clone()));
            }
        } else if crate::ui::icons::button(
            ui,
            icon,
            26.,
            theme::text_primary(),
            tr!("Layout & timeframes"),
        )
        .clicked()
        {
            self.interval_draft = Some((self.whole_layout, self.intervals.clone()));
        }
    }

    pub fn choosing_intervals(&mut self, ctx: &egui::Context) -> bool {
        let Some((whole, choice)) = &mut self.interval_draft else {
            return false;
        };
        let spec = dialog::Dialog::new(
            Icon::Clock,
            theme::text_secondary(),
            tr!("Layout & timeframes"),
            tr!("Choose where the next indicator appears."),
            tr!("Apply"),
        );
        let result = dialog::show(ctx, Id::unique("picker-timeframes"), &spec, |ui| {
            ui.add_space(10.);
            kit::scroll::keep_bars_visible(ui);
            let page = egui::ScrollArea::vertical()
                .max_height(ui.available_height().max(88.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    intervals::toggle(ui, tr!("Whole layout"), whole);
                    intervals::note(
                        ui,
                        tr!("Link settings, style and timeframes across compatible charts in this layout."),
                    );
                    ui.add_space(12.);
                    kit::divider(ui);
                    ui.add_space(12.);
                    let layout = self
                        .chosen
                        .choices()
                        .iter()
                        .filter_map(|row| row.market.as_ref().map(|(_, tf)| *tf));
                    intervals::show(ui, choice, layout, true);
                });
            kit::scroll::fade_page(ui, &page, theme::floating());
        });
        if let Some(result) = result {
            if result == dialog::Outcome::Accepted {
                self.whole_layout = *whole;
                self.intervals = std::mem::take(choice);
            }
            self.interval_draft = None;
            ctx.request_repaint();
        }
        true
    }

    /// Suspend the host's keyboard shortcuts while this dialog is open.
    pub fn choosing(&mut self, ctx: &egui::Context, id: Id, hint: &str) -> bool {
        let Some(draft) = &mut self.draft else {
            return false;
        };
        if let Some(accept) = draft.dialog(
            ctx,
            id,
            tr!("Choose destination charts"),
            hint,
            tr!("Apply"),
            false,
        ) {
            if let Some(choice) = self.draft.take()
                && accept
            {
                self.chosen = choice;
            }
            ctx.request_repaint();
        }
        true
    }
}
