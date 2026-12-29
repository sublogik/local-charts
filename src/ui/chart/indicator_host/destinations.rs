//! Chart selection lives only as long as the picker or template editor.
//! These commands run on Apply, so unlike a live edit the source is optional.
use super::super::scope::Selection;
use crate::i18n::tr;
use crate::ui::kit;
use eframe::egui::{self, Id, Ui};

pub(crate) struct Destinations {
    chosen: Selection,
    draft: Option<Selection>,
}

impl Destinations {
    pub fn new(chosen: Selection) -> Self {
        Self {
            chosen,
            draft: None,
        }
    }

    pub fn selected(&self) -> Vec<u64> {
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
            ui.horizontal(|ui| self.buttons(ui));
        }
    }

    fn buttons(&mut self, ui: &mut Ui) {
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
