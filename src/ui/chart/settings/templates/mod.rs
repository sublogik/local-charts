//! Chart appearance templates in the chart settings: the Templates menu in the sheet's footer,
//! the save, manage and confirmation dialogs it opens, and the line of feedback after each
//! action. A template restyles the chart (type, colors, canvas) and nothing else; this module only
//! asks the card to apply one, so symbols, indicators, scripts, drawings and alerts never move.
//!
//! The saved templates are read when the sheet opens and again before every change (see
//! [`ChartTemplateStore`]); there is no database access in the paint path.

mod manager;
mod preview;

use crate::i18n::tr;
use crate::model::ChartAppearance;
use crate::model::chart::template::{
    ApplyScope, MAX_DESCRIPTION_CHARS, MAX_NAME_CHARS, TemplateEntry, TemplateId, clean_name,
};
use crate::store::SharedStore;
use crate::store::chart::template::ChartTemplateStore;
use crate::ui::chart::card::ChartCard;
use crate::ui::chart::scope::Selection;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::dialog;
use crate::ui::kit::sheet;
use crate::ui::kit::{self, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{self, Align, Id, Layout, Rect, Sense, Ui, vec2};
use local_charts_market_core::lock::lock;
use manager::manage_dialog;
pub use preview::Preview;
use std::time::{Duration, Instant};

const DIALOG_WIDTH: f32 = 460.0;
const NOTICE_LIFETIME: Duration = Duration::from_secs(7);

/// What the template dialogs ask the workspace to do beyond the one chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TemplateAction {
    /// Give every chart of the workspace the look of the chart whose sheet this is, taking from
    /// it what the scope says.
    ApplyToAll(ApplyScope),
}

#[derive(Clone, Debug)]
enum Dialog {
    Save {
        name: String,
        description: String,
        focus: bool,
        error: Option<String>,
    },
    Manage(Manage),
    Update(TemplateId),
    Delete(TemplateId),
    ApplyToAll,
    ResetAppearance,
}

#[derive(Clone, Debug, Default)]
struct Manage {
    selected: Option<TemplateId>,
    reveal: bool,
    renaming: Option<Renaming>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct Renaming {
    id: TemplateId,
    name: String,
    description: String,
    focus: bool,
}

struct Notice {
    text: String,
    error: bool,
    at: Instant,
}

/// The template side of one open settings sheet.
pub struct TemplateState {
    store: Option<ChartTemplateStore>,
    /// What applying a template takes from it.
    pub scope: ApplyScope,
    dialog: Option<Dialog>,
    notice: Option<Notice>,
    /// Explicit whole-look copies have their own destination list, without
    /// the source. Choosing destinations here never changes live edit scope.
    pub(super) copy_targets: Option<Selection>,
    /// A named template or reset replaces its scope even when the source
    /// already has that look and no ordinary field change would be detected.
    pub(super) applied: Option<ApplyScope>,
}

impl Default for TemplateState {
    fn default() -> Self {
        Self {
            store: None,
            scope: ApplyScope::AppearanceAndCanvas,
            dialog: None,
            notice: None,
            copy_targets: None,
            applied: None,
        }
    }
}

impl TemplateState {
    /// Whether a template dialog is up, so Escape closes it before it closes the sheet.
    pub fn has_dialog(&self) -> bool {
        self.dialog.is_some()
    }

    /// Opens the dialog that saves the chart's current look as a template.
    pub fn open_save(&mut self) {
        self.dialog = Some(Dialog::Save {
            name: String::new(),
            description: String::new(),
            focus: true,
            error: None,
        });
    }

    /// Opens the dialog that renames, updates and deletes saved templates.
    pub fn open_manage(&mut self) {
        self.dialog = Some(Dialog::Manage(Manage::default()));
    }

    /// Opens the confirmation that puts the chart's look back to the defaults.
    pub fn open_reset(&mut self) {
        self.dialog = Some(Dialog::ResetAppearance);
    }

