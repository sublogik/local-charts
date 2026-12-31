//! The small slot shows the same choices one level down.
use super::*;

pub(super) fn compact(
    ui: &mut Ui,
    filter: &mut Filter,
    sel: &mut Selection,
    s: &Snapshot,
    enabled: bool,
    width: f32,
) {
    let title = tr!("Filters");
    let w =
        (kit::push_button_width(ui, None, title) + 10.).min((ui.available_width() - 106.).max(62.));
    let r = kit::picker_trigger(ui, w, 24., Some(title), "", true);
    if !wants_menu(ui, &r) {
        return;
    }
    if r.clicked() || !enabled && matches!(filter, Filter::Strikes | Filter::Exchange) {
        *filter = Filter::Menu;
    }
    // At 320 pt two fitted popups would obscure one another. Keep Back
    // above the scroller so a long list can never trap the user.
    let popup = kit::menu_popup(&r)
        .align(egui::RectAlign::BOTTOM_START)
        .gap(4.);
    kit::show_popup(&r, popup, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        match *filter {
            Filter::Strikes => strike_menu(ui, sel, Menu::Compact(filter)),
            Filter::Exchange => route_menu(ui, sel, s, Menu::Compact(filter)),
            Filter::Columns => column_menu(
                ui,
                sel,
                width,
                table::timed(s),
                s.mode == PanelMode::Analysis,
                Menu::Compact(filter),
            ),
            Filter::Menu => {
                let labels = [tr!("Strikes"), tr!("Exchange"), tr!("Columns")];
                kit::menu_fit(ui, &labels);
                for (label, (child, ok)) in labels.into_iter().zip([
                    (Filter::Strikes, enabled),
                    (Filter::Exchange, enabled && sel.expiry.is_some()),
                    (Filter::Columns, true),
                ]) {
                    if kit::menu_row(
                        ui,
                        kit::MenuRow {
                            reserve_icon: false,
                            chevron: true,
                            enabled: ok,
                            ..kit::MenuRow::new(label)
                        },
                    )
                    .clicked()
                    {
                        *filter = child;
                    }
                }
            }
        }
    });
}

enum Menu<'a> {
    Direct(&'a Response),
    Compact(&'a mut Filter),
}

impl Menu<'_> {
    fn show(
        self,
        ui: &mut Ui,
        align: egui::RectAlign,
        labels: &[impl AsRef<str>],
        draw: impl FnOnce(&mut Ui, f32),
    ) {
        match self {
            Self::Direct(r) => {
                kit::fitted_menu(ui, r, align, labels, |ui| draw(ui, 0.));
            }
            Self::Compact(filter) => {
                let back = tr!("Back");
                let labels = labels
                    .iter()
                    .map(|v| v.as_ref())
                    .chain([back])
                    .collect::<Vec<_>>();
                kit::menu_fit(ui, &labels);
                ui.set_width(
                    ui.available_width()
                        .min((ui.ctx().content_rect().width() - 16.).max(1.)),
                );
                if kit::menu_row(
                    ui,
                    kit::MenuRow {
                        icon: Some(Icon::ChevronLeft),
                        ..kit::MenuRow::new(back)
                    },
                )
                .clicked()
                {
                    *filter = Filter::Menu;
                    return;
                }
                kit::menu_separator(ui);
                draw(ui, 34.);
            }
        }
    }
}

const COUNTS: [Option<usize>; 5] = [Some(6), Some(10), Some(20), Some(40), None];
fn counts() -> [&'static str; 5] {
    ["6", "10", "20", "40", tr!("All")]
}

pub(super) fn strikes(ui: &mut Ui, sel: &mut Selection, enabled: bool, wide: bool) {
    let current = counts()[COUNTS.iter().position(|v| *v == sel.strikes).unwrap_or(4)];
    let width = if wide { 102. } else { 53. };
    let full = tr!("Strikes {value}", value = current);
    let response = kit::picker_trigger(
        ui,
        width,
        24.,
        Some(if wide { &full } else { current }),
        "",
        enabled,
    )
    .on_hover_text(tr!("Strikes"));
    if enabled && wants_menu(ui, &response) {
        strike_menu(ui, sel, Menu::Direct(&response));
    }
}

fn strike_menu(ui: &mut Ui, sel: &mut Selection, r: Menu<'_>) {
    let labels = counts();
    r.show(ui, egui::RectAlign::BOTTOM_START, &labels, |ui, _| {
        for (label, value) in labels.iter().zip(COUNTS) {
            if marked(ui, label, value == sel.strikes, true) {
                sel.strikes = value;
                sel.first = None;
                ui.close();
            }
        }
    });
}

pub(super) fn route(ui: &mut Ui, sel: &mut Selection, s: &Snapshot, enabled: bool, wide: bool) {
    let response = if wide {
        let name = sel.expiry.as_ref().map(|e| e.series.exchange.as_ref());
        kit::picker_trigger(
            ui,
            99.,
            24.,
            name,
            tr!("Exchange"),
            enabled && name.is_some(),
        )
    } else {
        icon(
            ui,
            Icon::Exchange,
            tr!("Exchange"),
            enabled && sel.expiry.is_some(),
        )
    };
    if enabled && wants_menu(ui, &response) {
        route_menu(ui, sel, s, Menu::Direct(&response));
    }
}

