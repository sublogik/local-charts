//! An editor for one indicator's reusable settings. Only chart popovers attach it.
//! A manual popover stages presets alongside the chart edits. Closing it discards
//! both. A docked or auto-apply popover saves each completed action.
use super::*;
use crate::model::pine::presets::{self, IndicatorPresets};
use crate::ui::chart::scope::strip::{Destination, Memory, Strip};
use crate::ui::icons;
use std::time::{Duration, Instant};

/// How long after the last edit the other charts follow one that applies at once, so that typing
/// a number does not run the script on every chart for each digit.
const FOLLOW_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Settings,
    Library,
    Name(Option<u64>),
    Update(u64),
    Delete(u64),
}

pub(super) struct Editor {
    source: PineInstance,
    /// What each other copy was last sent while edits apply as they are made. The next edit is
    /// told apart from this, not from `source`: a value put back is an edit too.
    sent: HashMap<Destination, PineInstance>,
    book: IndicatorPresets,
    before: Option<IndicatorPresets>,
    problem: Option<String>,
    reload: bool,
    screen: Screen,
    name: String,
    focus_name: bool,
    invalid: bool,
    /// Which charts the settings go to, once the workspace has said where they can.
    strip: Option<Strip>,
    /// What the strip took of the page in the frame before.
    strip_height: f32,
    /// Where the settings go was changed in the frame just drawn.
    redirected: bool,
    /// When the other charts take the edits already on this one.
    follow_at: Option<Instant>,
}

impl PineSettingsPopover {
    pub(crate) fn enable_presets(
        &mut self,
        source: &PineInstance,
        loaded: Result<IndicatorPresets, String>,
    ) {
        let mut editor = Editor {
            source: source.clone(),
            sent: HashMap::new(),
            book: IndicatorPresets::default(),
            before: None,
            problem: None,
            reload: false,
            screen: Screen::Settings,
            name: String::new(),
            focus_name: false,
            invalid: false,
            strip: None,
            strip_height: 0.,
            redirected: false,
            follow_at: None,
        };
        editor.loaded(loaded);
        self.presets = Some(Box::new(editor));
    }

    /// A script can change under an open editor after undo, sync or recompiling it.
    /// A replacement with the same instance id must not receive the old schema's draft.
    pub(crate) fn still_editing(&self, script: &PineInstance) -> bool {
        self.presets
            .as_ref()
            .is_none_or(|editor| presets::same_indicator(&editor.source, script))
    }

    /// What the script was when `to` last heard of it, for a partial copy; `None` copies every
    /// setting. A copy not sent anything yet starts from the script as its settings opened: each
    /// live edit already reached its chart by the time the chooser opens.
    pub(crate) fn baseline_for(&self, to: Destination) -> Option<&PineInstance> {
        let editor = self.presets.as_ref()?;
        editor
            .strip
            .as_ref()
            .is_none_or(|strip| strip.only_changes)
            .then(|| editor.sent.get(&to).unwrap_or(&editor.source))
    }

    /// The copies in `to` now hold what was edited in `script`.
    pub(crate) fn note_sent(&mut self, to: &[Destination], script: &PineInstance) {
        if let Some(editor) = &mut self.presets {
            editor
                .sent
                .extend(to.iter().map(|copy| (*copy, script.clone())));
        }
    }

    /// Whether a page other than the settings is up: the presets or the chart chooser.
    pub(super) fn is_elsewhere(&self) -> bool {
        self.presets
            .as_ref()
            .is_some_and(|editor| editor.screen != Screen::Settings)
            || self.strip().is_some_and(Strip::is_choosing)
    }

    /// The script as it was when its settings opened.
    pub(crate) fn as_opened(&self) -> Option<&PineInstance> {
        self.presets.as_ref().map(|editor| &editor.source)
    }

