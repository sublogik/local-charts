//! The bar over a slot: its contents as tabs, what it is linked to, a plus for one more, and a menu
//! for the one in front. The same bar in a slot, a tab of its own and a window.

use super::link::{self, Badge};
use crate::i18n::tr;
use crate::model::panel::PanelKind;
use crate::model::panel::slot::SlotLink;
use crate::model::tab::link::LinkToggles;
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, Tone, size};
use crate::ui::theme;
use eframe::egui::{Id, Rect, RectAlign, Sense, Stroke, Ui, Vec2, pos2, vec2};

pub const HEIGHT: f32 = 28.0;
const BUTTON: f32 = 24.0;
const PAD: f32 = 8.0;
const ICON: f32 = 12.0;
/// The most one tab takes, and what is left of one before the others are only their icons.
const TAB_MAX: f32 = 170.0;
const TAB_MIN: f32 = 30.0;

/// One content of the slot.
pub struct Tab<'a> {
    pub id: u64,
    pub icon: Icon,
    pub title: &'a str,
}

/// Where the slot is, for what its menu offers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Place {
    /// It is a tab of its own already.
    pub alone: bool,
    /// The layout it left is open, so it can go back.
    pub has_home: bool,
    /// It is all there is in its window already.
    pub own_window: bool,
}

pub struct Bar<'a> {
    pub place: Place,
    pub tabs: &'a [Tab<'a>],
    /// The content in front.
    pub front: u64,
    /// The front one is a panel, and can be another.
    pub front_panel: Option<&'a PanelKind>,
    /// Why the front one cannot leave the slot.
    pub stays: &'a dyn Fn() -> Option<&'static str>,
    /// `None` for contents a link does nothing for.
    pub link: Option<Badge<'a>>,
    /// Said only when there is something to say.
    pub status: Option<(&'a str, Tone)>,
    /// There is a chart to copy into the slot.
    pub can_add_chart: bool,
    /// What stands elsewhere in the layout and can come here, by name.
    pub others: &'a [(u64, String)],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Front(u64),
    Close(u64),
    Add(PanelKind),
    AddChart,
    Join(u64),
    Replace(PanelKind),
    PopOut,
    ToTab,
    PutBack,
    Link(SlotLink),
    Toggles(u32, LinkToggles),
}

/// Draws the bar over `rect` under `id`. A tab is picked up like a chart's header.
pub fn show(ui: &mut Ui, rect: Rect, id: Id, bar: &Bar<'_>) -> Option<Pick> {
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 0.0, theme::chrome());
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
    let mut pick = None;
    let mut right = rect.right() - 4.0;
    let mut place = |width: f32| {
        right -= width;
        Rect::from_center_size(
            pos2(right + width / 2.0, rect.center().y),
            vec2(width, BUTTON),
        )
    };
    let more_rect = place(BUTTON);
    let link_rect = bar.link.as_ref().map(|_| place(BUTTON));
    let add_rect = place(BUTTON);

    let more = kit::hover_button(
        ui,
        more_rect,
        id.with("more"),
        Icon::Ellipsis,
        tr!("More"),
        true,
        true,
    );
    if let (Some(badge), Some(link_rect)) = (&bar.link, link_rect) {
        pick = link::badge(ui, link_rect, id.with("link"), badge)
            .map(|picked| match picked {
                link::Pick::Link(link) => Pick::Link(link),
                link::Pick::Toggles(group, toggles) => Pick::Toggles(group, toggles),
            })
            .or(pick);
    }
    let add = kit::hover_button(
        ui,
        add_rect,
        id.with("add"),
        Icon::Plus,
        tr!("Add to this slot"),
        true,
        true,
    );
    pick = add_menu(ui, &add, bar).or(pick);
    let mut end = add_rect.left() - 4.0;
    if let Some((label, tone)) = bar.status {
        let width = kit::status_badge_size(ui, label).x;
        // Not at the expense of the tabs' names.
        if end - width > rect.left() + TAB_MAX {
            end = kit::paint_status_badge(ui, end, rect.center().y, label, tone).left() - 4.0;
        }
    }
    let strip = Rect::from_min_max(rect.left_top(), pos2(end, rect.bottom()));
    let all_fit = strip.width() + 1.0 >= TAB_MIN * bar.tabs.len() as f32;
    pick = more_menu(ui, &more, bar, all_fit).or(pick);
    tabs(ui, strip, id, bar).or(pick)
}