    /// The presets and saved templates, presets first, as the chart menu lists them.
    pub fn entries(&mut self, store: &SharedStore) -> Vec<TemplateEntry> {
        self.templates(store).book().entries()
    }

    /// Gives `card` the template `id`, taking from it what the scope says. Returns its name, or
    /// why it could not be applied.
    pub fn apply(
        &mut self,
        store: &SharedStore,
        id: TemplateId,
        card: &mut ChartCard,
    ) -> Result<String, String> {
        let scope = self.scope;
        let entry = self
            .templates(store)
            .book()
            .entry(id)
            .ok_or_else(|| tr!("That template no longer exists.").to_owned())?;
        card.apply_template(&entry.appearance, scope);
        Ok(entry.name)
    }

    /// The feedback the last dialog left, once: `(text, is_error)`.
    pub fn take_notice(&mut self) -> Option<(String, bool)> {
        self.notice.take().map(|notice| (notice.text, notice.error))
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: false,
            at: Instant::now(),
        });
    }

    fn complain(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: true,
            at: Instant::now(),
        });
    }

    fn templates(&mut self, store: &SharedStore) -> &mut ChartTemplateStore {
        self.store
            .get_or_insert_with(|| ChartTemplateStore::new(store.clone()))
    }
}

// MARK: Footer

/// The feedback line, centred in the footer's free space.
pub fn notice(ui: &mut Ui, state: &mut TemplateState) {
    if state
        .notice
        .as_ref()
        .is_some_and(|notice| notice.at.elapsed() > NOTICE_LIFETIME)
    {
        state.notice = None;
    }
    let Some(notice) = &state.notice else {
        return;
    };
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let color = if notice.error {
        kit::ORANGE
    } else {
        theme::text_secondary()
    };
    let icon = if notice.error {
        Icon::TriangleFill
    } else {
        Icon::Check
    };
    icons::inline(ui, icon, 12.0, color);
    let text = kit::text(&notice.text, size::SUBHEADLINE, REGULAR, color);
    ui.add(egui::Label::new(text).truncate());
}

