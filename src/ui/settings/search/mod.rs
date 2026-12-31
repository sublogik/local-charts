//! Navigation is transient. Opening a result makes the real control available and
//! never edits it. Only the page being left can flush an outstanding edit.
mod index;
#[cfg(test)]
mod tests;

use super::market_data::Service;
use super::window::{SettingsSection, SettingsState};
use crate::i18n::tr;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Key, Modifiers, Rect, Ui, pos2, vec2};

#[derive(Default)]
pub(super) struct Search {
    query: String,
    hits: Vec<Hit>,
    selected: usize,
    follow: bool,
    pub(super) menu: bool,
    pub(super) heading: Option<&'static str>,
}

struct Hit {
    page: SettingsSection,
    title: &'static str,
    target: Target,
}

enum Target {
    Page,
    Heading(&'static str),
    Command(String),
    Provider(Service),
    ProviderHeading(Service),
}

pub(super) fn words(text: &str) -> String {
    text.to_lowercase()
        .replace(['+', '-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Search {
    pub(super) fn active(&self) -> bool {
        !self.query.trim().is_empty()
    }

    #[cfg(test)]
    pub(super) fn set_query(&mut self, text: &str) {
        self.query = text.into();
        self.refresh();
    }

    fn refresh(&mut self) {
        self.hits = if self.active() {
            index::find(&self.query)
        } else {
            Vec::new()
        };
        self.selected = 0;
        self.follow = true;
    }
}

impl SettingsState {
    pub(crate) fn open_section(&mut self, page: SettingsSection) {
        self.search = Search::default();
        self.shortcuts.cancel();
        self.closing = false;
        self.section = page;
    }

    fn choose(&mut self, ui: &Ui, index: usize) {
        if index >= self.search.hits.len() {
            return;
        }
        let hit = self.search.hits.swap_remove(index);
        ui.memory_mut(|m| m.surrender_focus(field_id()));
        self.open_section(hit.page);
        match hit.page {
            SettingsSection::Appearance => self.app_themes.leave(),
            SettingsSection::DataSources => self.data_sources.detail = None,
            SettingsSection::PineStudio => self.pine_studio.leave(),
            SettingsSection::Shortcuts => {
                self.shortcuts
                    .find(if matches!(&hit.target, Target::Command(_)) {
                        hit.title
                    } else {
                        ""
                    })
            }
            _ => {}
        }
        match hit.target {
            Target::Provider(service) => self.market_data.open(service),
            Target::ProviderHeading(service) => {
                self.market_data.unfold(service);
                self.search.heading = Some(hit.title);
            }
            Target::Heading(title) => self.search.heading = Some(title),
            Target::Page | Target::Command(_) => self.search.heading = Some(hit.page.title()),
        }
        ui.ctx().request_repaint();
    }
}

fn field_id() -> egui::Id {
    egui::Id::unique("find-settings")
}

/// Both layouts share this id, so resizing never loses focus or the selection.
pub(super) fn field(ui: &mut Ui, state: &mut SettingsState) {
    let id = field_id();
    let can_type = !state.shortcuts.capturing()
        && !kit::focus::any_menu_open(ui.ctx())
        && ui.memory(|m| m.allows_interaction(ui.layer_id()));
    if can_type {
        if ui.input_mut(|i| {
            i.consume_key(Modifiers::COMMAND, Key::F) || i.consume_key(Modifiers::COMMAND, Key::K)
        }) {
            use egui::text::{CCursor, CCursorRange};
            ui.memory_mut(|m| m.request_focus(id));
            let mut edit = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            edit.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(state.search.query.chars().count()),
            )));
            edit.store(ui.ctx(), id);
        }
        if (state.search.active() || state.search.menu)
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            state.search = Search::default();
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        let count = state.search.hits.len();
        if count != 0 && ui.memory(|m| m.has_focus(id)) {
            let at = state.search.selected;
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                state.choose(ui, at);
            } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                state.search.selected = (at + 1) % count;
                state.search.follow = true;
            } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                state.search.selected = (at + count - 1) % count;
                state.search.follow = true;
            }
        }
    }
    let old = state.search.query.clone();
    let at = ui.next_widget_position();
    let width = ui.available_width();
    let search = kit::search_field(ui, id, &mut state.search.query, tr!("Find settings"), width);
    if search.gained_focus() {
        state.shortcuts.cancel();
    }
    if old != state.search.query {
        state.search.menu = false;
        state.search.refresh();
    }
    if !search.has_focus() && state.search.query.is_empty() {
        let modifier = if crate::ui::shortcut::is_mac() {
            "⌘"
        } else {
            "Ctrl"
        };
        let hint_width =
            kit::keycap::keycap_width(ui, modifier) + kit::keycap::keycap_width(ui, "F") + 3.;
        let prompt_width = kit::galley(
            ui,
            tr!("Find settings"),
            kit::size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        )
        .size()
        .x;
        if prompt_width + hint_width + 40. < width {
            let rect = Rect::from_min_size(
                pos2(at.x + width - hint_width - 7., search.rect.center().y - 10.),
                vec2(hint_width, 20.),
            );
            let mut keys = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            keys.spacing_mut().item_spacing.x = 3.;
            kit::keycap::keycap(&mut keys, modifier);
            kit::keycap::keycap(&mut keys, "F");
        }
    }
}

