//! Both entrances to a column edit the same per-list preferences. Nothing in a
//! presentation preset (including the named ones) owns selection, filters or paging.
use super::{WatchlistAction, WatchlistSidebarInput, WatchlistSidebarState};
use crate::i18n::tr;
use crate::model::watchlist::{
    EntryId, Watchlist, WatchlistColumn, WatchlistSort, WatchlistSortKey as Key,
    WatchlistSymbolDisplay,
};
use crate::ui::watchlist::{
    appearance::*,
    grid::{GAP, Grid},
    identity::{Identity, Naming},
    values::Reading,
};
use crate::ui::{
    accessibility,
    icons::{self, Icon},
    kit::{self, size},
    theme,
};
use eframe::egui::{
    self, Align, Align2, Id, Key as Keyboard, Layout, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sheet {
    Columns,
    Company,
    Save,
}

impl Sheet {
    pub fn label(self) -> &'static str {
        match self {
            Self::Columns => tr!("Columns and rows"),
            Self::Company => tr!("Company blocks"),
            Self::Save => tr!("Save as preset"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Columns => Icon::SplitColumns,
            Self::Company => Icon::Sliders,
            Self::Save => Icon::Star,
        }
    }
}

#[derive(Default)]
pub(super) struct Editor {
    sheet: Option<(EntryId, Sheet)>,
    query: String,
    field: Option<Field>,
    name: String,
    remove: Option<String>,
    copy: Option<CopyToAll>,
    pub(super) advanced: bool,
}

impl Editor {
    pub fn open(&mut self, list: EntryId, sheet: Sheet) {
        *self = Self {
            sheet: Some((list, sheet)),
            ..Self::default()
        };
    }

    pub fn is_open(&self) -> bool {
        self.sheet.is_some()
    }
}

impl WatchlistSidebarState {
    pub(super) fn read_look(&mut self, list: &Watchlist) {
        if self.editor.sheet.is_some_and(|(id, _)| id != list.id) {
            self.editor = Editor::default();
        }
        self.look = self
            .preferences
            .lists
            .get(&list.id)
            .cloned()
            .unwrap_or_else(|| Look::from_display(&list.display));
    }

    pub(super) fn apply_look(&mut self, list: EntryId, look: Look) {
        Arc::make_mut(&mut self.preferences).apply(list, look.clone());
        self.look = look;
    }

    pub(super) fn extra_sort(&self, list: &Watchlist) -> Option<(Column, bool)> {
        if let Some(&(field, up)) = self.preferences.order.get(&list.id) {
            return Some((*self.look.list.column(field)?, up));
        }
        // When the unit was changed, sort the figure the column actually prints.
        let sort = list.display.sort;
        self.look
            .list
            .columns
            .iter()
            .find(|c| {
                c.field.sort_key() == Some(sort.key)
                    && c.field.unit_choice()
                    && Column::new(c.field, true).percent != c.percent
            })
            .map(|c| (*c, sort.ascending))
    }

    fn direction(&self, list: &Watchlist, field: Option<Field>) -> Option<bool> {
        if let Some(&(f, up)) = self.preferences.order.get(&list.id) {
            return (field == Some(f)).then_some(up);
        }
        let key = field.map_or(Some(Key::Symbol), Field::sort_key)?;
        (key == list.display.sort.key).then_some(list.display.sort.ascending)
    }

    pub(super) fn standard_sort(
        &mut self,
        id: EntryId,
        sort: WatchlistSort,
        actions: &mut Vec<WatchlistAction>,
    ) {
        if self.preferences.order.contains_key(&id) {
            Arc::make_mut(&mut self.preferences).order.remove(&id);
        }
        actions.push(WatchlistAction::SetSort { list: id, sort });
    }

    fn sort(
        &mut self,
        list: &Watchlist,
        field: Option<Field>,
        direction: Option<bool>,
        actions: &mut Vec<WatchlistAction>,
    ) {
        if let Some(key) = field.map_or(Some(Key::Symbol), Field::sort_key) {
            let current = if self.preferences.order.contains_key(&list.id) {
                WatchlistSort::MANUAL
            } else {
                list.display.sort
            };
            let sort = direction.map_or_else(
                || current.after_clicking(key),
                |ascending| WatchlistSort { key, ascending },
            );
            self.standard_sort(list.id, sort, actions);
        } else if let Some(field) = field {
            let first_up = matches!(field, Field::Note | Field::ExDate | Field::Earnings);
            let next = direction.or_else(|| match self.direction(list, Some(field)) {
                None => Some(first_up),
                Some(up) if up == first_up => Some(!up),
                _ => None,
            });
            if let Some(up) = next {
                Arc::make_mut(&mut self.preferences)
                    .order
                    .insert(list.id, (field, up));
            } else {
                self.standard_sort(list.id, WatchlistSort::MANUAL, actions);
            }
        }
    }
}

pub(super) fn presets(
    ui: &Ui,
    button: &egui::Response,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
) {
    let sheets = [Sheet::Columns, Sheet::Company, Sheet::Save];
    match preset_menu(ui, button, &state.preferences, Some(&state.look), &sheets) {
        Some(Pick::Apply(look)) => state.apply_look(list.id, look),
        Some(Pick::Edit(sheet)) => state.editor.open(list.id, sheet),
        None => {}
    }
}

pub(crate) fn settings_preset(
    ui: &Ui,
    button: &egui::Response,
    saved: &Preferences,
    list: EntryId,
) -> Option<Look> {
    match preset_menu(ui, button, saved, saved.lists.get(&list), &[]) {
        Some(Pick::Apply(look)) => Some(look),
        _ => None,
    }
}

enum Pick {
    Apply(Look),
    Edit(Sheet),
}

/// The header adds its editors below the same choices as Settings ▸ Appearance.
fn preset_menu(
    ui: &Ui,
    button: &egui::Response,
    saved: &Preferences,
    current: Option<&Look>,
    sheets: &[Sheet],
) -> Option<Pick> {
    if !button.clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(button))
    {
        return None;
    }
    let custom = current.and_then(|look| saved.matching(look)).is_none();
    let mut labels = saved.preset_labels(custom);
    labels.extend(sheets.iter().map(|sheet| sheet.label().to_owned()));
    let mut picked = None;
    kit::fitted_menu(ui, button, egui::RectAlign::BOTTOM_END, &labels, |ui| {
        for density in Density::ALL {
            let look = Look::preset(density);
            if kit::menu_item_marked(ui, Icon::Check, density.name(), current == Some(&look)) {
                picked = Some(Pick::Apply(look));
                ui.close();
            }
        }
        if custom {
            kit::menu_row(
                ui,
                kit::MenuRow {
                    enabled: false,
                    checked: true,
                    ..kit::MenuRow::new(tr!("Custom"))
                },
            );
        }
        if !saved.named.is_empty() {
            kit::menu_separator(ui);
            egui::ScrollArea::vertical()
                .max_height(160.0)
                .show(ui, |ui| {
                    for (name, look) in &saved.named {
                        if kit::menu_item_marked(ui, Icon::Check, name, current == Some(look)) {
                            picked = Some(Pick::Apply(look.clone()));
                            ui.close();
                        }
                    }
                });
        }
        if !sheets.is_empty() {
            kit::menu_separator(ui);
            for &sheet in sheets {
                if kit::menu_item(ui, sheet.icon(), sheet.label(), true, false) {
                    picked = Some(Pick::Edit(sheet));
                    ui.close();
                }
            }
        }
    });
    picked
}