fn tabs(ui: &mut Ui, strip: Rect, id: Id, bar: &Bar<'_>) -> Option<Pick> {
    let mut pick = None;
    let share = strip.width() / bar.tabs.len().max(1) as f32;
    let mut left = strip.left();
    for tab in bar.tabs {
        let front = tab.id == bar.front;
        let ink = if front {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        let weight = if front { MEDIUM } else { REGULAR };
        let most = share.clamp(TAB_MIN, TAB_MAX);
        // Its own close button is there while the pointer is on it.
        let room = most - 2.0 * PAD - ICON - 6.0;
        let title = kit::galley(ui, tab.title, size::SUBHEADLINE, weight, ink, room.max(0.0));
        let named = room > 24.0;
        let width = if named {
            (title.size().x + 2.0 * PAD + ICON + 6.0).min(most)
        } else {
            TAB_MIN
        };
        let area = Rect::from_min_size(pos2(left, strip.top()), vec2(width, strip.height()));
        if area.right() > strip.right() + 1.0 {
            break;
        }
        left += width;
        let response = ui.interact(area, id.with(("tab", tab.id)), Sense::click_and_drag());
        let response = accessibility::label(response, tab.title);
        response.dnd_set_drag_payload(tab.id);
        if response.hovered() && !front {
            ui.painter().rect_filled(area, 0.0, kit::primary(0.05));
        }
        let at = pos2(area.left() + PAD + ICON / 2.0, area.center().y);
        let mark = Rect::from_center_size(at, Vec2::splat(ICON));
        if front && bar.tabs.len() > 1 {
            ui.painter().hline(
                area.x_range(),
                area.bottom() - 1.0,
                Stroke::new(2.0, theme::text_secondary()),
            );
        }
        let close = ui.rect_contains_pointer(area) && !ui.ctx().is_being_dragged(response.id);
        if close {
            let button = kit::hover_button(
                ui,
                mark.expand(4.0),
                kit::child_button_id(id, ("close", tab.id)),
                Icon::Xmark,
                &tr!("Close {name}", name = tab.title),
                true,
                true,
            );
            if button.clicked() {
                pick = Some(Pick::Close(tab.id));
            }
        } else {
            icons::paint(ui.painter(), mark, tab.icon, ink);
        }
        if named {
            ui.painter().galley(
                pos2(mark.right() + 6.0, area.center().y - title.size().y / 2.0),
                title,
                ink,
            );
        } else {
            response.clone().on_hover_text(tab.title);
        }
        if response.clicked() && pick.is_none() {
            pick = Some(Pick::Front(tab.id));
        }
        if response.middle_clicked() {
            pick = Some(Pick::Close(tab.id));
        }
    }
    pick
}

fn row(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> bool {
    let clicked = kit::menu_item(ui, icon, label, enabled, false);
    if clicked {
        ui.close();
    }
    clicked
}

/// The rows for each kind of panel there is.
pub fn kinds(ui: &mut Ui) -> Option<&'static PanelKind> {
    let mut picked = None;
    for kind in PanelKind::OFFERED {
        if row(ui, super::icon(kind), kind.title(), true) {
            picked = Some(kind);
        }
    }
    picked
}

fn add_menu(ui: &Ui, button: &eframe::egui::Response, bar: &Bar<'_>) -> Option<Pick> {
    let mut labels: Vec<&str> = PanelKind::OFFERED.iter().map(PanelKind::title).collect();
    labels.push(tr!("Copy of the chart in use"));
    labels.push(tr!("Move here"));
    labels.extend(bar.others.iter().map(|(_, name)| name.as_str()));
    kit::fitted_menu(ui, button, RectAlign::BOTTOM_END, &labels, |ui| {
        let mut pick = kinds(ui).cloned().map(Pick::Add);
        kit::menu_separator(ui);
        if row(
            ui,
            Icon::ChartLine,
            tr!("Copy of the chart in use"),
            bar.can_add_chart,
        ) {
            pick = Some(Pick::AddChart);
        }
        if !bar.others.is_empty() {
            kit::menu_heading(ui, tr!("Move here"));
            for (id, name) in bar.others {
                if row(ui, Icon::ArrowDownRight, name, true) {
                    pick = Some(Pick::Join(*id));
                }
            }
        }
        pick
    })
    .flatten()
}

/// `all_fit` says whether every tab has room in the bar; else they are listed here too.
fn more_menu(
    ui: &Ui,
    button: &eframe::egui::Response,
    bar: &Bar<'_>,
    all_fit: bool,
) -> Option<Pick> {
    let replace: Vec<(PanelKind, String)> = bar
        .front_panel
        .map(|front| {
            PanelKind::OFFERED
                .iter()
                .filter(|kind| *kind != front)
                .map(|kind| {
                    let label = tr!("Replace with {panel}", panel = kind.title());
                    (kind.clone(), label)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut labels = vec![
        tr!("Pop out to window"),
        tr!("Move to tab"),
        tr!("Put back in its layout"),
        tr!("Close tab"),
    ];
    labels.extend(replace.iter().map(|(_, label)| label.as_str()));
    let listed = if all_fit { &[] } else { bar.tabs };
    labels.extend(listed.iter().map(|tab| tab.title));
    kit::fitted_menu(ui, button, RectAlign::BOTTOM_END, &labels, |ui| {
        let mut pick = None;
        for tab in listed {
            if row(ui, tab.icon, tab.title, true) {
                pick = Some(Pick::Front(tab.id));
            }
        }
        if !listed.is_empty() {
            kit::menu_separator(ui);
        }
        let stays = (bar.stays)();
        let free = stays.is_none();
        if let Some(reason) = stays {
            kit::field_hint(ui, reason);
        }
        if !bar.place.own_window
            && row(ui, Icon::ArrowUpRightSquare, tr!("Pop out to window"), free)
        {
            pick = Some(Pick::PopOut);
        }
        if !bar.place.alone && row(ui, Icon::ArrowUpRight, tr!("Move to tab"), free) {
            pick = Some(Pick::ToTab);
        }
        if bar.place.alone
            && row(
                ui,
                Icon::ArrowDownRight,
                tr!("Put back in its layout"),
                free && bar.place.has_home,
            )
        {
            pick = Some(Pick::PutBack);
        }
        if !replace.is_empty() {
            kit::menu_separator(ui);
            for (kind, label) in &replace {
                if row(ui, super::icon(kind), label, true) {
                    pick = Some(Pick::Replace(kind.clone()));
                }
            }
        }
        kit::menu_separator(ui);
        if row(ui, Icon::Xmark, tr!("Close tab"), true) {
            pick = Some(Pick::Close(bar.front));
        }
        pick
    })
    .flatten()
}
