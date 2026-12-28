//! A chart destination chooser shared by chart settings, indicators and the legend.
//! Indices and labels tell copies apart. Only stable chart or instance keys leave here.

use crate::i18n::tr;
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, dialog, scroll, size};
use crate::ui::theme;
use eframe::egui::{self, Id, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

const ROW_HEIGHT: f32 = 32.0;
const LIST_HEIGHT: f32 = 240.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice<K = u64> {
    pub id: K,
    /// One-based position in the complete layout, including charts not eligible here.
    pub index: usize,
    pub symbol: String,
    pub interval: String,
    /// Additional identifying information, e.g. the indicator name and period.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection<K = u64> {
    choices: Vec<Choice<K>>,
    checked: Vec<bool>,
    current: Option<usize>,
    keep_current: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Current,
    All,
    None,
    Custom,
}

impl<K: Copy + Eq> Selection<K> {
    pub fn new(choices: Vec<Choice<K>>, current: K) -> Self {
        let current = choices.iter().position(|row| row.id == current);
        let mut checked = vec![false; choices.len()];
        if let Some(index) = current {
            checked[index] = true;
        }
        Self {
            choices,
            checked,
            current,
            keep_current: false,
        }
    }

    /// A live setting already changed the source. Only additional targets are optional.
    pub fn keep_current(mut self) -> Self {
        if let Some(index) = self.current {
            self.checked[index] = true;
            self.keep_current = true;
        }
        self
    }

    pub fn choices(&self) -> &[Choice<K>] {
        &self.choices
    }

    pub fn selected(&self) -> Vec<K> {
        self.choices
            .iter()
            .zip(&self.checked)
            .filter_map(|(choice, on)| on.then_some(choice.id))
            .collect()
    }

    pub fn contains(&self, id: K) -> bool {
        self.choices
            .iter()
            .zip(&self.checked)
            .any(|(choice, on)| *on && choice.id == id)
    }

    /// The number selected, as opposed to `choices().len()` available.
    pub fn len(&self) -> usize {
        self.checked.iter().filter(|on| **on).count()
    }

    pub fn is_empty(&self) -> bool {
        !self.checked.contains(&true)
    }

    pub fn set_selected(&mut self, id: K, active: bool) {
        if let Some(index) = self.choices.iter().position(|choice| choice.id == id) {
            self.checked[index] = active || self.locked(index);
        }
    }

    pub fn select_all(&mut self) {
        self.checked.fill(true);
    }

    fn locked(&self, index: usize) -> bool {
        self.keep_current && self.current == Some(index)
    }

    fn pick(&mut self, pick: Pick) {
        match pick {
            Pick::All => self.select_all(),
            Pick::Current | Pick::None => {
                self.checked.fill(false);
                if let Some(index) = self.current
                    && (pick == Pick::Current || self.keep_current)
                {
                    self.checked[index] = true;
                }
            }
            Pick::Custom => {}
        }
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        let n = self.len();
        let total = self.choices.len();
        let selected = if n == 0 {
            Pick::None
        } else if n == 1 && self.current.is_some_and(|i| self.checked[i]) {
            Pick::Current
        } else if n == total {
            Pick::All
        } else {
            Pick::Custom
        };
        let mut options = Vec::with_capacity(3);
        if self.current.is_some() {
            options.push(kit::Segment::new(Pick::Current, tr!("Current only")));
        }
        options.push(kit::Segment::new(Pick::All, tr!("All")).tooltip(tr!("Select all")));
        if !self.keep_current {
            options.push(kit::Segment::new(Pick::None, tr!("None")).tooltip(tr!("Select none")));
        }
        let width = ui.available_width();
        if kit::segments_width(ui, &options) > width && self.current.is_some() && !self.keep_current
        {
            // The current destination remains individually selectable in the list.
            options.remove(0);
        }
        let id = ui.make_persistent_id("quick-selection");
        ui.horizontal(|ui| {
            if let Some(pick) = kit::segments(ui, id, &options, selected, total != 0) {
                self.pick(pick);
                ui.ctx().request_repaint();
            }
            let count = kit::galley(
                ui,
                &format!("{n} / {total}"),
                size::CALLOUT,
                kit::MEDIUM,
                theme::text_secondary(),
                f32::INFINITY,
            );
            if count.size().x + 8. <= ui.available_width() {
                let at = pos2(
                    ui.max_rect().right() - count.size().x,
                    ui.min_rect().center().y - count.size().y / 2.,
                );
                ui.painter().galley(at, count, theme::text_secondary());
            }
        });
    }

    /// Inline version for a settings sheet. A short list takes only its own height.
    pub fn show(&mut self, ui: &mut Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            self.shortcuts(ui);
            ui.add_space(8.);
            scroll::keep_bars_visible(ui);
            let max_height = ui.available_height().clamp(ROW_HEIGHT, LIST_HEIGHT);
            let response = egui::ScrollArea::vertical()
                .id_salt("chart-choices")
                .max_height(max_height)
                .auto_shrink([false, true])
                .show_rows(ui, ROW_HEIGHT, self.choices.len(), |ui, range| {
                    for index in range {
                        if row(
                            ui,
                            &self.choices[index],
                            self.checked[index],
                            self.locked(index),
                        ) {
                            self.checked[index] = !self.checked[index];
                            ui.ctx().request_repaint();
                        }
                    }
                });
            let rect = response.inner_rect;
            let beyond = scroll::Beyond::of(
                response.state.clamped_offset().y,
                response.content_size.y,
                rect.height(),
            );
            scroll::fade_edges(ui.painter(), rect, theme::floating(), beyond);
        });
    }

    /// A modal for a command that hasn't run yet. Nothing is applied on Escape
    /// or on an empty selection, including when the source itself was excluded.
    pub fn dialog(
        &mut self,
        ctx: &egui::Context,
        id: Id,
        title: &str,
        message: &str,
        action: &str,
        destructive: bool,
    ) -> Option<bool> {
        let (icon, tint) = if destructive {
            (Icon::Trash, kit::RED)
        } else {
            (Icon::Layers, theme::text_secondary())
        };
        let mut spec = dialog::Dialog::new(icon, tint, title, message, action);
        spec.destructive = destructive;
        spec.accept_enabled = !self.is_empty();
        let result = dialog::show(ctx, id, &spec, |ui| {
            ui.add_space(14.);
            self.show(ui);
        });
        match result {
            Some(dialog::Outcome::Accepted) if self.is_empty() => None,
            Some(answer) => Some(answer == dialog::Outcome::Accepted),
            None => None,
        }
    }
}