fn move_to<T>(items: &mut [T], from: usize, to: usize) {
    if from == to || from >= items.len() || to >= items.len() {
        return;
    }
    if from < to {
        items[from..=to].rotate_left(1);
    } else {
        items[to..=from].rotate_right(1);
    }
}

fn move_field(list: &mut ListStyle, from: Field, to: Field) {
    let index = |field| list.columns.iter().position(|c| c.field == field);
    if let (Some(a), Some(b)) = (index(from), index(to)) {
        move_to(&mut list.columns, a, b);
    }
}

/// Fitting is an explicit operation on the available values. It does not request
/// prices, history or company data from a provider.
fn fitted_width(
    ui: &Ui,
    input: &WatchlistSidebarInput,
    list: &Watchlist,
    style: &ListStyle,
    col: Option<Column>,
) -> u16 {
    let width = |s: &str| {
        kit::galley(
            ui,
            s,
            size::CALLOUT,
            kit::SEMIBOLD,
            theme::text_primary(),
            1000.0,
        )
        .size()
        .x
    };
    let wanted = if let Some(c) = col {
        if c.field == Field::Trend {
            return 0;
        }
        list.instruments()
            .map(|item| {
                let q = (input.quote)(&item.instrument);
                let reading = Reading::new(input, item, q.as_ref());
                width(&reading.text(c).0)
            })
            .fold(width(&c.heading()) + 12.0, f32::max)
            + 4.0
    } else {
        list.instruments()
            .map(|item| style.identity.fit_width(ui, item))
            .fold(0.0, f32::max)
    };
    (wanted.ceil() as u16).clamp(if col.is_some() { 36 } else { 64 }, 480)
}

#[derive(Clone, Copy)]
struct HeadingDrag(EntryId, Field);

pub(super) fn headings(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
    input: &WatchlistSidebarInput,
    grid: &Grid,
    actions: &mut Vec<WatchlistAction>,
) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    ui.painter().hline(
        row.x_range(),
        row.bottom(),
        Stroke::new(1.0, kit::hairline()),
    );
    let mut movement = None;
    for (rect, col) in std::iter::once((grid.symbol(row), None))
        .chain(grid.cells.iter().map(|c| (c.rect(row), Some(c.column))))
    {
        let field = col.map(|c| c.field);
        let id = ui.scope_id().with(("heading", list.id, field));
        let name = field.map_or(tr!("Symbol"), Field::title);
        let direction = state.direction(list, field);
        let color = if direction.is_some() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        let heading = col.map_or_else(|| name.to_string(), Column::heading);
        let anchor = if col.is_none_or(|c| c.left) {
            Align2::LEFT_CENTER
        } else {
            Align2::RIGHT_CENTER
        };
        let mut target = rect;
        if let Some(up) = direction {
            let icon =
                Rect::from_center_size(pos2(rect.right() - 4.0, rect.center().y), Vec2::splat(9.0));
            icons::paint(
                ui.painter(),
                icon,
                if up { Icon::ArrowUp } else { Icon::ArrowDown },
                color,
            );
            target.max.x -= 11.0;
        }
        let label =
            |text: &str| kit::galley(ui, text, size::CAPTION, kit::REGULAR, color, target.width());
        let mut words = label(&heading);
        // Keep the full description for hover, keyboard and the column picker.
        if words.elided && field == Some(Field::Profit) {
            words = label(tr!("P&L"));
        }
        ui.painter().galley(
            anchor.align_size_within_rect(words.size(), target).min,
            words,
            color,
        );
        let response = accessibility::label(ui.interact(rect, id, Sense::click_and_drag()), name)
            .on_hover_text(name)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            state.sort(list, field, None, actions);
        }
        if let Some(f) = field {
            response.dnd_set_drag_payload(HeadingDrag(list.id, f));
            if let Some(source) = response.dnd_hover_payload::<HeadingDrag>()
                && source.0 == list.id
                && source.1 != f
            {
                ui.painter().rect_filled(rect, 2.0, kit::primary(0.08));
            }
            if let Some(source) = response.dnd_release_payload::<HeadingDrag>()
                && source.0 == list.id
            {
                movement = Some((source.1, f));
            }
        }
        context_menu(ui, state, &response, list, input, col, actions);
        // Value columns are right anchored. Their left edges move when resized.
        let edge = if col.is_none() {
            rect.right() + GAP / 2.0
        } else {
            rect.left() - GAP / 2.0
        };
        let slot = Rect::from_center_size(pos2(edge, rect.center().y), vec2(GAP, rect.height()));
        let drag = ui
            .interact(slot, id.with("width"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if drag.hovered() || drag.dragged() {
            ui.painter().vline(
                edge,
                rect.y_range().shrink(4.0),
                Stroke::new(1.0, theme::text_secondary()),
            );
        }
        let width = if drag.double_clicked() {
            Some(fitted_width(ui, input, list, &state.look.list, col))
        } else if drag.dragged() {
            let dx = drag.drag_delta().x * if col.is_none() { 1.0 } else { -1.0 };
            Some(
                ((rect.width() + dx).round() as u16)
                    .clamp(if col.is_none() { 64 } else { 36 }, 480),
            )
        } else {
            None
        };
        if let Some(width) = width {
            if let Some(f) = field {
                if let Some(c) = state.look.list.columns.iter_mut().find(|c| c.field == f) {
                    c.width = width;
                }
            } else {
                state.look.list.symbol_width = width;
            }
        }
    }
    if let Some((from, to)) = movement {
        move_field(&mut state.look.list, from, to);
    }
}

