//! Watchlist-standard controls for direct device sync: full-row switches, responsive comparison
//! rows, flat hairline callouts, and clear primary/secondary action bars.

use super::{
    Category, Counts, Icon, SyncAction, SyncHost, SyncView, egui, kit, selected, theme, tr,
};
use crate::model::link::PhoneView;
use crate::sync::hub::CATEGORIES;
use crate::ui::{accessibility, icons};
use egui::{Align, Layout, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

const SWITCH: f32 = 32.;
const SWITCH_HEIGHT: f32 = 18.;
const GAP: f32 = 12.;
const ACTION_HEIGHT: f32 = 32.;
const ACTION_RADIUS: f32 = 8.;
const ROW_RADIUS: f32 = 6.;
const ICON_SIZE: f32 = 16.;
const ICON_INSET: f32 = 26.;
const ACTION_GAP: f32 = 8.;

/// A flat card tailored for interactive row lists (phones, categories), with balanced vertical
/// rhythm and hairline dividers between rows.
pub(super) fn list_card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    kit::card_frame(false)
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            content(ui);
        });
}

/// A calm flat callout with semantic tone, bare icon, and wrapped text.
pub(super) fn callout(ui: &mut Ui, icon: Icon, tone: kit::Tone, lead: &str, body: Option<&str>) {
    let (fill, edge, icon_color) = match tone {
        kit::Tone::Neutral => (
            kit::primary(0.035),
            kit::hairline(),
            theme::text_secondary(),
        ),
        tone => (tone.fill(), tone.edge(), tone.dot()),
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1., edge))
        .corner_radius(8.)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let room = (ui.available_width() - 22.).max(40.);
            let title = kit::paragraph(
                ui,
                lead,
                kit::size::SUBHEADLINE + 1.,
                if body.is_some() {
                    kit::SEMIBOLD
                } else {
                    kit::REGULAR
                },
                if tone == kit::Tone::Neutral {
                    theme::text_secondary()
                } else {
                    theme::text_primary()
                },
                room,
            );
            let detail = body.map(|text| {
                kit::paragraph(
                    ui,
                    text,
                    kit::size::CAPTION + 0.5,
                    kit::REGULAR,
                    theme::text_secondary(),
                    room,
                )
            });
            let total_h = title.size().y + detail.as_ref().map_or(0., |d| 3. + d.size().y);
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), total_h.max(16.)), Sense::hover());
            let first_line_center = rect.top() + (title.size().y.min(16.) / 2.).max(7.5);
            icons::paint(
                ui.painter(),
                Rect::from_center_size(pos2(rect.left() + 7.5, first_line_center), Vec2::splat(14.)),
                icon,
                icon_color,
            );
            let text_left = rect.left() + 22.;
            ui.painter()
                .galley(pos2(text_left, rect.top()), title.clone(), theme::text_primary());
            if let Some(detail) = detail {
                ui.painter().galley(
                    pos2(text_left, rect.top() + title.size().y + 3.),
                    detail,
                    theme::text_secondary(),
                );
            }
        });
}

/// A short quiet line with a bare icon and wrapping text, for card footers and assurances.
pub(super) fn detail(ui: &mut Ui, icon: Icon, tint: egui::Color32, text: &str) {
    detail_colored(ui, icon, tint, theme::text_secondary(), text);
}

/// [`detail`] with an explicit text colour (e.g. primary lead instructions on setup cards).
pub(super) fn detail_colored(
    ui: &mut Ui,
    icon: Icon,
    icon_tint: egui::Color32,
    text_color: egui::Color32,
    text: &str,
) {
    let room = (ui.available_width() - 22.).max(40.);
    let words = kit::paragraph(
        ui,
        text,
        kit::size::SUBHEADLINE + 1.,
        kit::REGULAR,
        text_color,
        room,
    );
    let (space, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), words.size().y.max(16.)),
        Sense::hover(),
    );
    let icon_y = space.top() + (words.size().y.min(16.) / 2.).max(7.5);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(space.left() + 7.5, icon_y), Vec2::splat(14.)),
        icon,
        icon_tint,
    );
    ui.painter()
        .galley(pos2(space.left() + 22., space.top()), words, text_color);
}

