//! Named screens and undo history describe the controls alone. Opening a screen
//! never starts a scan, changes the feed, or restores symbols from a different feed.
use super::{Action, Preferences, controls, table};
use crate::i18n::tr;
use crate::model::screener::{Column, Screen, Section};
use crate::ui::{icons::Icon, kit, shortcut, theme};
use egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const TEMPLATE_FORMAT: &str = "local-charts-screener-templates";
pub const TEMPLATE_VERSION: u32 = 1;
pub const MAX_TEMPLATE_BYTES: usize = 512 * 1024;
pub const MAX_TEMPLATE_SCREENS: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TemplateBundle {
    format: String,
    version: u32,
    screens: Vec<NamedTemplate>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct NamedTemplate {
    name: String,
    screen: Screen,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportError {
    TooLarge,
    Invalid,
}

/// Strips control characters, trims whitespace, and caps length to 64 characters.
pub fn sanitize_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn clean_screen(screen: &Screen) -> Screen {
    let mut cleaned = screen.clone();
    cleaned.columns.retain(|c| !matches!(c, Column::Study(_)));
    if matches!(cleaned.sort_column, Some(Column::Study(_))) {
        cleaned.sort_column = None;
        cleaned.sort_ascending = None;
    }
    cleaned
}

/// Encodes one named screen as portable JSON containing only filters, columns, MAs and sort.
/// Data source, ticker lists, watchlists and credentials are never included.
pub fn export_json(name: &str, screen: &Screen) -> Result<String, serde_json::Error> {
    let safe_name = sanitize_name(name).unwrap_or_else(|| "Screen".to_owned());
    let bundle = TemplateBundle {
        format: TEMPLATE_FORMAT.to_owned(),
        version: TEMPLATE_VERSION,
        screens: vec![NamedTemplate {
            name: safe_name,
            screen: clean_screen(screen),
        }],
    };
    serde_json::to_string_pretty(&bundle)
}

/// Parses and validates a portable JSON screen template bundle. Any extra fields such as
/// data sources, ticker lists or credentials are ignored and stripped.
pub fn parse_import_json(raw: &str) -> Result<Vec<(String, Screen)>, ImportError> {
    if raw.len() > MAX_TEMPLATE_BYTES {
        return Err(ImportError::TooLarge);
    }
    let bundle: TemplateBundle = serde_json::from_str(raw).map_err(|_| ImportError::Invalid)?;
    if bundle.format != TEMPLATE_FORMAT
        || bundle.version != TEMPLATE_VERSION
        || bundle.screens.is_empty()
        || bundle.screens.len() > MAX_TEMPLATE_SCREENS
    {
        return Err(ImportError::Invalid);
    }
    let mut out = Vec::with_capacity(bundle.screens.len());
    for entry in bundle.screens {
        let name = sanitize_name(&entry.name).ok_or(ImportError::Invalid)?;
        if !entry.screen.filters.valid(entry.screen.preset) {
            return Err(ImportError::Invalid);
        }
        out.push((name, clean_screen(&entry.screen)));
    }
    Ok(out)
}

#[derive(Default)]
pub(super) struct Library {
    pub current: Option<String>,
    pub query: String,
    prompt: Option<Prompt>,
    menu: bool,
    columns: bool,
    restore_rail: Option<bool>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    travel: bool,
}

struct Prompt {
    name: String,
    delete: bool,
    focus: bool,
}

#[derive(Clone)]
struct Step {
    name: Option<String>,
    screen: Screen,
}

impl Library {
    pub fn editing(&self) -> bool {
        self.prompt.is_some()
    }
    pub fn maximized(&self) -> bool {
        self.restore_rail.is_some()
    }
    pub fn maximize(&mut self, hidden: &mut bool) {
        if let Some(restore) = self.restore_rail.take() {
            *hidden = restore;
        } else {
            self.restore_rail = Some(*hidden);
            *hidden = true;
        }
    }
    fn name_screen(&mut self, delete: bool) {
        self.prompt = Some(Prompt {
            name: self.current.clone().unwrap_or_default(),
            delete,
            focus: true,
        });
    }
    fn new_screen(
        &mut self,
        prefs: &mut Preferences,
        hidden: &mut bool,
        desk: &mut controls::Desk,
        section: &mut Section,
    ) {
        self.current = None;
        prefs.clear_rules();
        prefs.sort_column = None;
        prefs.sort_ascending = None;
        *section = Section::Overview;
        *hidden = false;
        *desk = controls::Desk::default();
        desk.find_filter();
    }
    pub fn keys(
        &mut self,
        ctx: &Context,
        prefs: &mut Preferences,
        hidden: &mut bool,
        desk: &mut controls::Desk,
        section: &mut Section,
    ) {
        use shortcut::*;
        if self.editing() || kit::focus::any_menu_open(ctx) || ctx.text_edit_focused() {
            return;
        }
        let pressed = |binding: Shortcut| ctx.input_mut(|i| binding.consume_once(i));
        if pressed(FIND_FILTER) {
            *hidden = false;
            desk.find_filter();
        } else if pressed(OPEN_SCREEN) {
            self.menu = true;
        } else if pressed(NEW_SCREEN) {
            self.new_screen(prefs, hidden, desk, section);
        } else if pressed(ADD_COLUMN) {
            self.columns = true;
        } else if pressed(SAVE) {
            self.name_screen(false);
        } else if pressed(MAXIMIZE_SCREEN) {
            self.maximize(hidden);
        } else {
            let undo = pressed(UNDO);
            if undo || pressed(REDO) {
                let (from, to) = if undo {
                    (&mut self.undo, &mut self.redo)
                } else {
                    (&mut self.redo, &mut self.undo)
                };
                if let Some(prior) = from.pop() {
                    to.push(Step {
                        name: self.current.take(),
                        screen: Screen::capture(prefs, *section),
                    });
                    prior.screen.apply(prefs);
                    *section = prior.screen.section;
                    self.current = prior.name;
                    *desk = controls::Desk::default();
                    self.travel = true;
                }
            }
        }
    }

    pub fn remember(
        &mut self,
        before: &Preferences,
        now: &Preferences,
        old: Section,
        section: Section,
        name: Option<String>,
    ) {
        if std::mem::take(&mut self.travel) {
            return;
        }
        if old == section
            && before.preset == now.preset
            && before.selected_mas == now.selected_mas
            && before.ma_dollars == now.ma_dollars
            && before.sort_column == now.sort_column
            && before.sort_ascending == now.sort_ascending
            && before.extended == now.extended
            && before.overrides == now.overrides
            && before.columns == now.columns
            && self.current == name
        {
            return;
        }
        if before.preset != now.preset && name == self.current {
            self.current = None;
        }
        if self.undo.len() == 60 {
            self.undo.remove(0);
        }
        self.undo.push(Step {
            name,
            screen: Screen::capture(before, old),
        });
        self.redo.clear();
    }

    pub fn menu(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        prefs: &mut Preferences,
        hidden: &mut bool,
        desk: &mut controls::Desk,
        section: &mut Section,
    ) -> Option<Action> {
        let id = egui::Popup::default_response_id(response);
        if std::mem::take(&mut self.menu) {
            egui::Popup::open_id(ui.ctx(), id);
        }
        if !response.clicked() && !egui::Popup::is_id_open(ui.ctx(), id) {
            return None;
        }
        let entries = prefs.saved.clone();
        let create = tr!("New screen");
        let save = tr!("Save screen");
        let export = tr!("Export screen");
        let import = tr!("Import screens");
        let erase = tr!("Delete screen");
        let expand = if self.maximized() {
            tr!("Restore")
        } else {
            tr!("Maximize")
        };
        let shortcuts = [
            shortcut::NEW_SCREEN.label(),
            shortcut::SAVE.label(),
            shortcut::MAXIMIZE_SCREEN.label(),
        ];
        let commands = [
            (create, Icon::Plus),
            (save, Icon::FolderPlus),
            (
                expand,
                if self.maximized() {
                    Icon::Restore
                } else {
                    Icon::Maximize
                },
            ),
        ];
        let mut rows: Vec<_> = commands
            .iter()
            .zip(&shortcuts)
            .map(|((label, _), key)| (*label, Some(key.as_str())))
            .collect();
        rows.push((export, None));
        rows.push((import, None));
        if self.current.is_some() {
            rows.push((erase, None));
        }
        let heading = tr!("Saved screens");
        if !entries.is_empty() {
            rows.push((heading, None));
            rows.extend(entries.keys().map(|name| (name.as_str(), None)));
        }
        let mut action = None;
        kit::fitted_menu_rows(ui, response, egui::RectAlign::BOTTOM_START, &rows, |ui| {
            for (i, (label, icon)) in commands.into_iter().enumerate() {
                if kit::menu_row(
                    ui,
                    kit::MenuRow {
                        icon: Some(icon),
                        shortcut: Some(&shortcuts[i]),
                        ..kit::MenuRow::new(label)
                    },
                )
                .clicked()
                {
                    match i {
                        0 => self.new_screen(prefs, hidden, desk, section),
                        1 => self.name_screen(false),
                        _ => self.maximize(hidden),
                    }
                    ui.close();
                }
            }
            if kit::menu_item(ui, Icon::ArrowUpRightSquare, export, true, false) {
                action = Some(Action::ExportTemplate);
                ui.close();
            }
            if kit::menu_item(ui, Icon::Download, import, true, false) {
                action = Some(Action::ImportTemplate);
                ui.close();
            }
            if self.current.is_some() && kit::menu_item(ui, Icon::Trash, erase, true, true) {
                self.name_screen(true);
                ui.close();
            }
            if !entries.is_empty() {
                kit::menu_separator(ui);
                kit::menu_heading(ui, heading);
                egui::ScrollArea::vertical()
                    .max_height(kit::MENU_MAX_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (name, screen) in entries.iter() {
                            let selected = self.current.as_ref() == Some(name);
                            if kit::menu_row(
                                ui,
                                kit::MenuRow {
                                    checked: selected,
                                    ..kit::MenuRow::new(name)
                                },
                            )
                            .clicked()
                            {
                                screen.apply(prefs);
                                *section = screen.section;
                                *desk = Default::default();
                                self.current = Some(name.clone());
                                ui.close();
                            }
                        }
                    });
            }
        });
        action
    }

    pub fn column_menu(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        prefs: &mut Preferences,
        section: Section,
    ) {
        let id = egui::Popup::default_response_id(response);
        if std::mem::take(&mut self.columns) {
            egui::Popup::open_id(ui.ctx(), id);
        }
        if !response.clicked() && !egui::Popup::is_id_open(ui.ctx(), id) {
            return;
        }
        let filters = prefs.filters();
        let mut offered = table::choices(prefs, section)
            .into_iter()
            .map(|column| (column, column.title(prefs.preset, &filters)))
            .collect::<Vec<_>>();
        offered.sort_by_cached_key(|(column, title)| match column {
            // Keep the averages in daily, weekly, monthly groups, shortest first.
            table::Column::Sma(i) => (1, *i, String::new()),
            _ => (0, 0, title.to_lowercase()),
        });
        let mut labels = offered
            .iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>();
        labels.extend([tr!("Add column"), tr!("Reset"), tr!("MA distance")]);
        kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_END, &labels, |ui| {
            kit::menu_heading(ui, tr!("Add column"));
            let max_rows = (kit::MENU_MAX_HEIGHT / kit::MENU_ROW_HEIGHT).floor();
            egui::ScrollArea::vertical()
                .max_height(max_rows * kit::MENU_ROW_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut averages = false;
                    for (column, title) in &offered {
                        if matches!(column, table::Column::Sma(_)) && !averages {
                            kit::menu_heading(ui, tr!("MA distance"));
                            averages = true;
                        }
                        let checked = prefs.columns.contains(column);
                        if kit::menu_row(
                            ui,
                            kit::MenuRow {
                                checked,
                                ..kit::MenuRow::new(title)
                            },
                        )
                        .clicked()
                        {
                            if checked {
                                prefs.columns.retain(|c| c != column);
                            } else {
                                prefs.columns.push(*column);
                            }
                        }
                    }
                });
            kit::menu_separator(ui);
            if kit::menu_item(
                ui,
                Icon::Cycle,
                tr!("Reset"),
                !prefs.columns.is_empty(),
                false,
            ) {
                prefs.columns.clear();
                ui.close();
            }
        });
    }

    pub fn prompt(&mut self, ctx: &Context, prefs: &mut Preferences, section: Section) -> bool {
        let Some(dialog) = self.prompt.as_mut() else {
            return false;
        };
        let id = egui::Id::unique("name-stock-screen");
        let mut accepted = false;
        let mut cancelled = kit::focus::escape_below_popups(ctx);
        let width = (ctx.content_rect().width() - 32.0).clamp(238.0, 400.0);
        kit::sheet::show(ctx, id, width, |ui| {
            egui::Frame::new().inner_margin(20).show(ui,|ui|{
                ui.spacing_mut().item_spacing=egui::vec2(8.,10.);
                let title=if dialog.delete{tr!("Delete screen")}else{tr!("Save screen")};
                ui.label(kit::text(title,18.,kit::SEMIBOLD,theme::text_primary()));
                let mut enter=false;
                if dialog.delete{
                    ui.label(kit::text(&dialog.name,14.,kit::MEDIUM,theme::text_secondary()));
                }else{
                    let key=id.with("name");
                    let focus=ui.memory(|m|m.has_focus(key));
                    kit::field_frame(focus).show(ui,|ui|{
                        let field=kit::plain_field(ui,key,&mut dialog.name,tr!("Screen name"),14.,kit::MEDIUM,ui.available_width());
                        if std::mem::take(&mut dialog.focus) {field.request_focus();}
                        enter=field.lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter));
                    });
                    dialog.name=dialog.name.chars().filter(|c|!c.is_control()).take(64).collect();
                    kit::field_hint(ui,tr!("Saves filters, columns and moving averages on this computer. Your data source and ticker list stay separate."));
                }
                let name=dialog.name.trim();
                let replace=prefs.saved.contains_key(name);
                let confirm=if dialog.delete{tr!("Delete")}else if replace{tr!("Replace")}else{tr!("Save")};
                ui.add_space(4.);
                ui.horizontal(|ui|{
                    if kit::push_button(ui,None,confirm,!name.is_empty()).clicked() || (enter && !name.is_empty() && !replace) {
                        accepted=true;
                    }
                    if kit::push_button(ui,None,tr!("Cancel"),true).clicked(){cancelled=true;}
                });
            });
        });
        if accepted {
            let name = dialog.name.trim().to_string();
            if dialog.delete {
                Arc::make_mut(&mut prefs.saved).remove(&name);
                self.current = None;
            } else {
                let snapshot = Screen::capture(prefs, section);
                Arc::make_mut(&mut prefs.saved).insert(name.clone(), snapshot);
                self.current = Some(name);
            }
        }
        if accepted || cancelled {
            self.prompt = None;
        }
        accepted
    }
}