fn context_menu(
    ui: &Ui,
    state: &mut WatchlistSidebarState,
    response: &egui::Response,
    list: &Watchlist,
    input: &WatchlistSidebarInput,
    column: Option<Column>,
    actions: &mut Vec<WatchlistAction>,
) {
    if !response.secondary_clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
    {
        return;
    }
    let field = column.map(|c| c.field);
    let mut labels = vec![
        tr!("Ascending"),
        tr!("Descending"),
        tr!("Manual"),
        tr!("Fit width"),
        tr!("Automatic width"),
    ];
    if let Some(c) = column {
        labels.extend([tr!("Hide column"), tr!("Move left"), tr!("Move right")]);
        if c.field != Field::Trend {
            labels.push(if c.left {
                tr!("Align right")
            } else {
                tr!("Align left")
            });
        }
        if c.field.unit_choice() {
            labels.push(if c.percent {
                tr!("Money")
            } else {
                tr!("Percent")
            });
        }
        if uses_color(c.field) {
            labels.push(tr!("Use colour"));
        }
        labels.push(tr!("Column options"));
    }
    labels.push(Sheet::Columns.label());
    let rows: Vec<_> = labels.iter().map(|&l| (l, None)).collect();
    kit::fitted_context_menu(ui, response, &rows, |ui| {
        let current = state.direction(list, field);
        for (ascending, icon, label) in [
            (true, Icon::ArrowUp, labels[0]),
            (false, Icon::ArrowDown, labels[1]),
        ] {
            if kit::menu_item_marked(ui, icon, label, current == Some(ascending)) {
                state.sort(list, field, Some(ascending), actions);
                ui.close();
            }
        }
        if kit::menu_item(ui, Icon::List, labels[2], true, false) {
            state.standard_sort(list.id, WatchlistSort::MANUAL, actions);
            ui.close();
        }
        kit::menu_separator(ui);
        let fit = kit::menu_item(ui, Icon::ArrowLeftRight, labels[3], true, false);
        let auto = kit::menu_item(ui, Icon::ResetView, labels[4], true, false);
        let style = &mut state.look.list;
        if fit || auto {
            let width = if auto {
                0
            } else {
                fitted_width(ui, input, list, style, column)
            };
            if let Some(f) = field {
                if let Some(c) = style.columns.iter_mut().find(|c| c.field == f) {
                    c.width = width;
                }
            } else {
                style.symbol_width = width;
            }
            ui.close();
        }
        if let Some(c) = column
            && let Some(i) = style.columns.iter().position(|a| a.field == c.field)
        {
            let left = style.columns[..i].iter().rposition(|v| v.visible);
            let right = style
                .columns
                .iter()
                .enumerate()
                .skip(i + 1)
                .find_map(|(i, v)| v.visible.then_some(i));
            for (to, icon, label) in [
                (left, Icon::ChevronLeft, tr!("Move left")),
                (right, Icon::ChevronRight, tr!("Move right")),
            ] {
                if kit::menu_item(ui, icon, label, to.is_some(), false)
                    && let Some(to) = to
                {
                    move_to(&mut style.columns, i, to);
                    ui.close();
                }
            }
            let value = &mut style.columns[i];
            if kit::menu_item(ui, Icon::EyeSlash, tr!("Hide column"), true, false) {
                value.visible = false;
                ui.close();
            }
            kit::menu_separator(ui);
            if c.field != Field::Trend
                && kit::menu_item(
                    ui,
                    Icon::ArrowLeftRight,
                    if c.left {
                        tr!("Align right")
                    } else {
                        tr!("Align left")
                    },
                    true,
                    false,
                )
            {
                value.left = !c.left;
                ui.close();
            }
            if c.field.unit_choice()
                && kit::menu_item(
                    ui,
                    if c.percent {
                        Icon::Banknote
                    } else {
                        Icon::Percent
                    },
                    if c.percent {
                        tr!("Money")
                    } else {
                        tr!("Percent")
                    },
                    true,
                    false,
                )
            {
                value.percent = !c.percent;
                ui.close();
            }
            if uses_color(c.field)
                && kit::menu_item_marked(ui, Icon::Palette, tr!("Use colour"), c.color)
            {
                value.color = !c.color;
                ui.close();
            }
            if kit::menu_item(ui, Icon::Sliders, tr!("Column options"), true, false) {
                state.editor.open(list.id, Sheet::Columns);
                state.editor.field = field;
                ui.close();
            }
        }
        if kit::menu_item(
            ui,
            Sheet::Columns.icon(),
            Sheet::Columns.label(),
            true,
            false,
        ) {
            state.editor.open(list.id, Sheet::Columns);
            ui.close();
        }
    });
}

fn uses_color(field: Field) -> bool {
    field.numeric() || matches!(field, Field::Basic(WatchlistColumn::Status) | Field::Trend)
}

fn link(ui: &mut Ui, label: &str) -> bool {
    ui.add(
        egui::Label::new(
            egui::RichText::new(label)
                .size(size::CALLOUT)
                .color(theme::text_secondary())
                .underline(),
        )
        .sense(Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

fn number(ui: &mut Ui, label: &str, value: &mut u16, range: std::ops::RangeInclusive<u16>) {
    let id = ui.scope_id().with(("quantity", label));
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2((ui.available_width() - 110.0).max(20.0), 26.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(label);
            },
        );
        let focused = ui.memory(|m| m.has_focus(id));
        let mut text = ui
            .data_mut(|d| d.get_temp::<String>(id))
            .unwrap_or_else(|| value.to_string());
        let response = kit::field_frame(focused)
            .show(ui, |ui| {
                kit::plain_field(ui, id, &mut text, "", size::BODY, kit::MEDIUM, 48.0)
            })
            .inner;
        let response = accessibility::label(response, label);
        if response.changed()
            && let Ok(n) = text.parse::<u16>()
            && range.contains(&n)
        {
            *value = n;
        }
        // A response queries the context. Finish that query before taking
        // the context's data lock to keep an unfinished number between frames.
        let editing = response.has_focus();
        ui.data_mut(|d| {
            if editing {
                d.insert_temp(id, text);
            } else {
                d.remove::<String>(id);
            }
        });
        if let Some(next) = kit::stepper(
            ui,
            id.with("step"),
            i64::from(*value),
            i64::from(*range.start())..=i64::from(*range.end()),
            1,
        ) {
            *value = next as u16;
        }
    });
}

fn picker(ui: &mut Ui, label: &str, labels: &[String], selected: usize) -> Option<usize> {
    let available = ui.available_width();
    let width = kit::fitted_picker_width(ui, 100.0, labels).min(available);
    let words = kit::galley(
        ui,
        label,
        size::BODY,
        kit::REGULAR,
        theme::text_primary(),
        f32::INFINITY,
    );
    if words.size().x + width + 12.0 > available {
        ui.label(label);
        return kit::menu_picker(ui, available, labels, selected, true);
    }
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            kit::menu_picker(ui, width, labels, selected, true)
        })
        .inner
    })
    .inner
}

