//! The sidebar's rows, with drag reorder and its insertion line, and the empty state.

use super::menus::{instrument_menu, menu_width, section_menu, submenu_width};
use super::{
    Drag, WatchlistAction, WatchlistSidebarInput, WatchlistSidebarState, centered_message,
};
use crate::ui::kit::focus::keys_reach;

use crate::i18n::tr;
use crate::model::watchlist;
use crate::model::watchlist::layout::Row;
use crate::model::watchlist::{Watchlist, WatchlistSortKey};
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::theme;
use crate::ui::watchlist::grid::Grid;
use crate::ui::watchlist::rows::{self, RowStyle};
use crate::ui::watchlist::style::{self, LEADING_INSET, TRAILING_INSET};
use eframe::egui::{self, Pos2, Rect, Sense, Stroke, Vec2};

/// Only a visible heading asks for breadth. Reuse its result for an
/// unchanged section and quote revision. These reads are from the quote
/// book and never add a symbol to quote demand.
#[derive(Default)]
pub(super) struct DayBars {
    revision: Option<(u64, u64)>,
    counts: std::collections::HashMap<watchlist::EntryId, SectionDay>,
}

#[derive(Default)]
struct SectionDay {
    breadth: rows::Breadth,
    charted: Vec<(super::InstrumentId, super::WatchlistQuote)>,
}

impl DayBars {
    pub(super) fn read(
        &mut self,
        plan: &super::plan::Plan,
        index: usize,
        list: &Watchlist,
        filter: &watchlist::layout::Filter,
        input: &WatchlistSidebarInput,
    ) -> Option<rows::Breadth> {
        let Row::Section { section, count } = &plan.rows[index] else {
            return None;
        };
        if *count == 0 {
            return None;
        }
        let revision = input
            .extra
            .revision
            .map(|revision| (plan.generation, revision.quotes));
        if revision.is_none() || self.revision != revision {
            self.revision = revision;
            self.counts.clear();
        }
        // A chart price can lapse or return without a new quote. As in the
        // sort plan, recheck only those markets while the book is unchanged.
        if self.counts.get(&section.id).is_some_and(|day| {
            day.charted
                .iter()
                .any(|(id, quote)| (input.quote)(id).as_ref() != Some(quote))
        }) {
            self.counts.remove(&section.id);
        }
        let day = self.counts.entry(section.id).or_insert_with(|| {
            let mut day = SectionDay::default();
            let mut observe = |item: &watchlist::WatchlistInstrument| {
                if item.card.is_some() {
                    return;
                }
                let id = &item.instrument;
                let quote = (input.quote)(id);
                day.breadth.observe(quote.as_ref());
                if let Some(quote) = quote
                    && input.extra.charted.is_some_and(|has_chart| has_chart(id))
                {
                    day.charted.push((id.clone(), quote));
                }
            };
            // The filtered plan spans page boundaries. A collapsed section
            // has no rows in it, so use the same filter on its stored members.
            if section.is_collapsed {
                for item in list
                    .entries
                    .iter()
                    .skip_while(|e| e.id() != section.id)
                    .skip(1)
                    .map_while(|e| e.instrument())
                    .filter(|item| watchlist::layout::matches(item, filter, input.flags))
                {
                    observe(item);
                }
            } else {
                for row in plan.rows[index + 1..].iter().take(*count) {
                    if let Row::Instrument { item, .. } = row {
                        observe(item);
                    }
                }
            }
            day
        });
        let bar = day.breadth;
        (bar.up + bar.down > 0).then_some(bar)
    }
}

