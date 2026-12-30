//! The same choices in the picker and in both settings windows. The original
//! volume profile groups cover custom lengths too. Exact choices use the
//! chart's canonical timeframe, including odd intervals that are in the layout.
use crate::i18n::tr;
use crate::model::indicators::intervals::Intervals;
use crate::model::{Visibility, VisibilityRow};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, size};
use crate::ui::{accessibility, theme};
use eframe::egui::{self, Role, Ui, vec2};
use local_charts_market_core::Timeframe;
use std::collections::BTreeSet;

pub fn note(ui: &mut Ui, message: &str) {
    ui.add(
        egui::Label::new(kit::text(
            message,
            size::CALLOUT,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// The caption, empty space and switch are one clickable row and one
/// labelled control. Clicking the text is especially useful on a small screen.
pub fn toggle(ui: &mut Ui, title: &str, on: &mut bool) -> bool {
    let width = ui.available_width();
    let color = theme::text_primary();
    let text = kit::paragraph(
        ui,
        title,
        size::BODY,
        kit::REGULAR,
        color,
        (width - 48.).max(1.),
    );
    let (rect, button) = ui.allocate_exact_size(
        vec2(width, (text.size().y + 8.).max(34.)),
        egui::Sense::click(),
    );
    if button.clicked() {
        *on = !*on;
    }
    let button = accessibility::selected_as(button, Role::CheckBox, title, *on);
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - text.size().y / 2.),
        text,
        color,
    );
    let switch = egui::Rect::from_center_size(rect.right_center() - vec2(16., 0.), vec2(32., 18.));
    kit::paint_switch(
        ui.painter(),
        switch,
        ui.ctx().animate_bool(button.id, *on),
        !button.enabled(),
    );
    button.clicked()
}

pub fn groups(ui: &mut Ui, visibility: &mut Visibility) {
    for row in VisibilityRow::ALL {
        let mut on = visibility.shows_row(row);
        let locked = on && visibility.with_row(row, false) == *visibility;
        ui.add_enabled_ui(!locked, |ui| {
            if toggle(ui, row.label(), &mut on) {
                *visibility = visibility.with_row(row, on);
            }
        });
    }
}

pub fn show(
    ui: &mut Ui,
    choice: &mut Intervals,
    layout: impl Iterator<Item = Timeframe>,
    scripts: bool,
) {
    ui.spacing_mut().item_spacing = vec2(6., 6.);
    let mut offered: BTreeSet<_> = Timeframe::PRESETS.into_iter().chain(layout).collect();
    if let Intervals::Only(selected) = &*choice {
        offered.extend(selected);
    }
    let all = matches!(choice, Intervals::Groups(mask) if mask.is_all());
    let grouped = matches!(choice, Intervals::Groups(mask) if !mask.is_all());
    let id = ui.make_persistent_id("show-timeframe-groups");
    let mut expanded = ui.data(|data| data.get_temp(id)).unwrap_or(grouped);
    ui.horizontal_wrapped(|ui| {
        if kit::push_button(ui, all.then_some(Icon::Check), tr!("All timeframes"), true).clicked() {
            *choice = Intervals::default();
            expanded = false;
        }
        if kit::push_button(ui, grouped.then_some(Icon::Check), tr!("Groups"), true).clicked() {
            expanded = !expanded;
        }
    });
    if expanded {
        let mut mask = match choice {
            Intervals::Groups(mask) => *mask,
            Intervals::Only(_) => Visibility::ALL,
        };
        let old = mask;
        groups(ui, &mut mask);
        if mask != old {
            *choice = Intervals::Groups(mask);
        }
    }
    note(
        ui,
        tr!("Show this indicator only on the timeframes you select."),
    );
    ui.horizontal_wrapped(|ui| {
        for tf in offered {
            let label = tf.label();
            let on = matches!(choice, Intervals::Only(chosen) if chosen.contains(&tf));
            let button = kit::value_chip(ui, &label, on);
            if on {
                ui.painter().rect_stroke(
                    button.rect,
                    button.rect.height() / 2.,
                    egui::Stroke::new(1., theme::text_secondary()),
                    egui::StrokeKind::Inside,
                );
            }
            if accessibility::selected_as(button, Role::CheckBox, label, on).clicked() {
                expanded = false;
                if let Intervals::Only(chosen) = choice {
                    if !chosen.insert(tf) {
                        chosen.remove(&tf);
                        if chosen.is_empty() {
                            *choice = Intervals::default();
                        }
                    }
                } else {
                    *choice = Intervals::Only([tf].into());
                }
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(id, expanded));
    if scripts {
        note(ui, tr!("Script alerts stay active on hidden timeframes."));
    }
}