fn column_options(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
    input: &WatchlistSidebarInput,
    field: Field,
    actions: &mut Vec<WatchlistAction>,
) {
    let Some(mut c) = state.look.list.column(field).copied() else {
        return;
    };
    ui.push_id(field, |ui| {
        if link(ui, Sheet::Columns.label()) {
            state.editor.field = None;
        }
        ui.add_space(6.0);
        kit::switch_row(ui, field.title(), &mut c.visible);
        ui.separator();
        let selected = match state.direction(list, Some(field)) {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        };
        if let Some(index) = picker(
            ui,
            tr!("Sort by"),
            &[
                tr!("Off").into(),
                tr!("Ascending").into(),
                tr!("Descending").into(),
            ],
            selected,
        ) {
            if index == 0 {
                if selected != 0 {
                    state.standard_sort(list.id, WatchlistSort::MANUAL, actions);
                }
            } else {
                state.sort(list, Some(field), Some(index == 1), actions);
            }
        }
        if field != Field::Trend {
            if let Some(alignment) = picker(
                ui,
                tr!("Alignment"),
                &[tr!("Left").into(), tr!("Right").into()],
                usize::from(!c.left),
            ) {
                c.left = alignment == 0;
            }
        }
        if field.unit_choice()
            && let Some(unit) = picker(
                ui,
                tr!("Display as"),
                &[tr!("Money").into(), tr!("Percent").into()],
                usize::from(c.percent),
            )
        {
            c.percent = unit == 1;
        }
        if field.numeric() {
            let places: Vec<_> = std::iter::once(tr!("Auto").to_string())
                .chain((0..=10).map(|n| n.to_string()))
                .collect();
            if let Some(n) = picker(
                ui,
                tr!("Decimal places"),
                &places,
                c.decimals.map_or(0, |n| usize::from(n) + 1),
            ) {
                c.decimals = n.checked_sub(1).map(|n| n as u8);
            }
        }
        if uses_color(field) {
            kit::switch_row(ui, tr!("Use colour"), &mut c.color);
        }
        if matches!(field, Field::Trend | Field::PeriodChange | Field::Distance) {
            number(ui, tr!("Period (days)"), &mut c.days, 1..=3650);
        }
        ui.separator();
        let mut auto = c.width == 0;
        if kit::switch_row(ui, tr!("Automatic width"), &mut auto).clicked() {
            c.width = if auto { 0 } else { 72 };
        }
        if !auto {
            number(ui, tr!("Width"), &mut c.width, 36..=480);
        }
        if field != Field::Trend && link(ui, tr!("Fit width")) {
            c.width = fitted_width(ui, input, list, &state.look.list, Some(c));
        }
        let mut priority = u16::from(c.priority);
        number(ui, tr!("Priority"), &mut priority, 1..=99);
        c.priority = priority as u8;
        kit::field_hint(
            ui,
            tr!("Lower numbers stay visible longer when space is tight."),
        );
    });
    if let Some(target) = state
        .look
        .list
        .columns
        .iter_mut()
        .find(|v| v.field == field)
    {
        *target = c;
    }
}

#[derive(Clone, Copy)]
struct Reorder(Id, usize);

#[derive(Default)]
struct RowEdit {
    options: bool,
    movement: Option<(usize, usize)>,
}

fn order_row(
    ui: &mut Ui,
    group: Id,
    index: usize,
    count: usize,
    label: &str,
    visible: &mut bool,
    more: Option<Icon>,
) -> RowEdit {
    let mut edit = RowEdit::default();
    let id = ui.scope_id();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
    let y = rect.center().y;
    let painter = ui.painter();
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, kit::hairline()),
    );
    let grip = Rect::from_center_size(pos2(rect.left() + 10.0, y), vec2(20.0, 30.0));
    for dx in [-2.0, 2.0] {
        for dy in [-4.0, 0.0, 4.0] {
            painter.circle_filled(grip.center() + vec2(dx, dy), 0.95, theme::text_tertiary());
        }
    }
    let drag = accessibility::label(
        ui.interact(grip, id.with("grip"), Sense::drag()),
        tr!("Reorder"),
    )
    .on_hover_cursor(egui::CursorIcon::Grab);
    drag.dnd_set_drag_payload(Reorder(group, index));
    let space = if more.is_some() { 72.0 } else { 48.0 };
    let mut hit = rect;
    hit.min.x += 22.0;
    hit.max.x -= space;
    let response =
        accessibility::label(ui.interact(hit, id.with("visible"), Sense::click()), label);
    let drop = ui.interact(rect, id.with("drop"), Sense::hover());
    if let Some(from) = drop.dnd_hover_payload::<Reorder>()
        && from.0 == group
        && from.1 != index
    {
        painter.hline(
            rect.x_range(),
            if index > from.1 {
                rect.bottom()
            } else {
                rect.top()
            },
            Stroke::new(2.0, theme::text_secondary()),
        );
    }
    if let Some(from) = drop.dnd_release_payload::<Reorder>()
        && from.0 == group
    {
        edit.movement = Some((from.1, index));
    }
    if response.clicked() {
        *visible = !*visible;
        response.request_focus();
    }
    if response.has_focus()
        && let Some(to) = ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::ALT, Keyboard::ArrowUp) {
                index.checked_sub(1)
            } else if i.consume_key(egui::Modifiers::ALT, Keyboard::ArrowDown) {
                (index + 1 < count).then_some(index + 1)
            } else {
                None
            }
        })
    {
        edit.movement = Some((index, to));
    }
    if response.hovered() || response.has_focus() {
        painter.rect_filled(hit, 4.0, kit::primary(0.05));
    }
    let box_rect = Rect::from_center_size(pos2(hit.left() + 10.0, y), Vec2::splat(14.0));
    let color = if *visible {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    if *visible {
        painter.rect_filled(box_rect, 4.0, color);
        icons::paint(painter, box_rect.shrink(3.0), Icon::Check, theme::chrome());
    } else {
        painter.rect_stroke(
            box_rect,
            4.0,
            Stroke::new(1.0, theme::text_tertiary()),
            egui::StrokeKind::Inside,
        );
    }
    hit.min.x += 26.0;
    let words = kit::galley(
        ui,
        label,
        size::CALLOUT,
        kit::REGULAR,
        color,
        hit.width() - 3.0,
    );
    if words.elided {
        response.on_hover_text(label);
    }
    painter.galley(
        Align2::LEFT_CENTER
            .align_size_within_rect(words.size(), hit)
            .min,
        words,
        color,
    );
    let button = |ui: &mut Ui, n: u8, icon, label: &str, enabled| {
        let r = Rect::from_center_size(
            pos2(rect.right() - 12.0 - 24.0 * f32::from(n), y),
            Vec2::splat(23.0),
        );
        kit::hover_button(
            ui,
            r,
            kit::child_button_id(id, n),
            icon,
            label,
            true,
            enabled,
        )
        .clicked()
    };
    if let Some(icon) = more {
        edit.options = button(
            ui,
            2,
            icon,
            if icon == Icon::Sliders {
                tr!("Column options")
            } else if icon == Icon::ChevronRight {
                tr!("Expand")
            } else {
                tr!("Collapse")
            },
            true,
        );
    }
    if button(ui, 1, Icon::ArrowUp, tr!("Move up"), index > 0) && index > 0 {
        edit.movement = Some((index, index - 1));
    }
    if button(ui, 0, Icon::ArrowDown, tr!("Move down"), index + 1 < count) {
        edit.movement = Some((index, index + 1));
    }
    edit
}