pub(super) fn content(
    ui: &mut egui::Ui,
    state: &mut WatchlistSidebarState,
    input: &WatchlistSidebarInput,
    list: &Watchlist,
    plan: &super::plan::Plan,
    range: std::ops::Range<usize>,
    actions: &mut Vec<WatchlistAction>,
) -> std::ops::Range<usize> {
    let all = &plan.rows;
    let rows = &all[range.clone()];
    if rows.is_empty() {
        empty_state(ui, state, input, list, actions);
        return range;
    }
    let grid = Grid::new(&state.look.list, ui.available_width() - style::SCROLL_BAR);
    state.columns.actions |= state.look.list.identity.dividend;
    state.columns.filings |= state.look.list.identity.earnings;
    for cell in &grid.cells {
        state.columns.include(cell.column);
    }
    if let Some((column, _)) = state.extra_sort(list) {
        state.columns.include(column);
        state.sorting.include(column);
    }
    super::editor::headings(ui, state, list, input, &grid, actions);
    let scroll_to = browse_rows(ui, state, rows, actions);
    // Order on screen is the stored order only in Manual with no filter.
    let derived_order = list.display.sort.key != WatchlistSortKey::Manual
        || state.extra_sort(list).is_some()
        || state.filter.is_active();
    // A sorted list in pages is one sequence over all its symbols, without sections.
    let unsectioned = list.display.pages.enabled
        && (state.extra_sort(list).is_some() || list.display.sort.key != WatchlistSortKey::Manual);
    let mut rects: Vec<Rect> = Vec::new();
    let mut drop_requested = false;
    let mut drag_started = None;
    // A hairline parts two symbol rows unless either is lit (selected or hovered), so a lit
    // row's rounded fill never sits against a line.
    let mut previous_symbol_unlit = false;

    style::scroll_bars(ui);
    let continuation = match rows.first() {
        Some(Row::Instrument {
            section_id: Some(id),
            ..
        }) => list.sections().find(|s| s.id == *id),
        _ => None,
    };
    let heading = if continuation.is_some() { 20.0 } else { 0.0 };
    let offset = |i| heading + plan.offsets[i] - plan.offsets[range.start];
    let mut drawn = range.start..range.start;
    let height = state.look.list.height();
    let mut area = egui::ScrollArea::vertical()
        .id_salt((
            ui.ctx().viewport_id(),
            "watchlist-rows",
            list.id,
            state.navigation.index,
        ))
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
    if let Some((key, fraction, old)) = state.navigation.anchor
        && old != height
        && let Some(index) = rows.iter().position(|row| row.entry_id() == Some(key))
    {
        let i = range.start + index;
        area = area.vertical_scroll_offset(offset(i) + fraction * (offset(i + 1) - offset(i)));
    }
    let scroll = area.show_viewport(ui, |ui, view| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let origin = ui.max_rect().min;
        let width = ui.available_width();
        let rect_at = |i| {
            Rect::from_min_size(
                origin + Vec2::new(0.0, offset(i)),
                Vec2::new(width, offset(i + 1) - offset(i)),
            )
        };
        ui.set_min_height(offset(range.end));
        if let Some(section) = continuation
            && view.top() < heading
        {
            let words = kit::galley(
                ui,
                &section.title,
                kit::size::CAPTION,
                kit::MEDIUM,
                theme::text_secondary(),
                width - 16.0,
            );
            ui.painter().galley(
                origin + Vec2::new(LEADING_INSET, 3.0),
                words,
                theme::text_secondary(),
            );
        }
        if let Some(id) = scroll_to
            && let Some(index) = rows.iter().position(|r| r.entry_id() == Some(id))
        {
            ui.scroll_to_rect(rect_at(range.start + index), None);
        }
        drawn = plan.visible(range.clone(), view.top() - heading, view.bottom() - heading);
        state.navigation.anchor = drawn.clone().find_map(|i| {
            all[i].entry_id().map(|id| {
                (
                    id,
                    (view.top() - offset(i)) / (offset(i + 1) - offset(i)),
                    height,
                )
            })
        });
        // Hidden rows on this page can warm their logos, but are not quote demand.
        if state.look.list.identity.logo && state.hidden_logos.due(ui) {
            for index in (range.start..drawn.start).chain(drawn.end..range.end) {
                if let Row::Instrument { item, .. } = &all[index] {
                    rows::request_logo(ui, rect_at(index), item, &state.look.list);
                }
            }
        }
        // Focus, open menus and a drag can belong to a row that scrolled out of view.
        // Also keep the last two rows for Shift+Tab into a list ending in an empty section.
        let every_row =
            scroll_to.is_some() || state.drag.is_some() || kit::scroll::needs_hidden_rows(ui);
        let interactive = if every_row {
            range.clone()
        } else {
            drawn.clone()
        };
        // In a keyboard frame every row is registered, including the ones off screen.
        let arrow = ui.input(|input| {
            input.events.iter().rev().find_map(|event| match event {
                egui::Event::Key {
                    key: key @ (egui::Key::ArrowUp | egui::Key::ArrowDown),
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                    ..
                } => Some(*key),
                _ => None,
            })
        });
        let mut stops = Vec::new();
        let tail = interactive.end.max(range.end.saturating_sub(2));
        let mut next = range.start;
        for index in interactive.chain(tail..range.end) {
            // Each child takes one auto id, including rows we skipped.
            ui.skip_ahead_auto_ids(index - next);
            next = index + 1;
            if index == drawn.start {
                previous_symbol_unlit = false;
            }
            let row = &all[index];
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("row", row.entry_id(), row.owning_section_id()))
                    .max_rect(rect_at(index)),
            );
            let ui = &mut child;
            let dragged = state
                .drag
                .as_ref()
                .is_some_and(|drag| row.entry_id() == Some(drag.entry));
            let mut symbol_unlit = false;
            let response = match row {
                Row::Section { section, count } => {
                    let breadth = if state.look.list.day_bar && drawn.contains(&index) {
                        state.day_bars.read(plan, index, list, &state.filter, input)
                    } else {
                        None
                    };
                    let response = rows::section_row(
                        ui,
                        section,
                        *count,
                        dragged,
                        state.look.list.section_count,
                        breadth,
                    );
                    if response.clicked() {
                        actions.push(WatchlistAction::SetSectionCollapsed {
                            list: list.id,
                            section: section.id,
                            collapsed: !section.is_collapsed,
                        });
                    }
                    let button = kit::hover_button(
                        ui,
                        Rect::from_center_size(
                            response.rect.right_center() - Vec2::new(16.0, 0.0),
                            Vec2::splat(22.0),
                        ),
                        response.id.with("menu"),
                        Icon::Ellipsis,
                        &tr!("Actions for {name}", name = section.title),
                        true,
                        true,
                    );
                    if arrow.is_some() {
                        stops.push([response.id, button.id]);
                    }
                    kit::menu_popup(&button)
                        .width(submenu_width(ui, &button))
                        .show(|ui| {
                            section_menu(
                                ui,
                                state,
                                list,
                                section.id,
                                &section.title,
                                section.is_collapsed,
                                actions,
                            );
                        });
                    let width = submenu_width(ui, &response);
                    kit::context_popup(&response).width(width).show(|ui| {
                        section_menu(
                            ui,
                            state,
                            list,
                            section.id,
                            &section.title,
                            section.is_collapsed,
                            actions,
                        );
                    });
                    response
                }
                Row::Instrument { item, .. } => {
                    let selected = state
                        .group
                        .contains(state.selected_entry.as_ref(), &item.id);
                    let style = RowStyle {
                        list: &state.look.list,
                        grid: &grid,
                        input,
                        pages: list.display.pages.enabled,
                        sort: list.display.sort.key,
                        selected,
                        dragged,
                        divider: previous_symbol_unlit,
                    };
                    let response = rows::instrument_row(ui, item, &style);
                    symbol_unlit = !selected && !response.hovered();
                    let more_rect = rows::action_rect(response.rect, &state.look.list);
                    let more = ui.interact(
                        more_rect,
                        kit::child_button_id(response.id, "more"),
                        Sense::click(),
                    );
                    let more = crate::ui::accessibility::label(
                        more,
                        tr!("Actions for {name}", name = item.shown_name()),
                    );
                    if arrow.is_some() {
                        stops.push([response.id, more.id]);
                    }
                    let popup = kit::menu_popup(&more).width(menu_width(ui, &more));
                    let open = popup.is_open();
                    let logo = state.look.list.identity.logo;
                    if !logo || response.hovered() || more.hovered() || more.has_focus() || open {
                        if logo {
                            ui.painter().rect_filled(more_rect, 6.0, theme::chrome());
                        }
                        if open || more.is_pointer_button_down_on() {
                            ui.painter().rect_filled(more_rect, 6.0, theme::ink(26));
                        } else if more.hovered() {
                            ui.painter().rect_filled(more_rect, 6.0, theme::ink(14));
                        }
                        rows::action_icon(ui, more_rect);
                    }
                    if scroll_to == Some(item.id) {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() && !more.clicked() {
                        if ui.input(|i| i.modifiers.command) {
                            state.group.toggle(&mut state.selected_entry, item.id);
                            state.keys_armed = state.selected_entry.is_some();
                        } else {
                            state.select_entry(item.id);
                            actions.push(WatchlistAction::Open(item.clone()));
                        }
                    }
                    popup.show(|ui| instrument_menu(ui, state, input, list, item, actions));
                    let width = menu_width(ui, &response);
                    kit::context_popup(&response)
                        .width(width)
                        .show(|ui| instrument_menu(ui, state, input, list, item, actions));
                    response
                }
                Row::EmptySection { .. } => rows::empty_section_row(ui),
            };
            previous_symbol_unlit = symbol_unlit;
            if drawn.contains(&index) {
                rects.push(response.rect);
            }

            // Without sections on screen a sorted row has nowhere to go.
            if row.entry_id().is_some() && !unsectioned {
                if response.drag_started() {
                    drag_started = row.entry_id();
                }
                if response.drag_stopped() {
                    drop_requested = true;
                }
            }
        }
        if let Some(key) = arrow {
            move_row_focus(ui, &stops, key);
        }
    });

    state.navigation.scroll = Some((
        scroll.inner_rect,
        scroll.state.clamped_offset().y <= 0.5,
        scroll.state.clamped_offset().y + scroll.inner_rect.height() >= scroll.content_size.y - 0.5,
    ));
    if let Some(entry) = drag_started {
        state.drag = Some(Drag { entry });
    }
    if let Some(drag) = &state.drag {
        let pointer = ui.input(|input| input.pointer.latest_pos());
        let destination = pointer.map(|pointer| insertion_index(&rects, pointer.y));
        if let Some(destination) = destination {
            paint_insertion_line(ui, &rects, destination);
        }
        // The original row may be on another page now or have moved in a live sort.
        if drop_requested || ui.input(|i| !i.pointer.primary_down()) {
            // Wherever the line is drawn, letting go moves the row there: above the first row and
            // below the last too.
            if let Some(destination) = destination
                && let Some(source) = all.iter().position(|r| r.entry_id() == Some(drag.entry))
            {
                let destination = drawn.start + destination;
                let dragged_is_symbol = matches!(all.get(source), Some(Row::Instrument { .. }));
                if derived_order && dragged_is_symbol {
                    if let Some(mv) =
                        watchlist::layout::resolve_section_move(all, &[source], destination)
                    {
                        actions.push(WatchlistAction::MoveToSectionByDrop { list: list.id, mv });
                    }
                } else if let Some(mv) =
                    watchlist::layout::resolve_move(all, &[source], destination)
                {
                    actions.push(WatchlistAction::Move { list: list.id, mv });
                }
            }
            state.drag = None;
        }
    }
    // Only a row the person picked and that is drawn can be opened or removed from the keyboard,
    // and not on the frame the filter box lets go of focus (its Enter confirms the filter, not a
    // row).
    if !state.editor.is_open()
        && keys_reach(ui)
        && !kit::focus::any_menu_open(ui.ctx())
        && state.keys_armed
        && !state.filter_blurred
        && let Some(item) = state.selected_entry.and_then(|id| {
            all[drawn.clone()].iter().find_map(|row| match row {
                Row::Instrument { item, .. } if item.id == id => Some(item),
                _ => None,
            })
        })
    {
        if ui.input_mut(|input| crate::ui::shortcut::OPEN_ROW.consume_once(input)) {
            actions.push(WatchlistAction::Open(item.clone()));
        }
        // Only remove a single, deliberately picked row. Selecting a range to
        // flag it must not arm deletion for one arbitrary member of that range.
        if ui.input_mut(|input| crate::ui::shortcut::REMOVE_ROW.consume_once(input))
            && !state.group.multiple()
        {
            actions.push(WatchlistAction::RemoveEntry {
                list: list.id,
                entry: item.id,
            });
            state.selected_entry = None;
            state.disarm();
        }
    }
    drawn
}

