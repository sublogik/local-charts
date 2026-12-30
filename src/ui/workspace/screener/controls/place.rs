//! Where the screener is shown and which charts its rows open in: the bar of its own tab, and the
//! buttons a docked one carries in its header. Every control only asks; the host moves it.
use super::*;
use crate::model::screener::place::{Destination, Fit, Place, Target};
use crate::model::tab::choice::Choice;
use crate::ui::kit::bar::{self, Button, Glyph, Item};
use crate::ui::kit::outline;
use eframe::egui::RectAlign;

/// Where the screener is, as its host sees it this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spot<'a> {
    pub place: Place,
    /// The person's choice while docked, whether or not there is room for it now.
    pub fit: Fit,
    /// The docked screener is too wide for the room to leave the charts any beside it.
    pub crowded: bool,
    /// Every open chart tab.
    pub tabs: &'a [Choice],
    /// The chart tab its rows open in. `None`, or one that is closed, is the one used last.
    pub chart_tab: Option<u64>,
    /// The open chart tab that is now.
    pub target: Option<u64>,
    /// Its tab is the only one of the only window, so it has no window to leave.
    pub alone: bool,
    /// It is a panel in a slot, whose bar has the controls of its place. Otherwise it is as
    /// docked: the charts are beside it.
    pub in_panel: bool,
}

impl Spot<'_> {
    /// It says itself where it goes: a panel leaves that to its slot.
    fn moves(&self) -> bool {
        self.place == Place::Docked && !self.in_panel
    }

    /// Beside the charts one click on a row changes the chart. In a tab or window of its own it
    /// only selects the row, since opening it can bring another tab to the front.
    pub(in crate::ui::workspace::screener) fn click_opens(&self) -> bool {
        self.place == Place::Docked
    }

    /// What adding a chart is called here. A docked screener adds it beside the charts it is
    /// next to; anywhere else the tab it goes to is named. `None` with no tab to add it to.
    pub(in crate::ui::workspace::screener) fn add_label(&self) -> Option<String> {
        if self.place == Place::Docked {
            return Some(tr!("Add to this layout").to_owned());
        }
        let tab = self.tabs.iter().find(|tab| Some(tab.id) == self.target)?;
        let alike = self.tabs.iter().filter(|other| other.name == tab.name);
        let name = if alike.count() > 1 && !tab.detail.is_empty() {
            format!("{} · {}", tab.name, tab.detail)
        } else {
            tab.name.clone()
        };
        Some(tr!("Add to {list}", list = name))
    }
}

/// Below this the header keeps only what a narrow dock has room for.
pub(in crate::ui::workspace::screener) const NARROW: f32 = 560.0;
/// Below this the header of a dock leaves the choice of beside or over to its menu.
const FIT_SWITCH: f32 = 400.0;
/// Below this the bar of its own tab says which chart tab its rows open in by name alone.
const BAR_PHRASE: f32 = 640.0;

#[derive(Clone, Copy)]
enum Ask {
    Move(Destination),
    Connect(Target),
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Target,
    Dock,
}

/// A window with a panel at its right: apart from the charts, or lying over them.
fn dock_glyph(painter: &egui::Painter, r: Rect, fit: Fit, ink: Color32) {
    if fit == Fit::Over {
        icons::paint(painter, r, Icon::Overlay, ink);
        return;
    }
    let frame = r.shrink2(vec2(1.0, 2.0));
    let line = Stroke::new(1.3 * icons::STROKE_SCALE, ink);
    painter.rect_stroke(frame, 2.0, line, egui::StrokeKind::Inside);
    painter.vline(frame.left() + frame.width() * 0.58, frame.y_range(), line);
}