/// Right-aligned single secondary action (e.g. Dismiss on a conflict card, avoiding competing
/// solid primary buttons on the same screen).
pub(super) fn quiet_action(ui: &mut Ui, label: &str, busy: bool) -> bool {
    let avail = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(avail, ACTION_HEIGHT),
        Layout::right_to_left(Align::Center),
        |ui| secondary_button(ui, None, label, !busy).clicked(),
    )
    .inner
}

/// A full-row interactive switch for a paired phone, matching the category rows below.
pub(super) fn phone_row(ui: &mut Ui, phone: &PhoneView, on: bool, enabled: bool) -> bool {
    let width = ui.available_width();
    let text_width = (width - ICON_INSET - SWITCH - GAP).max(40.);
    let title_color = if on {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let name = kit::paragraph(
        ui,
        &phone.name,
        kit::size::BODY,
        kit::MEDIUM,
        title_color,
        text_width,
    );
    let state_label = if phone.connected {
        tr!("Connected")
    } else {
        tr!("Offline")
    };
    let dot_space = 12.;
    let state = kit::paragraph(
        ui,
        state_label,
        kit::size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
        (text_width - dot_space).max(24.),
    );
    let content_h = name.size().y + 2. + state.size().y;
    let (_, row) = ui.allocate_space(vec2(width, (content_h + 18.).max(48.)));
    let id = ui.make_persistent_id(("device-sync-phone", &phone.id));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let mut response = ui.interact(row, id, sense);
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let response = accessibility::selected_as(response, egui::Role::CheckBox, &phone.name, on);
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_description(state_label);
        if !enabled {
            node.set_disabled();
        }
    });
    let y = row.center().y;
    let painter = ui.painter();
    if enabled && response.hovered() {
        painter.rect_filled(row.expand2(vec2(4., -2.)), ROW_RADIUS, kit::primary(0.055));
    }
    if response.has_focus() {
        kit::focus::paint_ring(painter, row.shrink2(vec2(0., 2.)), ROW_RADIUS);
    }
    let icon_color = if !enabled && !on {
        theme::text_tertiary()
    } else if on {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let mark = Rect::from_center_size(pos2(row.left() + 8., y), Vec2::splat(ICON_SIZE));
    icons::paint(painter, mark, Icon::Phone, icon_color);
    let top = y - content_h / 2.;
    let left = row.left() + ICON_INSET;
    painter.galley(pos2(left, top), name.clone(), title_color);
    let state_top = top + name.size().y + 2.;
    let dot_color = if phone.connected {
        kit::Tone::Good.dot()
    } else {
        kit::Tone::Neutral.dot()
    };
    painter.circle_filled(
        pos2(left + 3., state_top + state.size().y.min(13.) / 2.),
        3.,
        dot_color,
    );
    painter.galley(pos2(left + dot_space, state_top), state, theme::text_secondary());
    let slot = Rect::from_center_size(
        pos2(row.right() - SWITCH / 2., y),
        vec2(SWITCH, SWITCH_HEIGHT),
    );
    kit::paint_switch(painter, slot, ui.ctx().animate_bool(id, on), !enabled);
    enabled && response.clicked()
}

fn secondary_width(ui: &Ui, icon: Option<Icon>, label: &str) -> f32 {
    let text = kit::galley(
        ui,
        label,
        kit::size::BODY,
        kit::MEDIUM,
        theme::text_primary(),
        f32::INFINITY,
    );
    let icon_room = if icon.is_some() { 18. } else { 0. };
    (text.size().x + icon_room + 28.).max(72.)
}