/// A row and its Actions button have the same vertical centre and overlap.
/// egui would break that tie by hash map order, which changes when earlier
/// frames skipped hidden rows. Keep focus on the same control in the next row.
fn move_row_focus(ui: &egui::Ui, stops: &[[egui::Id; 2]], key: egui::Key) {
    let Some(focus) = ui.memory(|memory| memory.focused()) else {
        return;
    };
    let Some(index) = stops.iter().position(|pair| pair.contains(&focus)) else {
        return;
    };
    // Let a menu take its own arrows without moving the focus underneath it.
    if kit::focus::any_menu_open(ui.ctx()) {
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        return;
    }
    let next = if key == egui::Key::ArrowUp {
        index.checked_sub(1).and_then(|i| stops.get(i))
    } else {
        stops.get(index + 1)
    };
    if let Some(next) = next {
        let target = next[usize::from(stops[index][1] == focus)];
        ui.memory_mut(|memory| {
            memory.move_focus(egui::FocusDirection::None);
            memory.request_focus(target);
        });
        if let Some(response) = ui.ctx().read_response(target) {
            response.scroll_to_me(None);
        }
    }
}

fn browse_rows(
    ui: &egui::Ui,
    state: &mut WatchlistSidebarState,
    rows: &[Row],
    actions: &mut Vec<WatchlistAction>,
) -> Option<crate::model::watchlist::EntryId> {
    use kit::row_keys::Intent;
    if state.editor.is_open()
        || (!state.keys_armed && !state.browse)
        || !keys_reach(ui)
        || state.filter_blurred
        || kit::focus::any_menu_open(ui.ctx())
    {
        return None;
    }
    let intent = Intent::take(ui, state.keys_armed, true)?;
    let items = rows.iter().filter_map(|row| match row {
        Row::Instrument { item, .. } => Some(item),
        _ => None,
    });
    if intent == Intent::Flag {
        let instruments = items
            .filter(|item| {
                state
                    .group
                    .contains(state.selected_entry.as_ref(), &item.id)
            })
            .map(|item| item.instrument.clone())
            .collect();
        actions.push(WatchlistAction::ToggleFlags(instruments));
        return None;
    }
    let order: Vec<_> = items.clone().map(|item| item.id).collect();
    state.group.apply(intent, &mut state.selected_entry, &order);
    let id = state.selected_entry?;
    state.keys_armed = true;
    if matches!(intent, Intent::Move { extend: false, .. })
        && let Some(item) = items.into_iter().find(|item| item.id == id)
    {
        actions.push(WatchlistAction::Open(item.clone()));
    }
    Some(id)
}

