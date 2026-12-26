//! A personal transcription is stored only on this drawing. It is never used
//! to call X and never replaces the returned preview.
use crate::i18n::tr;
use crate::model::annotation::link_card::MAX_EXCERPT_CHARS;
use crate::ui::{kit, theme};
use eframe::egui::{self, Id};

#[derive(PartialEq, Eq)]
pub enum Decision {
    Wait,
    Cancel,
    Save,
    Remove,
}

pub fn show(
    ctx: &egui::Context,
    id: u64,
    text: &mut String,
    previous: bool,
    focus: bool,
) -> Decision {
    let width = (ctx.content_rect().width() - 24.0).clamp(260.0, 555.0);
    let height = (ctx.content_rect().height() - 254.0).clamp(90.0, 350.0);
    let (result, escaped) = kit::sheet::show_escapable(
        ctx,
        Id::unique(("local-post", id)),
        width,
        |ui| {
            let mut decision = Decision::Wait;
            egui::Frame::new().inner_margin(18).show(ui,|ui| {
            ui.set_width(width-36.0);
            ui.spacing_mut().item_spacing.y=10.0;
            ui.label(kit::text(tr!("Local copy"),19.0,kit::SEMIBOLD,theme::text_primary()));
            ui.add(egui::Label::new(kit::text(
                tr!("X may return only a preview. Paste the complete text here to save it with the chart. It stays on this device."),
                13.5,kit::REGULAR,theme::text_secondary()
            )).wrap());
            let field = ui.scope_id().with("body");
            kit::field_frame(ui.memory(|m|m.has_focus(field))).show(ui,|ui| {
                egui::ScrollArea::vertical().max_height(height).auto_shrink([false,false]).show(ui,|ui|{
                    let edit=ui.add(kit::TextEdit::multiline(text).id(field).desired_width(f32::INFINITY)
                        .desired_rows(6).frame(egui::Frame::NONE).char_limit(MAX_EXCERPT_CHARS+1));
                    if focus { edit.request_focus(); }
                });
            });
            let count = text.chars().count();
            let exceeded = count>MAX_EXCERPT_CHARS;
            if exceeded {
                ui.label(kit::text(tr!("This copy exceeds 25,000 characters. Shorten it before saving."),13.0,kit::MEDIUM,kit::ORANGE));
            }
            ui.horizontal_wrapped(|ui|{
                if kit::sheet_button(ui,tr!("Save"),true,!exceeded && !text.trim().is_empty()).clicked(){decision=Decision::Save}
                if kit::sheet_button(ui,tr!("Cancel"),false,true).clicked(){decision=Decision::Cancel}
                if previous && kit::sheet_button(ui,tr!("Remove"),false,true).clicked(){decision=Decision::Remove}
                ui.label(kit::text(format!("{count} / {MAX_EXCERPT_CHARS}"),12.0,kit::REGULAR,theme::text_secondary()));
            });
        });
            decision
        },
    );
    if escaped { Decision::Cancel } else { result }
}
