//! Device sync uses the same category rows before and after pairing.
//! During review the two counts sit beside the switch that controls them.
use super::{
    Category, Counts, Icon, SyncAction, SyncHost, SyncView, egui, kit, selected, theme, tr,
};
use crate::sync::transport::portable::CATEGORIES;
use crate::ui::{accessibility, icons};
use egui::{Align, Layout, Rect, Sense, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

/// A short line with an icon and text that can wrap, including a long folder name.
pub(super) fn detail(ui: &mut Ui, icon: Icon, text: &str) {
    let color = theme::text_secondary();
    let words = kit::paragraph(
        ui,
        text,
        kit::size::SUBHEADLINE + 1.,
        kit::REGULAR,
        color,
        ui.available_width() - 22.,
    );
    let (space, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), words.size().y.max(16.)),
        Sense::hover(),
    );
    icons::paint(
        ui.painter(),
        Rect::from_min_size(space.min, Vec2::splat(15.)),
        icon,
        color,
    );
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(space.with_min_x(space.left() + 22.))
            .layout(Layout::top_down(Align::Min)),
    )
    .add(egui::Label::new(words).wrap());
}

/// A quiet secondary action and the primary action share the same 32 pt target.
/// Longer translations can wrap to a second line without squeezing the main label.
pub(super) fn actions(
    ui: &mut Ui,
    primary: &str,
    secondary: Option<&str>,
    ready: bool,
    busy: bool,
) -> (bool, bool) {
    // A full-height child here would push the next section below the viewport.
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 32.),
        Layout::right_to_left(Align::Center).with_main_wrap(true),
        |ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            let action = kit::neutral_button(ui, primary, true, ready, busy, 0.);
            if action.has_focus() {
                kit::focus::paint_ring(ui.painter(), action.rect, 8.);
            }
            let other = secondary.is_some_and(|label| {
                let text = kit::galley(
                    ui,
                    label,
                    kit::size::BODY,
                    kit::MEDIUM,
                    theme::text_primary(),
                    f32::INFINITY,
                );
                let size = vec2(text.size().x + 24., action.rect.height());
                let (rect, response) = ui
                    .allocate_exact_size(size, if busy { Sense::hover() } else { Sense::click() });
                let response = accessibility::button(response, label, !busy);
                if !busy && response.hovered() {
                    ui.painter().rect_filled(
                        rect,
                        8.,
                        kit::primary(if response.is_pointer_button_down_on() {
                            0.12
                        } else {
                            0.06
                        }),
                    );
                }
                if response.has_focus() {
                    kit::focus::paint_ring(ui.painter(), rect, 8.);
                }
                ui.painter().galley(
                    rect.center() - text.size() / 2.,
                    text,
                    theme::text_primary(),
                );
                response.clicked()
            });
            (action.clicked(), other)
        },
    )
    .inner
}

const SWITCH: f32 = 32.;
const GAP: f32 = 12.;

#[derive(Clone, Copy)]
struct Comparison {
    counts: [Counts; 2],
    column: f32,
}

impl Comparison {
    fn center(self, rect: Rect, index: usize) -> f32 {
        rect.right() - SWITCH - GAP - (1.5 - index as f32) * self.column
    }

    fn name_width(self, width: f32) -> f32 {
        width - SWITCH - GAP - self.column * 2. - GAP
    }

    fn heading(self, ui: &mut Ui) {
        let color = theme::text_secondary();
        let size = kit::size::SUBHEADLINE;
        let title = kit::paragraph(
            ui,
            tr!("What syncs"),
            size,
            kit::MEDIUM,
            color,
            self.name_width(ui.available_width()),
        );
        let labels = [tr!("This device"), tr!("Shared workspace")]
            .map(|s| kit::centered_paragraph(ui, s, size, kit::MEDIUM, color, self.column - 6.));
        let height = labels
            .iter()
            .fold(title.size().y, |h, label| h.max(label.size().y));
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), height + 8.), Sense::hover());
        let put = |x, text: Arc<egui::Galley>| {
            ui.painter()
                .galley(pos2(x, rect.center().y - text.size().y / 2.), text, color);
        };
        put(rect.left(), title);
        for (i, label) in labels.into_iter().enumerate() {
            put(self.center(rect, i), label);
        }
        kit::divider(ui);
    }
}

