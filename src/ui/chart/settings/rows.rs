//! Compact rows for the chart sheet. Keep the labels on a single leading
//! edge and the controls on a single trailing edge. Descriptions remain
//! available over the label without pushing related controls off the page.

use crate::ui::{icons::Icon, kit, theme};
use eframe::egui::{self, Align, Layout, Ui, vec2};

pub(super) use crate::ui::settings::card::{switch, switch_enabled};
pub(super) const CONTROL_RESERVE: f32 = 170.0;
pub(super) const SPACING: f32 = 2.0;
const HEIGHT: f32 = 32.0;

pub(super) fn section_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.spacing_mut().item_spacing.y = SPACING;
    ui.label(kit::text(title, 15.0, kit::SEMIBOLD, theme::text_primary()));
    if let Some(subtitle) = subtitle {
        ui.label(kit::text(
            subtitle,
            12.0,
            kit::REGULAR,
            theme::text_secondary(),
        ));
    }
    ui.add_space(6.0);
}

pub(super) fn card<R>(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    card_reserving(ui, icon, title, hint, CONTROL_RESERVE, control)
}

pub(super) fn card_reserving<R>(
    ui: &mut Ui,
    _icon: Icon,
    title: &str,
    hint: Option<&str>,
    reserve: f32,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    field(ui, title, hint, reserve, control)
}

pub(super) fn card_below<R>(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    hint: Option<&str>,
    reserve: f32,
    control: impl FnOnce(&mut Ui) -> R,
    below: Option<impl FnOnce(&mut Ui)>,
) -> R {
    let result = card_reserving(ui, icon, title, hint, reserve, control);
    if let Some(below) = below {
        below(ui);
    }
    result
}

pub(super) fn sub_row(ui: &mut Ui, title: &str, hint: Option<&str>, control: impl FnOnce(&mut Ui)) {
    field(ui, title, hint, CONTROL_RESERVE, control);
}

pub(super) fn field<R>(
    ui: &mut Ui,
    title: &str,
    hint: Option<&str>,
    reserve: f32,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width();
    let room = width - reserve - 12.0;
    let words = |ui: &mut Ui| {
        let label = ui.add(
            egui::Label::new(kit::text(
                title,
                kit::size::BODY,
                kit::REGULAR,
                theme::text_primary(),
            ))
            .wrap(),
        );
        if let Some(hint) = hint {
            label.on_hover_text(hint).on_disabled_hover_text(hint);
        }
    };
    let trailing = Layout::right_to_left(Align::Center);
    // Give translated labels room to wrap. In a narrow window a wide
    // segmented control has a line to itself.
    if room < 96.0 {
        words(ui);
        ui.allocate_ui_with_layout(vec2(width, HEIGHT), trailing, control)
            .inner
    } else {
        ui.allocate_ui_with_layout(
            vec2(width, HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_height(HEIGHT);
                ui.spacing_mut().item_spacing.x = 8.;
                ui.allocate_ui_with_layout(
                    vec2(room, HEIGHT),
                    Layout::left_to_right(Align::Center),
                    words,
                );
                ui.with_layout(trailing, control).inner
            },
        )
        .inner
    }
}

/// A small explanation for a choice whose effect or availability changes.
pub(super) fn note(ui: &mut Ui, text: &str) {
    ui.label(kit::text(text, 12., kit::REGULAR, theme::text_secondary()));
    ui.add_space(3.);
}
