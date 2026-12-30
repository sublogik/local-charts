//! Per-list view choices and navigation over the filtered, ordered rows.
use super::{WatchlistAction, WatchlistSidebarState};
use crate::model::watchlist::layout::Filter;
use crate::model::watchlist::{EntryId, PageSettings, Watchlist, WatchlistSort};
use crate::ui::icons::Icon;
use crate::ui::kit;
use eframe::egui::containers::menu::{MenuConfig, MenuState, SubMenu};
use eframe::egui::{self, Rect, Ui};
use std::ops::Range;

pub(super) fn settings(
    ui: &mut Ui,
    label: &str,
    list: &Watchlist,
    actions: &mut Vec<WatchlistAction>,
) {
    let width = kit::pages::choices_width(ui);
    // A normal submenu closes on the first click, before the size field
    // can accept any typing. Only the choices should close this one.
    let id = SubMenu::id_from_widget_id(ui.next_auto_id());
    let focused = MenuState::from_ui(ui, |state, _| state.open_item == Some(id));
    let trigger = kit::menu_row(
        ui,
        kit::MenuRow {
            icon: Some(Icon::Sliders),
            chevron: true,
            focused,
            ..kit::MenuRow::new(label)
        },
    );
    let config = MenuConfig::find(ui).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let mut chosen = None;
    SubMenu::new().config(config).show(ui, &trigger, |ui| {
        ui.set_width(width);
        kit::menu_scope(ui, width);
        ui.style_mut().explanation_tooltips = false;
        chosen = kit::pages::choices(ui, list.display.pages);
    });
    if let Some(pages) = chosen {
        actions.push(WatchlistAction::SetPages {
            list: list.id,
            pages,
        });
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    view: Option<(EntryId, PageSettings, WatchlistSort, Filter)>,
    pub index: usize,
    pub anchor: Option<(EntryId, f32, f32)>,
    extra: Option<(crate::ui::watchlist::appearance::Field, bool)>,
    // Only turn at the boundary. A tall page still scrolls normally.
    pub scroll: Option<(Rect, bool, bool)>,
    last_wheel: Option<f64>,
}

impl Navigation {
    fn wheel(&mut self, ui: &Ui) -> isize {
        let Some((area, top, bottom)) = self.scroll else {
            return 0;
        };
        if !ui.rect_contains_pointer(area) {
            return 0;
        }
        let (delta, time) = ui.input(|i| {
            let delta = i.events.iter().find_map(|e| match e {
                egui::Event::MouseWheel {
                    delta, modifiers, ..
                } if modifiers.is_none() && delta.y.abs() > delta.x.abs() => Some(delta.y),
                _ => None,
            });
            (delta, i.time)
        });
        let Some(delta) = delta else { return 0 };
        // A touchpad sends many small events for a single swipe.
        let previous = self.last_wheel.replace(time);
        if previous.is_some_and(|last| time - last < 0.18) {
            return 0;
        }
        if delta < 0.0 && bottom {
            1
        } else if delta > 0.0 && top {
            -1
        } else {
            0
        }
    }
}

pub(super) fn visible(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    list: &Watchlist,
    plan: &super::plan::Plan,
    actions: &mut Vec<WatchlistAction>,
) -> Range<usize> {
    use crate::i18n::{tr, tr_n};
    use crate::ui::{accessibility, icons, theme};
    use eframe::egui::{Align2, Sense, Stroke, Vec2, pos2, vec2};
    let view = (
        list.id,
        list.display.pages,
        list.display.sort,
        state.filter.clone(),
    );
    let extra = state.extra_sort(list).map(|(c, up)| (c.field, up));
    let nav = &mut state.navigation;
    if nav.view.as_ref() != Some(&view) || nav.extra != extra {
        *nav = Navigation {
            view: Some(view),
            extra,
            ..Default::default()
        };
        state.drag = None;
    }
    let pages = plan.pages.as_ref().expect("planned rows have pages");
    let count = pages.count();
    let last = count - 1;
    let enabled = list.display.pages.enabled;
    let mut step = 0;
    if enabled
        && !state.editor.is_open()
        && !kit::focus::any_menu_open(ui.ctx())
        && ui.memory(|m| m.allows_interaction(ui.layer_id()))
    {
        step = nav.wheel(ui);
        if !state.filter_blurred {
            let keys = kit::pages::key_step(ui);
            if keys != 0 {
                step = keys;
            }
        }
    }
    let mut page = nav.index.min(last).saturating_add_signed(step).min(last);
    let size = usize::from(list.display.pages.size());
    if ui.available_height() >= 64.0 {
        egui::Panel::bottom(ui.scope_id().with(("list-footer", list.id)))
            .frame(egui::Frame::NONE)
            .exact_size(30.0)
            .resizable(false)
            .show(ui, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
                let y = rect.center().y;
                let text = theme::text_secondary();
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    Stroke::new(1.0, kit::hairline()),
                );
                let mut edge = rect.right() - 6.0;
                if enabled {
                    let compact = format!("{} / {}", page + 1, count);
                    let full = tr!("Page {page} of {pages}", page = page + 1, pages = count);
                    let width = |s| {
                        kit::galley(ui, s, kit::size::CAPTION, kit::MEDIUM, text, f32::INFINITY)
                            .size()
                            .x
                    };
                    let label = if rect.width() > 380.0 && width(&full) < rect.width() * 0.35 {
                        &full
                    } else {
                        &compact
                    };
                    let room = width(label).min((rect.width() - 103.0).max(12.0));
                    let prev =
                        Rect::from_center_size(pos2(edge - 40.0 - room, y), Vec2::splat(24.0));
                    let next = Rect::from_center_size(pos2(edge - 12.0, y), Vec2::splat(24.0));
                    let galley =
                        kit::galley(ui, label, kit::size::CAPTION, kit::MEDIUM, text, room);
                    let at = Align2::CENTER_CENTER
                        .anchor_size(pos2((prev.right() + next.left()) / 2.0, y), galley.size());
                    ui.painter().galley(at.min, galley, text);
                    if kit::hover_button(
                        ui,
                        prev,
                        ui.scope_id().with("prev"),
                        Icon::ChevronLeft,
                        tr!("Previous page (Page Up)"),
                        true,
                        page > 0,
                    )
                    .clicked()
                    {
                        page = page.saturating_sub(1);
                    }
                    if kit::hover_button(
                        ui,
                        next,
                        ui.scope_id().with("next"),
                        Icon::ChevronRight,
                        tr!("Next page (Page Down)"),
                        true,
                        page < last,
                    )
                    .clicked()
                    {
                        page = (page + 1).min(last);
                    }
                    edge = prev.left() - 6.0;
                }
                let label = if enabled {
                    tr_n!(size, "{count} row", "{count} rows")
                } else {
                    tr!("Scroll").to_string()
                };
                let natural = kit::galley(
                    ui,
                    &label,
                    kit::size::SUBHEADLINE,
                    kit::REGULAR,
                    text,
                    f32::INFINITY,
                );
                let trigger = Rect::from_min_max(
                    pos2(rect.left() + 5.0, rect.top()),
                    pos2(
                        (rect.left() + natural.size().x + 42.0).min(edge),
                        rect.bottom(),
                    ),
                );
                let response = accessibility::label(
                    ui.interact(trigger, ui.scope_id().with("mode"), Sense::click()),
                    &label,
                )
                .on_hover_text(tr!("Watchlist settings"));
                if response.hovered() {
                    ui.painter()
                        .rect_filled(trigger.shrink(2.0), 3.0, kit::primary(0.06));
                }
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(pos2(trigger.left() + 9.0, y), Vec2::splat(12.0)),
                    if enabled {
                        Icon::SplitColumns
                    } else {
                        Icon::List
                    },
                    text,
                );
                if trigger.width() > 46.0 {
                    let words = kit::galley(
                        ui,
                        &label,
                        kit::size::SUBHEADLINE,
                        kit::REGULAR,
                        text,
                        trigger.width() - 31.0,
                    );
                    ui.painter().galley(
                        pos2(trigger.left() + 18.0, y - words.size().y / 2.0),
                        words,
                        text,
                    );
                }
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(pos2(trigger.right() - 7.0, y), Vec2::splat(9.0)),
                    Icon::ChevronDown,
                    text,
                );
                let popup = kit::menu_popup(&response).gap(3.0);
                if let Some(chosen) = kit::show_popup(&response, popup, |ui| {
                    let width = kit::pages::choices_width(ui) - kit::MENU_FRAME_MARGIN;
                    kit::menu_scope(ui, width);
                    ui.set_width(width);
                    ui.style_mut().explanation_tooltips = false;
                    kit::pages::choices(ui, list.display.pages)
                })
                .and_then(|menu| menu.inner)
                {
                    actions.push(WatchlistAction::SetPages {
                        list: list.id,
                        pages: chosen,
                    });
                }
                let total = plan.count;
                let summary = if enabled && total > 0 {
                    tr!(
                        "{start}–{end} of {total}",
                        start = page * size + 1,
                        end = ((page + 1) * size).min(total),
                        total = total
                    )
                } else {
                    tr_n!(total, "{count} symbol", "{count} symbols")
                };
                let left = trigger.right() + 7.0;
                if edge - left > 34.0 {
                    let words = kit::galley(
                        ui,
                        &summary,
                        kit::size::CAPTION,
                        kit::REGULAR,
                        text,
                        edge - left,
                    );
                    ui.painter()
                        .galley(pos2(left, y - words.size().y / 2.0), words, text);
                }
            });
    }
    if nav.index != page {
        nav.index = page;
        nav.scroll = None;
        nav.anchor = None;
        ui.ctx().request_repaint();
    }
    if enabled && ui.available_height() >= 100.0 {
        let (name, up) = extra.map_or(
            (list.display.sort.key.title(), list.display.sort.ascending),
            |(field, up)| (field.title(), up),
        );
        let n = plan.count;
        let all = tr_n!(n, "All {count} symbol", "All {count} symbols");
        let text = if extra.is_some()
            || list.display.sort.key != crate::model::watchlist::WatchlistSortKey::Manual
        {
            format!("{all}  ·  {name} {}", if up { "↑" } else { "↓" })
        } else {
            all
        };
        let (r, hover) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let color = theme::text_secondary();
        let words = kit::galley(
            ui,
            &text,
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            color,
            r.width() - 36.0,
        );
        ui.painter().galley(
            pos2(r.left() + 9.0, r.center().y - words.size().y / 2.0),
            words,
            color,
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), Vec2::splat(12.0)),
            Icon::InfoCircle,
            color,
        );
        hover.on_hover_text(tr!("The whole list is sorted before it is divided into pages. Other pages keep their last quote and time. Alerts stay active on every page."));
    }
    pages.range(page)
}