/// The row boundary the pointer is nearest to: before the first row whose middle is
/// below it, or the end.
pub(super) fn insertion_index(rects: &[Rect], pointer_y: f32) -> usize {
    rects
        .iter()
        .position(|rect| rect.center().y > pointer_y)
        .unwrap_or(rects.len())
}

fn paint_insertion_line(ui: &egui::Ui, rects: &[Rect], destination: usize) {
    let Some(first) = rects.first() else {
        return;
    };
    let y = match rects.get(destination) {
        Some(rect) => rect.top(),
        None => rects.last().map_or(first.top(), |rect| rect.bottom()),
    };
    let painter = ui.painter();
    let (left, right) = (first.left() + LEADING_INSET, first.right() - TRAILING_INSET);
    painter.line_segment(
        [Pos2::new(left, y), Pos2::new(right, y)],
        Stroke::new(2.0, theme::text_secondary()),
    );
    painter.circle_filled(Pos2::new(left, y), 3.0, theme::text_secondary());
}

fn empty_state(
    ui: &mut egui::Ui,
    state: &mut WatchlistSidebarState,
    input: &WatchlistSidebarInput,
    list: &Watchlist,
    actions: &mut Vec<WatchlistAction>,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.filter.is_active() {
                centered_message(
                    ui,
                    Icon::Magnifier,
                    tr!("No Matches"),
                    &tr!("Nothing in {name} matches this filter.", name = list.name),
                );
                ui.vertical_centered(|ui| {
                    if kit::sheet_button(ui, tr!("Clear Filter"), false, true).clicked() {
                        state.clear_filter();
                    }
                });
                return;
            }
            ui.add_space(28.0);
            ui.vertical_centered(|ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::splat(23.0), Sense::hover());
                icons::paint(ui.painter(), icon, Icon::Watchlist, theme::text_secondary());
                ui.add_space(8.0);
                ui.label(kit::text(
                    tr!("Start a watchlist"),
                    15.0,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.add_space(4.0);
                ui.label(kit::text(
                    tr!(
                        "Search for a market, import symbols or add a chart you already have open."
                    ),
                    12.0,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
                ui.add_space(12.0);
                if kit::sheet_button(ui, tr!("Add Symbol"), true, true).clicked() {
                    actions.push(WatchlistAction::AddSymbol {
                        list: Some(list.id),
                    });
                }
                ui.add_space(4.0);
                if kit::sheet_button(ui, tr!("Import Symbols…"), false, true).clicked() {
                    state.import_text = Some(String::new());
                    state.import_error = None;
                    actions.push(WatchlistAction::BeginImport);
                }
            });
            if input.extra.charts.is_empty() {
                return;
            }
            kit::field_title(ui, tr!("Open in this workspace"));
            for item in input.extra.charts {
                let (r, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                let response = crate::ui::accessibility::label(
                    response,
                    tr!("Add {name}", name = item.shown_name()),
                );
                if response.hovered() {
                    ui.painter().rect_filled(r, 0.0, kit::primary(0.05));
                }
                rows::paint_logo(
                    ui,
                    ui.painter(),
                    Rect::from_center_size(
                        r.left_center() + Vec2::new(19.0, 0.0),
                        Vec2::splat(18.0),
                    ),
                    item,
                    1.0,
                );
                let words = kit::galley(
                    ui,
                    &item.label,
                    kit::size::CALLOUT,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                    r.width() - 68.0,
                );
                ui.painter().galley(
                    r.left_center() + Vec2::new(36.0, -words.size().y / 2.0),
                    words,
                    theme::text_primary(),
                );
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(
                        r.right_center() - Vec2::new(16.0, 0.0),
                        Vec2::splat(12.0),
                    ),
                    Icon::WatchlistAdd,
                    theme::text_secondary(),
                );
                if response.clicked() {
                    actions.push(WatchlistAction::AddToList {
                        list: list.id,
                        item: item.clone(),
                    });
                }
            }
        });
}