/// The chart tabs of a menu, this window's first. `last_used` offers whichever was used last.
fn tab_menu(
    ui: &Ui,
    response: &Response,
    align: RectAlign,
    tabs: &[Choice],
    current: Option<Target>,
    last_used: bool,
) -> Option<Target> {
    let newest = tr!("Last used chart");
    let create = tr!("New chart tab");
    // Spaces stand for the room a scroll bar takes from the rows of a long list.
    let scrolls = tabs.len() as f32 * kit::MENU_ROW_HEIGHT > kit::MENU_MAX_HEIGHT;
    let beside_bar = if scrolls { "      " } else { "" };
    let details: Vec<String> = tabs
        .iter()
        .map(|tab| format!("{}{beside_bar}", tab.detail))
        .collect();
    let mut rows = vec![(newest, None), (create, None)];
    for (tab, detail) in tabs.iter().zip(&details) {
        rows.push((tab.name.as_str(), Some(detail.as_str())));
        rows.push((tab.group.as_str(), None));
    }
    let mut picked = None;
    kit::fitted_menu_rows(ui, response, align, &rows, |ui| {
        let mut row = |ui: &mut Ui, label: &str, detail: &str, target: Target| {
            let row = kit::MenuRow {
                checked: current == Some(target),
                shortcut: (!detail.is_empty()).then_some(detail),
                ..kit::MenuRow::new(label)
            };
            if kit::menu_row(ui, row).clicked() {
                picked = Some(target);
                ui.close();
            }
        };
        if last_used {
            row(ui, newest, "", Target::LastUsed);
            if !tabs.is_empty() {
                kit::menu_separator(ui);
            }
        }
        ui.scope(|ui| {
            kit::scroll::keep_bars_visible(ui);
            let list = egui::ScrollArea::vertical()
                .max_height(kit::MENU_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut group = "";
                    for tab in tabs {
                        if tab.group != group {
                            kit::menu_heading(ui, &tab.group);
                            group = &tab.group;
                        }
                        row(ui, &tab.name, &tab.detail, Target::Tab(tab.id));
                    }
                });
            let view = list.inner_rect;
            let beyond = kit::scroll::Beyond::of(
                list.state.clamped_offset().y,
                list.content_size.y,
                view.height(),
            );
            kit::scroll::fade_edges(ui.painter(), view, kit::menu_fill(), beyond);
        });
        if !tabs.is_empty() {
            kit::menu_separator(ui);
        }
        row(ui, create, "", Target::New);
    });
    picked
}

/// The bar of the screener's own tab, on the left what its rows change and on the right where
/// else it can go.
pub(in crate::ui::workspace::screener) fn bar(ui: &mut Ui, spot: &Spot) -> Option<Action> {
    let area = strip(ui, bar::HEIGHT);
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt("place-bar"));
    let connected = spot
        .chart_tab
        .and_then(|id| spot.tabs.iter().find(|tab| tab.id == id));
    let choose = tr!("Choose the chart tab that a result opens in");
    let name = connected.map_or(tr!("Last used chart"), |tab| &tab.name);
    let mut target = Button::new("rows-open-in", format!("{choose}\n{name}"))
        .icon(Icon::ChartLine)
        .with_menu(Menu::Target)
        .chevron();
    target.access = Some(choose.to_owned());
    target.keep_label = true;
    if area.width() < BAR_PHRASE {
        target.label = Some(name.to_owned());
    } else {
        target.label = Some(tr!("Rows open in").to_owned());
        target.suffix = Some(name.to_owned());
    }
    let window = if spot.place == Place::Window {
        Button::new(
            "to-tab",
            tr!("Move the screener to a tab of the main window"),
        )
        .icon(Icon::Restore)
        .label(tr!("Open in tab"))
        .on_click(Ask::Move(Destination::Tab))
    } else {
        Button::new(
            "to-window",
            if spot.alone {
                tr!("The screener is the only tab of this window.")
            } else {
                tr!("Move the screener to a window of its own")
            },
        )
        .icon(Icon::ArrowUpRightSquare)
        .label(tr!("Open in window"))
        .enabled(!spot.alone)
        .on_click(Ask::Move(Destination::Window))
    };
    let mut dock = Button::new(
        "to-dock",
        tr!("Dock the screener at the right of a chart tab"),
    )
    .label(tr!("Open in chart tab"));
    dock.glyph = Some(Glyph::Custom(std::sync::Arc::new(|painter, rect, ink| {
        dock_glyph(painter, rect, Fit::Beside, ink);
    })));
    dock = match spot.tabs {
        [] => dock.on_click(Ask::Move(Destination::Dock(None))),
        [only] => dock.on_click(Ask::Move(Destination::Dock(Some(only.id)))),
        _ => dock.with_menu(Menu::Dock).chevron(),
    };
    let asked = bar::show(
        ui,
        &[Item::Button(target)],
        &[Item::Button(window), Item::Button(dock)],
        |ui, menu, response, asked| {
            let current = match menu {
                Menu::Target => Some(connected.map_or(Target::LastUsed, |tab| Target::Tab(tab.id))),
                Menu::Dock => None,
            };
            let align = match menu {
                Menu::Target => RectAlign::BOTTOM_START,
                Menu::Dock => RectAlign::BOTTOM_END,
            };
            if let Some(target) = tab_menu(
                ui,
                response,
                align,
                spot.tabs,
                current,
                menu == Menu::Target,
            ) {
                asked.push(match (menu, target) {
                    (Menu::Target, target) => Ask::Connect(target),
                    (Menu::Dock, Target::Tab(id)) => Ask::Move(Destination::Dock(Some(id))),
                    (Menu::Dock, _) => Ask::Move(Destination::Dock(None)),
                });
            }
        },
    );
    ui.painter().hline(
        area.x_range(),
        area.bottom() - 0.5,
        Stroke::new(1.0, theme::border()),
    );
    asked.into_iter().next_back().map(|ask| match ask {
        Ask::Move(destination) => Action::Move(destination),
        Ask::Connect(target) => Action::Connect(target),
    })
}