    /// An undo, sync or external update follows the chart without turning
    /// unrelated settings into edits that the user wants copied elsewhere.
    pub(super) fn follow_baseline(&mut self, current: &PineInstance, saved: &InputValues) {
        let Some(editor) = self.presets.as_mut() else {
            return;
        };
        let inputs = &self.opened != saved && &self.inputs != saved;
        let style =
            self.opened_style != current.style_overrides && self.style != current.style_overrides;
        let now = current
            .rule()
            .map(|r| r.intervals.clone())
            .unwrap_or_default();
        let intervals = self.opened_intervals != now && self.intervals != now;
        if !inputs && !style && !intervals {
            return;
        }
        for start in std::iter::once(&mut editor.source).chain(editor.sent.values_mut()) {
            if intervals {
                start.study_rule.clone_from(&current.study_rule);
            }
            if inputs {
                let mut values = start.input_values();
                follow_external(&mut values, &self.opened, &self.inputs, saved);
                start.set_input_values(&values);
            }
            if style {
                follow_external(
                    &mut start.style_overrides,
                    &self.opened_style,
                    &self.style,
                    &current.style_overrides,
                );
            }
        }
    }

    pub(crate) fn input_schema(&self) -> &InputSchema {
        &self.schema
    }

    pub(crate) fn strip(&self) -> Option<&Strip> {
        self.presets.as_ref()?.strip.as_ref()
    }

    pub(crate) fn strip_mut(&mut self) -> Option<&mut Strip> {
        self.presets.as_mut()?.strip.as_mut()
    }

    /// Says where the settings can go. It starts where the tab last applied some, except while
    /// edits apply at once: then no button would confirm it.
    pub(crate) fn set_strip(&mut self, mut strip: Strip, memory: &Memory, subject: &str) {
        let live = self.is_live();
        if !live {
            strip.recall(memory, subject);
        }
        if let Some(editor) = &mut self.presets {
            editor.strip = Some(strip);
        }
    }

    /// Where the settings go now: the script itself where there is nowhere else.
    pub(crate) fn targets(&self) -> Vec<Destination> {
        self.strip().map_or_else(
            || {
                vec![Destination::Change {
                    chart: self.chart_id,
                    instance: self.instance_id,
                }]
            },
            Strip::targets,
        )
    }

    /// An edit reached this chart by itself; the others follow in a moment.
    pub(crate) fn follow_soon(&mut self) {
        if let Some(editor) = &mut self.presets
            && editor.strip.as_ref().is_some_and(Strip::reaches_others)
        {
            editor.follow_at = Some(Instant::now() + FOLLOW_DELAY);
        }
    }

    /// Whether the other charts are to take the edits now; `closing` does not wait. While they
    /// are to wait, how long.
    pub(crate) fn take_follow(&mut self, closing: bool) -> Result<(), Option<Duration>> {
        let editor = self.presets.as_mut().ok_or(None)?;
        let left = editor
            .follow_at
            .ok_or(None)?
            .saturating_duration_since(Instant::now());
        if left.is_zero() || closing {
            editor.follow_at = None;
            Ok(())
        } else {
            Err(Some(left))
        }
    }

    /// Whether anything edited since the settings opened can go to another chart.
    fn has_reusable_changes(&self) -> bool {
        if self.intervals != self.opened_intervals {
            return true;
        }
        let Some(editor) = &self.presets else {
            return false;
        };
        let draft = editor.draft(self);
        presets::copy_changes(
            &editor.source,
            &draft,
            &mut editor.source.clone(),
            &self.schema,
        )
    }

    fn reusable_if_asked(&self) -> bool {
        !self.strip().is_some_and(Strip::reaches_others) || self.has_reusable_changes()
    }

    /// What the button that applies says, and whether there is anything for it to do.
    pub(super) fn apply_button(&self) -> (String, bool) {
        let Some(strip) = self.strip() else {
            return (tr!("Apply").to_owned(), true);
        };
        let edited = self.has_edits();
        let enabled =
            strip.can_apply(edited, self.reusable_if_asked()) || self.pending_presets().is_some();
        (strip.apply_label(), enabled)
    }

    /// The room the strip takes above the buttons, as of the frame before.
    pub(super) fn strip_height(&self) -> f32 {
        self.presets
            .as_ref()
            .map_or(0., |editor| editor.strip_height)
    }

    pub(super) fn show_strip(&mut self, ui: &mut Ui) {
        let reusable = self.reusable_if_asked();
        let live = self.is_live();
        let Some(editor) = &mut self.presets else {
            return;
        };
        let Some(strip) = &mut editor.strip else {
            return;
        };
        strip.set_live(live);
        let top = ui.cursor().top();
        editor.redirected |= strip.show(ui, reusable);
        let height = ui.cursor().top() - top;
        if (height - editor.strip_height).abs() > 0.5 {
            editor.strip_height = height;
            ui.ctx().request_repaint();
        }
    }

