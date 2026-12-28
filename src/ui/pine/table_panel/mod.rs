//! One dock for the workspace's Pine tables. Only the selected table is measured
//! and painted. Text export is on demand and uses the original grid coordinates.
use super::chart_render;
use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::{kit, theme};
use eframe::egui::{self, Id, Ui, vec2};
use local_charts_pine::outputs::TableOutput;

type Key = (u64, u64);
const ACTION: f32 = 28.;
const GAP: f32 = 6.;
const COPY_LIMIT: usize = 4 * 1024 * 1024;

pub(crate) struct Entry<'a> {
    pub key: Key,
    pub name: String,
    pub tables: Result<&'a [TableOutput], &'a str>,
}

fn selection(workspace: u64) -> Id {
    Id::unique(("pine-table-selection", workspace))
}

pub(crate) fn select(ctx: &egui::Context, workspace: u64, key: Key) {
    ctx.data_mut(|data| data.insert_temp(selection(workspace), key));
}

pub(crate) fn show(ui: &mut Ui, workspace: u64, entries: &[Entry<'_>]) -> Option<Key> {
    let first = entries.first()?;
    let id = selection(workspace);
    let chosen = ui
        .data(|data| data.get_temp::<Key>(id))
        .unwrap_or(first.key);
    let index = entries
        .iter()
        .position(|entry| entry.key == chosen)
        .unwrap_or(0);
    let available = ui.available_height();
    let maximum = (available * 0.46).max(72.);
    let mut restore = None;
    egui::Panel::bottom(id.with("panel"))
        .resizable(true)
        .min_size(72.)
        .max_size(maximum)
        .default_size(186_f32.min(maximum))
        .frame(
            egui::Frame::new()
                .fill(theme::chrome())
                .inner_margin(egui::Margin::symmetric(10, 6)),
        )
        .show(ui, |ui| {
            // Even an empty or loading script must claim the resizable panel's
            // height. Otherwise egui remembers only the toolbar plus one line
            // and the next ready table opens cropped to its header.
            ui.set_min_height(ui.available_height());
            let mut pick = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                let labels: Vec<_> = entries.iter().map(|entry| entry.name.clone()).collect();
                let copy = tr!("Copy table");
                let back = tr!("Move tables to chart");
                let button_widths = kit::push_button_width(ui, Some(Icon::CopyDoc), copy)
                    + kit::push_button_width(ui, Some(Icon::ChartLine), back);
                let compact = ui.available_width() < button_widths + 310.;
                let actions = if compact { 2. * ACTION } else { button_widths };
                let fields = (ui.available_width() - actions - GAP * 2.).max(1.);
                let has_many = entries[index].tables.is_ok_and(|tables| {
                    tables
                        .iter()
                        .filter(|table| !table.cells.is_empty())
                        .take(2)
                        .count()
                        > 1
                });
                let table_width = if has_many {
                    (fields * 0.36).min(136.)
                } else {
                    0.
                };
                let source_width = (fields - table_width - if has_many { GAP } else { 0. }).max(1.);
                if let Some(next) =
                    kit::menu_picker(ui, source_width, &labels, index, labels.len() > 1)
                {
                    // Resize the table selector on the next frame, when this source is current.
                    select(ui.ctx(), workspace, entries[next].key);
                    ui.ctx().request_repaint();
                }
                let entry = &entries[index];
                let source_id = id.with(entry.key);
                let tables: Vec<_> = entry
                    .tables
                    .unwrap_or_default()
                    .iter()
                    .filter(|table| !table.cells.is_empty())
                    .collect();
                let mut selected = ui
                    .data(|data| data.get_temp::<usize>(source_id))
                    .unwrap_or_default();
                selected = selected.min(tables.len().saturating_sub(1));
                if has_many {
                    let items: Vec<_> = (1..=tables.len())
                        .map(|number| tr!("Table {number}", number = number))
                        .collect();
                    if let Some(next) = kit::menu_picker(ui, table_width, &items, selected, true) {
                        selected = next;
                        ui.data_mut(|data| data.insert_temp(source_id, next));
                    }
                }
                pick = tables.get(selected).copied();
                let supported = pick.is_some_and(chart_render::table_supported);
                let copy_id = source_id.with(("copy", selected));
                let now = ui.input(|input| input.time);
                let copied = ui
                    .data(|data| data.get_temp::<f64>(copy_id))
                    .is_some_and(|until| until > now);
                if action(
                    ui,
                    copy_id,
                    if copied { Icon::Check } else { Icon::CopyDoc },
                    copy,
                    compact,
                    supported,
                ) && let Some(table) = pick
                {
                    if let Some(text) = tsv(table) {
                        ui.ctx().copy_text(text);
                        ui.data_mut(|data| {
                            data.insert_temp(copy_id, now + 1.5);
                            data.remove::<usize>(source_id.with("copy-failed"));
                        });
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(1510));
                    } else {
                        ui.data_mut(|data| {
                            data.insert_temp(source_id.with("copy-failed"), table.id)
                        });
                    }
                }
                if action(
                    ui,
                    source_id.with("back"),
                    Icon::ChartLine,
                    back,
                    compact,
                    true,
                ) {
                    restore = Some(entry.key);
                }
            });
            let entry = &entries[index];
            let source_id = id.with(entry.key);
            if let Some(table) = pick {
                if !chart_render::table_supported(table) {
                    ui.label(tr!(
                        "This table is too large to display. Reduce the number of rows or columns."
                    ));
                    return;
                }
                if ui.data(|data| data.get_temp::<usize>(source_id.with("copy-failed")))
                    == Some(table.id)
                {
                    ui.label(tr!("This table exceeds the 4 MB copy limit."));
                }
                paint(ui, source_id.with(table.id), table);
            } else {
                ui.label(
                    egui::RichText::new(
                        entry
                            .tables
                            .err()
                            .unwrap_or_else(|| tr!("No data available")),
                    )
                    .color(theme::text_secondary()),
                );
            }
        });
    restore
}