/// A flat bordered 32 pt secondary button: easy to spot, clearly subordinate to the monochrome
/// primary action, never blue.
pub(super) fn secondary_button(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let ink = if enabled {
        theme::text_primary()
    } else {
        theme::text_tertiary()
    };
    let text = kit::galley(ui, label, kit::size::BODY, kit::MEDIUM, ink, f32::INFINITY);
    let icon_room = if icon.is_some() { 18. } else { 0. };
    let width = (text.size().x + icon_room + 28.).max(72.);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, ACTION_HEIGHT), sense);
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let response = accessibility::button(response, label, enabled);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let fill = if !enabled {
        kit::primary(0.03)
    } else if pressed {
        kit::primary(0.14)
    } else if hovered {
        kit::primary(0.09)
    } else {
        theme::card_fill(false)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, ACTION_RADIUS, fill);
    painter.rect_stroke(
        rect,
        ACTION_RADIUS,
        Stroke::new(1., theme::card_border(hovered)),
        StrokeKind::Inside,
    );
    if response.has_focus() {
        kit::focus::paint_ring(painter, rect, ACTION_RADIUS);
    }
    let content_w = text.size().x + icon_room;
    let mut x = rect.center().x - content_w / 2.;
    if let Some(icon) = icon {
        icons::paint(
            painter,
            Rect::from_center_size(pos2(x + 6.5, rect.center().y), Vec2::splat(13.)),
            icon,
            if enabled {
                theme::text_secondary()
            } else {
                theme::text_tertiary()
            },
        );
        x += icon_room;
    }
    painter.galley(pos2(x, rect.center().y - text.size().y / 2.), text, ink);
    response
}

fn destructive_width(ui: &Ui, label: &str) -> f32 {
    let text = kit::galley(
        ui,
        label,
        kit::size::BODY,
        kit::MEDIUM,
        kit::RED,
        f32::INFINITY,
    );
    (text.size().x + 28.).max(72.)
}

/// A 32 pt flat red-tinted destructive button matching the height and radius of [`actions`].
fn destructive_button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let ink = if enabled {
        kit::RED
    } else {
        theme::with_alpha(kit::RED, 0.45)
    };
    let text = kit::galley(ui, label, kit::size::BODY, kit::MEDIUM, ink, f32::INFINITY);
    let width = (text.size().x + 28.).max(72.);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, ACTION_HEIGHT), sense);
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let response = accessibility::button(response, label, enabled);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let fill = theme::with_alpha(
        kit::RED,
        if !enabled {
            0.04
        } else if pressed {
            0.20
        } else if hovered {
            0.14
        } else {
            0.09
        },
    );
    let painter = ui.painter();
    painter.rect_filled(rect, ACTION_RADIUS, fill);
    painter.rect_stroke(
        rect,
        ACTION_RADIUS,
        Stroke::new(
            1.,
            theme::with_alpha(kit::RED, if hovered { 0.36 } else { 0.24 }),
        ),
        StrokeKind::Inside,
    );
    if response.has_focus() {
        kit::focus::paint_ring(painter, rect, ACTION_RADIUS);
    }
    painter.galley(rect.center() - text.size() / 2., text, ink);
    response
}

/// Single high-contrast monochrome primary button for inline rows.
pub(super) fn primary_action(ui: &mut Ui, label: &str, ready: bool, busy: bool) -> bool {
    primary_button(ui, label, ready, busy).clicked()
}

