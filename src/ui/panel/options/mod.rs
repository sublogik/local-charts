//! The same view goes inside a slot, a tab or a detached window. The host
//! supplies a unique egui scope per panel. No receiver, timer or socket lives here.

mod builder;
mod controls;
mod table;
#[cfg(test)]
mod tests;
mod words;

use crate::i18n::{tr, tr_c};
use crate::model::panel::options::{math::Strategy, *};
use crate::ui::{
    icons::Icon,
    kit::{self, size, time_text::clock_time_seconds as clock},
    theme,
};
use eframe::egui::{self, Align, Color32, Key, Rect, Response, Sense, Ui, pos2, vec2};
use std::ops::Range;
use std::sync::Arc;
use words::{number, price};

#[derive(Default)]
pub struct OptionChain {
    selection: Selection,
    filters: controls::Filter,
    demand: Demand,
    range: Range<usize>,
    sides: Sides,
    kept: Option<Snapshot>,
    table: table::Table,
    builder: builder::Builder,
    generation: Option<u64>,
}

impl OptionChain {
    pub fn title() -> &'static str {
        tr!("Option chain")
    }

    pub fn wants(&self) -> &Demand {
        &self.demand
    }

    /// The host hands back the snapshot used for the last paint and immediately
    /// releases this view's demand. No live cache or egui state survives.
    pub fn sleep(self, s: &Snapshot) -> Kept {
        Kept::capture(
            &self.selection,
            self.kept.as_ref().unwrap_or(s),
            self.range,
            self.sides,
        )
    }

    pub fn wake(kept: Kept) -> Self {
        Self {
            selection: kept.selection,
            generation: Some(kept.frame.generation),
            kept: Some(kept.frame),
            ..Self::default()
        }
    }

    pub fn show(&mut self, ui: &mut Ui, s: &Snapshot) -> Vec<Action> {
        let mut actions = Vec::new();
        let (area, _) = ui.allocate_exact_size(ui.available_size_before_wrap(), Sense::hover());
        // A host can expose just one corner of a larger slot. Measure the
        // table and ask for lines only inside the space we can actually use.
        let area = area.intersect(ui.clip_rect());
        if area.width() < 1. || area.height() < 1. || !ui.is_rect_visible(area) {
            self.demand = Demand::default();
            self.table = table::Table::default();
            self.builder = builder::Builder::default();
            return actions;
        }
        let area =
            Rect::from_center_size(area.center(), vec2(area.width().min(1480.), area.height()));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("option-chain", s.underlying.id, s.generation))
                .max_rect(area),
        );
        ui.set_clip_rect(ui.clip_rect().intersect(area));
        let changed = self.generation.is_some_and(|g| g != s.generation)
            || self
                .selection
                .expiry
                .as_ref()
                .is_some_and(|e| e.series.underlying != s.underlying);
        if changed {
            self.selection.basket = Basket::default();
            self.selection.edited_legs();
            self.selection.paused = false;
            self.table = table::Table::default();
            self.builder = builder::Builder::default();
            self.kept = None;
        }
        self.generation = Some(s.generation);
        let mut saved = self.kept.take().filter(|f| f.underlying == s.underlying);
        let was_paused = self.selection.paused;
        // If the gateway is still loading, retain the time on the old picture.
        // An account or listing change must never inherit this picture.
        let waiting = matches!(s.state, State::Loading)
            && self.selection.expiry.as_ref().is_some_and(|e| {
                e.day >= s.today
                    && s.chain(e).is_none()
                    && (s.catalog_ms.is_none() || s.has_expiry(e))
            });
        let keep = was_paused || waiting || matches!(s.state, State::Lost(_) | State::Asleep);
        if !keep {
            saved = None;
        }
        if let Some(f) = &mut saved {
            f.masked = s.masked;
            f.state = if matches!(s.state, State::Lost(_)) {
                s.state.clone()
            } else {
                State::Asleep
            };
        }
        let display = saved.as_ref().unwrap_or(s);
        self.selection.sync(display);
        self.sides = effective_sides(self.selection.sides, area.width());
        let mut body = area;
        let lines = self.controls(&mut ui, display, &mut body, &mut actions);
        self.sides = effective_sides(self.selection.sides, area.width());
        let drawer_visible = self.selection.builder && body.height() > 90.;
        if drawer_visible {
            let h = if body.height() >= 235. {
                130.
            } else {
                (body.height() - 50.).min(110.)
            };
            let drawer = body.split_top_bottom_at_y(body.bottom() - h);
            body = drawer.0;
            self.builder.draw(
                &mut ui,
                drawer.1,
                &mut self.selection,
                display,
                &mut actions,
            );
        } else {
            self.builder = builder::Builder::default();
            if !self.selection.builder {
                self.selection.calendar = None;
            } else {
                // A host can shrink below one slot during a drag. Keep the
                // chain visible without accepting edits to an invisible drawer.
                ui.disable();
            }
        }
        // The retained slice starts at zero. Keep the absolute scroll position
        // for the live chain and never use a slice offset on the full table.
        let first = self.selection.first;
        if saved.is_some() && first.is_some() {
            self.selection.first = Some(0);
        }
        self.range = self.table.draw(
            &mut ui,
            body,
            &mut self.selection,
            self.sides,
            display,
            &mut actions,
        );
        if saved.is_some() {
            self.selection.first = first;
        }
        if self.selection.paused && !was_paused && saved.is_none() {
            saved =
                Some(Kept::capture(&self.selection, display, self.range.clone(), self.sides).frame);
            self.range = 0..self.range.len();
        }
        // A resume click can occur on a sleeping frame after the current
        // listing is already available. Restore the absolute row offset.
        if saved.is_some()
            && !self.selection.paused
            && !waiting
            && !matches!(s.state, State::Lost(_) | State::Asleep)
        {
            saved = None;
            self.selection.sync(s);
            self.range = self.selection.visible(s, self.range.len());
        }
        self.selection.demand(
            s,
            saved.as_ref().unwrap_or(s),
            self.range.clone(),
            self.sides,
            drawer_visible,
            &mut self.demand,
        );
        self.line_status(&mut ui, lines, saved.as_ref().unwrap_or(s));
        self.kept = saved;
        actions
    }
}

