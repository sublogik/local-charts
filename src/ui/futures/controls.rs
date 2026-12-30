use super::columns::{band, fit, rule};
use super::navigation::Navigation;
use super::words;
use super::{Invalid, List, Mode};
use crate::i18n::tr;
use crate::model::futures::{Category, Group, Root};
use crate::ui::{
    accessibility,
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Align2, Id, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

pub(super) enum Choice {
    Group(List),
    Root(Root),
    Mode(Mode),
    Search,
    New,
    Edit(usize),
    Expired,
    Inspect,
}

fn items(
    ui: &Ui,
    trigger: &Response,
    entries: Vec<(String, bool, Option<Icon>, Choice)>,
) -> Option<Choice> {
    let labels = entries
        .iter()
        .map(|(name, ..)| name.as_str())
        .collect::<Vec<_>>();
    let selected = kit::fitted_menu(ui, trigger, egui::RectAlign::BOTTOM_START, &labels, |ui| {
        let height = (ui.ctx().content_rect().height() - 50.0).clamp(60.0, kit::MENU_MAX_HEIGHT);
        egui::ScrollArea::vertical()
            .max_height(height)
            .show(ui, |ui| {
                for (i, (label, checked, icon, _)) in entries.iter().enumerate() {
                    let mut row = kit::MenuRow::new(label);
                    row.checked = *checked;
                    row.icon = *icon;
                    if kit::menu_row(ui, row).clicked() {
                        ui.close();
                        return Some(i);
                    }
                }
                None
            })
            .inner
    })??;
    entries
        .into_iter()
        .nth(selected)
        .map(|(_, _, _, choice)| choice)
}

fn wanted(r: &Response) -> bool {
    r.clicked() || egui::Popup::is_id_open(&r.ctx, egui::Popup::default_response_id(r))
}

fn button(ui: &mut Ui, id: Id, rect: Rect, text: &str, active: bool, arrow: bool) -> Response {
    let r = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if r.hovered() || active {
        ui.painter().rect_filled(
            rect.shrink(2.0),
            4.0,
            kit::primary(if active { 0.09 } else { 0.05 }),
        );
    }
    let tint = if r.hovered() || active {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let mut room = rect.shrink2(vec2(6.0, 0.0));
    if arrow {
        room.max.x -= 13.0;
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(room.right() + 9.0, room.center().y), Vec2::splat(10.0)),
            Icon::ChevronDown,
            tint,
        );
    }
    let mut g = fit(ui, text, 12.0, tint, room.width());
    // Keep the selected family visible when even its symbol and venue
    // need two lines. The arrow and the hit target stay in the same place.
    if g.elided
        && arrow
        && let Some((symbol, venue)) = text.split_once(" · ")
    {
        let first = fit(ui, symbol, 11.0, tint, room.width());
        let mut top = room;
        top.max.y = room.center().y;
        ui.painter().galley(
            Align2::CENTER_CENTER
                .align_size_within_rect(first.size(), top)
                .min,
            first,
            tint,
        );
        room.min.y = top.max.y;
        g = fit(ui, venue, 10.0, tint, room.width());
    }
    let cut = g.elided;
    ui.painter().galley(
        Align2::CENTER_CENTER
            .align_size_within_rect(g.size(), room)
            .min,
        g,
        tint,
    );
    let r = accessibility::label(r, text);
    if cut { r.on_hover_text(text) } else { r }
}

fn natural(ui: &Ui, text: &str) -> f32 {
    kit::galley(
        ui,
        text,
        12.0,
        kit::REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    )
    .size()
    .x
}