/// The "Templates ▾" button and its menu.
pub fn menu(ui: &mut Ui, state: &mut TemplateState, store: &SharedStore, card: &mut ChartCard) {
    let response = kit::push_button(ui, Some(Icon::Palette), tr!("Templates"), true);
    let response = crate::ui::accessibility::label(response, tr!("Templates"))
        .on_hover_text(tr!("Save this chart's look, or give it another."));
    let scope = state.scope;
    if !response.clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response))
    {
        return;
    }
    let entries: Vec<TemplateEntry> = state.templates(store).book().entries();
    let load_error = state.templates(store).load_error().map(str::to_owned);
    let mut next_dialog = None;
    let mut next_scope = None;
    let mut applied: Option<TemplateEntry> = None;
    let copy = tr!("Copy settings to other charts…");
    let can_copy = state
        .copy_targets
        .as_ref()
        .is_some_and(|s| !s.choices().is_empty());
    let mut labels = vec![
        tr!("Save current settings as template…"),
        tr!("Manage Templates…"),
        tr!("Reset chart appearance to defaults…"),
    ];
    labels.extend(ApplyScope::ALL.map(|scope| scope.label()));
    labels.extend(entries.iter().map(|entry| entry.name.as_str()));
    if can_copy {
        labels.push(copy);
    }
    if load_error.is_some() {
        labels.push(tr!("Saved templates could not be read"));
    } else if entries.iter().all(|entry| entry.built_in) {
        labels.push(tr!("None saved yet"));
    }
    kit::fitted_menu(ui, &response, egui::RectAlign::BOTTOM_END, &labels, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        if kit::menu_item(
            ui,
            Icon::Plus,
            tr!("Save current settings as template…"),
            true,
            false,
        ) {
            next_dialog = Some(Dialog::Save {
                name: String::new(),
                description: String::new(),
                focus: true,
                error: None,
            });
            ui.close();
        }
        kit::menu_separator(ui);
        heading(ui, tr!("When applying"));
        for option in ApplyScope::ALL {
            if kit::menu_item_marked(ui, Icon::Check, option.label(), option == scope) {
                next_scope = Some(option);
            }
        }
        kit::menu_separator(ui);
        let saved: Vec<&TemplateEntry> = entries.iter().filter(|e| !e.built_in).collect();
        heading(ui, tr!("My templates"));
        if load_error.is_some() {
            disabled(ui, tr!("Saved templates could not be read"));
        } else if saved.is_empty() {
            disabled(ui, tr!("None saved yet"));
        }
        for entry in saved {
            if template_item(ui, entry) {
                applied = Some(entry.clone());
                ui.close();
            }
        }
        kit::menu_separator(ui);
        heading(ui, tr!("Presets"));
        for entry in entries.iter().filter(|e| e.built_in) {
            if template_item(ui, entry) {
                applied = Some(entry.clone());
                ui.close();
            }
        }
        kit::menu_separator(ui);
        if kit::menu_item(ui, Icon::Sliders, tr!("Manage Templates…"), true, false) {
            next_dialog = Some(Dialog::Manage(Manage::default()));
            ui.close();
        }
        kit::menu_separator(ui);
        if can_copy && kit::menu_item(ui, Icon::CopyDoc, copy, true, false) {
            next_dialog = Some(Dialog::ApplyToAll);
            ui.close();
        }
        if kit::menu_item(
            ui,
            Icon::ResetView,
            tr!("Reset chart appearance to defaults…"),
            true,
            false,
        ) {
            next_dialog = Some(Dialog::ResetAppearance);
            ui.close();
        }
    });
    if let Some(next) = next_scope {
        state.scope = next;
    }
    if let Some(entry) = applied {
        card.apply_template(&entry.appearance, state.scope);
        state.applied = Some(state.scope);
        state.say(if state.scope == ApplyScope::ColorsAndCanvas {
            tr!(
                "Applied “{name}” (colors and canvas only).",
                name = entry.name
            )
        } else {
            tr!("Applied “{name}”.", name = entry.name)
        });
    }
    if let Some(dialog) = next_dialog {
        state.dialog = Some(dialog);
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(3.0);
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(9.5)
            .strong()
            .color(theme::text_tertiary()),
    );
    ui.add_space(2.0);
}

fn disabled(ui: &mut Ui, text: &str) {
    kit::menu_item(ui, Icon::Circle, text, false, false);
}

fn template_item(ui: &mut Ui, entry: &TemplateEntry) -> bool {
    kit::menu_item(ui, Icon::Palette, &entry.name, true, false)
}

// MARK: Dialogs