    /// Whether where the settings go was changed since the last call.
    pub(crate) fn take_redirected(&mut self) -> bool {
        self.presets
            .as_mut()
            .is_some_and(|editor| std::mem::take(&mut editor.redirected))
    }

    pub(crate) fn reload_requested(&self) -> bool {
        self.presets.as_ref().is_some_and(|e| e.reload)
    }

    pub(crate) fn reloaded_presets(&mut self, result: Result<IndicatorPresets, String>) {
        if let Some(editor) = &mut self.presets {
            editor.loaded(result);
        }
    }

    /// Return the exact version first read so a second window cannot overwrite a newer book.
    pub(crate) fn pending_presets(&self) -> Option<(&IndicatorPresets, &IndicatorPresets)> {
        let editor = self.presets.as_ref()?;
        let before = editor.before.as_ref()?;
        (before != &editor.book).then_some((before, &editor.book))
    }

    pub(crate) fn presets_written(&mut self, result: Result<(), String>) -> bool {
        if let Some(editor) = &mut self.presets {
            if let Err(error) = result {
                editor.screen = Screen::Library;
                editor.problem = Some(error);
                return false;
            }
            editor.before = None;
            editor.problem = None;
        }
        true
    }

    pub(crate) fn preset_conflict(&self) -> bool {
        self.presets
            .as_ref()
            .is_some_and(|e| e.problem.is_some() && e.before.is_some())
    }

    pub(super) fn preset_bar(&mut self, ui: &mut Ui) -> f32 {
        let Some(e) = self.presets.as_mut() else {
            return 0.0;
        };
        let row = ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            if kit::push_button(ui, Some(Icon::Layers), tr!("Presets"), true).clicked() {
                e.screen = Screen::Library;
            }
        });
        ui.add_space(10.);
        row.response.rect.height() + 10.
    }

    /// Returning None leaves the usual Inputs and Style pages completely unchanged.
    pub(super) fn preset_page(
        &mut self,
        ui: &mut Ui,
        width: f32,
        page_height: Option<f32>,
    ) -> Option<Outcome> {
        let mut editor = self.presets.take()?;
        if let Some(strip) = editor.strip.as_mut().filter(|strip| strip.is_choosing()) {
            let height = page_height.map_or_else(
                || ui.available_height(),
                |page| page + CHROME_HEIGHT - HEADER_HEIGHT - 2. * f32::from(PADDING) - 16.,
            );
            let before = strip.targets();
            ui.scope(|ui| {
                ui.set_width(width);
                ui.set_max_height(height);
                strip.show_chooser(ui);
            });
            editor.redirected |= strip.targets() != before;
            self.presets = Some(editor);
            return Some(Outcome::Open);
        }
        if editor.screen == Screen::Settings {
            self.presets = Some(editor);
            return None;
        }
        let screen = editor.screen;
        let footer = screen == Screen::Library && !self.is_live();
        // The outer popover measures the last page. Let a larger page use the
        // window's full allowance instead of clipping it to the previous page.
        // Keep Apply outside the list even when the user has dozens of presets.
        let height = page_height.map_or_else(
            || ui.available_height(),
            |h| {
                h + CHROME_HEIGHT - HEADER_HEIGHT - 2. * f32::from(PADDING) - 16.
                    + if self.switcher() { SWITCHER_HEIGHT } else { 0. }
            },
        );
        let height = (height - if footer { 52. } else { 0. }).max(MIN_PAGE_HEIGHT);
        let mut outcome = Outcome::Open;
        let mut area = ScrollArea::vertical()
            .id_salt(("preset-page", std::mem::discriminant(&screen)))
            .max_height(height)
            .auto_shrink([false, true]);
        if page_height.is_some() {
            area = area.min_scrolled_height(height);
        }
        area.show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            match screen {
                Screen::Library => editor.library(ui, self),
                Screen::Name(id) => editor.edit_name(ui, self, id),
                Screen::Update(id) | Screen::Delete(id) => {
                    editor.confirm(ui, self, id, screen == Screen::Delete(id))
                }
                Screen::Settings => {}
            }
        });
        if footer && screen == editor.screen {
            ui.add_space(12.);
            self.presets = Some(editor);
            self.apply_buttons(ui, &mut outcome);
            return Some(outcome);
        }
        self.presets = Some(editor);
        Some(outcome)
    }
}