fn independent_style(ui: &mut Ui, label: &str, current: Density) -> Option<Density> {
    let labels = Density::ALL.map(|d| d.name().to_string());
    picker(
        ui,
        label,
        &labels,
        Density::ALL
            .iter()
            .position(|d| *d == current)
            .unwrap_or_default(),
    )
    .map(|i| Density::ALL[i])
}

/// Give the ready combinations their own trigger. Custom describes the current
/// combination and is not a selectable preset.
fn name_picker(
    ui: &mut Ui,
    label: &str,
    options: &[&str],
    selected: Option<usize>,
) -> Option<usize> {
    let mut labels: Vec<_> = options.iter().map(|s| (*s).to_owned()).collect();
    labels.push(tr!("Custom").to_owned());
    let width = kit::fitted_picker_width(ui, 0., &labels).min(ui.available_width());
    let current = selected.map_or(tr!("Custom"), |i| options[i]);
    let trigger = |ui: &mut Ui| {
        let button = kit::picker_trigger(ui, width, kit::outline::HEIGHT, Some(current), "", true);
        let button = accessibility::label(
            button,
            tr!("{label}: {value}", label = label, value = current),
        );
        let mut choice = None;
        kit::fitted_menu(ui, &button, egui::RectAlign::BOTTOM_END, options, |ui| {
            for (i, name) in options.iter().enumerate() {
                if kit::menu_item_marked(ui, Icon::Check, name, selected == Some(i)) {
                    choice = Some(i);
                    ui.close();
                }
            }
        });
        choice
    };
    let title = kit::text(label, size::BODY, kit::REGULAR, theme::text_primary());
    if kit::galley(
        ui,
        label,
        size::BODY,
        kit::REGULAR,
        theme::text_primary(),
        f32::INFINITY,
    )
    .size()
    .x + width
        + 12.
        > ui.available_width()
    {
        ui.label(title);
        return trigger(ui);
    }
    ui.horizontal(|ui| {
        ui.label(title);
        ui.with_layout(Layout::right_to_left(Align::Center), trigger)
            .inner
    })
    .inner
}

fn switches(ui: &mut Ui, items: &mut [(&str, &mut bool)]) {
    // A switch takes 32 points and a 16-point gap. Keep the entire
    // translated label beside it, or give each switch its own row.
    let half = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
    let pair_fits = items.iter().all(|(label, _)| {
        kit::galley(
            ui,
            label,
            size::BODY,
            kit::REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x + 48.
            <= half
    });
    let count = if pair_fits { 2 } else { 1 };
    for pair in items.chunks_mut(count) {
        ui.columns(count, |columns| {
            for ((label, on), col) in pair.iter_mut().zip(columns) {
                col.push_id(*label, |ui| {
                    kit::switch_row(ui, label, on);
                });
            }
        });
    }
}

fn identity_controls(
    ui: &mut Ui,
    label: &str,
    style: &mut Identity,
    chart: &mut bool,
    advanced: &mut bool,
) {
    use WatchlistSymbolDisplay::{CompanyName, Ticker};
    let selected = Naming::ALL
        .iter()
        .position(|preset| preset.matches(*style, *chart));
    if let Some(picked) = name_picker(ui, label, &Naming::ALL.map(Naming::label), selected) {
        Naming::ALL[picked].apply(style, chart);
    }
    let mut ticker = style.shows(Ticker);
    let mut name = style.shows(CompanyName);
    switches(
        ui,
        &mut [
            (tr!("Logo"), &mut style.logo),
            (Ticker.title(), &mut ticker),
            (CompanyName.title(), &mut name),
            (tr!("Exchange"), &mut style.exchange),
        ],
    );
    if ticker != style.shows(Ticker) {
        style.set(Ticker, ticker);
    } else if name != style.shows(CompanyName) {
        style.set(CompanyName, name);
    }
    if style.both {
        let leads = WatchlistSymbolDisplay::ALL;
        if let Some(i) = name_picker(
            ui,
            tr!("Lead with"),
            &leads.map(|lead| lead.title()),
            leads.iter().position(|lead| *lead == style.lead),
        ) {
            style.lead = leads[i];
        }
    }
    kit::switch_row(ui, tr!("Show symbol subtitle"), &mut style.subtitle);
    let id = ui.scope_id().with("identity-advanced");
    if kit::disclosure::row(ui, id, *advanced, tr!("Advanced"), "", &[], true).clicked() {
        *advanced = !*advanced;
    }
    if !*advanced {
        return;
    }
    switches(
        ui,
        &mut [
            (tr!("Flag"), &mut style.flag),
            (tr!("My position"), &mut style.position),
            (tr!("Alert"), &mut style.alert),
            (tr!("Earnings"), &mut style.earnings),
            (tr!("Dividend"), &mut style.dividend),
            (tr!("Small chart"), chart),
            (tr!("Quote status"), &mut style.status),
        ],
    );
    number(ui, tr!("Logo size"), &mut style.logo_size, 12..=32);
    number(ui, tr!("Font size"), &mut style.font_size, 10..=18);
}

fn columns(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
    input: &WatchlistSidebarInput,
) {
    let style = &mut state.look.list;
    if let Some(density) = independent_style(ui, tr!("Row style"), style.density) {
        *style = ListStyle::preset(density);
    }
    // The chart switch and the chooser edit the same column and demand.
    if let Some(trend) = style.columns.iter_mut().find(|c| c.field == Field::Trend) {
        identity_controls(
            ui,
            tr!("Symbol Display"),
            &mut style.identity,
            &mut trend.visible,
            &mut state.editor.advanced,
        );
    }
    let minimum = style.identity.min_height();
    style.height = style.height.max(minimum);
    number(ui, tr!("Row height"), &mut style.height, minimum..=72);
    if state.editor.advanced {
        switches(
            ui,
            &mut [
                (tr!("Separators"), &mut style.separators),
                (tr!("Shade changes"), &mut style.shade_change),
                (tr!("Section counts"), &mut style.section_count),
                (tr!("Daily advances and declines"), &mut style.day_bar),
            ],
        );
    }
    ui.separator();
    let search = ui.scope_id().with("column-search");
    kit::search_field(
        ui,
        search,
        &mut state.editor.query,
        tr!("Search columns"),
        ui.available_width(),
    );
    let query = state.editor.query.trim().to_lowercase();
    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Columns in order"),
            size::SUBHEADLINE,
            kit::MEDIUM,
            theme::text_secondary(),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let n = style.columns.iter().filter(|c| c.visible).count() + 1;
            ui.label(kit::text(
                tr!("{count} visible", count = n),
                size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        });
    });
    let group = ui.scope_id().with(("list", list.id));
    let mut movement = None;
    let count = style.columns.len();
    let mut found = false;
    if query.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(24.0);
            ui.label(kit::text(
                tr!("Symbol"),
                size::CALLOUT,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
            if link(ui, tr!("Fit width")) {
                style.symbol_width = fitted_width(ui, input, list, style, None);
            }
            if link(ui, tr!("Automatic width")) {
                style.symbol_width = 0;
            }
        });
    }
    for (i, c) in style.columns.iter_mut().enumerate() {
        let label = c.field.title();
        if !label.to_lowercase().contains(&query) && !c.heading().to_lowercase().contains(&query) {
            continue;
        }
        found = true;
        let edit = ui
            .push_id(c.field, |ui| {
                order_row(
                    ui,
                    group,
                    i,
                    count,
                    label,
                    &mut c.visible,
                    Some(Icon::Sliders),
                )
            })
            .inner;
        if edit.options {
            state.editor.field = Some(c.field);
        }
        movement = edit.movement.or(movement);
    }
    if !found {
        kit::field_hint(ui, tr!("No matching columns"));
    }
    if let Some((i, j)) = movement {
        move_to(&mut style.columns, i, j);
    }
}