/// Draws the open dialog, if any. Returns what the workspace has to do.
pub fn dialogs(
    ctx: &egui::Context,
    state: &mut TemplateState,
    store: &SharedStore,
    card: &mut ChartCard,
    preview: Preview<'_>,
) -> Option<TemplateAction> {
    let dialog = state.dialog.take()?;
    let mut keep = None;
    let mut action = None;
    match dialog {
        Dialog::Save {
            mut name,
            mut description,
            mut focus,
            mut error,
        } => {
            if name.is_empty() && focus {
                name = state.templates(store).book().free_name(tr!("My Template"));
            }
            match save_dialog(
                ctx,
                &mut name,
                &mut description,
                &mut focus,
                error.as_deref(),
                preview,
                &card.appearance(),
            ) {
                Some(Outcome::Confirm) => {
                    let result =
                        state
                            .templates(store)
                            .save(&name, &description, &card.appearance());
                    match result {
                        Ok(_) => state.say(tr!("Saved the template “{name}”.", name = name.trim())),
                        Err(message) => {
                            error = Some(message);
                            keep = Some(Dialog::Save {
                                name,
                                description,
                                focus,
                                error,
                            });
                        }
                    }
                }
                Some(Outcome::Cancel) => {}
                None => {
                    keep = Some(Dialog::Save {
                        name,
                        description,
                        focus,
                        error,
                    });
                }
            }
        }
        Dialog::Manage(mut manage) => {
            match manage_dialog(ctx, state, store, card, preview, &mut manage) {
                ManageOutcome::Close => {}
                ManageOutcome::Stay => keep = Some(Dialog::Manage(manage)),
                ManageOutcome::Open(next) => keep = Some(next),
            }
        }
        Dialog::Update(id) => {
            let name = state
                .templates(store)
                .book()
                .entry(id)
                .map(|entry| entry.name);
            match name {
                None => {}
                Some(name) => match confirm(
                    ctx,
                    "chart-template-update",
                    Icon::Save,
                    &tr!("Update “{name}”?", name = name),
                    tr!(
                        "Replaces the template's look with this chart's current look. Charts that already use it keep theirs."
                    ),
                    tr!("Update Template"),
                ) {
                    Some(Outcome::Confirm) => {
                        match state
                            .templates(store)
                            .update_appearance(id, &card.appearance())
                        {
                            Ok(()) => {
                                state.say(tr!("Updated “{name}” from this chart.", name = name))
                            }
                            Err(message) => state.complain(message),
                        }
                        keep = Some(Dialog::Manage(Manage {
                            selected: Some(id),
                            reveal: true,
                            ..Default::default()
                        }));
                    }
                    Some(Outcome::Cancel) => {
                        keep = Some(Dialog::Manage(Manage {
                            selected: Some(id),
                            reveal: true,
                            ..Default::default()
                        }))
                    }
                    None => keep = Some(Dialog::Update(id)),
                },
            }
        }
        Dialog::Delete(id) => {
            let name = state
                .templates(store)
                .book()
                .entry(id)
                .map(|entry| entry.name);
            if let Some(name) = name {
                let title = tr!("Delete “{name}”?", name = name);
                match kit::confirm(
                    ctx,
                    Id::unique("chart-template-delete"),
                    &kit::Confirm {
                        icon: Icon::Trash,
                        title: &title,
                        message: tr!("Charts that already use it keep their look."),
                        destructive: tr!("Delete Template"),
                    },
                ) {
                    Some(kit::ConfirmOutcome::Confirmed) => {
                        match state.templates(store).delete(id) {
                            Ok(()) => state.say(tr!("Deleted “{name}”.", name = name)),
                            Err(message) => state.complain(message),
                        }
                        keep = Some(Dialog::Manage(Manage {
                            selected: Some(id),
                            reveal: true,
                            ..Default::default()
                        }));
                    }
                    Some(kit::ConfirmOutcome::Cancelled) => {
                        keep = Some(Dialog::Manage(Manage {
                            selected: Some(id),
                            reveal: true,
                            ..Default::default()
                        }));
                    }
                    None => keep = Some(Dialog::Delete(id)),
                }
            }
        }
        Dialog::ApplyToAll if state.copy_targets.is_some() => {
            let scope = state.scope;
            let message = match scope {
                ApplyScope::AppearanceAndCanvas => tr!(
                    "Copy the chart type, colors and canvas. Each chart keeps its symbol, interval, indicators and drawings."
                ),
                ApplyScope::ColorsAndCanvas => {
                    tr!("Copy colors and canvas only. Each chart keeps its chart type.")
                }
            };
            let targets = state.copy_targets.as_mut().expect("destinations checked");
            match targets.dialog(
                ctx,
                Id::unique("copy-chart-appearance"),
                tr!("Copy chart settings"),
                message,
                tr!("Copy"),
                false,
            ) {
                Some(true) => action = Some(TemplateAction::ApplyToAll(scope)),
                Some(false) => {}
                None => keep = Some(Dialog::ApplyToAll),
            }
        }
        Dialog::ApplyToAll => {
            let scope = state.scope;
            let message = match scope {
                ApplyScope::AppearanceAndCanvas => {
                    tr!(
                        "Gives every chart in this workspace this chart's type, colors and canvas. Symbols, timeframes, indicators, scripts, alerts and drawings stay as they are."
                    )
                }
                ApplyScope::ColorsAndCanvas => {
                    tr!(
                        "Gives every chart in this workspace this chart's colors and canvas. Each keeps its own chart type, symbol, timeframe, indicators, scripts, alerts and drawings."
                    )
                }
            };
            match confirm(
                ctx,
                "chart-template-apply-all",
                Icon::CopyDoc,
                tr!("Apply to all charts in this workspace?"),
                message,
                tr!("Apply to All Charts"),
            ) {
                Some(Outcome::Confirm) => {
                    action = Some(TemplateAction::ApplyToAll(scope));
                }
                Some(Outcome::Cancel) => {}
                None => keep = Some(Dialog::ApplyToAll),
            }
        }
        Dialog::ResetAppearance => match confirm(
            ctx,
            "chart-template-reset",
            Icon::ResetView,
            tr!("Reset chart appearance?"),
            tr!(
                "Puts the chart type and its settings, the colors and the whole canvas back to the defaults. Indicators, scripts, drawings and alerts stay. The price axis' decimals stay too."
            ),
            tr!("Reset Appearance"),
        ) {
            Some(Outcome::Confirm) => {
                card.apply_template(&ChartAppearance::default(), ApplyScope::AppearanceAndCanvas);
                state.applied = Some(ApplyScope::AppearanceAndCanvas);
                state.say(tr!("Reset the chart's appearance to the defaults."));
            }
            Some(Outcome::Cancel) => {}
            None => keep = Some(Dialog::ResetAppearance),
        },
    }
    state.dialog = keep;
    action
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Confirm,
    Cancel,
}