pub(super) fn results(ui: &mut Ui, state: &mut SettingsState) {
    let search = &mut state.search;
    let mut chosen = None;
    let mut clear = false;
    super::window::page_contents(ui, "find-results", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(kit::text(
                tr!("Search results"),
                kit::size::TITLE2 + 3.,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(kit::text(
                    tr!(
                        "Matches {matches} · Pages {pages}",
                        matches = search.hits.len(),
                        pages = SettingsSection::visible().count()
                    ),
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            });
        });
        ui.add_space(14.);
        ui.add(
            egui::Label::new(kit::text(
                tr!("Use the arrow keys to move, Enter to open and Esc to return."),
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
        ui.add_space(20.);
        kit::card_frame(false)
            .inner_margin(egui::Margin::symmetric(1, 2))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if search.hits.is_empty() {
                    ui.add_space(10.);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(10.);
                        ui.label(kit::text(
                            tr!("No matches"),
                            kit::size::BODY,
                            kit::MEDIUM,
                            theme::text_primary(),
                        ));
                        clear = kit::sheet_button(ui, tr!("Clear search"), false, true).clicked();
                    });
                    ui.add_space(10.);
                }
                for (i, hit) in search.hits.iter().enumerate() {
                    if i != 0 {
                        kit::divider(ui);
                    }
                    let selected = search.selected == i;
                    let response = result(ui, hit, selected);
                    if selected && search.follow {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() {
                        chosen = Some(i);
                    }
                }
            });
        search.follow = false;
    });
    if clear {
        state.search = Search::default();
        ui.memory_mut(|m| m.request_focus(field_id()));
    }
    if let Some(index) = chosen {
        state.choose(ui, index);
    }
}

fn result(ui: &mut Ui, hit: &Hit, selected: bool) -> egui::Response {
    let width = ui.available_width();
    let label = match &hit.target {
        Target::Command(keys) if !keys.is_empty() => format!("{}   {keys}", hit.title),
        _ => hit.title.to_owned(),
    };
    let page = if matches!(hit.target, Target::Page) {
        tr!("Settings")
    } else {
        hit.page.title()
    };
    let text_width = width - 119.;
    let title = kit::paragraph(
        ui,
        &label,
        kit::size::BODY,
        kit::MEDIUM,
        theme::text_primary(),
        text_width,
    );
    let detail = kit::paragraph(
        ui,
        page,
        kit::size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
        text_width,
    );
    let text_height = title.size().y + 4. + detail.size().y;
    let (row, response) = ui.allocate_exact_size(
        vec2(width, (text_height + 18.).max(58.)),
        egui::Sense::click(),
    );
    let response =
        crate::ui::accessibility::selected_as(response, egui::Role::RadioButton, &label, selected)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    if selected || response.hovered() || response.has_focus() {
        painter.rect_filled(
            row,
            4.,
            if selected {
                theme::selected_tint(false)
            } else {
                kit::primary(0.06)
            },
        );
    }
    let y = row.center().y;
    if selected {
        painter.vline(
            row.left() + 1.,
            row.y_range(),
            egui::Stroke::new(2., theme::text_primary()),
        );
    }
    icons::paint(
        painter,
        Rect::from_center_size(pos2(row.left() + 21., y), vec2(17., 17.)),
        hit.page.icon(),
        theme::text_secondary(),
    );
    let start = pos2(row.left() + 44., y - text_height / 2.);
    let sub = start + vec2(0., title.size().y + 4.);
    painter.galley(start, title, theme::text_primary());
    painter.galley(sub, detail, theme::text_secondary());
    icons::paint(
        painter,
        Rect::from_center_size(pos2(row.right() - 20., y), vec2(12., 12.)),
        Icon::ChevronRight,
        theme::text_secondary(),
    );
    if selected {
        let mut keys = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(
            pos2(row.right() - 53., y),
            vec2(28., 18.),
        )));
        kit::keycap::keycap(&mut keys, "↵");
    }
    response
}
