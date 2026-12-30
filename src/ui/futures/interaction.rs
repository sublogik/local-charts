use super::cells::Cells;
use super::columns::rule;
use super::data::*;
use super::navigation::{Navigation, Selection};
use super::rows::{Intent, Role, Row, Rows};
use super::{details, words};
use crate::i18n::tr;
use crate::ui::kit;
use eframe::egui::{self, Rect, Sense, Ui};

#[derive(Debug, Hash)]
enum Button {
    Expand,
    Watch(bool),
    Ticket,
    Protection(Option<Position>),
}

pub(super) enum Click {
    Row(Intent),
    Expand,
    Inspect,
}

pub(super) fn click(
    ui: &mut Ui,
    rect: Rect,
    cells: &Cells,
    selection: Option<Selection>,
    s: &Snapshot<'_>,
    enabled: bool,
) -> Option<Click> {
    let row = cells.row.as_ref()?;
    let key = row.key();
    let selected = key.is_some() && key == selection;
    let id = ui.scope_id().with((
        "month",
        &row.root,
        row.role,
        key,
        row.near.as_ref().map(|a| a.month.con_id),
        s.generation,
        s.account,
        enabled,
    ));
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && response.hovered();
    if selected || hovered || row.role == Role::Continuous {
        ui.painter().rect_filled(
            rect,
            0.0,
            kit::primary(if selected {
                0.10
            } else if hovered {
                0.06
            } else {
                0.03
            }),
        );
    }
    cells.draw(ui, rect.min);
    rule(ui, rect);
    if !enabled {
        return None;
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, &cells.name)
    });
    let child = |rect: Rect, key: Button, active: bool| {
        let rect = rect.translate(response.rect.min.to_vec2());
        // Reserve the hit area even when disabled. A click on a blocked
        // ticket or watchlist control must never fall through to the linked month.
        let id = kit::child_button_id(id, (key, active));
        let r = ui.interact(rect, id, Sense::click());
        if r.hovered() && active {
            ui.painter()
                .rect_filled(rect.shrink(2.0), 3.0, kit::primary(0.08));
        }
        r
    };
    // egui hit-tests against the previous frame. Always register every
    // child even on a click, or a fast second click can hit the row instead.
    let mut event = None;
    if let Some(more) = cells.more {
        let b = child(more, Button::Expand, true);
        let label = tr!("Show contract months");
        b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        if b.hovered() {
            b.clone().on_hover_text(label);
        }
        if b.clicked() {
            event = Some(Click::Expand);
        }
    }
    if let Some(a) = &row.near {
        if let Some(watch) = cells.watch {
            let b = child(watch, Button::Watch(a.watched), cells.can_watch);
            let label = if a.watched {
                tr!("Remove from watchlist")
            } else {
                tr!("Add to watchlist")
            };
            b.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, cells.can_watch, a.watched, label)
            });
            if b.hovered() && cells.can_watch {
                b.clone().on_hover_text(label);
            }
            if cells.can_watch && b.clicked() {
                event = Some(Click::Row(Intent::Watch));
            }
        }
        if let Some(trade) = cells.trade {
            let b = child(trade, Button::Ticket, cells.can_trade);
            b.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, cells.can_trade, tr!("Trade"))
            });
            if cells.can_trade && b.clicked() {
                event = Some(Click::Row(Intent::Trade));
            }
            if b.hovered() {
                let text = match (s.state, a.access) {
                    (State::ReadOnly(r), _) | (_, Err(r)) => words::reason(r),
                    _ if a.month.expired(s.now_ms) => tr!("Expired"),
                    _ if !cells.can_trade => tr!("Trading is unavailable for this contract."),
                    _ => tr!("Open the order ticket"),
                };
                b.on_hover_text(text);
            }
        }
        if let Some(badge) = cells.badge {
            let b = child(
                badge,
                Button::Protection(a.position.map(|p| p.value)),
                a.current,
            );
            let label = tr!("Check protection");
            b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, a.current, label));
            if b.hovered() && a.current {
                b.clone().on_hover_text(label);
            }
            if b.clicked() && a.current {
                event = Some(Click::Row(Intent::Check));
            }
        }
    }
    if event.is_some() {
        return event;
    }
    if response.double_clicked() || response.secondary_clicked() {
        return Some(Click::Inspect);
    }
    if response.clicked() {
        return Some(Click::Row(Intent::Select));
    }
    if hovered && row.near.is_some() {
        response.on_hover_ui(|ui| details::summary(ui, row, s));
    }
    None
}

pub(super) fn select(row: &Row, nav: &mut Navigation, s: &Snapshot<'_>, actions: &mut Vec<Action>) {
    nav.selection = row.key();
    if let Some(action) = row.action(Intent::Select, s) {
        actions.push(action);
    }
}

pub(super) fn keys(
    ui: &Ui,
    nav: &mut Navigation,
    rows: &Rows,
    s: &Snapshot<'_>,
    actions: &mut Vec<Action>,
) {
    if !s.focused || !kit::focus::chords_reach(ui) || kit::focus::any_menu_open(ui.ctx()) {
        return;
    }
    let down = ui.input_mut(|i| {
        if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
            Some(true)
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
            Some(false)
        } else {
            None
        }
    });
    let Some(down) = down else {
        return;
    };
    let current = rows.locate(nav, s);
    let count = rows.len(nav);
    let start = match current {
        None if down => 0,
        None => count.saturating_sub(1),
        Some(n) if down => n + 1,
        Some(0) => return,
        Some(n) => n - 1,
    };
    for step in 0..count {
        let n = if down {
            Some(start + step)
        } else {
            start.checked_sub(step)
        };
        let Some(row) = n.and_then(|n| rows.get(n, nav, s)) else {
            return;
        };
        if row.key().is_some() {
            select(&row, nav, s, actions);
            nav.reveal = true;
            break;
        }
    }
}