/// A neutral confirmation on the shared dialog: a grey badge, the question, Cancel and the action.
/// Return presses the action (it starts focused), Escape cancels.
fn confirm(
    ctx: &egui::Context,
    id: &'static str,
    icon: Icon,
    title: &str,
    message: &str,
    action: &str,
) -> Option<Outcome> {
    let spec = dialog::Dialog::new(icon, theme::text_secondary(), title, message, action);
    dialog::show(ctx, Id::unique(id), &spec, |_| {}).map(|outcome| match outcome {
        dialog::Outcome::Accepted => Outcome::Confirm,
        dialog::Outcome::Dismissed | dialog::Outcome::Leading => Outcome::Cancel,
    })
}

pub(in crate::ui) fn text_field(
    ui: &mut Ui,
    id: Id,
    icon: Icon,
    value: &mut String,
    hint: &str,
    focus: &mut bool,
    limit: usize,
) {
    let focused = ui.memory(|memory| memory.has_focus(id));
    kit::field_frame(focused).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            icons::inline(ui, icon, 13.0, theme::text_secondary());
            let width = ui.available_width();
            let response = kit::plain_field(ui, id, value, hint, size::BODY, REGULAR, width);
            if response.changed() && value.chars().count() > limit {
                *value = value.chars().take(limit).collect();
            }
            if std::mem::take(focus) {
                response.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(value.chars().count()),
                        )));
                    state.store(ui.ctx(), id);
                }
            }
        });
    });
}