fn blocks(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
    input: &WatchlistSidebarInput,
) {
    let mut follows = state.pinned.is_none();
    if kit::switch_row(ui, tr!("Follow the focused chart"), &mut follows).clicked() {
        if follows {
            state.pinned = None;
        } else {
            state.pinned = state.detail_item(Some(list), input);
        }
    }
    let style = &mut state.look.company;
    if let Some(density) = independent_style(ui, tr!("Company"), style.density) {
        *style = CompanyStyle::preset(density);
    }
    kit::switch_row(ui, tr!("Keep the quote visible"), &mut style.sticky);
    identity_controls(
        ui,
        tr!("Company header"),
        &mut style.identity,
        &mut style.chart,
        &mut state.editor.advanced,
    );
    ui.separator();
    kit::field_title(ui, tr!("Visible blocks"));
    let count = style.sections.len();
    let group = ui.scope_id().with(("blocks", list.id));
    let mut movement = None;
    for (i, s) in style.sections.iter_mut().enumerate() {
        let icon = if s.folded {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        let edit = ui
            .push_id(s.block, |ui| {
                order_row(
                    ui,
                    group,
                    i,
                    count,
                    s.block.title(),
                    &mut s.visible,
                    Some(icon),
                )
            })
            .inner;
        if edit.options {
            s.folded = !s.folded;
        }
        movement = edit.movement.or(movement);
    }
    if let Some((i, j)) = movement {
        move_to(&mut style.sections, i, j);
    }
}

fn save_as(ui: &mut Ui, state: &mut WatchlistSidebarState, list: &Watchlist) -> bool {
    let editor = &mut state.editor;
    kit::field(
        ui,
        ui.scope_id().with("name"),
        tr!("Name"),
        None,
        tr!("Preset name"),
        &mut editor.name,
        false,
    );
    let name = editor.name.trim();
    let exists = state.preferences.named.contains_key(name)
        || Density::ALL.iter().any(|d| d.name() == name)
        || name == tr!("Custom");
    let valid = !exists
        && !name.is_empty()
        && name.chars().count() <= 80
        && !name.chars().any(char::is_control);
    if exists {
        kit::field_hint(ui, tr!("This name is already in use."));
    }
    if kit::sheet_button(ui, tr!("Save"), true, valid).clicked() && valid {
        let prefs = Arc::make_mut(&mut state.preferences);
        prefs.named.insert(name.to_owned(), state.look.clone());
        prefs.lists.insert(list.id, state.look.clone());
        return true;
    }
    let saved = Arc::clone(&state.preferences);
    for name in saved.named.keys() {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(name);
            if editor.remove.as_ref() == Some(name) {
                if link(ui, tr!("Cancel")) {
                    editor.remove = None;
                }
                if kit::destructive_sheet_button(ui, Icon::Trash, tr!("Delete")).clicked() {
                    Arc::make_mut(&mut state.preferences).named.remove(name);
                    editor.remove = None;
                }
            } else if link(ui, tr!("Remove")) {
                editor.remove = Some(name.clone());
            }
        });
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CopyToAll {
    Columns,
    Rows,
    Header,
}

impl CopyToAll {
    fn label(self) -> &'static str {
        match self {
            Self::Columns => tr!("Copy columns to all lists"),
            Self::Rows => tr!("Copy row style to all lists"),
            Self::Header => tr!("Copy company header to all lists"),
        }
    }

    fn confirm(self) -> &'static str {
        match self {
            Self::Columns => tr!("Replace columns in every list?"),
            Self::Rows => tr!("Replace row styles in every list?"),
            Self::Header => tr!("Replace the company header in every list?"),
        }
    }

    fn apply(self, state: &mut WatchlistSidebarState, lists: &[Watchlist]) {
        let prefs = Arc::make_mut(&mut state.preferences);
        for list in lists {
            let target = prefs
                .lists
                .entry(list.id)
                .or_insert_with(|| Look::from_display(&list.display));
            match self {
                Self::Columns => {
                    target.list.columns.clone_from(&state.look.list.columns);
                    target.list.symbol_width = state.look.list.symbol_width;
                }
                Self::Rows => {
                    let source = &state.look.list;
                    target.list.density = source.density;
                    target.list.height = source.height;
                    target.list.identity = source.identity;
                    target.list.separators = source.separators;
                    target.list.shade_change = source.shade_change;
                    target.list.section_count = source.section_count;
                    target.list.day_bar = source.day_bar;
                    // The small chart is also a column. Copy only its visibility.
                    if let Some(trend) = source.column(Field::Trend)
                        && let Some(target) = target
                            .list
                            .columns
                            .iter_mut()
                            .find(|c| c.field == Field::Trend)
                    {
                        target.visible = trend.visible;
                    }
                }
                Self::Header => {
                    target.company.identity = state.look.company.identity;
                    target.company.chart = state.look.company.chart;
                }
            }
        }
    }
}

