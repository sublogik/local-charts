//! The question over the editor when a script's file changed outside the app while it holds unsaved
//! typing. A view only: it reports which button was pressed and `PineStudio` acts on it.

use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Margin, Ui, vec2};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BannerAction {
    /// Take the file's text. Undo brings the typing back.
    Reload,
    /// Keep the editor's text; saving will overwrite the file.
    Keep,
    Save,
    Discard,
}

pub fn show(ui: &mut Ui, name: &str, missing: bool) -> Option<BannerAction> {
    let mut action = None;
    let tint = kit::ORANGE;
    egui::Frame::new()
        .fill(theme::with_alpha(tint, 0.12))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            ui.horizontal_top(|ui| {
                icons::inline(ui, Icon::InfoCircle, 13.0, tint);
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 4.0).max(40.0));
                    ui.add(
                        egui::Label::new(kit::text(
                            if missing {
                                tr!("{name} is missing from the scripts folder", name = name)
                            } else {
                                tr!("{name} changed outside the app", name = name)
                            },
                            kit::size::SUBHEADLINE + 0.5,
                            kit::SEMIBOLD,
                            theme::text_primary(),
                        ))
                        .wrap(),
                    );
                    ui.add(
                        egui::Label::new(kit::text(
                            if missing {
                                tr!("Save to recreate the file with your changes, or discard them.")
                            } else {
                                tr!("You have unsaved changes too. Saving is on hold until you choose.")
                            },
                            kit::size::SUBHEADLINE,
                            kit::REGULAR,
                            theme::text_secondary(),
                        ))
                        .wrap(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                        if missing {
                            if kit::sheet_button(ui, tr!("Save"), true, true).clicked() {
                                action = Some(BannerAction::Save);
                            }
                            if kit::sheet_button(ui, tr!("Discard"), false, true).clicked() {
                                action = Some(BannerAction::Discard);
                            }
                            return;
                        }
                        if kit::sheet_button(ui, tr!("Reload from disk"), true, true)
                            .on_hover_text(tr!(
                                "Shows the file's text. Undo brings your changes back."
                            ))
                            .clicked()
                        {
                            action = Some(BannerAction::Reload);
                        }
                        if kit::sheet_button(ui, tr!("Keep my version"), false, true)
                            .on_hover_text(tr!(
                                "Keeps what you typed. Saving will overwrite the file."
                            ))
                            .clicked()
                        {
                            action = Some(BannerAction::Keep);
                        }
                    });
                });
            });
        });
    action
}
