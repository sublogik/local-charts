//! Selecting a template changes the preview. Only Apply writes a look to the chart.
use super::*;
use crate::ui::kit::focus;

struct Actions {
    outcome: ManageOutcome,
    new_charts: Option<Option<TemplateId>>,
    duplicate: bool,
    rename: bool,
}

pub(super) fn manage_dialog(
    ctx: &egui::Context,
    state: &mut TemplateState,
    store: &SharedStore,
    card: &mut ChartCard,
    preview: Preview<'_>,
    manage: &mut Manage,
) -> ManageOutcome {
    let mut entries = state.entries(store);
    entries.sort_by_key(|entry| entry.built_in);
    let load_error = state.templates(store).load_error().map(str::to_owned);
    let new_charts = lock(store).default_chart_template_cached().id;
    let mut actions = Actions {
        outcome: ManageOutcome::Stay,
        new_charts: None,
        duplicate: false,
        rename: false,
    };
    let id = Id::unique("chart-template-manage");
    let width = (ctx.content_rect().width() - 32.).clamp(280., 1028.);
    let height = (ctx.content_rect().height() - 160.).clamp(130., 508.);
    let mut index = entries
        .iter()
        .position(|entry| Some(entry.id) == manage.selected)
        .unwrap_or_default();
    let mut moved = manage.selected.is_none() || std::mem::take(&mut manage.reveal);
    let mut apply = false;
    if manage.renaming.is_none() && focus::modal_keys(ctx, id) && !ctx.text_edit_focused() {
        ctx.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                index = (index + 1) % entries.len();
                moved = true;
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                index = (index + entries.len() - 1) % entries.len();
                moved = true;
            }
        });
    }
    let (_, escaped) = sheet::show_escapable(ctx, id, width, |ui| {
        if header(ui, manage.renaming.is_none(), &mut actions) {
            actions.outcome = ManageOutcome::Close;
        }
        kit::divider(ui);
        let (body, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let mut list = body;
        let mut details = body;
        if width >= 600. {
            list.max.x = body.left() + width * 0.338;
            details.min.x = list.right();
            ui.painter().vline(
                list.right(),
                body.y_range(),
                egui::Stroke::new(1., kit::hairline()),
            );
        } else {
            list.max.y = body.top() + (height * 0.35).min(160.);
            details.min.y = list.bottom();
            ui.painter().hline(
                body.x_range(),
                list.bottom(),
                egui::Stroke::new(1., kit::hairline()),
            );
        }
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(list.shrink(10.)));
        left.add_enabled_ui(manage.renaming.is_none(), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("templates-list")
                .auto_shrink([false, false])
                .min_scrolled_height(0.)
                .show(ui, |ui| {
                    for built_in in [false, true] {
                        ui.add_space(5.);
                        heading(
                            ui,
                            if built_in {
                                tr!("Presets")
                            } else {
                                tr!("My templates")
                            },
                        );
                        ui.add_space(5.);
                        if !built_in && entries[0].built_in {
                            ui.label(kit::text(
                                if load_error.is_some() {
                                    tr!("Saved templates could not be read")
                                } else {
                                    tr!("None saved yet")
                                },
                                size::SUBHEADLINE,
                                REGULAR,
                                theme::text_secondary(),
                            ));
                        }
                        for (i, entry) in entries
                            .iter()
                            .enumerate()
                            .filter(|(_, entry)| entry.built_in == built_in)
                        {
                            let response =
                                row(ui, preview, entry, i == index, new_charts == Some(entry.id));
                            if response.clicked() {
                                index = i;
                            }
                            if i == index && moved {
                                response.scroll_to_me(None);
                            }
                        }
                        ui.add_space(10.);
                    }
                });
        });
        let entry = &entries[index];
        manage.selected = Some(entry.id);
        let mut right =
            ui.new_child(egui::UiBuilder::new().max_rect(details.shrink2(vec2(20., 12.))));
        egui::ScrollArea::vertical()
            .id_salt("look-detail")
            .auto_shrink([false, false])
            .min_scrolled_height(0.)
            .show(&mut right, |ui| {
                if let Some(error) = load_error.as_deref() {
                    let message = tr!(
                        "Saved templates could not be read ({error}). They have been left as they are; presets still work.",
                        error = error
                    );
                    ui.label(kit::text(message, size::SUBHEADLINE, REGULAR, kit::ORANGE));
                }
                if let Some(error) = &manage.error {
                    ui.label(kit::text(error, size::SUBHEADLINE, REGULAR, kit::ORANGE));
                }
                if let Some(renaming) = &mut manage.renaming {
                    if rename(ui, renaming, &mut actions) {
                        manage.renaming = None;
                    }
                    return;
                }
                let look = state.scope.merge(&card.appearance(), &entry.appearance);
                description(ui, entry, preview, &look, &mut actions, manage);
                let plot_height = (details.height() - 252.).clamp(115., 250.);
                preview.show(ui, &look, plot_height);
                ui.add_space(16.);
                scope_picker(ui, &mut state.scope);
                ui.add_space(10.);
                let mut is_default = new_charts == Some(entry.id);
                ui.horizontal_wrapped(|ui| {
                    if kit::switch(ui, &mut is_default, tr!("Start new charts with this template")).clicked() {
                        actions.new_charts = Some(is_default.then_some(entry.id));
                    }
                    ui.label(kit::text(
                        tr!("Start new charts with this template"),
                        size::BODY,
                        REGULAR,
                        theme::text_primary(),
                    ));
                })
                .response
                .on_hover_text(if is_default {
                    tr!("New charts start with this template. Click to stop.")
                } else {
                    tr!("Start new charts with this template")
                });
            });
        let editing = manage.renaming.is_some();
        sheet::footer_split(
            ui,
            |ui| {
                if width > 790. {
                    for (key, text) in [
                        ("↑ ↓", tr!("Preview")),
                        ("↵", tr!("Apply")),
                        ("⎋", tr!("Close")),
                    ] {
                        ui.label(kit::text(
                            key,
                            size::CAPTION,
                            REGULAR,
                            theme::text_tertiary(),
                        ));
                        ui.label(kit::text(
                            text,
                            size::CAPTION,
                            REGULAR,
                            theme::text_secondary(),
                        ));
                    }
                }
            },
            |ui| {
                apply = kit::sheet_button(ui, tr!("Apply"), true, !editing).clicked();
                if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                    actions.outcome = ManageOutcome::Close;
                }
            },
        );
    });
    if escaped {
        return if manage.renaming.take().is_some() {
            ManageOutcome::Stay
        } else {
            ManageOutcome::Close
        };
    }
    let entry = &entries[index];
    if manage.renaming.is_none()
        && matches!(actions.outcome, ManageOutcome::Stay)
        && (apply || focus::modal_keys(ctx, id) && focus::return_applies(ctx, id))
    {
        card.apply_template(&entry.appearance, state.scope);
        state.applied = Some(state.scope);
        state.say(tr!("Applied “{name}”.", name = entry.name));
        return ManageOutcome::Close;
    }
    let templates = state.templates(store);
    if let Some(choice) = actions.new_charts {
        manage.error = templates.set_default(choice).err();
    }
    if actions.duplicate {
        match templates.duplicate(entry.id) {
            Ok(id) => {
                manage.selected = Some(id);
                manage.reveal = true;
                manage.error = None;
            }
            Err(error) => manage.error = Some(error),
        }
    }
    if actions.rename
        && let Some(edit) = &manage.renaming
    {
        manage.error = templates
            .rename(edit.id, &edit.name, &edit.description)
            .err();
        if manage.error.is_none() {
            manage.renaming = None;
        }
    }
    actions.outcome
}

