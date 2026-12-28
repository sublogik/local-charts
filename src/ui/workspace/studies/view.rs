use super::*;
use crate::model::indicators::BuiltIn;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Align, Layout, Rect, Ui, vec2};

pub(super) fn title(ui: &mut Ui, text: &str) {
    ui.label(kit::text(text, 15.0, kit::SEMIBOLD, theme::text_primary()));
}

pub(super) fn subtle(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(kit::text(text, 13.0, kit::REGULAR, theme::text_secondary())).wrap());
}

pub(super) fn item(ui: &mut Ui, text: &str, selected: bool, suffix: &str, scroll: bool) -> bool {
    let w = ui.available_width().max(35.0);
    let (rect, hit) = ui.allocate_exact_size(vec2(w, 29.0), egui::Sense::click());
    let hit =
        crate::ui::accessibility::label(hit, text).on_hover_cursor(egui::CursorIcon::PointingHand);
    if scroll {
        hit.scroll_to_me(Some(Align::Center))
    }
    if hit.hovered() || hit.has_focus() || selected {
        let color = if selected {
            theme::selected_tint(hit.hovered())
        } else {
            theme::quaternary(0.6)
        };
        ui.painter().rect_filled(rect, 6.0, color);
    }
    let color = if selected {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let right = kit::galley(ui, suffix, 14.0, kit::MEDIUM, theme::accent(), w * 0.3);
    let name = kit::galley(
        ui,
        text,
        14.0,
        if selected { kit::SEMIBOLD } else { kit::MEDIUM },
        color,
        (w - right.size().x - 23.0).max(1.0),
    );
    let cut = name.elided;
    let loc = |x, y| egui::pos2(x, rect.center().y - y * 0.5);
    ui.painter()
        .galley(loc(rect.left() + 8.0, name.size().y), name, color);
    ui.painter().galley(
        loc(rect.right() - right.size().x - 8.0, right.size().y),
        right,
        theme::accent(),
    );
    if cut {
        hit.on_hover_text(text).clicked()
    } else {
        hit.clicked()
    }
}

impl Editor {
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        if self.copying.is_some() {
            return self.copy_dialog(ctx);
        }
        if let Some(destinations) = &mut self.destinations
            && destinations.choosing(
                ctx,
                egui::Id::unique("study-destinations"),
                tr!("Choose where to apply this template. Applying replaces indicators on the chosen charts and keeps symbols, intervals and drawings."),
            )
        {
            return None;
        }
        let room = ctx.content_rect().size();
        let width = (room.x - 26.0).clamp(285.0, 1070.0);
        let height = (room.y - 34.0).clamp(284.0, 685.0);
        let id = egui::Id::unique("study-editor");
        let (event, esc) = kit::sheet::show_escapable(ctx, id, width, |ui| {
            ui.set_height(height);
            let mut out = None;
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                ui.set_width(width - 32.0);
                ui.set_height(height - 32.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 9.0);
                if self.confirm.is_some() {
                    out = self.confirmation(ui);
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(kit::text(
                        tr!("Indicator templates"),
                        if width < 450.0 { 17.0 } else { 21.0 },
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ));
                    if self.saved && self.error.is_none() {
                        let status = if self.copied {
                            tr!("Indicator copied")
                        } else {
                            tr!("Saved")
                        };
                        ui.label(kit::text(status, 13.0, kit::MEDIUM, kit::GREEN));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close = if self.destinations.is_none() {
                            tr!("Skip")
                        } else {
                            tr!("Close")
                        };
                        if kit::sheet_button(ui, close, false, true).clicked() {
                            out = self.close()
                        }
                    });
                });
                if let Some(err) = self.error.as_deref() {
                    ui.add(
                        egui::Label::new(kit::text(err, 13.0, kit::MEDIUM, kit::ORANGE)).truncate(),
                    )
                    .on_hover_text(err);
                }
                let compact = width < 954.0;
                if compact {
                    kit::segmented_filling(
                        ui,
                        id.with("section"),
                        &[
                            (Page::Library, tr!("Templates")),
                            (Page::Contents, tr!("Indicators")),
                            (Page::Details, tr!("Customize")),
                        ],
                        &mut self.page,
                        ui.available_width(),
                    );
                }
                let space = ui.available_rect_before_wrap();
                let bottom = if compact
                    && self
                        .destinations
                        .as_ref()
                        .is_some_and(Destinations::multiple)
                {
                    84.0
                } else {
                    46.0
                };
                let body = space.with_max_y((space.bottom() - bottom).max(space.top() + 48.0));
                let mut child = |rect: Rect, salt: &'static str| {
                    let mut area =
                        ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect));
                    area.set_clip_rect(area.clip_rect().intersect(rect));
                    area
                };
                if compact {
                    let mut pane = child(body, "focus");
                    match self.page {
                        Page::Library => self.sidebar(&mut pane),
                        Page::Contents => self.contents(&mut pane, &mut out),
                        Page::Details => self.details(&mut pane),
                    }
                } else {
                    let one = body.left() + 213.0;
                    let two = body.right() - 357.0;
                    let mut side = child(body.with_max_x(one - 12.0), "side");
                    let mut center =
                        child(body.with_min_x(one + 12.0).with_max_x(two - 12.0), "center");
                    let mut detail = child(body.with_min_x(two + 12.0), "detail");
                    self.sidebar(&mut side);
                    self.contents(&mut center, &mut out);
                    self.details(&mut detail);
                    for x in [one, two] {
                        ui.painter().vline(
                            x,
                            body.y_range(),
                            egui::Stroke::new(1.0, theme::separator()),
                        );
                    }
                }
                let mut footer = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("footer")
                        .max_rect(space.with_min_y(body.bottom() + 7.0)),
                );
                if compact && let Some(destinations) = &mut self.destinations {
                    destinations.button(&mut footer);
                }
                footer.horizontal_wrapped(|ui| {
                    if !compact && let Some(destinations) = &mut self.destinations {
                        destinations.button(ui);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(destinations) = &self.destinations
                            && kit::sheet_button(ui, tr!("Apply"), true, !destinations.is_empty())
                                .clicked()
                        {
                            out = self.request_apply()
                        }
                        if kit::sheet_button(
                            ui,
                            tr!("Use for new charts"),
                            self.destinations.is_none(),
                            !self.read_only,
                        )
                        .clicked()
                        {
                            out = self.write(SaveMode::Choose)
                        }
                    });
                });
            });
            out
        });
        if esc && event.is_none() {
            self.close()
        } else {
            event
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let mut choose = None;
        let preferred = self.book.choice(self.personal);
        let saved = &self.book;
        let mut reveal = self.scroll_to_selection;
        egui::ScrollArea::vertical()
            .id_salt("choices")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if self.current.is_some()
                    && item(ui, tr!("On this chart"), self.selected.is_none(), "", false)
                {
                    choose = Some(None)
                }
                let mut entry = |ui: &mut Ui, c: Choice| {
                    let active = self.selected == Some(c);
                    if item(
                        ui,
                        saved.name(c).unwrap_or(""),
                        active,
                        if preferred == c { "★" } else { "" },
                        reveal && active,
                    ) {
                        choose = Some(Some(c))
                    }
                    if active {
                        reveal = false
                    }
                };
                if !self.book.entries.is_empty() {
                    ui.add_space(8.0);
                    title(ui, tr!("My templates"));
                    ui.add_space(4.0);
                    for template in &self.book.entries {
                        entry(ui, Choice::Saved(template.id))
                    }
                }
                ui.add_space(8.0);
                title(ui, tr!("Presets"));
                ui.add_space(4.0);
                for p in Starter::ALL {
                    if p == Starter::Kullamagi {
                        ui.add_space(10.0);
                        title(ui, tr!("Trader setups"));
                        ui.add_space(4.0);
                    }
                    entry(ui, Choice::Preset(p));
                }
            });
        self.scroll_to_selection = false;
        if let Some(pick) = choose {
            self.pick(pick)
        }
    }

    fn contents(&mut self, ui: &mut Ui, event: &mut Option<Action>) {
        egui::ScrollArea::vertical()
            .id_salt(("set", self.selected))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let label = self
                    .selected
                    .and_then(|c| self.book.name(c))
                    .unwrap_or(tr!("On this chart"));
                ui.add(
                    egui::Label::new(kit::text(label, 18.0, kit::SEMIBOLD, theme::text_primary()))
                        .wrap(),
                );
                if let Some(Choice::Preset(preset)) = self.selected {
                    subtle(ui, preset.description());
                    if let Some(url) = preset.reference() {
                        kit::open_button(ui, tr!("Source"), url);
                    }
                }
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    title(
                        ui,
                        &format!("{}  {}", tr!("Indicators"), self.draft.count()),
                    );
                    if kit::push_button(ui, Some(Icon::Plus), tr!("Add"), true).clicked() {
                        self.show_catalog()
                    }
                });
                ui.spacing_mut().item_spacing.y = 3.0;
                if self.draft.count() == 0 {
                    subtle(ui, tr!("Price only"));
                }
                self.script_list(ui);
                ui.spacing_mut().item_spacing.y = 9.0;
                ui.add_space(9.0);
                if self.read_only {
                    return;
                }
                if kit::field(
                    ui,
                    "template-name",
                    tr!("Template name"),
                    None,
                    tr!("Name"),
                    &mut self.name,
                    false,
                )
                .changed()
                {
                    self.saved = false;
                    self.error = None;
                }
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(Choice::Saved(id)) = self.selected {
                        if kit::sheet_button(ui, tr!("Update"), false, self.dirty()).clicked() {
                            *event = self.write(SaveMode::Update(id));
                        }
                        if kit::sheet_button(ui, tr!("Save as new"), false, true).clicked() {
                            *event = self.write(SaveMode::New)
                        }
                        if icons::button(
                            ui,
                            Icon::Trash,
                            18.0,
                            theme::text_secondary(),
                            tr!("Delete template"),
                        )
                        .clicked()
                        {
                            self.confirm = Some(Confirm::Delete(id));
                        }
                    } else if kit::sheet_button(ui, tr!("Save template"), false, true).clicked() {
                        *event = self.write(SaveMode::New)
                    }
                    if self.dirty() && kit::sheet_button(ui, tr!("Reset"), false, true).clicked() {
                        self.load(self.selected);
                    }
                });
            });
    }

    fn script_list(&mut self, ui: &mut Ui) {
        let mut remove = None;
        let mut open = None;
        for (i, s) in self.draft.scripts.iter().enumerate() {
            let choice = Study::Script(i);
            let suffix = if s.visible { "›" } else { "—" };
            ui.push_id(("entry", s.id), |ui| {
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 36.0).max(24.0);
                    ui.allocate_ui_with_layout(vec2(w, 29.0), Layout::top_down(Align::Min), |ui| {
                        if item(ui, &s.name, self.active == Some(choice), suffix, false) {
                            open = Some(choice)
                        }
                    });
                    if icons::button(
                        ui,
                        Icon::Xmark,
                        16.0,
                        theme::text_secondary(),
                        tr!("Remove"),
                    )
                    .clicked()
                    {
                        remove = Some(i)
                    }
                });
            });
        }
        for study in BuiltIn::ALL {
            if study != BuiltIn::Vrvp
                && study.applied(&self.draft.native)
                && item(ui, study.display_title(), false, tr!("Remove"), false)
            {
                study.set_applied(&mut self.draft.native, false);
                self.saved = false;
            }
        }
        if self.draft.native.visible_volume_profile
            && item(
                ui,
                BuiltIn::Vrvp.display_title(),
                self.active == Some(Study::Profile),
                if self.draft.native.hide_volume_profile {
                    "—"
                } else {
                    "›"
                },
                false,
            )
        {
            open = Some(Study::Profile)
        }
        if let Some(i) = remove {
            self.draft.scripts.remove(i);
            self.edits = None;
            self.active = None;
            self.saved = false;
        } else if let Some(edit) = open {
            self.open_details(edit);
        }
    }

    fn confirmation(&mut self, ui: &mut Ui) -> Option<Action> {
        let confirm = self.confirm?;
        let (question, button) = match confirm {
            Confirm::Change(_) | Confirm::Close => {
                (tr!("Discard unsaved template changes?"), tr!("Discard"))
            }
            Confirm::Delete(_) => (
                tr!("Delete this saved template? Open charts will stay as they are."),
                tr!("Delete"),
            ),
            Confirm::Replace { pending } => (
                if pending {
                    tr!(
                        "Replace indicators and cancel unfinished setups on the selected charts? Undo can restore applied indicators only."
                    )
                } else {
                    tr!(
                        "Replace indicators on the selected charts? You can undo the changes together."
                    )
                },
                tr!("Apply"),
            ),
        };
        let mut event = None;
        let name = self
            .selected
            .and_then(|key| self.book.name(key))
            .unwrap_or(tr!("On this chart"));
        ui.add_space((ui.available_height() * 0.33).max(2.0));
        ui.label(kit::text(name, 18.0, kit::SEMIBOLD, theme::text_primary()));
        subtle(ui, question);
        ui.horizontal_wrapped(|ui| {
            if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                self.confirm = None;
            }
            if kit::sheet_button(ui, button, true, true).clicked() {
                event = self.confirmed()
            }
        });
        event
    }
}