fn effective_sides(sides: Sides, width: f32) -> Sides {
    if sides == Sides::Both && width < 420. {
        Sides::Calls
    } else {
        sides
    }
}

fn strip(ui: &mut Ui, rect: Rect, salt: &str) -> Ui {
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    bar.set_clip_rect(ui.clip_rect().intersect(rect));
    bar.spacing_mut().item_spacing.x = 5.;
    bar
}

fn take(area: &mut Rect, height: f32) -> Rect {
    let rect = Rect::from_min_size(
        area.min,
        vec2(area.width(), area.height().min(height).max(0.)),
    );
    area.min.y = rect.bottom();
    rect
}

fn label(ui: &Ui, rect: Rect, value: &str, align: Align, size: f32, color: Color32) {
    if rect.width() <= 0. {
        return;
    }
    let mut text = kit::galley(ui, value, size, kit::REGULAR, color, rect.width());
    if text.elided {
        // Give short translated captions some room before abbreviating them.
        let natural = kit::galley(ui, value, size, kit::REGULAR, color, f32::INFINITY);
        if natural.size().x < rect.width() * 1.25 {
            text = kit::galley_fitted(ui, value, size, kit::REGULAR, color, rect.width());
        }
    }
    let x = rect.left() + (rect.width() - text.size().x) * align.to_factor();
    ui.painter()
        .galley(pos2(x, rect.center().y - text.size().y * 0.5), text, color);
}

fn icon(ui: &mut Ui, icon: Icon, hint: &str, enabled: bool) -> Response {
    let (id, rect) = ui.allocate_space(vec2(22., 24.));
    kit::hover_button(
        ui,
        rect,
        kit::child_button_id(id, "option-control"),
        icon,
        hint,
        true,
        enabled,
    )
}