fn header(ui: &mut Ui, enabled: bool, actions: &mut Actions) -> bool {
    let mut close = false;
    sheet::inset(ui, |ui| {
        ui.add_space(16.);
        ui.horizontal(|ui| {
            let save = tr!("Save as Template");
            let compact = ui.available_width() < kit::push_button_width(ui, Some(Icon::Plus), save) + 260.;
            let reserved = if compact {
                68.
            } else {
                kit::push_button_width(ui, Some(Icon::Plus), save) + 46.
            };
            ui.allocate_ui(vec2((ui.available_width() - reserved).max(60.), 32.), |ui| {
                let note = tr!("Saved looks for charts. Star one to start new charts with it. Presets are fixed; duplicate one to make it your own.");
                let title = kit::text(tr!("Manage Templates"), size::TITLE2, SEMIBOLD, theme::text_primary());
                ui.add(egui::Label::new(title).truncate()).on_hover_text(note);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = icon_button(ui, Icon::Xmark, tr!("Close"), true);
                let save_now = if compact {
                    icon_button(ui, Icon::Plus, save, enabled)
                } else {
                    kit::push_button(ui, Some(Icon::Plus), save, enabled).clicked()
                };
                if save_now {
                    actions.outcome = ManageOutcome::Open(Dialog::Save {
                        name: String::new(),
                        description: String::new(),
                        focus: true,
                        error: None,
                    });
                }
            });
        });
        ui.add_space(16.);
    });
    close
}