/// Trigger widths follow translated labels. When there is no space for
/// one, the same command remains in the group or root menu.
pub(super) fn toolbar(ui: &mut Ui, nav: &Navigation, s: &super::Snapshot<'_>) -> Option<Choice> {
    let area = band(ui, 28.0);
    rule(ui, area);
    let cfg = &nav.settings;
    let overview = cfg.mode == Mode::Overview;
    let group = match cfg.list {
        List::BuiltIn(c) => words::category(c),
        List::Own(i) => &cfg.groups[i].name,
        List::Search => tr!("Search"),
    };
    let root_name = |r: &Root| {
        if matches!(cfg.list, List::BuiltIn(_)) {
            format!("{} · {}", r.symbol(), r.exchange())
        } else {
            format!("{} · {} {}", r.symbol(), r.exchange(), r.currency())
        }
    };
    let root = if overview {
        tr!("All roots").to_owned()
    } else {
        root_name(&cfg.root)
    };
    // A linked symbol can replace the rows of an open menu between
    // mouse down and up. Commands belong to the list that was pressed.
    let bar = ui
        .scope_id()
        .with(("tools", cfg.list, &cfg.root, cfg.mode, cfg.expired));
    let mut left = area.left() + 3.0;
    let mut right = area.right() - 3.0;
    let mut take_right = |width: f32| {
        right -= width;
        Rect::from_min_size(pos2(right, area.top()), vec2(width, area.height()))
    };
    let waiting_for_expired = cfg.expired
        && cfg.mode == Mode::Months
        && s.state.connected()
        && s.chain(&cfg.root).is_none_or(|c| !c.includes_expired);
    if s.state == super::State::Loading || waiting_for_expired {
        kit::loading::LoadingIndicator::new().size(12.0).paint_at(
            ui,
            Rect::from_center_size(take_right(22.0).center(), Vec2::splat(12.0)),
        );
    }
    let mut selected = None;
    for (key, icon, tip, choice) in [
        (
            "details",
            Icon::InfoCircle,
            tr!("Contract details"),
            Choice::Inspect,
        ),
        ("search", Icon::Magnifier, tr!("Search"), Choice::Search),
    ] {
        let id = if matches!(choice, Choice::Inspect) {
            let front = s
                .chain(&cfg.root)
                .and_then(|c| c.front(s.now_ms))
                .map(|m| m.con_id);
            bar.with((key, nav.selection, front, s.generation))
        } else {
            bar.with(key)
        };
        if kit::hover_button(ui, take_right(27.0), id, icon, tip, true, true).clicked() {
            selected = Some(choice);
        }
    }
    let spread = cfg.mode == Mode::Spreads;
    let mode = if spread { Mode::Months } else { Mode::Spreads };
    if !overview {
        let label = if spread {
            tr!("Months")
        } else {
            tr!("Calendar spreads")
        };
        let width = natural(ui, label) + 18.0;
        let click = if area.width() > width + 342.0 {
            button(
                ui,
                bar.with("spreads"),
                take_right(width),
                label,
                spread,
                false,
            )
            .clicked()
        } else {
            kit::hover_button(
                ui,
                take_right(27.0),
                bar.with("spreads"),
                Icon::ArrowLeftRight,
                label,
                true,
                true,
            )
            .clicked()
        };
        if click {
            selected = Some(Choice::Mode(mode));
        }
        let label = tr!("Show expired contracts (2 years)");
        let length = natural(ui, label) + 32.0;
        if !spread && area.width() > length + width + 360.0 {
            let target = take_right(length);
            let r = button(ui, bar.with("expired"), target, label, cfg.expired, false);
            if cfg.expired {
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(
                        pos2(target.left() + 8.0, target.center().y),
                        Vec2::splat(10.0),
                    ),
                    Icon::Check,
                    theme::text_secondary(),
                );
            }
            if r.clicked() {
                selected = Some(Choice::Expired);
            }
        }
    }
    let remaining = right - left;
    let root_w = (natural(ui, &root) + 27.0).min((remaining - 32.0).max(72.0));
    let group_w = (natural(ui, group) + 27.0).min((remaining - root_w - 3.0).max(27.0));
    let rect = |x, w| Rect::from_min_size(pos2(x, area.top()), vec2(w, area.height()));
    let groups = if fit(ui, group, 12.0, theme::text_secondary(), group_w - 25.0).elided {
        let r = kit::hover_button(
            ui,
            rect(left, 27.0),
            bar.with("groups"),
            Icon::List,
            group,
            true,
            true,
        );
        left += 28.0;
        r
    } else {
        let r = button(
            ui,
            bar.with("groups"),
            rect(left, group_w),
            group,
            false,
            true,
        );
        left += group_w + 3.0;
        r
    };
    if wanted(&groups) {
        let mut entries = Vec::new();
        if let List::Own(i) = cfg.list {
            entries.push((
                tr!("Edit group").into(),
                false,
                Some(Icon::Pencil),
                Choice::Edit(i),
            ));
        }
        entries.push((
            tr!("New group").into(),
            false,
            Some(Icon::Plus),
            Choice::New,
        ));
        for c in Category::ALL {
            let list = List::BuiltIn(c);
            entries.push((
                words::category(c).into(),
                cfg.list == list,
                None,
                Choice::Group(list),
            ));
        }
        for (i, g) in cfg.groups.iter().enumerate() {
            let list = List::Own(i);
            entries.push((g.name.clone(), cfg.list == list, None, Choice::Group(list)));
        }
        if let Some(c) = items(ui, &groups, entries) {
            selected = Some(c);
        }
    }
    let roots = button(ui, bar.with("roots"), rect(left, root_w), &root, true, true);
    if wanted(&roots) {
        let mut entries = vec![(
            tr!("All roots").into(),
            overview,
            None,
            Choice::Mode(Mode::Overview),
        )];
        if !overview {
            entries.push((
                tr!("Expired (2 years)").into(),
                cfg.expired,
                None,
                Choice::Expired,
            ));
            entries.push((
                tr!("Calendar spreads").into(),
                spread,
                None,
                Choice::Mode(mode),
            ));
        }
        for r in &nav.roots {
            entries.push((
                root_name(r),
                !overview && &cfg.root == r,
                None,
                Choice::Root(r.clone()),
            ));
        }
        entries.push((
            tr!("Search").into(),
            false,
            Some(Icon::Magnifier),
            Choice::Search,
        ));
        if let Some(c) = items(ui, &roots, entries) {
            selected = Some(c);
        }
    }
    selected
}