fn row<K>(ui: &mut Ui, choice: &Choice<K>, checked: bool, locked: bool) -> bool {
    let sense = if locked {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), sense);
    let Choice {
        symbol,
        interval,
        index,
        detail,
        ..
    } = choice;
    let label = if detail.is_empty() {
        format!("{index}   {symbol} · {interval}")
    } else {
        format!("{index}   {symbol} · {interval} · {detail}")
    };
    let response = accessibility::selected_as(response, Role::CheckBox, &label, checked);
    let response = if locked {
        response.on_hover_text(tr!("Changes already apply to this chart."))
    } else {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    let hovered = response.hovered() && !locked;
    let painter = ui.painter();
    let bounds = rect.shrink2(vec2(0., 1.));
    if checked || hovered {
        painter.rect_filled(
            bounds,
            5.,
            if checked {
                theme::selected_tint(hovered)
            } else {
                kit::primary(0.05)
            },
        );
    }
    if response.has_focus() {
        kit::focus::paint_ring(painter, bounds.shrink(1.), 5.);
    }
    let middle = rect.center().y;
    let mark = Rect::from_center_size(pos2(rect.left() + 15., middle), Vec2::splat(14.));
    let primary = theme::text_primary();
    let secondary = theme::text_secondary();
    let color = if checked && !locked {
        primary
    } else {
        secondary
    };
    if locked {
        icons::paint(painter, mark, Icon::Pin, secondary);
    } else {
        painter.rect_stroke(mark, 3., Stroke::new(1., color), StrokeKind::Inside);
        if checked {
            icons::paint(painter, mark.shrink(1.), Icon::Check, primary);
        }
    }
    let index = kit::galley(
        ui,
        &index.to_string(),
        size::CALLOUT,
        kit::MEDIUM,
        secondary,
        22.,
    );
    painter.galley(
        pos2(
            rect.left() + 49. - index.size().x,
            middle - index.size().y / 2.,
        ),
        index,
        secondary,
    );
    let left = rect.left() + 60.;
    let end = rect.right() - 9.;
    let interval = kit::galley(
        ui,
        interval,
        size::CALLOUT,
        kit::MEDIUM,
        secondary,
        (end - left).max(0.),
    );
    let right = end - interval.size().x;
    let mut cut = interval.elided;
    painter.galley(
        pos2(right, middle - interval.size().y / 2.),
        interval,
        secondary,
    );
    let available = (right - 10. - left).max(0.);
    let ceiling = if detail.is_empty() {
        available
    } else {
        available * 0.48
    };
    let name = kit::galley(ui, symbol, size::BODY, kit::MEDIUM, primary, ceiling);
    cut |= name.elided;
    let detail_left = left + name.size().x + 10.;
    painter.galley(pos2(left, middle - name.size().y / 2.), name, primary);
    if !detail.is_empty() && detail_left < right - 6. {
        let value = kit::galley(
            ui,
            detail,
            size::CALLOUT,
            kit::REGULAR,
            secondary,
            right - 6. - detail_left,
        );
        cut |= value.elided;
        painter.galley(
            pos2(detail_left, middle - value.size().y / 2.),
            value,
            secondary,
        );
    } else {
        cut |= !detail.is_empty();
    }
    let clicked = response.clicked() && !locked;
    if cut && !locked {
        response.on_hover_text(label);
    }
    clicked
}

#[cfg(test)]
mod tests;