fn route_menu(ui: &mut Ui, sel: &mut Selection, s: &Snapshot, r: Menu<'_>) {
    let mut choices = Vec::new();
    for e in s.available() {
        if choices
            .last()
            .is_none_or(|old: &&Expiry| old.series != e.series)
        {
            choices.push(e);
        }
    }
    let labels = choices
        .iter()
        .map(|e| {
            format!(
                "{} · {} × {}",
                e.series.exchange, e.series.class, e.series.multiplier
            )
        })
        .collect::<Vec<_>>();
    r.show(ui, egui::RectAlign::BOTTOM_START, &labels, |ui, pinned| {
        menu_list(ui, pinned).show(ui, |ui| {
            for (first, label) in choices.iter().zip(&labels) {
                let selected = sel
                    .expiry
                    .as_ref()
                    .is_some_and(|e| e.series == first.series);
                if marked(ui, label, selected, true) {
                    let same_day = sel.expiry.as_ref().and_then(|e| {
                        let dates = s.dates(&first.series);
                        dates
                            .binary_search_by_key(&e.day, |d| d.day)
                            .ok()
                            .map(|i| &dates[i])
                    });
                    sel.select(Some(same_day.unwrap_or(first).clone()));
                    ui.close();
                }
            }
        });
    });
}

pub(super) fn columns(
    ui: &mut Ui,
    sel: &mut Selection,
    wide: bool,
    width: f32,
    timed: bool,
    analysis: bool,
) {
    let r = if wide {
        kit::push_button(ui, Some(Icon::SplitColumns), tr!("Columns"), true)
    } else {
        icon(ui, Icon::SplitColumns, tr!("Columns"), true)
    };
    if wants_menu(ui, &r) {
        column_menu(ui, sel, width, timed, analysis, Menu::Direct(&r));
    }
}

fn column_menu(
    ui: &mut Ui,
    sel: &mut Selection,
    width: f32,
    timed: bool,
    analysis: bool,
    r: Menu<'_>,
) {
    let cols: &[Column] = if analysis {
        &Column::ALL
    } else {
        &Column::BROKER_ALL
    };
    let col_labels: Vec<&'static str> = cols.iter().copied().map(words::column).collect();
    let preset_labels = ColumnPreset::ALL.map(words::preset);
    let mut labels: Vec<&str> = col_labels.clone();
    if analysis {
        labels.extend(preset_labels);
        labels.push(tr!("Presets"));
    }
    labels.push(tr!("Reset"));
    r.show(ui, egui::RectAlign::BOTTOM_END, &labels, |ui, pinned| {
        if analysis {
            kit::menu_heading(ui, tr!("Presets"));
            for (preset, label) in ColumnPreset::ALL.into_iter().zip(preset_labels) {
                let active = sel.columns == preset.columns();
                if marked(ui, label, active, true) {
                    sel.columns = preset.columns().to_vec();
                    ui.close();
                }
            }
        }
        if marked(ui, tr!("Reset"), false, !sel.columns.is_empty()) {
            sel.columns.clear();
            ui.close();
        }
        kit::menu_separator(ui);
        let arrow_room = if analysis && !sel.columns.is_empty() {
            42.
        } else {
            0.
        };
        let extra_pinned = if analysis { 150. } else { 34. };
        menu_list(ui, extra_pinned + pinned).show(ui, |ui| {
            let shown =
                table::shown_columns(sel, effective_sides(sel.sides, width), width, timed).to_vec();
            for (&col, &label) in cols.iter().zip(&col_labels) {
                let required = timed && col == Column::Time;
                let selected = required || shown.contains(&col);
                if arrow_room == 0. {
                    if marked(
                        ui,
                        label,
                        selected,
                        !required && (!selected || shown.len() > 1),
                    ) {
                        if sel.columns.is_empty() {
                            sel.columns = shown.clone();
                        }
                        sel.columns.retain(|c| *c != col);
                        if !selected {
                            sel.columns.insert(0, col);
                        }
                    }
                    continue;
                }
                let pos = sel.columns.iter().position(|c| *c == col);
                let total_w = ui.available_width();
                let (row_rect, _) =
                    ui.allocate_exact_size(vec2(total_w, kit::MENU_ROW_HEIGHT), Sense::hover());
                let main_rect = Rect::from_min_max(
                    row_rect.min,
                    pos2(
                        (row_rect.right() - arrow_room).max(row_rect.left() + 40.),
                        row_rect.bottom(),
                    ),
                );
                let mut main_ui = ui.new_child(egui::UiBuilder::new().max_rect(main_rect));
                if marked(
                    &mut main_ui,
                    label,
                    selected,
                    !required && (!selected || shown.len() > 1),
                ) {
                    if sel.columns.is_empty() {
                        sel.columns = shown.clone();
                    }
                    sel.columns.retain(|c| *c != col);
                    if !selected {
                        sel.columns.insert(0, col);
                    }
                }
                if let Some(i) = pos {
                    let up_rect = Rect::from_min_size(
                        pos2(row_rect.right() - 40., row_rect.top() + 1.),
                        vec2(19., kit::MENU_ROW_HEIGHT - 2.),
                    );
                    let down_rect = Rect::from_min_size(
                        pos2(row_rect.right() - 20., row_rect.top() + 1.),
                        vec2(19., kit::MENU_ROW_HEIGHT - 2.),
                    );
                    if kit::hover_button(
                        ui,
                        up_rect,
                        kit::child_button_id(ui.scope_id(), ("col-up", col)),
                        Icon::ArrowUp,
                        tr!("Move column up"),
                        true,
                        i > 0,
                    )
                    .clicked()
                    {
                        sel.columns.swap(i, i - 1);
                    }
                    if kit::hover_button(
                        ui,
                        down_rect,
                        kit::child_button_id(ui.scope_id(), ("col-down", col)),
                        Icon::ArrowDown,
                        tr!("Move column down"),
                        true,
                        i + 1 < sel.columns.len(),
                    )
                    .clicked()
                    {
                        sel.columns.swap(i, i + 1);
                    }
                }
            }
        });
    });
}