fn primary_button(ui: &mut Ui, label: &str, ready: bool, busy: bool) -> egui::Response {
    let mut action = kit::neutral_button(ui, label, true, ready, busy, 0.);
    if ready && !busy {
        action = action.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if action.has_focus() {
        kit::focus::paint_ring(ui.painter(), action.rect, ACTION_RADIUS);
    }
    action
}

fn primary_width(ui: &Ui, label: &str, busy: bool) -> f32 {
    kit::neutral_button_width(ui, label, 0.) + if busy { 22. } else { 0. }
}

/// A flat bordered secondary action and the high-contrast monochrome primary action share one
/// 32 pt row, stacking cleanly on two measured rows when narrow or in long translations.
pub(super) fn actions(
    ui: &mut Ui,
    primary: &str,
    secondary: Option<&str>,
    ready: bool,
    busy: bool,
) -> (bool, bool) {
    let avail = ui.available_width();
    let p_w = primary_width(ui, primary, busy);
    let s_w = secondary.map_or(0., |label| secondary_width(ui, None, label));
    let fits_one_row = secondary.is_none() || p_w + s_w + ACTION_GAP <= avail;
    if fits_one_row {
        ui.allocate_ui_with_layout(
            vec2(avail, ACTION_HEIGHT),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = ACTION_GAP;
                let primary_clicked = primary_button(ui, primary, ready, busy).clicked();
                let secondary_clicked = secondary
                    .is_some_and(|label| secondary_button(ui, None, label, !busy).clicked());
                (primary_clicked, secondary_clicked)
            },
        )
        .inner
    } else {
        let mut primary_clicked = false;
        let mut secondary_clicked = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = ACTION_GAP;
            ui.allocate_ui_with_layout(
                vec2(avail, ACTION_HEIGHT),
                Layout::right_to_left(Align::Center),
                |ui| {
                    primary_clicked = primary_button(ui, primary, ready, busy).clicked();
                },
            );
            if let Some(label) = secondary {
                ui.allocate_ui_with_layout(
                    vec2(avail, ACTION_HEIGHT),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        secondary_clicked = secondary_button(ui, None, label, !busy).clicked();
                    },
                );
            }
        });
        (primary_clicked, secondary_clicked)
    }
}

/// Safe primary action paired with a same-height destructive action (for held removals).
pub(super) fn destructive_actions(
    ui: &mut Ui,
    safe: &str,
    destructive: &str,
    busy: bool,
) -> (bool, bool) {
    let avail = ui.available_width();
    let safe_w = primary_width(ui, safe, busy);
    let dest_w = destructive_width(ui, destructive);
    if safe_w + dest_w + ACTION_GAP <= avail {
        ui.allocate_ui_with_layout(
            vec2(avail, ACTION_HEIGHT),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = ACTION_GAP;
                let safe_clicked = primary_button(ui, safe, true, busy).clicked();
                let dest_clicked = destructive_button(ui, destructive, !busy).clicked();
                (safe_clicked, dest_clicked)
            },
        )
        .inner
    } else {
        let mut safe_clicked = false;
        let mut dest_clicked = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = ACTION_GAP;
            ui.allocate_ui_with_layout(
                vec2(avail, ACTION_HEIGHT),
                Layout::right_to_left(Align::Center),
                |ui| {
                    safe_clicked = primary_button(ui, safe, true, busy).clicked();
                },
            );
            ui.allocate_ui_with_layout(
                vec2(avail, ACTION_HEIGHT),
                Layout::right_to_left(Align::Center),
                |ui| {
                    dest_clicked = destructive_button(ui, destructive, !busy).clicked();
                },
            );
        });
        (safe_clicked, dest_clicked)
    }
}

#[derive(Clone, Copy)]
struct Comparison {
    column: f32,
}

impl Comparison {
    /// Use the 3-column table when both headers and the category names fit cleanly; fall back to
    /// stacked rows on ultra-narrow widths or very long translations.
    fn tabular(ui: &Ui, width: f32) -> Option<Self> {
        let column = ((width - SWITCH - GAP) * 0.255).clamp(74., 116.);
        let name_width = width - SWITCH - GAP - column * 2. - GAP;
        if name_width < 116. {
            return None;
        }
        let max_header_rows = [tr!("This device"), tr!("Shared workspace")]
            .into_iter()
            .map(|label| {
                kit::centered_paragraph(
                    ui,
                    label,
                    kit::size::SUBHEADLINE,
                    kit::MEDIUM,
                    theme::text_secondary(),
                    column - 6.,
                )
                .rows
                .len()
            })
            .max()
            .unwrap_or(1);
        (max_header_rows <= 2).then_some(Self { column })
    }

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
            theme::text_tertiary(),
            self.name_width(ui.available_width()),
        );
        let labels = [tr!("This device"), tr!("Shared workspace")]
            .map(|s| kit::centered_paragraph(ui, s, size, kit::MEDIUM, color, self.column - 6.));
        let height = labels
            .iter()
            .fold(title.size().y, |h, label| h.max(label.size().y));
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), height + 12.), Sense::hover());
        let put = |x, text: Arc<egui::Galley>, ink| {
            ui.painter()
                .galley(pos2(x, rect.center().y - text.size().y / 2.), text, ink);
        };
        put(rect.left(), title, theme::text_tertiary());
        for (i, label) in labels.into_iter().enumerate() {
            put(self.center(rect, i), label, color);
        }
        kit::divider(ui);
    }
}