pub(super) struct Editor {
    group: bool,
    target: Option<(usize, Group)>,
    name: String,
    lines: String,
    focus: bool,
    confirm_delete: bool,
    error: Option<Invalid>,
}

impl Editor {
    pub fn search() -> Self {
        Self {
            group: false,
            target: None,
            name: String::new(),
            lines: String::new(),
            focus: true,
            confirm_delete: false,
            error: None,
        }
    }

    pub fn group(existing: Option<(usize, &Group)>, root: &Root) -> Self {
        let mut editor = Self::search();
        editor.group = true;
        if let Some((index, group)) = existing {
            editor.target = Some((index, group.clone()));
            editor.name = group.name.clone();
            editor.lines = group
                .roots
                .iter()
                .map(qualified)
                .collect::<Vec<_>>()
                .join("\n");
        } else {
            editor.lines = qualified(root);
        }
        editor
    }

    /// A draft can outlive its page. Retain only the entered values
    /// and the original group, never a pending destructive confirmation.
    pub fn suspend(mut self) -> Self {
        self.name.shrink_to_fit();
        self.lines.shrink_to_fit();
        self.confirm_delete = false;
        self.focus = true;
        self
    }

    pub fn resume(mut self, nav: &Navigation) -> Self {
        if let Some((_, original)) = self.target.take() {
            if let Some(i) = nav.settings.groups.iter().position(|g| g == &original) {
                self.target = Some((i, original));
            } else {
                // Don't let Done replace a different group at this index.
                self.error = Some(Invalid::Missing);
            }
        }
        self
    }

    pub fn heap(&self) -> usize {
        self.name.capacity()
            + self.lines.capacity()
            + self.target.as_ref().map_or(0, |(_, group)| {
                group.name.capacity()
                    + group.roots.capacity() * size_of::<Root>()
                    + group
                        .roots
                        .iter()
                        .map(super::sleep::root_heap)
                        .sum::<usize>()
            })
    }