fn save_dialog(
    ctx: &egui::Context,
    name: &mut String,
    description: &mut String,
    focus: &mut bool,
    error: Option<&str>,
    preview: Preview<'_>,
    look: &ChartAppearance,
) -> Option<Outcome> {
    let mut outcome = None;
    let mut valid = false;
    let sheet_id = Id::unique("chart-template-save");
    let width = DIALOG_WIDTH.min((ctx.content_rect().width() - 32.).max(272.));
    let height = (ctx.content_rect().height() - 160.).clamp(100., 510.);
    let note = tr!(
        "Saves this chart's type, colors and canvas, so any chart can wear them. Nothing about its market, indicators or drawings is saved."
    );
    let (_, escaped) = sheet::show_escapable(ctx, sheet_id, width, |ui| {
        sheet::inset(ui, |ui| {
            ui.add_space(14.);
            ui.horizontal(|ui| {
                ui.label(kit::text(
                    tr!("Save as Template"),
                    size::TITLE2,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Xmark, tr!("Close"), true) {
                        outcome = Some(Outcome::Cancel);
                    }
                });
            });
            ui.add_space(14.);
            egui::ScrollArea::vertical()
                .id_salt("save-look")
                .max_height(height)
                .min_scrolled_height(0.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    preview.show(ui, look, (height - 262.).clamp(88., 188.));
                    ui.add_space(20.);
                    ui.horizontal(|ui| {
                        ui.label(kit::text(
                            tr!("Template name"),
                            size::SUBHEADLINE,
                            REGULAR,
                            theme::text_secondary(),
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(kit::text(
                                format!("{} / {}", name.chars().count(), MAX_NAME_CHARS),
                                size::CAPTION,
                                REGULAR,
                                theme::text_secondary(),
                            ));
                        });
                    });
                    ui.add_space(7.);
                    text_field(
                        ui,
                        Id::unique("chart-template-name"),
                        Icon::Tag,
                        name,
                        tr!("Template name"),
                        focus,
                        MAX_NAME_CHARS,
                    );
                    ui.add_space(14.);
                    let label = ui.label(kit::text(
                        tr!("Description (optional)"),
                        size::SUBHEADLINE,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                    ui.add_space(7.);
                    let id = Id::unique("chart-template-description");
                    let focused = ui.memory(|memory| memory.has_focus(id));
                    kit::field_frame(focused).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let field = kit::TextEdit::singleline(description)
                            .id(id)
                            .frame(egui::Frame::NONE)
                            .font(egui::FontId::proportional(size::BODY))
                            .desired_width(ui.available_width())
                            .char_limit(MAX_DESCRIPTION_CHARS);
                        ui.add(field).labelled_by(label.id);
                    });
                    ui.add_space(16.);
                    ui.label(kit::text(
                        note,
                        size::SUBHEADLINE,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                    if let Some(error) = error {
                        ui.add_space(8.);
                        ui.label(kit::text(error, size::SUBHEADLINE, REGULAR, kit::ORANGE));
                    }
                    ui.add_space(16.);
                });
        });
        valid = clean_name(name).is_ok();
        sheet::footer(ui, |ui| {
            if kit::sheet_button(ui, tr!("Save"), true, valid).clicked() {
                outcome = Some(Outcome::Confirm);
            }
            if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                outcome = Some(Outcome::Cancel);
            }
        });
    });
    if escaped {
        outcome = Some(Outcome::Cancel);
    } else if outcome.is_none()
        && valid
        && kit::focus::modal_keys(ctx, sheet_id)
        && kit::focus::return_applies(ctx, sheet_id)
    {
        outcome = Some(Outcome::Confirm);
    }
    outcome
}

// MARK: Manage

enum ManageOutcome {
    Close,
    Stay,
    Open(Dialog),
}

/// A small square icon button with a tooltip, always drawn.
fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str, enabled: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        vec2(26.0, 26.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let response = crate::ui::accessibility::label(response, tooltip).on_hover_text(tooltip);
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 6.0, theme::ink(26));
    }
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(13.0, 13.0)),
        icon,
        if enabled {
            theme::text_secondary()
        } else {
            theme::text_tertiary()
        },
    );
    enabled
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

#[cfg(test)]
mod tests;
