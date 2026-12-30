//! One working copy per frame. An edit goes through the same version check as
//! a context-menu action, even if a different window changed the bar meanwhile.
use super::{
    labels::{icon, name},
    *,
};
use crate::i18n::tr;
use crate::model::bottom_bar::{
    Block, Change, Direction, MAX_BLOCKS, MAX_PICKS, MAX_SETS, Preset, Side,
};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use egui::{Id, Key, Modifiers, Rect, Sense, vec2};

pub(super) struct Editor {
    selected: u64,
    pub(super) page: u8,
    pub(super) gallery: bool,
    search: String,
    zones: labels::Zones,
    set_name: String,
    dragging: Option<u64>,
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(kit::text(
        text,
        kit::size::TITLE2,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(kit::text(
        text,
        kit::size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
    ));
}

fn button(ui: &mut Ui, s: &str) -> bool {
    kit::push_button(ui, None, s, true).clicked()
}

fn field(ui: &mut Ui, value: &mut String, tip: &'static str) {
    ui.add(
        kit::TextEdit::singleline(value)
            .hint_text(tip)
            .desired_width(ui.available_width())
            .char_limit(48),
    );
}

fn pane(ui: &mut Ui, rect: Rect, id: u8, body: impl FnOnce(&mut Ui)) {
    let rect = rect.shrink2(vec2(14., 12.));
    let mut column = ui.new_child(egui::UiBuilder::new().id_salt(("pane", id)).max_rect(rect));
    column.set_clip_rect(rect.intersect(ui.clip_rect()));
    column.spacing_mut().item_spacing = vec2(7., 7.);
    kit::scroll::keep_bars_visible(&mut column);
    let area = egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        .show(&mut column, body);
    kit::scroll::fade_page(&column, &area, theme::floating());
}

fn rule(ui: &mut Ui) {
    ui.painter().hline(
        ui.available_rect_before_wrap().x_range(),
        ui.cursor().top(),
        egui::Stroke::new(1., theme::separator()),
    );
}

impl Editor {
    pub(super) fn new(selected: u64) -> Self {
        Self {
            selected,
            page: if selected == 0 { 0 } else { 1 },
            gallery: false,
            search: String::new(),
            zones: labels::Zones::default(),
            set_name: String::new(),
            dragging: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        id: Id,
        window: u64,
        layout: Option<u64>,
        settings: &Settings,
        data: &Snapshot,
    ) -> (bool, Option<Settings>) {
        let (scope, active) = settings.active(window, layout);
        let mut bar = active.clone();
        let mut next = settings.clone();
        let mut target = scope;
        if !bar.blocks.iter().any(|b| b.id == self.selected) {
            self.selected = bar
                .blocks
                .iter()
                .find(|b| b.kind == Kind::Quotes)
                .or_else(|| bar.blocks.first())
                .map_or(0, |b| b.id);
        }
        let width = (ctx.content_rect().width() - 32.).clamp(270., 1600.);
        let wide = width >= 1060.;
        let mut done = false;
        let (_, escape) = kit::sheet::show_escapable(ctx, id, width, |ui| {
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(10., 6.);
                ui.horizontal_wrapped(|ui| {
                    title(ui, tr!("Customize status bar"));
                    if let Some(layout) = data.layout.as_deref().filter(|_| wide) {
                        hint(ui, layout);
                    }
                    if wide {
                        let controls = kit::sheet_button_width(ui, tr!("Done"), true)
                            + kit::push_button_width(ui, None, tr!("Restore defaults"))
                            + kit::galley(
                                ui,
                                tr!("Show bar"),
                                kit::size::CALLOUT,
                                kit::REGULAR,
                                theme::text_secondary(),
                                f32::INFINITY,
                            )
                            .size()
                            .x
                            + 76.;
                        ui.add_space((ui.available_size_before_wrap().x - controls - 4.).max(0.));
                    }
                    let toggle = kit::galley(
                        ui,
                        tr!("Show bar"),
                        kit::size::CALLOUT,
                        kit::REGULAR,
                        theme::text_secondary(),
                        f32::INFINITY,
                    )
                    .size()
                    .x + 44.;
                    ui.allocate_ui_with_layout(
                        vec2(toggle, 24.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            hint(ui, tr!("Show bar"));
                            let mut show = !bar.hidden;
                            kit::switch(ui, &mut show, tr!("Show bar"));
                            bar.hidden = !show;
                        },
                    );
                    if button(ui, tr!("Restore defaults")) {
                        bar = Bar::default();
                    }
                    if kit::sheet_button(ui, tr!("Done"), true, true).clicked() {
                        done = true;
                    }
                });
                if !wide {
                    super::choices(
                        ui,
                        id.with("page"),
                        &[(0, tr!("Items")), (1, tr!("Options")), (2, tr!("Display"))],
                        &mut self.page,
                        ui.available_width(),
                    );
                }
            });
            rule(ui);
            let used = ui.cursor().top() - ui.min_rect().top();
            let has_extra = bar.blocks.iter().any(|b| b.expanded_only && b.visible);
            let extra = if has_extra { bar.height as f32 } else { 0. };
            let height = (ctx.content_rect().height() - used - 108. - extra).clamp(104., 565.);
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let mut x = rect.left();
            for (index, fraction) in [(0, 0.31), (1, 0.37), (2, 0.32)] {
                if !wide && index != self.page {
                    continue;
                }
                let w = if wide { width * fraction } else { width };
                let pane_rect = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, height));
                if x > rect.left() {
                    ui.painter().vline(
                        x,
                        rect.y_range(),
                        egui::Stroke::new(1., theme::separator()),
                    );
                }
                pane(ui, pane_rect, index, |ui| match index {
                    0 => self.items(ui, &mut bar, data),
                    1 => self.options(ui, &mut bar, data),
                    _ => self.display(ui, &mut bar, &mut target, window, layout, &mut next),
                });
                x += w;
            }
            rule(ui);
            egui::Frame::new()
                .inner_margin(9)
                .show(ui, |ui| hint(ui, tr!("Live preview")));
            if has_extra {
                let blocks = bar
                    .blocks
                    .iter()
                    .filter(|b| b.expanded_only && b.visible)
                    .collect::<Vec<_>>();
                let (rect, _) = ui.allocate_exact_size(vec2(width, extra), Sense::hover());
                ui.painter().rect_filled(rect, 0., theme::chrome());
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("expanded-preview")
                        .max_rect(rect),
                );
                child.set_clip_rect(rect.intersect(ui.clip_rect()));
                strip::quick(&mut child, None, &bar, data, &blocks, extra);
            }
            let (rect, _) = ui.allocate_exact_size(vec2(width, bar.height as f32), Sense::hover());
            ui.painter().rect_filled(rect, 0., theme::chrome());
            let mut preview = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            let mut shown = bar.clone();
            shown.hidden = false;
            strip::draw(&mut preview, &mut State::default(), &shown, data, true);
        });
        if target != scope {
            next.select(window, layout, target);
        } else if bar != *active {
            next.set(scope, bar);
        }
        (done || escape, (next != *settings).then_some(next))
    }

    fn select(&mut self, id: u64) {
        self.selected = id;
        self.page = 1;
        self.search.clear();
    }

    fn items(&mut self, ui: &mut Ui, bar: &mut Bar, data: &Snapshot) {
        ui.horizontal_wrapped(|ui| {
            title(
                ui,
                if self.gallery {
                    tr!("Block gallery")
                } else {
                    tr!("Items and order")
                },
            );
            if kit::push_button(
                ui,
                Some(if self.gallery {
                    Icon::ChevronLeft
                } else {
                    Icon::Plus
                }),
                if self.gallery {
                    tr!("Back")
                } else {
                    tr!("Add block")
                },
                true,
            )
            .clicked()
            {
                self.gallery = !self.gallery;
            }
        });
        if self.gallery {
            hint(
                ui,
                tr!("Add the same block more than once to use different options."),
            );
            for kind in Kind::ALL {
                ui.push_id(kind, |ui| {
                    let b = bar
                        .blocks
                        .iter()
                        .find(|b| b.kind == kind)
                        .cloned()
                        .unwrap_or_else(|| Block::new(kind, 0));
                    if kit::push_button(
                        ui,
                        Some(icon(kind)),
                        name(kind),
                        bar.blocks.len() < MAX_BLOCKS,
                    )
                    .clicked()
                        && let Some(id) = bar.add(kind)
                    {
                        self.select(id);
                        self.gallery = false;
                    }
                    if data.available(kind) {
                        strip::sample(ui, &b, data);
                    } else {
                        hint(ui, needs(kind));
                    }
                    rule(ui);
                });
            }
            hint(
                ui,
                tr!(
                    "Index movers need a dated membership list licensed for this use and a local screener snapshot."
                ),
            );
            return;
        }
        hint(
            ui,
            tr!("Pin to keep an item when space is short. Use the eye to show or hide it."),
        );
        let mut moved = None;
        ui.spacing_mut().item_spacing.y = 3.;
        let mut selected = None;
        let pointer = ui.input(|i| i.pointer.interact_pos());
        for (index, b) in bar.blocks.iter_mut().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
            let area = Rect::from_min_max(rect.min, rect.max - vec2(60., 0.));
            let response = ui
                .interact(
                    area,
                    ui.scope_id().with(("block", b.id)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::Grab);
            if response.clicked() {
                selected = Some(b.id);
            }
            if response.drag_started() {
                self.dragging = Some(b.id);
            }
            if let Some(from) = self.dragging
                && pointer.is_some_and(|p| rect.contains(p))
            {
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    egui::Stroke::new(1., theme::text_primary()),
                );
                if ui.input(|i| i.pointer.any_released()) {
                    moved = Some((from, index));
                }
            }
            if self.selected == b.id || response.hovered() {
                ui.painter()
                    .rect_filled(rect, 4., theme::selected_tint(self.selected == b.id));
            }
            let tint = if b.visible {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            let y = rect.center().y;
            for (dx, ic) in [(13., Icon::ArrowUpDown), (35., icon(b.kind))] {
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(egui::pos2(rect.left() + dx, y), vec2(15., 15.)),
                    ic,
                    theme::text_secondary(),
                );
            }
            let text = kit::galley(
                ui,
                name(b.kind),
                kit::size::BODY,
                kit::REGULAR,
                tint,
                (area.width() - 50.).max(1.),
            );
            ui.painter().galley(
                egui::pos2(area.left() + 49., y - text.size().y / 2.),
                text,
                tint,
            );
            let mut tools = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("tools", b.id))
                    .max_rect(Rect::from_min_max(
                        egui::pos2(area.right(), rect.top()),
                        rect.max,
                    ))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            if icons::button(
                &mut tools,
                if b.expanded_only {
                    Icon::Layers
                } else {
                    Icon::Pin
                },
                19.,
                if b.expanded_only || b.pinned {
                    theme::text_primary()
                } else {
                    theme::ink(90)
                },
                if b.expanded_only {
                    tr!("Only when expanded")
                } else {
                    tr!("Keep when narrow")
                },
            )
            .clicked()
            {
                if b.expanded_only {
                    b.expanded_only = false;
                } else {
                    b.pinned = !b.pinned;
                }
            }
            if icons::button(
                &mut tools,
                if b.visible { Icon::Eye } else { Icon::EyeSlash },
                19.,
                tint,
                if b.visible { tr!("Hide") } else { tr!("Show") },
            )
            .clicked()
            {
                b.visible = !b.visible;
            }
        }
        if !ui.input(|i| i.pointer.any_down()) {
            self.dragging = None;
        }
        if let Some(id) = selected {
            self.select(id);
        }
        if !ui.ctx().egui_wants_keyboard_input()
            && let Some(index) = bar.blocks.iter().position(|b| b.id == self.selected)
        {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::ALT, Key::ArrowUp) && index > 0 {
                    moved = Some((self.selected, index - 1));
                }
                if i.consume_key(Modifiers::ALT, Key::ArrowDown) && index + 1 < bar.blocks.len() {
                    moved = Some((self.selected, index + 1));
                }
                if i.consume_key(Modifiers::NONE, Key::Space) {
                    bar.blocks[index].visible = !bar.blocks[index].visible;
                }
            });
        }
        if let Some((id, to)) = moved {
            bar.move_to(id, to);
        }
        hint(
            ui,
            tr!("Drag or use Alt + ↑ / ↓ to move. Space shows or hides the selected item."),
        );
    }

    fn options(&mut self, ui: &mut Ui, bar: &mut Bar, data: &Snapshot) {
        use Kind::*;
        let Some(b) = bar.get_mut(self.selected) else {
            hint(ui, tr!("Choose a block to see its options."));
            return;
        };
        title(ui, name(b.kind));
        if data.available(b.kind) {
            strip::sample(ui, b, data);
        } else {
            hint(ui, needs(b.kind));
        }
        let mut side = b.side;
        super::choices(
            ui,
            ui.scope_id().with("side"),
            &[
                (Side::Left, tr!("Left")),
                (Side::Middle, tr!("Middle")),
                (Side::Right, tr!("Right")),
            ],
            &mut side,
            ui.available_width(),
        );
        kit::switch_row(ui, tr!("Only when expanded"), &mut b.expanded_only);
        if matches!(b.kind, Quotes | Sessions) {
            super::picks::choose(ui, b, data, &mut self.search);
            rule(ui);
        }
        if matches!(
            b.kind,
            Quotes
                | Holdings
                | Watchlist
                | Sectors
                | World
                | Sessions
                | Company
                | Calendar
                | Headlines
        ) {
            kit::switch_row(ui, tr!("Rotate every five seconds"), &mut b.rotate);
        }
        if matches!(
            b.kind,
            Quotes | Watchlist | Holdings | World | Sessions | Sectors
        ) {
            ui.horizontal_wrapped(|ui| {
                hint(ui, tr!("Items on the bar"));
                if button(ui, "−") {
                    b.count = b.count.saturating_sub(1).max(1);
                }
                title(ui, &b.count.to_string());
                if button(ui, "+") {
                    b.count = (b.count + 1).min(MAX_PICKS as u8);
                }
            });
        }
        if matches!(b.kind, Watchlist | Holdings) {
            super::choices(
                ui,
                ui.scope_id().with("move"),
                &[
                    (Direction::Up, tr!("Gainers")),
                    (Direction::Down, tr!("Losers")),
                    (Direction::Both, tr!("Both")),
                ],
                &mut b.direction,
                ui.available_width(),
            );
        }
        if matches!(b.kind, Quotes | Holdings | Watchlist | Sectors) {
            let mut changes = vec![
                (Change::Percent, tr!("Percent")),
                (
                    Change::Price,
                    if b.kind == Holdings {
                        tr!("Money")
                    } else {
                        tr!("Price")
                    },
                ),
            ];
            if b.kind != Holdings {
                changes.push((Change::Both, tr!("Both")));
            }
            super::choices(
                ui,
                ui.scope_id().with("change"),
                &changes,
                &mut b.change,
                ui.available_width(),
            );
        }
        if matches!(b.kind, Quotes | Watchlist | Sectors) {
            ui.columns(2, |cols| {
                kit::switch_row(&mut cols[0], tr!("Company mark"), &mut b.mark);
                kit::switch_row(&mut cols[1], tr!("Last price"), &mut b.price);
                kit::switch_row(&mut cols[0], tr!("Intraday sparkline"), &mut b.spark);
                kit::switch_row(&mut cols[1], tr!("Day change"), &mut b.movement);
            });
        }
        if matches!(b.kind, Clock | World) {
            kit::switch_row(ui, tr!("Clock seconds"), &mut b.seconds);
        }
        match b.kind {
            Quotes => {
                hint(
                    ui,
                    tr!(
                        "Select markets from your charts, watchlists or ready picks. Quotes stay in the order you choose."
                    ),
                );
            }
            Sectors => hint(ui, tr!("Strongest and weakest of the 11 US sector funds.")),
            Watchlist | Breadth => {
                for (index, (id, label, _)) in data.lists.iter().enumerate() {
                    if kit::menu_row(
                        ui,
                        kit::MenuRow {
                            checked: b.list.map_or(index == 0, |v| v == *id),
                            ..kit::MenuRow::new(label)
                        },
                    )
                    .clicked()
                    {
                        b.list = Some(*id);
                    }
                }
                if data.lists.is_empty() {
                    hint(ui, tr!("Create a watchlist first."));
                }
            }
            World => {
                kit::search_field(
                    ui,
                    ui.scope_id().with("zone-search"),
                    &mut self.search,
                    tr!("Search time zones"),
                    ui.available_width(),
                );
                let grid = data.focus.as_ref().map_or(Grid::Utc, |f| f.grid);
                let choices = self.zones.choices(grid, data.now, &self.search, &b.zones);
                egui::ScrollArea::vertical()
                    .id_salt("city-list")
                    .max_height(200.)
                    .show_rows(ui, kit::MENU_ROW_HEIGHT, choices.len(), |ui, rows| {
                        for index in rows {
                            let (zone, label, offset) = &choices[index];
                            let checked = b.zones.contains(zone);
                            if kit::menu_row(
                                ui,
                                kit::MenuRow {
                                    checked,
                                    shortcut: Some(offset),
                                    enabled: checked || b.zones.len() < MAX_PICKS,
                                    ..kit::MenuRow::new(label)
                                },
                            )
                            .clicked()
                            {
                                if checked {
                                    b.zones.retain(|z| z != zone);
                                } else {
                                    b.zones.push(*zone);
                                }
                            }
                        }
                    });
            }
            _ => (),
        }
        kit::switch_row(ui, tr!("Show"), &mut b.visible);
        if !b.expanded_only {
            kit::switch_row(ui, tr!("Keep when narrow"), &mut b.pinned);
        }
        if kit::push_button(ui, Some(Icon::Trash), tr!("Remove block"), true).clicked() {
            bar.blocks.retain(|b| b.id != self.selected);
        } else {
            bar.place(self.selected, side);
        }
    }

    fn display(
        &mut self,
        ui: &mut Ui,
        bar: &mut Bar,
        scope: &mut Scope,
        window: u64,
        layout: Option<u64>,
        settings: &mut Settings,
    ) {
        title(ui, tr!("Display"));
        let mut scopes = vec![
            (Scope::Shared, tr!("All windows")),
            (Scope::Window(window), tr!("This window")),
        ];
        if let Some(id) = layout {
            scopes.push((Scope::Layout(id), tr!("This layout")));
        }
        super::choices(
            ui,
            ui.scope_id().with("scope"),
            &scopes,
            scope,
            ui.available_width(),
        );
        hint(ui, tr!("Bar height"));
        super::choices(
            ui,
            ui.scope_id().with("height"),
            &[(28, "28 px"), (30, "30 px"), (32, "32 px")],
            &mut bar.height,
            ui.available_width(),
        );
        kit::switch_row(ui, tr!("Shorten labels first"), &mut bar.shorten);
        kit::switch_row(ui, tr!("Group date ranges"), &mut bar.group_ranges);
        tray::preferences(ui, settings, window);
        hint(
            ui,
            tr!("Connection warnings always stay visible. Other items move into More."),
        );
        let shortcut = crate::ui::shortcut::STATUS_BAR.label();
        if shortcut.is_empty() {
            hint(
                ui,
                tr!("Use All tools to show or hide the bar. F6 focuses it."),
            );
        } else {
            hint(
                ui,
                &tr!(
                    "{shortcut} shows or hides the bar. F6 focuses it.",
                    shortcut = shortcut
                ),
            );
        }
        rule(ui);
        title(ui, tr!("Ready-made sets"));
        ui.horizontal_wrapped(|ui| {
            for (label, preset) in [
                (tr!("Simple"), Preset::Simple),
                (tr!("Day trading"), Preset::Trading),
                (tr!("Long term"), Preset::LongTerm),
                (tr!("Markets"), Preset::Markets),
            ] {
                if button(ui, label) {
                    *bar = Bar::preset(preset);
                }
            }
        });
        title(ui, tr!("Saved sets"));
        field(ui, &mut self.set_name, tr!("Set name"));
        let key = self.set_name.trim();
        if kit::push_button(
            ui,
            Some(Icon::Plus),
            tr!("Save as new set"),
            !key.is_empty()
                && !settings.library.sets.contains_key(key)
                && settings.library.sets.len() < MAX_SETS,
        )
        .clicked()
        {
            settings.library.sets.insert(key.to_owned(), bar.clone());
            self.set_name.clear();
        }
        settings.library.sets.retain(|key, saved| {
            ui.horizontal_wrapped(|ui| {
                if button(ui, key) {
                    *bar = saved.clone();
                }
                !icons::button(
                    ui,
                    Icon::Trash,
                    17.,
                    theme::text_secondary(),
                    tr!("Remove set"),
                )
                .clicked()
            })
            .inner
        });
    }
}

pub(super) fn needs(k: Kind) -> &'static str {
    use Kind::*;
    match k {
        Profit => tr!("Day profit needs a connected trading account that reports it."),
        Positions => tr!("Sign in for trading to see account figures."),
        Company => tr!("Needs upcoming company events for the chart."),
        Headlines => super::news::requirement(),
        Dividend => tr!("Needs a declared dividend for a holding."),
        Holdings | Portfolio => tr!("Needs a portfolio with current prices."),
        Replay => tr!("Appears during Bar Replay."),
        Calendar => tr!("Needs an economic calendar."),
        _ => tr!("Needs a compatible chart."),
    }
}
