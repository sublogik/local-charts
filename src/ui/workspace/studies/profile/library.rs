//! Named presets for built-in studies. Changes stay with the draft until Apply.
use super::*;
use crate::model::pine::presets::IndicatorPresets;
use crate::ui::pine::settings_popover::presets::{Action, item};

#[derive(Default, Clone, Copy)]
enum Stage {
    #[default]
    List,
    Name(Option<u64>),
    Delete(u64),
    Update(u64),
}

pub(crate) struct Library {
    before: IndicatorPresets,
    draft: IndicatorPresets,
    error: Option<String>,
    stage: Stage,
    name: String,
    focus_name: bool,
    invalid: bool,
}

impl Library {
    pub fn back(&mut self) {
        self.stage = Stage::List;
    }
    pub fn new(read: Result<IndicatorPresets, String>) -> Self {
        let (before, error) = match read {
            Ok(book) => (book, None),
            Err(msg) => (IndicatorPresets::default(), Some(msg)),
        };
        Self {
            draft: before.clone(),
            before,
            error,
            stage: Stage::List,
            name: String::new(),
            focus_name: false,
            invalid: false,
        }
    }

    pub fn pending(&self) -> Option<(&IndicatorPresets, &IndicatorPresets)> {
        (self.draft != self.before).then_some((&self.before, &self.draft))
    }

    pub fn editing(&self) -> bool {
        !matches!(self.stage, Stage::List)
    }

    fn start_name(&mut self, id: Option<u64>, name: &str) {
        self.stage = Stage::Name(id);
        self.name = name.to_owned();
        self.invalid = false;
        self.focus_name = true;
    }

    pub fn show(&mut self, ui: &mut Ui, kind: BuiltIn, settings: &mut IndicatorConfig) -> bool {
        let note = super::super::view::subtle;
        ui.spacing_mut().item_spacing.y = 8.;
        if let Some(error) = &self.error {
            note(ui, error);
            return false;
        }
        let value = NativeStyle::of(kind, settings);
        let mut loaded = false;
        match self.stage {
            Stage::List => {
                ui.horizontal_wrapped(|ui| {
                    if kit::push_button(ui, Some(Icon::Plus), tr!("Save as…"), true).clicked() {
                        self.start_name(None, "");
                    }
                    if kit::push_button(ui, None, tr!("Reset to defaults"), true).clicked() {
                        NativeStyle::of(kind, &IndicatorConfig::default()).apply(settings, None);
                        loaded = true;
                    }
                });
                let list: Vec<_> = self.draft.native(kind).cloned().collect();
                if list.is_empty() {
                    note(
                        ui,
                        tr!("Save the current inputs and style to reuse them on this indicator."),
                    );
                } else {
                    if let Some(star) = list.iter().find(|p| p.preferred) {
                        let mut follow = star.follow_templates;
                        toggle(
                            ui,
                            tr!("Use preferred preset with saved templates"),
                            &mut follow,
                        );
                        if follow != star.follow_templates {
                            self.draft.prefer_native(kind, Some(star.id), follow);
                        }
                    }
                    for entry in list {
                        let selected = ui
                            .push_id(entry.id, |ui| item(ui, &entry.name, entry.preferred))
                            .inner;
                        match selected {
                            Some(Action::Use) => {
                                entry.value.apply(settings, None);
                                loaded = true;
                            }
                            Some(Action::Prefer) => self.draft.prefer_native(
                                kind,
                                (!entry.preferred).then_some(entry.id),
                                false,
                            ),
                            Some(Action::Rename) => self.start_name(Some(entry.id), &entry.name),
                            Some(Action::Update) => self.stage = Stage::Update(entry.id),
                            Some(Action::Delete) => self.stage = Stage::Delete(entry.id),
                            None => {}
                        }
                    }
                }
                if self.pending().is_some() {
                    note(
                        ui,
                        tr!("Apply saves your preset changes. Cancel discards them."),
                    );
                }
            }
            Stage::Name(id) => {
                ui.label(kit::text(
                    if id.is_some() {
                        tr!("Rename preset")
                    } else {
                        tr!("Save preset")
                    },
                    size::BODY,
                    kit::MEDIUM,
                    theme::text_primary(),
                ));
                let key = ui.make_persistent_id("name");
                let field = kit::field_frame(ui.memory(|m| m.has_focus(key)))
                    .show(ui, |ui| {
                        kit::plain_field(
                            ui,
                            key,
                            &mut self.name,
                            tr!("Preset name"),
                            13.,
                            kit::REGULAR,
                            ui.available_width(),
                        )
                    })
                    .inner;
                if std::mem::take(&mut self.focus_name) {
                    field.request_focus();
                }
                if field.changed() {
                    self.invalid = false;
                }
                if self.invalid {
                    note(
                        ui,
                        tr!("Use a unique name of 1 to 80 characters without control characters."),
                    );
                }
                let submit = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if kit::sheet_button(ui, tr!("Back"), false, true).clicked() {
                        self.stage = Stage::List;
                    }
                    if kit::sheet_button(ui, tr!("Save"), true, !self.name.trim().is_empty())
                        .clicked()
                        || submit
                    {
                        let stored = self
                            .draft
                            .native(kind)
                            .find(|p| Some(p.id) == id)
                            .map_or(value, |p| p.value);
                        self.invalid = !self.draft.save_native(stored, &self.name, id);
                        if !self.invalid {
                            self.stage = Stage::List;
                        }
                    }
                });
            }
            Stage::Delete(id) | Stage::Update(id) => {
                let Some(entry) = self.draft.native(kind).find(|p| p.id == id).cloned() else {
                    self.stage = Stage::List;
                    return false;
                };
                let delete = matches!(self.stage, Stage::Delete(_));
                let question = if delete {
                    tr!(
                        "Delete “{name}”? Indicators already on charts will stay as they are.",
                        name = entry.name.as_str()
                    )
                } else {
                    tr!(
                        "Replace “{name}” with the current inputs and style?",
                        name = entry.name.as_str()
                    )
                };
                note(ui, &question);
                ui.horizontal(|ui| {
                    if kit::sheet_button(ui, tr!("Back"), false, true).clicked() {
                        self.stage = Stage::List;
                    }
                    if delete {
                        if kit::destructive_sheet_button(ui, Icon::Trash, tr!("Delete")).clicked() {
                            self.draft.remove_native(id);
                            self.stage = Stage::List;
                        }
                    } else if kit::sheet_button(ui, tr!("Update"), true, true).clicked() {
                        self.draft.save_native(value, &entry.name, Some(id));
                        self.stage = Stage::List;
                    }
                });
            }
        }
        loaded
    }
}
