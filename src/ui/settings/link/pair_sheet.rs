//! The sheet that shows the pairing code: a QR code, the same as text to copy, and how long it lasts.

use super::{copy_button, note};
use crate::host::link::{LinkAction, LinkPage};
use crate::i18n::tr;
use crate::model::link::CodeState;
use crate::ui::kit::{self, sheet};
use crate::ui::settings::window::status_message;
use crate::ui::theme;
use eframe::egui::{self, Color32, Id, Rect, Sense, Ui, Vec2, pos2, vec2};
use qrcodegen::{QrCode, QrCodeEcc};
use std::sync::Arc;
use std::time::Instant;
use zeroize::Zeroizing;

const WIDTH: f32 = 340.0;
/// The side of the white plate the code sits on.
const PLATE: f32 = 260.0;
/// The empty border scanners need, in modules.
const QUIET: i32 = 4;

#[derive(Default)]
pub(super) struct SheetState {
    /// The code drawn last, and what it was made from.
    drawn: Option<(Arc<Zeroizing<String>>, QrCode)>,
    copied: Option<Instant>,
    copy_refused: bool,
}

fn copy(ui: &Ui, code: &str) -> bool {
    #[cfg(windows)]
    {
        let _ = ui;
        crate::service::system::clipboard::copy_secret(code)
    }
    #[cfg(not(windows))]
    {
        ui.ctx().copy_text(code.to_owned());
        true
    }
}

/// `4:07`.
fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub(super) fn show(
    ctx: &egui::Context,
    state: &mut SheetState,
    page: &LinkPage,
    actions: &mut Vec<LinkAction>,
) {
    let (close, escaped) = sheet::show_escapable(ctx, Id::unique("phone-link-pair"), WIDTH, |ui| {
        let mut close = false;
        egui::Frame::new()
            .inner_margin(egui::Margin::same(sheet::INSET))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    ui.label(kit::text(
                        tr!("Add a phone"),
                        kit::size::TITLE2,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ));
                    contents(ui, state, page, actions);
                    // The one button that is meant is Allow while a phone waits.
                    let asking = matches!(page.view.code, CodeState::Asking { .. });
                    if !asking {
                        close = kit::sheet_button(ui, tr!("Done"), true, true).clicked();
                    }
                });
            });
        close
    });
    if close || escaped {
        actions.push(LinkAction::EndCode);
    }
}

fn contents(ui: &mut Ui, state: &mut SheetState, page: &LinkPage, actions: &mut Vec<LinkAction>) {
    match (&page.view.code, &page.code) {
        (CodeState::Used(name), _) => {
            status_message(ui, &tr!("{name} is added.", name = name), false);
        }
        (CodeState::Expired | CodeState::None, _) => {
            note(ui, tr!("This code has expired."));
            new_code(ui, actions);
        }
        (CodeState::Denied, _) => {
            note(
                ui,
                tr!("The phone was not added, and its code no longer works."),
            );
            new_code(ui, actions);
        }
        (CodeState::Contested, _) => {
            status_message(
                ui,
                tr!(
                    "Two phones used this code, so neither was added. Somebody else may have seen it."
                ),
                true,
            );
            new_code(ui, actions);
        }
        (CodeState::Asking { name, check, error }, _) => {
            asking(ui, name, check, error.as_deref(), actions);
        }
        (_, None) => note(
            ui,
            tr!("None of the networks you picked is connected right now."),
        ),
        (said, Some(code)) => {
            note(
                ui,
                tr!("Open Local Charts on your phone and scan this code. It works for one phone."),
            );
            qr(ui, state, code);
            if let CodeState::Waiting { seconds_left } = said {
                note(ui, &tr!("Expires in {time}", time = clock(*seconds_left)));
            }
            if copy_button(ui, tr!("Copy code"), &mut state.copied) {
                state.copy_refused = !copy(ui, code);
                state.copied = (!state.copy_refused).then(Instant::now);
            }
            if state.copy_refused {
                status_message(ui, tr!("The code could not be copied. Try again."), true);
            }
        }
    }
}

fn new_code(ui: &mut Ui, actions: &mut Vec<LinkAction>) {
    if kit::push_button(ui, None, tr!("New code"), true).clicked() {
        actions.push(LinkAction::AddPhone);
    }
}

/// Whether the phone that used the code is the user's. A photo of the code would do as well as the code.
fn asking(
    ui: &mut Ui,
    name: &str,
    check: &str,
    error: Option<&str>,
    actions: &mut Vec<LinkAction>,
) {
    let line = |text: &str| kit::text(text, kit::size::BODY, kit::REGULAR, theme::text_primary());
    let who = tr!("{name} wants to read charts here.", name = name);
    ui.add(egui::Label::new(line(&who)).wrap());
    ui.label(kit::text(
        check,
        kit::size::TITLE2 * 1.6,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    note(
        ui,
        tr!("Allow it only if your phone shows the same number."),
    );
    if let Some(error) = error {
        let said = tr!("The phone could not be saved: {error}", error = error);
        status_message(ui, &said, true);
    }
    if kit::sheet_button(ui, tr!("Allow"), true, true).clicked() {
        actions.push(LinkAction::Allow(check.to_owned()));
    }
    if kit::sheet_button(ui, tr!("Do not allow"), false, true).clicked() {
        actions.push(LinkAction::Deny);
    }
}

/// The code in black on white, in both themes: scanners expect it.
fn qr(ui: &mut Ui, state: &mut SheetState, code: &Arc<Zeroizing<String>>) {
    if state.drawn.as_ref().is_none_or(|(held, _)| held != code) {
        state.drawn = QrCode::encode_text(code, QrCodeEcc::Medium)
            .ok()
            .map(|made| (Arc::clone(code), made));
    }
    let (plate, response) = ui.allocate_exact_size(Vec2::splat(PLATE), Sense::hover());
    crate::ui::accessibility::label_as(response, egui::Role::Image, tr!("Pairing code"));
    ui.painter().rect_filled(plate, 10.0, Color32::WHITE);
    let Some((_, made)) = &state.drawn else {
        return;
    };
    let scale = ui.ctx().pixels_per_point();
    // Whole pixels, so every module is as wide as the next.
    let module = (PLATE * scale / (made.size() + QUIET * 2) as f32).floor() / scale;
    let side = module * made.size() as f32;
    let snap = |at: f32| (at * scale).round() / scale;
    let from = pos2(
        snap(plate.center().x - side / 2.0),
        snap(plate.center().y - side / 2.0),
    );
    let mut mesh = egui::Mesh::default();
    for y in 0..made.size() {
        for x in (0..made.size()).filter(|x| made.get_module(*x, y)) {
            let at = from + vec2(x as f32, y as f32) * module;
            mesh.add_colored_rect(Rect::from_min_size(at, Vec2::splat(module)), Color32::BLACK);
        }
    }
    ui.painter().add(mesh);
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn the_time_left_reads_as_a_clock() {
        assert_eq!((clock(247), clock(9)), ("4:07".into(), "0:09".into()));
    }
}
