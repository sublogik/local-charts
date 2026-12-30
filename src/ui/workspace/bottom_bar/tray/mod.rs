//! The strip stays put. Only the region above it can cover the charts.
mod cards;
mod controls;
#[cfg(test)]
mod gallery;
pub(super) mod markets;
mod movers;
mod positions;
#[cfg(test)]
mod tests;

use super::{Action, Bar, Kind, Settings, Snapshot, State, choices, labels, popovers, strip};
use crate::i18n::tr;
use crate::model::bottom_bar::{
    Block,
    tray::{Size, Tray},
};
use crate::ui::{
    accessibility,
    icons::{self, Icon},
    kit, shortcut, theme,
};
use egui::{Id, Key, Modifiers, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

pub(super) use cards::quick_title;
pub(crate) use controls::{Interaction, height};
pub(super) use controls::{arrow, height_menu, height_row, height_width, preferences};
pub(crate) use positions::Position;

pub(super) fn draw(
    ui: &mut Ui,
    state: &mut State,
    bar: &Bar,
    data: &Snapshot,
    overflow: &[&Block],
) -> Option<Action> {
    let line = bar.height as f32;
    let strip = ui.max_rect();
    let mut rect = strip;
    rect.min.y = rect.bottom() - height(ui.ctx(), line, data.tray);
    if !data.tray.open || rect.height() <= line {
        state.tray.cards.clear();
        state.tray.engaged = false;
        controls::grip(ui, state, rect, line, data.tray);
        return None;
    }

    let upper = Rect::from_min_max(rect.min, strip.right_top());
    let pressed = ui.input(|i| i.pointer.any_pressed());
    if pressed {
        state.tray.engaged = ui.rect_contains_pointer(strip);
    }
    let mut body = |ui: &mut Ui| {
        if pressed && ui.rect_contains_pointer(upper) {
            state.tray.engaged = true;
        }
        ui.painter().rect_filled(upper, 0., theme::chrome());
        ui.painter().hline(
            upper.x_range(),
            upper.top(),
            Stroke::new(1., theme::separator()),
        );
        let mut child = ui.new_child(UiBuilder::new().id_salt("tray").max_rect(upper));
        child.set_clip_rect(upper.intersect(ui.clip_rect()));
        let result = cards::draw(&mut child, state, bar, data, overflow);
        controls::grip(ui, state, rect, line, data.tray);
        result
    };
    if data.tray.overlay {
        // A separate layer intercepts gestures over the covered part of the grid.
        egui::Area::new(ui.scope_id().with("tray-overlay"))
            .order(egui::Order::Background)
            .fixed_pos(upper.min)
            .default_size(upper.size())
            .movable(false)
            .fade_in(false)
            .constrain(false)
            .show(ui.ctx(), |ui| {
                if ui.is_sizing_pass() {
                    // Never present an empty frame on first open or restoration.
                    ui.ctx().request_discard("measure status bar overlay");
                }
                ui.allocate_rect(upper, Sense::click_and_drag());
                body(ui)
            })
            .inner
    } else {
        body(ui)
    }
}