    /// None while open, then whether preferences changed.
    pub fn show(&mut self, ui: &mut Ui, nav: &mut Navigation, focused: bool) -> Option<bool> {
        let index = self.target.as_ref().map(|(i, _)| *i);
        let scope = ui.scope_id().with(("group", self.group, index));
        if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            return Some(false);
        }
        egui::ScrollArea::vertical()
            .id_salt("form")
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        let width = ui.available_width().min(480.0);
                        ui.set_width(width);
                        if self.group {
                            kit::field_title(ui, tr!("Group name"));
                            let r = self.field(ui, scope.with("name"), width, true);
                            if focused && std::mem::take(&mut self.focus) {
                                r.request_focus();
                            }
                        }
                        kit::field_title(
                            ui,
                            if self.group {
                                tr!("One root per line")
                            } else {
                                tr!("Find a futures root")
                            },
                        );
                        let field = if self.group {
                            // A long list must scroll independently of the
                            // validation message and the save/cancel buttons.
                            egui::ScrollArea::vertical()
                                .id_salt("root-list")
                                .max_height((ui.available_height() - 90.0).max(56.0))
                                .show(ui, |ui| self.field(ui, scope.with("roots"), width, false))
                                .inner
                        } else {
                            self.field(ui, scope.with("roots"), width, false)
                        };
                        if focused && std::mem::take(&mut self.focus) {
                            field.request_focus();
                        }
                        if let Some(error) = self.error {
                            let text = match error {
                                Invalid::Name => {
                                    tr!("Use a unique group name of up to 36 characters.")
                                        .to_owned()
                                }
                                Invalid::Duplicate(line) => {
                                    tr!("Duplicate root on line {line}.", line = line)
                                }
                                Invalid::Root(line) => {
                                    tr!("Check the root on line {line}.", line = line)
                                }
                                Invalid::Limit => {
                                    tr!("You can keep 24 groups of up to 64 roots each.").to_owned()
                                }
                                Invalid::InputLength => {
                                    tr!("The list is too long. Remove extra spaces or blank lines.")
                                        .to_owned()
                                }
                                Invalid::Missing => {
                                    tr!("This group changed. Save these edits as a new group.")
                                        .to_owned()
                                }
                            };
                            ui.colored_label(kit::RED, text);
                        } else {
                            kit::field_hint(
                                ui,
                                tr!("Use ES or a root, exchange and currency like HSI HKFE HKD."),
                            );
                        }
                        let mut done = None;
                        ui.horizontal_wrapped(|ui| {
                            let label = if self.group {
                                tr!("Done")
                            } else {
                                tr!("Search")
                            };
                            let enter = focused
                                && !self.group
                                && field.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if kit::push_button(ui, None, label, true).clicked() || enter {
                                let result = if self.group {
                                    nav.save_group(index, &self.name, &self.lines)
                                } else {
                                    Root::parse(&self.lines)
                                        .map(|root| nav.expand(root))
                                        .ok_or(Invalid::Root(1))
                                };
                                match result {
                                    Ok(()) => done = Some(true),
                                    Err(why) => self.error = Some(why),
                                }
                            }
                            if kit::push_button(ui, None, tr!("Cancel"), true).clicked() {
                                done = Some(false);
                            }
                            if let Some(i) = index {
                                let text = if self.confirm_delete {
                                    tr!("Delete group")
                                } else {
                                    tr!("Delete")
                                };
                                if kit::push_button(ui, Some(Icon::Trash), text, true).clicked() {
                                    if self.confirm_delete {
                                        nav.delete_group(i);
                                        done = Some(true);
                                    } else {
                                        self.confirm_delete = true;
                                    }
                                }
                            }
                        });
                        done
                    })
                    .inner
            })
            .inner
    }

    fn field(&mut self, ui: &mut Ui, id: Id, width: f32, name: bool) -> Response {
        let frame = kit::input_frame(ui.memory(|m| m.has_focus(id)));
        let field = if name {
            kit::TextEdit::singleline(&mut self.name).char_limit(Group::MAX_NAME + 1)
        } else if self.group {
            kit::TextEdit::multiline(&mut self.lines)
                .desired_rows(3)
                .char_limit(Group::MAX_INPUT + 1)
        } else {
            kit::TextEdit::singleline(&mut self.lines).char_limit(Root::MAX_INPUT + 1)
        };
        let r = ui.add(field.frame(frame).id(id).desired_width(width));
        if r.changed() {
            self.error = None;
            self.confirm_delete = false;
        }
        r
    }
}

fn qualified(root: &Root) -> String {
    format!("{} {} {}", root.symbol(), root.exchange(), root.currency())
}