fn category(kind: Category) -> (Icon, &'static str, fn(Counts) -> usize) {
    match kind {
        Category::Watchlists => (Icon::Watchlist, tr!("Watchlists"), |c| c.watchlists),
        Category::Layouts => (Icon::ChartGrid, tr!("Layouts and drawings"), |c| c.layouts),
        Category::Templates => (Icon::Layers, tr!("Templates"), |c| c.templates),
        Category::Preferences => (Icon::Sliders, tr!("Settings"), |c| c.settings),
        _ => unreachable!("only shared workspace categories are shown"),
    }
}

pub(super) fn categories(
    ui: &mut Ui,
    host: &SyncHost,
    view: &SyncView,
    counts: Option<[Counts; 2]>,
) {
    let width = ui.available_width();
    let tabular = counts.and_then(|_| Comparison::tabular(ui, width));
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        if let Some(table) = tabular {
            table.heading(ui);
        }
        for (i, kind) in CATEGORIES.into_iter().enumerate() {
            if i > 0 {
                kit::divider(ui);
            }
            let (icon, title, read) = category(kind);
            let on = selected(view, kind);
            let name_width = tabular.map_or(width - SWITCH - GAP, |table| table.name_width(width));
            let ink = if on {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            let text_room = (name_width - ICON_INSET).max(40.);
            let name = kit::paragraph(ui, title, kit::size::BODY, kit::MEDIUM, ink, text_room);
            // When counts are present but the pane is too narrow for 3 columns, put the counts on
            // a clean second line under the category name instead of cramping columns.
            let stacked_line = counts.filter(|_| tabular.is_none()).map(|pair| {
                let values = pair.map(read);
                let (text, color) = if on {
                    (
                        tr!(
                            "This device: {local} · Shared workspace: {shared}",
                            local = values[0],
                            shared = values[1]
                        ),
                        theme::text_secondary(),
                    )
                } else {
                    (tr!("Off").to_owned(), theme::text_tertiary())
                };
                (
                    kit::paragraph(ui, &text, kit::size::CAPTION + 0.5, kit::REGULAR, color, text_room),
                    color,
                )
            });
            let content_h = name.size().y
                + stacked_line
                    .as_ref()
                    .map_or(0., |(galley, _)| 2. + galley.size().y);
            let (_, row) = ui.allocate_space(vec2(width, (content_h + 20.).max(42.)));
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
                painter.rect_filled(row.expand2(vec2(4., -2.)), ROW_RADIUS, kit::primary(0.055));
            }
            if response.has_focus() {
                kit::focus::paint_ring(painter, row.shrink2(vec2(0., 2.)), ROW_RADIUS);
            }
            let icon_color = if on {
                theme::text_primary()
            } else {
                theme::text_tertiary()
            };
            let mark = Rect::from_center_size(pos2(row.left() + 8., y), Vec2::splat(ICON_SIZE));
            icons::paint(painter, mark, icon, icon_color);
            let text_left = row.left() + ICON_INSET;
            let text_top = y - content_h / 2.;
            painter.galley(pos2(text_left, text_top), name.clone(), ink);
            if let Some((galley, color)) = stacked_line {
                painter.galley(pos2(text_left, text_top + name.size().y + 2.), galley, color);
            }
            if let Some(pair) = counts {
                let values = pair.map(read);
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
                if let Some(table) = tabular {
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
                                Stroke::new(1., theme::text_tertiary()),
                            );
                        }
                    }
                }
            }
            let slot = Rect::from_center_size(
                pos2(row.right() - SWITCH / 2., y),
                vec2(SWITCH, SWITCH_HEIGHT),
            );
            kit::paint_switch(
                painter,
                slot,
                ui.ctx().animate_bool(id, on),
                !ui.is_enabled(),
            );
        }
    });
}
