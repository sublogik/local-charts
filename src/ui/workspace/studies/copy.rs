//! Copy a single study to explicitly reviewed saved templates. Open charts
//! are separate destinations and are never modified by this operation.
use super::{Action, Editor, Selection, Study};
use crate::i18n::tr;
use crate::model::BuiltIn;
use crate::model::study_templates::CopyEffect;
use crate::ui::chart::scope::Choice;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, dialog, size};
use crate::ui::theme;
use eframe::egui::{self, Id};

pub(super) struct Transfer {
    study: Study,
    name: String,
    // No current destination, even when editing an existing template.
    targets: Selection<Option<u64>>,
    review: bool,
}

impl Editor {
    pub(super) fn start_copy(&mut self, study: Study) {
        if self.read_only || self.book.entries.is_empty() {
            return;
        }
        let name = match study {
            Study::Profile => BuiltIn::Vrvp.display_title(),
            Study::Script(i) => {
                let Some(script) = self.draft.scripts.get(i) else {
                    return;
                };
                script.name.as_str()
            }
        };
        let choices = self
            .book
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                let action = match entry.studies.copy_effect(&self.draft, study)? {
                    CopyEffect::Add => tr!("Add"),
                    CopyEffect::Update => tr!("Update"),
                };
                Some(Choice {
                    market: None,
                    id: Some(entry.id),
                    index: i + 1,
                    symbol: entry.name.clone(),
                    interval: action.to_owned(),
                    detail: String::new(),
                })
            })
            .collect();
        self.copying = Some(Transfer {
            study,
            name: name.to_owned(),
            targets: Selection::new(choices, None),
            review: false,
        });
    }

    pub(super) fn copy_dialog(&mut self, ctx: &egui::Context) -> Option<Action> {
        let accepted = self.copying.as_mut()?.show(ctx)?;
        let transfer = self.copying.take()?;
        if !accepted || self.read_only || transfer.targets.is_empty() {
            return None;
        }
        let ids = transfer
            .targets
            .selected()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let mut book = self.book.clone();
        if book.copy_to(&self.draft, transfer.study, &ids) == 0 {
            return None;
        }
        Some(Action::Write {
            book: Box::new(book),
            select: None,
            close: false,
        })
    }
}

impl Transfer {
    fn show(&mut self, ctx: &egui::Context) -> Option<bool> {
        let title = tr!("Copy “{name}”", name = self.name);
        let id = Id::unique("copy-indicator-to-templates");
        if self.targets.choices().is_empty() {
            let mut info = dialog::Dialog::new(
                Icon::Layers,
                theme::text_secondary(),
                &title,
                tr!("All saved templates already have these settings."),
                tr!("Done"),
            );
            info.dismiss = "";
            return dialog::show(ctx, id, &info, |_| {}).map(|_| false);
        }
        if !self.review {
            if !self.targets.dialog(
                ctx,
                id,
                &title,
                tr!(
                    "Choose saved templates to change. Templates with matching settings are hidden."
                ),
                tr!("Review changes"),
                false,
            )? {
                return Some(false);
            }
            self.review = true;
            ctx.request_repaint();
            return None;
        }

        let mut spec = dialog::Dialog::new(
            Icon::Layers,
            theme::text_secondary(),
            &title,
            tr!(
                "Only this indicator will change in the listed templates. Open charts stay unchanged."
            ),
            tr!("Copy"),
        );
        spec.dismiss = tr!("Back");
        spec.cautious = true;
        let answer = dialog::show(ctx, id.with("review"), &spec, |ui| {
            ui.add_space(14.);
            kit::scroll::keep_bars_visible(ui);
            egui::ScrollArea::vertical()
                .max_height(ui.available_height().clamp(32., 240.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 9.;
                    let actions = [tr!("Add"), tr!("Update")];
                    let width = actions
                        .into_iter()
                        .map(|label| {
                            kit::galley(
                                ui,
                                label,
                                size::CALLOUT,
                                kit::MEDIUM,
                                theme::text_secondary(),
                                f32::INFINITY,
                            )
                            .size()
                            .x
                        })
                        .fold(0., f32::max);
                    for row in self
                        .targets
                        .choices()
                        .iter()
                        .filter(|r| self.targets.contains(r.id))
                    {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.;
                            let name_width = (ui.available_width() - width - 10.).max(1.);
                            ui.vertical(|ui| {
                                ui.set_width(name_width);
                                ui.add(
                                    egui::Label::new(kit::text(
                                        &row.symbol,
                                        size::BODY,
                                        kit::MEDIUM,
                                        theme::text_primary(),
                                    ))
                                    .wrap(),
                                );
                            });
                            ui.label(kit::text(
                                &row.interval,
                                size::CALLOUT,
                                kit::MEDIUM,
                                theme::text_secondary(),
                            ));
                        });
                    }
                });
        })?;
        if answer == dialog::Outcome::Accepted {
            return Some(true);
        }
        self.review = false;
        ctx.request_repaint();
        None
    }
}