fn action(ui: &mut Ui, id: Id, icon: Icon, title: &str, compact: bool, enabled: bool) -> bool {
    if compact {
        let (_, rect) = ui.allocate_space(vec2(ACTION, ACTION));
        kit::hover_button(ui, rect, id.with("action"), icon, title, true, enabled).clicked()
    } else {
        kit::push_button(ui, Some(icon), title, enabled).clicked()
    }
}

fn paint(ui: &mut Ui, id: Id, table: &TableOutput) {
    let size = ui.available_size();
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .min_scrolled_height(0.)
        .min_scrolled_width(0.)
        .show(ui, |ui| {
            let layout = chart_render::table_layout(ui.painter(), table, size);
            let (rect, response) = ui.allocate_exact_size(layout.size(), egui::Sense::hover());
            chart_render::draw_table(ui.painter(), table, &layout, rect.min);
            if let Some(pointer) = response.hover_pos()
                && let Some(text) = table.cells.iter().find_map(|cell| {
                    let tooltip = cell.tooltip.as_deref()?;
                    layout
                        .rect_of(cell, rect.min)
                        .contains(pointer)
                        .then_some(tooltip)
                })
            {
                response.on_hover_text(text);
            }
        });
}

/// The origin of a merged cell owns the text. Other columns stay empty, as do
/// sparse rows. Quote embedded separators and line breaks for spreadsheet paste.
fn tsv(table: &TableOutput) -> Option<String> {
    if !chart_render::table_supported(table) {
        return None;
    }
    let mut values = vec![""; table.rows * table.columns];
    for cell in &table.cells {
        if cell.row < table.rows && cell.column < table.columns {
            values[cell.row * table.columns + cell.column] = &cell.text;
        }
    }
    let mut text = String::new();
    for (index, value) in values.into_iter().enumerate() {
        if index != 0 {
            text.push(if index % table.columns == 0 {
                '\n'
            } else {
                '\t'
            });
        }
        let quoted = value.contains(['"', '\t', '\r', '\n']);
        let added = if quoted {
            2 + value.matches('"').count()
        } else {
            0
        };
        if text.len() + value.len() + added > COPY_LIMIT {
            return None;
        }
        if quoted {
            text.push('"');
            text.push_str(&value.replace('"', "\"\""));
            text.push('"');
        } else {
            text.push_str(value);
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests;
