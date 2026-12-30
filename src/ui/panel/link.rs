//! What a slot is linked to: a small badge in its bar, and the menu behind it. The first nine
//! groups have the colours of linked tabs; the others are their number in an outline.

use crate::i18n::tr;
use crate::model::panel::slot::SlotLink;
use crate::model::tab::link::{LinkColor, LinkToggles};
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, SEMIBOLD, size};
use crate::ui::theme;
use crate::ui::window::tab_link_menu::swatch;
use eframe::egui::{Id, Pos2, Rect, RectAlign, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

const BADGE: f32 = 12.0;
const SWATCH: f32 = 16.0;
const PITCH: f32 = 26.0;
const PER_ROW: usize = 9;

pub struct Badge<'a> {
    pub link: SlotLink,
    /// The groups above nine that are in use.
    pub numbered: &'a [u32],
    /// The group "New group" starts.
    pub next: u32,
    /// The switches of the group it is in.
    pub toggles: LinkToggles,
    /// What it shows is a chart, which has more to keep in step than its symbol.
    pub chart: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pick {
    Link(SlotLink),
    Toggles(u32, LinkToggles),
}

/// Paints a group's mark: its colour, or its number.
fn mark(ui: &Ui, at: Pos2, across: f32, group: u32) {
    let painter = ui.painter();
    if let Some(color) = LinkColor::of_group(group) {
        painter.circle_filled(at, across / 2.0, swatch(color));
        return;
    }
    let text = kit::galley(
        ui,
        &group.to_string(),
        size::CAPTION,
        SEMIBOLD,
        theme::text_secondary(),
        f32::INFINITY,
    );
    let width = (text.size().x + 6.0).max(across);
    painter.rect_stroke(
        Rect::from_center_size(at, vec2(width, across + 2.0)),
        4.0,
        Stroke::new(1.0, theme::text_tertiary()),
        StrokeKind::Inside,
    );
    painter.galley(at - text.size() / 2.0, text, theme::text_secondary());
}

pub fn name(link: SlotLink) -> String {
    match link {
        SlotLink::AsTab => tr!("Follows its tab").to_owned(),
        SlotLink::Unlinked => tr!("Unlinked").to_owned(),
        SlotLink::Group(number) => match LinkColor::of_group(number) {
            Some(color) => tr!(
                "Group {number}, {color}",
                number = number,
                color = color.title()
            ),
            None => tr!("Group {number}", number = number),
        },
    }
}

pub fn badge(ui: &mut Ui, rect: Rect, id: Id, badge: &Badge<'_>) -> Option<Pick> {
    let response = ui.interact(rect, id, Sense::click());
    let label = tr!("Link: {state}", state = name(badge.link));
    let response = accessibility::label(response, &label);
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, kit::primary(0.07));
    }
    match badge.link {
        SlotLink::Group(number) => mark(ui, rect.center(), BADGE, number),
        SlotLink::AsTab | SlotLink::Unlinked => icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(BADGE)),
            if badge.link.is_as_tab() {
                Icon::Link
            } else {
                Icon::CircleDashed
            },
            theme::text_secondary(),
        ),
    }
    let response = response.on_hover_text(&label);
    let labels = [
        tr!("Follow tab"),
        tr!("Unlinked"),
        tr!("New group"),
        tr!("Date range"),
    ];
    let popup = kit::menu_popup(&response)
        .align(RectAlign::BOTTOM_END)
        .gap(4.0);
    let mut pick = None;
    kit::show_popup(&response, popup, |ui| {
        kit::menu_scope(ui, 0.0);
        // As wide as its rows or the nine swatches, whichever is more.
        kit::menu_fit(ui, &labels);
        let wide = ui.available_width().max(PER_ROW as f32 * PITCH + 8.0);
        ui.set_width(wide);
        for (link, label) in [
            (SlotLink::AsTab, tr!("Follow tab")),
            (SlotLink::Unlinked, tr!("Unlinked")),
        ] {
            let row = kit::MenuRow {
                checked: badge.link == link,
                ..kit::MenuRow::new(label)
            };
            if kit::menu_row(ui, row).clicked() {
                pick = Some(Pick::Link(link));
                ui.close();
            }
        }
        kit::menu_heading(ui, tr!("Groups"));
        let groups: Vec<u32> = (1..=9).chain(badge.numbered.iter().copied()).collect();
        for groups in groups.chunks(PER_ROW) {
            if let Some(group) = swatches(ui, id, groups, badge.link) {
                pick = Some(Pick::Link(SlotLink::Group(group)));
                ui.close();
            }
        }
        if kit::menu_item(ui, Icon::Plus, tr!("New group"), true, false) {
            pick = Some(Pick::Link(SlotLink::Group(badge.next)));
            ui.close();
        }
        if let SlotLink::Group(number) = badge.link {
            kit::menu_separator(ui);
            let mut toggles = badge.toggles;
            ui.scope(|ui| {
                ui.set_width(wide);
                switch(ui, tr!("Symbol"), &mut toggles.symbol);
                if badge.chart {
                    switch(ui, tr!("Interval"), &mut toggles.interval);
                    switch(ui, tr!("Time"), &mut toggles.time);
                    switch(ui, tr!("Date range"), &mut toggles.date_range);
                }
            });
            if toggles != badge.toggles {
                pick = Some(Pick::Toggles(number, toggles));
            }
        }
    });
    pick
}

fn switch(ui: &mut Ui, label: &str, on: &mut bool) {
    let wide = ui.available_width();
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.allocate_ui(vec2(wide - 16.0, 0.0), |ui| kit::switch_row(ui, label, on));
    });
}

fn swatches(ui: &mut Ui, id: Id, groups: &[u32], link: SlotLink) -> Option<u32> {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), PITCH), Sense::hover());
    let mut picked = None;
    for (index, group) in groups.iter().copied().enumerate() {
        let at = pos2(
            row.left() + 4.0 + PITCH * (index as f32 + 0.5),
            row.center().y,
        );
        let area = Rect::from_center_size(at, Vec2::splat(PITCH));
        let chosen = link == SlotLink::Group(group);
        let response = ui.interact(area, id.with(("group", group)), Sense::click());
        let label = name(SlotLink::Group(group));
        response.widget_info(|| {
            eframe::egui::WidgetInfo::selected(eframe::egui::Role::Button, true, chosen, &label)
        });
        if response.hovered() || chosen {
            ui.painter()
                .rect_filled(area.shrink(1.0), 5.0, kit::primary(0.1));
        }
        mark(ui, at, SWATCH, group);
        if chosen && LinkColor::of_group(group).is_some() {
            let tick = kit::galley(
                ui,
                &group.to_string(),
                size::CAPTION,
                MEDIUM,
                theme::text_primary(),
                f32::INFINITY,
            );
            // The colour alone does not say which it is to everybody.
            ui.painter()
                .galley(at - tick.size() / 2.0, tick, theme::text_primary());
        }
        if response.on_hover_text(label).clicked() {
            picked = Some(group);
        }
    }
    picked
}