fn copy_choices(ui: &mut Ui, state: &mut WatchlistSidebarState, lists: &[Watchlist], sheet: Sheet) {
    ui.horizontal_wrapped(|ui| {
        if let Some(copy) = state.editor.copy {
            ui.label(copy.confirm());
            if link(ui, tr!("Cancel")) {
                state.editor.copy = None;
            } else if link(ui, tr!("Replace")) {
                copy.apply(state, lists);
                state.editor.copy = None;
            }
        } else {
            let choices: &[_] = match sheet {
                Sheet::Columns => &[CopyToAll::Rows, CopyToAll::Columns],
                Sheet::Company => &[CopyToAll::Header],
                Sheet::Save => &[],
            };
            for (i, &choice) in choices.iter().enumerate() {
                let label = choice.label();
                // Move the whole next link to a new line when possible.
                let width = kit::galley(
                    ui,
                    label,
                    size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                )
                .size()
                .x;
                if i != 0 && width > ui.available_size_before_wrap().x {
                    ui.end_row();
                }
                if link(ui, label) {
                    state.editor.copy = Some(choice);
                }
            }
        }
    });
}

fn preview(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
    input: &WatchlistSidebarInput,
    sheet: Sheet,
) {
    use crate::ui::watchlist::rows::{self, RowStyle, instrument_row};
    let detail = if sheet == Sheet::Company {
        state.detail_item(Some(list), input)
    } else {
        None
    };
    let Some(item) = detail
        .as_ref()
        .or_else(|| {
            let id = state.selected_entry?;
            list.instruments().find(|item| item.id == id)
        })
        .or_else(|| list.instruments().next())
    else {
        return;
    };
    ui.add_space(5.0);
    egui::Frame::new()
        .stroke(Stroke::new(1.0, kit::hairline()))
        .corner_radius(6.0)
        .inner_margin(4)
        .show(ui, |ui| {
            ui.label(kit::text(
                tr!("Preview"),
                size::SUBHEADLINE,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
            // The preview is inert, but its colors match the live sidebar.
            let opacity = ui.opacity();
            ui.disable();
            ui.set_opacity(opacity);
            if sheet == Sheet::Company {
                super::detail::preview(ui, state, input, list, item);
                return;
            }
            let grid = Grid::new(&state.look.list, ui.available_width());
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            for (r, title, left) in
                std::iter::once((grid.symbol(row), tr!("Symbol").to_string(), true)).chain(
                    grid.cells
                        .iter()
                        .map(|c| (c.rect(row), c.column.heading(), c.column.left)),
                )
            {
                let words = kit::galley(
                    ui,
                    &title,
                    size::CAPTION,
                    kit::REGULAR,
                    theme::text_secondary(),
                    r.width(),
                );
                let align = if left {
                    Align2::LEFT_CENTER
                } else {
                    Align2::RIGHT_CENTER
                };
                ui.painter().galley(
                    align.align_size_within_rect(words.size(), r).min,
                    words,
                    theme::text_secondary(),
                );
            }
            if let Some(owner) = list.owning_section(item.id)
                && let Some((
                    index,
                    crate::model::watchlist::layout::Row::Section { section, count },
                )) = state
                    .plan
                    .rows
                    .iter()
                    .enumerate()
                    .find(|(_, row)| row.entry_id() == Some(owner.id))
            {
                let breadth = if state.look.list.day_bar {
                    state
                        .day_bars
                        .read(&state.plan, index, list, &state.filter, input)
                } else {
                    None
                };
                rows::section_row(
                    ui,
                    section,
                    *count,
                    false,
                    state.look.list.section_count,
                    breadth,
                );
            }
            let response = instrument_row(
                ui,
                item,
                &RowStyle {
                    list: &state.look.list,
                    grid: &grid,
                    input,
                    pages: list.display.pages.enabled,
                    sort: list.display.sort.key,
                    selected: false,
                    dragged: false,
                    divider: true,
                },
            );
            if !state.look.list.identity.logo {
                let slot = rows::action_rect(response.rect, &state.look.list);
                rows::action_icon(ui, slot);
            }
        });
}

pub(super) fn show(
    ctx: &egui::Context,
    state: &mut WatchlistSidebarState,
    input: &WatchlistSidebarInput,
    list: &Watchlist,
    actions: &mut Vec<WatchlistAction>,
) {
    let Some((id, sheet)) = state.editor.sheet else {
        return;
    };
    if list.id != id {
        return;
    }
    let mut close = false;
    let window = kit::sheet::window_id(ctx, Id::unique("sidebar-editor"));
    let available = ctx.content_rect().size();
    let width = (available.x - 20.0).clamp(220.0, 446.0);
    let (_, escape) = kit::sheet::show_escapable(ctx, window, width, |ui| {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
            ui.horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                icons::paint(ui.painter(), icon, sheet.icon(), theme::text_primary());
                let button = Rect::from_center_size(
                    pos2(ui.max_rect().right() - 12.0, icon.center().y),
                    Vec2::splat(24.0),
                );
                let title = state.editor.field.map_or(sheet.label(), Field::title);
                let reset = tr!("Reset");
                let reset_width = kit::galley(
                    ui,
                    reset,
                    size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                )
                .size()
                .x;
                // The title may need two lines in a narrow window. Reserve
                // both actions separately so a long title never moves them.
                let reserve = if sheet == Sheet::Save {
                    30.
                } else {
                    40. + reset_width
                };
                let title_width = (ui.available_width() - reserve).max(20.);
                ui.allocate_ui_with_layout(
                    vec2(title_width, 24.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(title_width);
                        ui.add(
                            egui::Label::new(kit::text(
                                title,
                                14.,
                                kit::SEMIBOLD,
                                theme::text_primary(),
                            ))
                            .wrap(),
                        );
                    },
                );
                if sheet != Sheet::Save && link(ui, reset) {
                    match (sheet, state.editor.field) {
                        (Sheet::Columns, Some(f)) => {
                            if let Some(c) =
                                state.look.list.columns.iter_mut().find(|c| c.field == f)
                            {
                                *c = Column::new(f, c.visible);
                            }
                        }
                        (Sheet::Columns, None) => {
                            state.look.list = ListStyle::preset(state.look.list.density)
                        }
                        (Sheet::Company, _) => {
                            state.look.company = CompanyStyle::preset(state.look.company.density)
                        }
                        _ => {}
                    }
                }
                close = kit::hover_button(
                    ui,
                    button,
                    window.with("close"),
                    Icon::Xmark,
                    tr!("Close"),
                    true,
                    true,
                )
                .clicked();
            });
            ui.separator();
            let overview = sheet != Sheet::Save && state.editor.field.is_none();
            let fixed_preview = overview && available.y >= 520.0;
            let limits = if fixed_preview {
                if sheet == Sheet::Company {
                    322.0
                } else {
                    324.0
                }
            } else if sheet == Sheet::Save {
                108.0
            } else {
                179.0
            };
            let height = (available.y - limits).clamp(80.0, 580.0);
            egui::ScrollArea::vertical()
                .id_salt((window, state.editor.field, sheet as u8))
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if overview && !fixed_preview {
                        preview(ui, state, list, input, sheet);
                    }
                    match sheet {
                        Sheet::Columns => {
                            if let Some(f) = state.editor.field {
                                column_options(ui, state, list, input, f, actions);
                            } else {
                                columns(ui, state, list, input);
                            }
                        }
                        Sheet::Company => blocks(ui, state, list, input),
                        Sheet::Save => close |= save_as(ui, state, list),
                    }
                });
            if fixed_preview {
                preview(ui, state, list, input, sheet);
            }
            if overview {
                copy_choices(ui, state, input.lists, sheet);
                ui.separator();
                ui.label(kit::text(
                    tr!("Drag or use Alt+↑ and Alt+↓. Changes apply immediately."),
                    size::SUBHEADLINE,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            }
        });
    });
    if escape && state.editor.field.is_some() {
        state.editor.field = None;
    } else if escape || close {
        state.editor = Editor::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_entered_width_is_kept_while_editing_and_only_valid_widths_apply() {
        use crate::ui::render_tests::Clicker;
        let mut ui = Clicker::new(vec2(320., 120.));
        let width = std::cell::Cell::new(80);
        let mut draw = |ui: &mut Ui| {
            let mut n = width.get();
            number(ui, "Width", &mut n, 36..=480);
            width.set(n);
        };
        ui.frame(vec![], &mut draw);
        // By its value: the label beside it carries the same name.
        ui.click_text("80", &mut draw);
        ui.press_key(egui::Key::End, &mut draw);
        ui.press_key(egui::Key::Backspace, &mut draw);
        assert_eq!(width.get(), 80);
        ui.frame(vec![egui::Event::Text("9".into())], &mut draw);
        assert_eq!(width.get(), 89);
        ui.frame(vec![egui::Event::Text("9".into())], &mut draw);
        assert_eq!(width.get(), 89);
    }

    #[test]
    fn copying_columns_preserves_every_lists_company_and_row_choices() {
        let a = Watchlist::new("A");
        let b = Watchlist::new("B");
        let id = b.id;
        let mut state = WatchlistSidebarState::default();
        state.apply_look(id, Look::preset(Density::Slim));
        state.apply_look(a.id, Look::preset(Density::Detailed));
        state.look.list.columns.rotate_right(2);
        state.look.list.symbol_width = 112;
        CopyToAll::Columns.apply(&mut state, &[a.clone(), b.clone()]);
        let target = &state.preferences.lists[&id];
        assert_eq!(target.list.columns, state.look.list.columns);
        assert_eq!(target.list.symbol_width, 112);
        assert_eq!(target.company, CompanyStyle::preset(Density::Slim));
        assert_eq!(target.list.density, Density::Slim);
        assert_eq!(state.preferences.title(target), tr!("Custom"));
        let columns = target.list.columns.clone();
        state.look.list.identity.logo = false;
        state.look.list.shade_change = true;
        state.look.company.identity.font_size = 17;
        state.look.company.chart = true;
        CopyToAll::Rows.apply(&mut state, &[a.clone(), b.clone()]);
        let target = &state.preferences.lists[&id];
        assert_eq!(target.list.identity, state.look.list.identity);
        assert!(target.list.shade_change);
        assert_eq!(target.list.columns, columns);
        assert_eq!(target.company, CompanyStyle::preset(Density::Slim));
        let row = target.list.clone();
        CopyToAll::Header.apply(&mut state, &[a, b]);
        let target = &state.preferences.lists[&id];
        assert_eq!(target.list, row);
        assert_eq!(target.company.identity, state.look.company.identity);
        assert!(target.company.chart);
        assert_eq!(
            target.company.sections,
            CompanyStyle::preset(Density::Slim).sections
        );
    }

    #[test]
    fn a_column_move_preserves_hidden_neighbours_and_every_format() {
        let mut list = ListStyle::preset(Density::Slim);
        let mut previous = list.columns.clone();
        previous[4].decimals = Some(7);
        list.columns.clone_from(&previous);
        move_field(&mut list, previous[4].field, previous[0].field);
        assert_eq!(list.columns[0], previous[4]);
        assert_eq!(&list.columns[1..5], &previous[..4]);
        move_field(&mut list, previous[4].field, previous[3].field);
        assert_eq!(list.columns, previous);
    }

    #[test]
    fn custom_sort_has_the_same_three_click_cycle_and_yields_to_a_builtin() {
        let mut state = WatchlistSidebarState::default();
        let list = Watchlist::new("Prices");
        let mut actions = Vec::new();
        for expected in [Some(false), Some(true), None] {
            state.sort(&list, Some(Field::Bid), None, &mut actions);
            assert_eq!(state.extra_sort(&list).map(|(_, up)| up), expected);
        }
        assert!(matches!(
            actions.pop(),
            Some(WatchlistAction::SetSort {
                sort: WatchlistSort::MANUAL,
                ..
            })
        ));
        state.sort(&list, Some(Field::Note), None, &mut actions);
        assert!(state.extra_sort(&list).unwrap().1);
        state.sort(&list, None, None, &mut actions);
        assert!(state.extra_sort(&list).is_none());
        assert!(matches!(
            actions.pop(),
            Some(WatchlistAction::SetSort {
                sort: WatchlistSort {
                    key: Key::Symbol,
                    ascending: true
                },
                ..
            })
        ));
    }
}