fn follow_external<V: PartialEq + Clone>(
    baseline: &mut HashMap<String, V>,
    opened: &HashMap<String, V>,
    draft: &HashMap<String, V>,
    saved: &HashMap<String, V>,
) {
    for key in opened.keys().chain(saved.keys()) {
        // If the chart now holds our draft, that is the echo of a live edit.
        if saved.get(key) == opened.get(key) || saved.get(key) == draft.get(key) {
            continue;
        }
        if let Some(new) = saved.get(key) {
            baseline.insert(key.clone(), new.clone());
        } else {
            baseline.remove(key);
        }
    }
}

impl Editor {
    fn loaded(&mut self, result: Result<IndicatorPresets, String>) {
        self.reload = false;
        match result {
            Ok(book) => {
                self.book = book;
                self.before = None;
                self.problem = None;
            }
            Err(error) => self.problem = Some(error),
        }
    }

    fn edit(&mut self) -> &mut IndicatorPresets {
        self.before.get_or_insert_with(|| self.book.clone());
        &mut self.book
    }

    fn draft(&self, p: &PineSettingsPopover) -> PineInstance {
        let mut instance = self.source.clone();
        instance.set_input_values(&p.inputs);
        instance.style_overrides = if p.style == p.opened_style {
            p.style.clone()
        } else {
            p.applied_style()
        };
        instance
    }

    fn load(&mut self, p: &mut PineSettingsPopover, preset: Option<u64>) {
        let mut draft = self.draft(p);
        let changed = match preset {
            Some(id) => self.book.apply(id, &mut draft, &p.schema),
            None => presets::reset(&mut draft, &p.schema),
        };
        if changed {
            p.inputs = draft.input_values();
            p.schema.type_values(&mut p.inputs);
            p.style = draft.style_overrides;
        }
        self.screen = Screen::Settings;
    }

    fn library(&mut self, ui: &mut Ui, p: &mut PineSettingsPopover) {
        if self.problem.is_some() && self.before.is_some() {
            ui.label(kit::text(
                tr!("Indicator presets"),
                kit::size::BODY,
                SEMIBOLD,
                theme::text_primary(),
            ));
        } else if back(ui, tr!("Indicator presets")) {
            self.screen = Screen::Settings;
        }
        if let Some(message) = &self.problem {
            note(ui, message);
            if self.before.is_some() {
                note(
                    ui,
                    tr!(
                        "Reloading discards unsaved preset changes. Your indicator edits stay here."
                    ),
                );
            }
            if kit::push_button(ui, Some(Icon::Cycle), tr!("Reload presets"), true).clicked() {
                self.reload = true;
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if kit::push_button(ui, Some(Icon::Plus), tr!("Save as…"), true).clicked() {
                self.name.clear();
                self.naming(None);
            }
            if kit::push_button(ui, None, tr!("Reset to defaults"), true).clicked() {
                self.load(p, None);
            }
        });
        if self.book.preferred(&self.source).is_some() {
            let mut follow = self.book.follows_templates(&self.source);
            if kit::switch_row(
                ui,
                tr!("Use preferred preset with saved templates"),
                &mut follow,
            )
            .clicked()
            {
                let source = self.source.clone();
                self.edit().follow_templates(&source, follow);
            }
        }
        let entries = self.book.matching(&self.source);
        if entries.is_empty() {
            note(
                ui,
                tr!("Save the current inputs and style to reuse them on this indicator."),
            );
        } else {
            note(
                ui,
                tr!("Select a preset to load it. Star one for new copies of this indicator."),
            );
        }
        if !p.is_live()
            && self
                .before
                .as_ref()
                .is_some_and(|before| before != &self.book)
        {
            note(
                ui,
                tr!("Apply saves your preset changes. Cancel discards them."),
            );
        }
        let preferred = self.book.preferred(&self.source);
        for preset in entries {
            let id = preset.id;
            let row = ui
                .push_id(id, |ui| item(ui, &preset.name, Some(id) == preferred))
                .inner;
            match row {
                Some(Action::Use) => self.load(p, Some(id)),
                Some(Action::Prefer) => {
                    let source = self.source.clone();
                    self.edit()
                        .prefer(&source, (Some(id) != preferred).then_some(id));
                }
                Some(Action::Rename) => {
                    self.name = preset.name.clone();
                    self.naming(Some(id));
                }
                Some(Action::Update) => self.screen = Screen::Update(id),
                Some(Action::Delete) => self.screen = Screen::Delete(id),
                None => continue,
            }
            break;
        }
    }