fn row(
    ui: &mut Ui,
    preview: Preview<'_>,
    entry: &TemplateEntry,
    selected: bool,
    default: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.), Sense::click());
    let response = crate::ui::accessibility::label(response, &entry.name)
        .on_hover_text(if default {
            format!("{} · {}", entry.name, tr!("New charts"))
        } else {
            entry.name.clone()
        })
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if selected || response.hovered() {
        ui.painter()
            .rect_filled(rect, 6., theme::ink(if selected { 20 } else { 10 }));
    }
    let thumb = Rect::from_min_size(rect.min + vec2(10., 8.), vec2(72., 30.));
    preview.paint(ui, thumb, &entry.appearance, true);
    let left = thumb.right() + 12.;
    let right = rect.right() - if default { 28. } else { 10. };
    // The name and thumbnail have one hit target. A selectable child label would
    // take the press away from the row when someone clicks its text.
    let ink = theme::text_primary();
    let label = kit::galley(
        ui,
        &entry.name,
        size::BODY,
        SEMIBOLD,
        ink,
        (right - left).max(1.),
    );
    ui.painter().galley(
        egui::pos2(left, rect.center().y - label.size().y / 2.),
        label,
        ink,
    );
    if default {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.right_center() - vec2(15., 0.), vec2(13., 13.)),
            Icon::CheckCircle,
            theme::text_secondary(),
        );
    }
    response
}

fn description(
    ui: &mut Ui,
    entry: &TemplateEntry,
    preview: Preview<'_>,
    look: &ChartAppearance,
    actions: &mut Actions,
    manage: &mut Manage,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            &entry.name,
            size::TITLE2,
            SEMIBOLD,
            theme::text_primary(),
        ));
        ui.add_space(8.);
        ui.label(kit::text(
            preview.label(),
            size::SUBHEADLINE,
            REGULAR,
            theme::text_secondary(),
        ));
    });
    ui.add_space(5.);
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            crate::model::labels::chart_type(look.style.chart_type),
            size::SUBHEADLINE,
            REGULAR,
            theme::text_secondary(),
        ));
        if entry.built_in {
            kit::status_badge(ui, tr!("Built-in"), kit::Tone::Neutral);
        } else {
            let when = if entry.updated_at > entry.created_at {
                tr!(
                    "Updated {time}",
                    time = crate::format::timestamp(entry.updated_at)
                )
            } else {
                tr!(
                    "Created {time}",
                    time = crate::format::timestamp(entry.created_at)
                )
            };
            ui.label(kit::text(
                when,
                size::CAPTION,
                REGULAR,
                theme::text_tertiary(),
            ));
        }
        if icon_button(ui, Icon::Duplicate, tr!("Duplicate template"), true) {
            actions.duplicate = true;
        }
        if !entry.built_in {
            if icon_button(ui, Icon::Pencil, tr!("Rename template"), true) {
                manage.renaming = Some(Renaming {
                    id: entry.id,
                    name: entry.name.clone(),
                    description: entry.description.clone().unwrap_or_default(),
                    focus: true,
                });
            }
            if icon_button(ui, Icon::Save, tr!("Update from this chart"), true) {
                actions.outcome = ManageOutcome::Open(Dialog::Update(entry.id));
            }
            if icon_button(ui, Icon::Trash, tr!("Delete template"), true) {
                actions.outcome = ManageOutcome::Open(Dialog::Delete(entry.id));
            }
        }
    });
    if let Some(description) = &entry.description {
        ui.label(kit::text(
            description,
            size::SUBHEADLINE,
            REGULAR,
            theme::text_secondary(),
        ));
    }
    ui.add_space(12.);
}

fn scope_picker(ui: &mut Ui, scope: &mut ApplyScope) {
    ui.label(kit::text(
        tr!("When applying"),
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
    ));
    ui.add_space(8.);
    let options = ApplyScope::ALL.map(|s| kit::Segment::new(s, s.label()).tooltip(s.hint()));
    let width = ui.available_width();
    if kit::segments_width(ui, &options) <= width {
        if let Some(selected) = kit::segments_filling(
            ui,
            ui.scope_id().with("template-scope"),
            &options,
            *scope,
            width,
        ) {
            *scope = selected;
        }
    } else {
        for option in ApplyScope::ALL {
            ui.radio_value(scope, option, option.label())
                .on_hover_text(option.hint());
        }
    }
}

fn rename(ui: &mut Ui, edit: &mut Renaming, actions: &mut Actions) -> bool {
    let mut no_focus = false;
    text_field(
        ui,
        Id::unique(("template-rename", edit.id)),
        Icon::Tag,
        &mut edit.name,
        tr!("Template name"),
        &mut edit.focus,
        MAX_NAME_CHARS,
    );
    ui.add_space(8.);
    text_field(
        ui,
        Id::unique(("template-rename-description", edit.id)),
        Icon::DocText,
        &mut edit.description,
        tr!("Description (optional)"),
        &mut no_focus,
        MAX_DESCRIPTION_CHARS,
    );
    ui.add_space(12.);
    let valid = clean_name(&edit.name).is_ok();
    ui.horizontal(|ui| {
        if kit::push_button(ui, None, tr!("Save"), valid).clicked()
            || (valid
                && focus::modal_keys(ui.ctx(), Id::unique("chart-template-manage"))
                && focus::return_applies(ui.ctx(), Id::unique("chart-template-manage")))
        {
            actions.rename = true;
        }
        kit::push_button(ui, None, tr!("Cancel"), true).clicked()
    })
    .inner
}