/// How the dock shares the room, both ways side by side with the present one lit.
fn fit_switch(ui: &Ui, track: Rect, now: Fit) -> Option<Action> {
    let track = Rect::from_center_size(track.center(), vec2(track.width(), outline::TALL_HEIGHT));
    outline::paint_track(ui.painter(), track, outline::RADIUS, outline::Wash::Rest);
    let mut action = None;
    let (left, right) = track.split_left_right_at_fraction(0.5);
    for (segment, fit, tip) in [
        (left, Fit::Beside, tr!("Show beside the charts")),
        (right, Fit::Over, tr!("Show over the charts")),
    ] {
        let response = ui
            .interact(segment, ui.scope_id().with(("fit", tip)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        let chosen = fit == now;
        let response =
            crate::ui::accessibility::selected_as(response, egui::Role::Button, tip, chosen);
        let plate = segment.shrink(outline::INSET);
        if chosen {
            outline::paint_plate(ui.painter(), plate, outline::PLATE_RADIUS, false);
        }
        if response.has_focus() {
            kit::focus::paint_ring(ui.painter(), plate, outline::PLATE_RADIUS);
        }
        let ink = if chosen || response.hovered() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        let glyph = Rect::from_center_size(segment.center(), vec2(16.0, 16.0));
        dock_glyph(ui.painter(), glyph, fit, ink);
        if response.clicked() && !chosen {
            action = Some(Action::Fit(fit));
        }
    }
    action
}

/// The buttons at the right end of a header: close, the menu of the places and, with room, how it
/// shares the space with the charts, and the arrow that gives it a tab of its own. In its own tab
/// the bar above has those, so all that can be left is the menu of what a narrow header has no
/// room for. That menu's part is `files`, whether a daily file is open, and `hours`, the extended
/// hours switch; `None` leaves them out. Returns where the buttons start, and what was clicked.
pub(super) fn buttons(
    ui: &mut Ui,
    header: Rect,
    spot: &Spot,
    files: Option<bool>,
    hours: Option<&mut bool>,
) -> (f32, Option<Action>) {
    let docked = spot.moves();
    let y = header.center().y;
    let gray = theme::text_secondary();
    let mut action = None;
    let mut left = header.right() - 16.0;
    let mut next = |width: f32| {
        left -= width;
        at(left, y, width, 30.0)
    };
    if docked {
        let close = hit(ui, next(32.0), "close", tr!("Close")).on_hover_text(tr!("Close"));
        hover(ui, &close);
        icon(ui, close.rect.center().x, y, 16.0, Icon::Xmark, gray);
        if close.clicked() {
            action = Some(Action::Close);
        }
    }
    if docked || files.is_some() || hours.is_some() {
        let more = hit(ui, next(30.0), "more", tr!("More")).on_hover_text(tr!("More"));
        hover(ui, &more);
        icon(ui, more.rect.center().x, y, 16.0, Icon::Ellipsis, gray);
        if let Some(chosen) = more_menu(ui, &more, spot, files, hours) {
            action = Some(chosen);
        }
    }
    if docked {
        if header.width() >= FIT_SWITCH && !spot.crowded {
            next(4.0);
            if let Some(chosen) = fit_switch(ui, next(60.0), spot.fit) {
                action = Some(chosen);
            }
            next(4.0);
        }
        let tip = tr!("Open in its own tab");
        let arrow = hit(ui, next(30.0), "to-tab", tip).on_hover_text(tip);
        hover(ui, &arrow);
        icon(ui, arrow.rect.center().x, y, 16.0, Icon::ArrowUpRight, gray);
        if arrow.clicked() {
            action = Some(Action::Move(Destination::Tab));
        }
    }
    (left, action)
}

fn more_menu(
    ui: &Ui,
    response: &Response,
    spot: &Spot,
    files: Option<bool>,
    hours: Option<&mut bool>,
) -> Option<Action> {
    let mut labels = Vec::new();
    if spot.moves() {
        labels.extend([
            tr!("Show beside the charts"),
            tr!("Show over the charts"),
            tr!("Open in its own tab"),
            tr!("Open in a separate window"),
        ]);
    }
    if let Some(daily) = files {
        labels.extend([tr!("Screener export"), tr!("Daily history")]);
        if daily {
            labels.push(tr!("Close file"));
        }
    }
    if hours.is_some() {
        labels.push(tr!("Extended hours"));
    }
    let above = spot.moves() || hours.is_some();
    let mut action = None;
    kit::fitted_menu(ui, response, RectAlign::BOTTOM_END, &labels, |ui| {
        let mut choose = |ui: &mut Ui, row: kit::MenuRow, chosen: Action| {
            if kit::menu_row(ui, row).clicked() {
                action = Some(chosen);
                ui.close();
            }
        };
        if spot.moves() {
            choose(
                ui,
                kit::MenuRow {
                    checked: spot.fit == Fit::Beside,
                    enabled: !spot.crowded,
                    ..kit::MenuRow::new(tr!("Show beside the charts"))
                },
                Action::Fit(Fit::Beside),
            );
            if spot.crowded {
                ui.horizontal(|ui| {
                    // Under the label it explains.
                    ui.add_space(32.0);
                    kit::field_hint(ui, tr!("Needs a wider window."));
                });
                ui.add_space(6.0);
            }
            choose(
                ui,
                kit::MenuRow {
                    checked: spot.fit == Fit::Over,
                    ..kit::MenuRow::new(tr!("Show over the charts"))
                },
                Action::Fit(Fit::Over),
            );
            kit::menu_separator(ui);
            choose(
                ui,
                kit::MenuRow {
                    icon: Some(Icon::ArrowUpRight),
                    ..kit::MenuRow::new(tr!("Open in its own tab"))
                },
                Action::Move(Destination::Tab),
            );
            choose(
                ui,
                kit::MenuRow {
                    icon: Some(Icon::ArrowUpRightSquare),
                    ..kit::MenuRow::new(tr!("Open in a separate window"))
                },
                Action::Move(Destination::Window),
            );
        }
        if let Some(hours) = hours {
            if spot.moves() {
                kit::menu_separator(ui);
            }
            let row = kit::MenuRow {
                checked: *hours,
                ..kit::MenuRow::new(tr!("Extended hours"))
            };
            if kit::menu_row(ui, row).clicked() {
                *hours = !*hours;
                ui.close();
            }
        }
        if files.is_some() && above {
            kit::menu_separator(ui);
        }
        if let Some(daily) = files {
            let row = |icon, label| kit::MenuRow {
                icon: Some(icon),
                ..kit::MenuRow::new(label)
            };
            choose(
                ui,
                row(Icon::List, tr!("Screener export")),
                Action::Snapshot,
            );
            choose(
                ui,
                row(Icon::ChartLine, tr!("Daily history")),
                Action::Daily,
            );
            if daily {
                choose(ui, row(Icon::Xmark, tr!("Close file")), Action::Unload);
            }
        }
    });
    action
}

/// The menu of a right-click on a result, a table row or a heatmap tile. `tickers` are the rows
/// Flag applies to: the whole selection when the row is part of it. `add` is [`Spot::add_label`].
pub(in crate::ui::workspace::screener) fn row_menu(
    ui: &Ui,
    response: &Response,
    ticker: &str,
    add: Option<&str>,
    tickers: impl FnOnce() -> Vec<String>,
) -> Option<Action> {
    if !response.secondary_clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
    {
        return None;
    }
    let open = tr!("Show on chart");
    let tab = tr!("Open in new chart tab");
    let flag = tr!("Flag");
    let copy = tr!("Copy ticker");
    let keys = [
        crate::ui::shortcut::OPEN_ROW.label(),
        crate::ui::shortcut::FLAG_ROWS.label(),
    ];
    let rows = [
        (open, Some(keys[0].as_str())),
        (tab, None),
        (add.unwrap_or_default(), None),
        (flag, Some(keys[1].as_str())),
        (copy, None),
    ];
    let mut action = None;
    kit::fitted_context_menu(ui, response, &rows, |ui| {
        let row = |ui: &mut Ui, icon: Icon, index: usize| {
            let (label, shortcut) = rows[index];
            let row = kit::MenuRow {
                icon: Some(icon),
                shortcut,
                ..kit::MenuRow::new(label)
            };
            let clicked = kit::menu_row(ui, row).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if row(ui, Icon::ChartLine, 0) {
            action = Some(Action::Chart(ticker.to_owned()));
        }
        if row(ui, Icon::ArrowUpRight, 1) {
            action = Some(Action::NewTab(ticker.to_owned()));
        }
        if add.is_some() && row(ui, Icon::Plus, 2) {
            action = Some(Action::AddChart(ticker.to_owned()));
        }
        kit::menu_separator(ui);
        if row(ui, Icon::Ribbon, 3) {
            action = Some(Action::Flag(tickers()));
        }
        if row(ui, Icon::CopyDoc, 4) {
            ui.ctx().copy_text(ticker.to_owned());
        }
    });
    action
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;