    fn naming(&mut self, id: Option<u64>) {
        self.screen = Screen::Name(id);
        self.focus_name = true;
        self.invalid = false;
    }

    fn edit_name(&mut self, ui: &mut Ui, p: &PineSettingsPopover, id: Option<u64>) {
        if back(
            ui,
            if id.is_some() {
                tr!("Rename preset")
            } else {
                tr!("Save preset")
            },
        ) {
            self.screen = Screen::Library;
        }
        let key = ui.make_persistent_id("preset-name");
        let focus = ui.memory(|m| m.has_focus(key));
        let field = kit::field_frame(focus)
            .show(ui, |ui| {
                kit::plain_field(
                    ui,
                    key,
                    &mut self.name,
                    tr!("Preset name"),
                    14.,
                    kit::MEDIUM,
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
        if (kit::sheet_button(ui, tr!("Save"), true, !self.name.trim().is_empty()).clicked()
            || submit)
            && self.screen == Screen::Name(id)
        {
            self.save_name(p, id);
        }
    }

    fn save_name(&mut self, p: &PineSettingsPopover, id: Option<u64>) {
        let name = self.name.trim().to_owned();
        let valid = if let Some(id) = id {
            self.edit().rename(id, &name)
        } else {
            let draft = self.draft(p);
            self.edit().create(&draft, &name, &p.schema).is_some()
        };
        self.invalid = !valid;
        if valid {
            self.screen = Screen::Library;
        }
    }

    fn confirm(&mut self, ui: &mut Ui, p: &PineSettingsPopover, id: u64, delete: bool) {
        let Some(entry) = self.book.matching(&self.source).iter().find(|s| s.id == id) else {
            self.screen = Screen::Library;
            return;
        };
        if back(
            ui,
            if delete {
                tr!("Delete preset")
            } else {
                tr!("Update preset")
            },
        ) {
            self.screen = Screen::Library;
        }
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
        let clicked = if delete {
            kit::destructive_sheet_button(ui, Icon::Trash, tr!("Delete")).clicked()
        } else {
            kit::sheet_button(ui, tr!("Update"), true, true).clicked()
        };
        if clicked {
            if delete {
                self.edit().delete(id);
            } else {
                let draft = self.draft(p);
                self.edit().update(id, &draft, &p.schema);
            }
            self.screen = Screen::Library;
        }
    }
}

fn back(ui: &mut Ui, title: &str) -> bool {
    ui.horizontal_wrapped(|ui| {
        let back = kit::push_button(ui, Some(Icon::ChevronLeft), tr!("Back"), true).clicked();
        ui.label(kit::text(
            title,
            kit::size::BODY,
            SEMIBOLD,
            theme::text_primary(),
        ));
        back
    })
    .inner
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(
        Label::new(kit::text(
            text,
            kit::size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

pub(crate) enum Action {
    Use,
    Prefer,
    Rename,
    Update,
    Delete,
}

pub(crate) fn item(ui: &mut Ui, name: &str, preferred: bool) -> Option<Action> {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut action = None;
            let mut button = |icon, tip, a| {
                if icons::button(ui, icon, 24., theme::text_secondary(), tip).clicked() {
                    action = Some(a);
                }
            };
            button(Icon::Trash, tr!("Delete preset"), Action::Delete);
            button(Icon::Cycle, tr!("Update preset"), Action::Update);
            button(Icon::Pencil, tr!("Rename preset"), Action::Rename);
            if preferred {
                button(
                    Icon::CheckCircle,
                    tr!("Stop using for new indicators"),
                    Action::Prefer,
                );
            } else {
                button(Icon::Circle, tr!("Use for new indicators"), Action::Prefer);
            }
            let text = kit::text(name, kit::size::BODY, kit::MEDIUM, theme::text_primary());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if ui
                    .add(Label::new(text).truncate().sense(Sense::click()))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(name)
                    .clicked()
                {
                    action = Some(Action::Use);
                }
            });
            action
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod tests;