fn category(kind: Category) -> (Icon, &'static str, fn(Counts) -> usize) {
    match kind {
        Category::Watchlists => (Icon::Watchlist, tr!("Watchlists"), |c| c.watchlists),
        Category::Layouts => (Icon::ChartGrid, tr!("Layouts and drawings"), |c| c.layouts),
        Category::Templates => (Icon::Layers, tr!("Templates"), |c| c.templates),
        _ => unreachable!("only portable categories are shown"),
    }
}

pub(super) fn categories(
    ui: &mut Ui,
    host: &SyncHost,
    view: &SyncView,
    counts: Option<[Counts; 2]>,
) {
    let comparison = counts.map(|counts| Comparison {
        counts,
        column: ((ui.available_width() - SWITCH - GAP) * 0.255).min(116.),
    });
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 3.;
        if let Some(table) = comparison {
            table.heading(ui);
        }
        for (i, kind) in CATEGORIES.into_iter().enumerate() {
            if i > 0 {
                kit::divider(ui);
            }
            let (icon, title, read) = category(kind);
            let on = selected(view, kind);
            let width = ui.available_width();
            let name_width =
                comparison.map_or(width - SWITCH - GAP, |table| table.name_width(width));
            let ink = if on {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            let name = kit::paragraph(
                ui,
                title,
                kit::size::BODY,
                kit::MEDIUM,
                ink,
                name_width - 25.,
            );
            let (_, row) = ui.allocate_space(vec2(width, (name.size().y + 18.).max(40.)));
            let id = ui.make_persistent_id(("device-sync-category", kind));
            let response = ui
                .interact(row, id, Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let response = accessibility::selected_as(response, egui::Role::CheckBox, title, on);
            if response.clicked() {
                host.act(SyncAction::SetCategory(kind, !on));
            }
            let y = row.center().y;
            let painter = ui.painter();
            if response.hovered() {
                painter.rect_filled(row.expand2(vec2(6., 0.)), 6., kit::primary(0.055));
            }
            if response.has_focus() {
                kit::focus::paint_ring(painter, row, 6.);
            }
            let mark = Rect::from_center_size(pos2(row.left() + 8., y), Vec2::splat(16.));
            icons::paint(painter, mark, icon, theme::text_secondary());
            painter.galley(pos2(row.left() + 25., y - name.size().y / 2.), name, ink);
            if let Some(table) = comparison {
                let values = table.counts.map(read);
                if on {
                    ui.ctx().accesskit_node_builder(id, |node| {
                        node.set_description(format!(
                            "{}  {}\n{}  {}",
                            tr!("This device"),
                            values[0],
                            tr!("Shared workspace"),
                            values[1]
                        ));
                    });
                }
                for (index, count) in values.into_iter().enumerate() {
                    let x = table.center(row, index);
                    if on {
                        let value = kit::digits(
                            ui,
                            &count.to_string(),
                            kit::size::BODY,
                            kit::SEMIBOLD,
                            ink,
                            table.column - 4.,
                        );
                        painter.galley(pos2(x, y) - value.size() / 2., value, ink);
                    } else {
                        painter.hline(
                            (x - 4.)..=(x + 4.),
                            y,
                            egui::Stroke::new(1., theme::text_tertiary()),
                        );
                    }
                }
            }
            let slot =
                Rect::from_center_size(pos2(row.right() - SWITCH / 2., y), vec2(SWITCH, 18.));
            kit::paint_switch(
                painter,
                slot,
                ui.ctx().animate_bool(id, on),
                !ui.is_enabled(),
            );
        }
    });
}
