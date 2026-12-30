use super::view::{item, subtle, title};
use super::*;
use crate::model::BuiltIn;
use crate::ui::pine::settings_popover::Outcome;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Ui};

impl Editor {
    pub(super) fn show_catalog(&mut self) {
        self.active = None;
        self.edits = None;
        self.page = Page::Details;
    }

    pub(super) fn open_details(&mut self, study: Study) {
        self.show_catalog();
        self.active = Some(study);
        if let Study::Script(i) = study
            && let Some(entry) = self.draft.scripts.get(i)
        {
            let rows = self
                .existing_styles
                .iter()
                .find(|(source, _)| *source == entry.source)
                .map(|(_, rows)| rows.clone())
                .unwrap_or_else(|| preview::rows(entry));
            let mut edit = PineSettingsPopover::open(u64::MAX, entry, rows, egui::Rect::NOTHING);
            edit.edit_template();
            self.edits = Some(edit);
        }
    }

    pub(super) fn details(&mut self, ui: &mut Ui) {
        let Some(study) = self.active else {
            self.catalog(ui);
            return;
        };
        let mut back = false;
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
            if kit::sheet_button(ui, tr!("Back"), false, true).clicked() {
                back = true
            }
            if !self.book.entries.is_empty()
                && !self.read_only
                && kit::sheet_button(ui, tr!("Copy to templates…"), false, true).clicked()
            {
                copy = true;
            }
        });
        match study {
            Study::Profile => {
                kit::scroll::keep_bars_visible(ui);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .id_salt("profile")
                    .show(ui, |ui| {
                        title(ui, BuiltIn::Vrvp.display_title());
                        let mut visible = !self.draft.native.hide_volume_profile;
                        if kit::switch_row(ui, tr!("Visible"), &mut visible).clicked() {
                            self.draft.native.hide_volume_profile = !visible;
                            self.saved = false;
                        }
                        let saved = self.draft.native.clone();
                        profile_controls(ui, &mut self.draft.native);
                        if saved != self.draft.native {
                            self.saved = false;
                        }
                        if kit::sheet_button(ui, tr!("Remove"), false, true).clicked() {
                            BuiltIn::Vrvp.set_applied(&mut self.draft.native, false);
                            self.saved = false;
                            back = true;
                        }
                    });
            }
            Study::Script(i) => {
                let count = self.draft.scripts.len();
                let Some(script) = self.draft.scripts.get_mut(i) else {
                    self.show_catalog();
                    return;
                };
                let mut shift = None;
                let mut reset = false;
                ui.horizontal_wrapped(|ui| {
                    if icons::button(
                        ui,
                        if script.visible {
                            Icon::Eye
                        } else {
                            Icon::EyeSlash
                        },
                        18.0,
                        theme::text_secondary(),
                        if script.visible {
                            tr!("Hide")
                        } else {
                            tr!("Show")
                        },
                    )
                    .clicked()
                    {
                        script.visible = !script.visible;
                        self.saved = false;
                    }
                    if i != 0
                        && icons::button(
                            ui,
                            Icon::ChevronUp,
                            17.0,
                            theme::text_secondary(),
                            tr!("Move up"),
                        )
                        .clicked()
                    {
                        shift = Some(i - 1);
                    }
                    if i + 1 < count
                        && icons::button(
                            ui,
                            Icon::ChevronDown,
                            17.0,
                            theme::text_secondary(),
                            tr!("Move down"),
                        )
                        .clicked()
                    {
                        shift = Some(i + 1);
                    }
                    if kit::sheet_button(ui, tr!("Reset"), false, true).clicked() {
                        script.inputs.clear();
                        script.style_overrides.clear();
                        script.study_rule = None;
                        self.saved = false;
                        reset = true;
                        shift = Some(i);
                    }
                });
                if !reset && let Some(editor) = &mut self.edits {
                    editor.follow(script);
                    // Salt the docked input widgets by `reset_gen` so a Reset clears any draft
                    // string or pending focus-loss commit kept under the previous field ids.
                    let outcome = ui
                        .push_id(("study-inputs", self.reset_gen), |ui| {
                            editor.show_docked(ui)
                        })
                        .inner;
                    match outcome {
                        Outcome::Open => {}
                        Outcome::Cancel => back = true,
                        Outcome::Apply { inputs, style } | Outcome::Live { inputs, style } => {
                            editor.apply_intervals(script);
                            if let Some(input) = inputs {
                                script.set_input_values(&input);
                            }
                            if let Some(style) = style {
                                script.style_overrides = style;
                            }
                            self.saved = false;
                        }
                    }
                }
                if let Some(j) = shift {
                    if reset {
                        self.reset_gen = self.reset_gen.wrapping_add(1);
                        ui.ctx().memory_mut(|m| {
                            if let Some(id) = m.focused() {
                                m.surrender_focus(id);
                            }
                            m.stop_text_input();
                        });
                    }
                    self.draft.scripts.swap(i, j);
                    self.open_details(Study::Script(j));
                    self.saved = false;
                }
            }
        }
        if back {
            self.show_catalog()
        } else if copy {
            // Include any input or color change committed on focus loss.
            self.start_copy(study);
        }
    }

    fn catalog(&mut self, ui: &mut Ui) {
        title(ui, tr!("Add indicators"));
        kit::search_field(
            ui,
            ui.scope_id().with("study-search"),
            &mut self.search,
            tr!("Search"),
            ui.available_width(),
        );
        let mut add = None;
        egui::ScrollArea::vertical()
            .id_salt(("catalog", self.search.is_empty()))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut found = 0;
                let p = BuiltIn::Vrvp.display_title();
                let hints = format!("{p} VRVP VPVR visible range volume profile volume by price")
                    .to_lowercase();
                if self
                    .search
                    .to_lowercase()
                    .split_whitespace()
                    .all(|q| hints.contains(q))
                {
                    found += 1;
                    let present = self.draft.native.visible_volume_profile;
                    if item(ui, p, false, if present { "✓" } else { "+" }, false) {
                        if !present {
                            BuiltIn::Vrvp.set_applied(&mut self.draft.native, true);
                        }
                        add = Some(Study::Profile);
                    }
                }
                let mut matches = self
                    .items
                    .iter()
                    .filter(|i| i.matches(&self.search))
                    .collect::<Vec<_>>();
                // Common indicators first. An exact ticker-sized name (RSI, MACD)
                // wins over an indicator that only mentions it in the description.
                let key = self.search.trim().to_lowercase();
                matches.sort_by_key(|item| {
                    if !key.is_empty() && (item.code == key || item.label.to_lowercase() == key) {
                        0
                    } else if matches!(
                        item.code,
                        "rsi" | "macd" | "ma" | "ema3" | "volume" | "session" | "bands" | "atr"
                    ) {
                        1
                    } else if item.label.to_lowercase().contains(&key) {
                        2
                    } else {
                        3
                    }
                });
                for entry in matches {
                    found += 1;
                    let n = self
                        .draft
                        .scripts
                        .iter()
                        .filter(|s| s.source.as_ref() == entry.source.as_ref())
                        .count();
                    let suffix = if n == 0 {
                        "+".to_owned()
                    } else {
                        format!("{n}  +")
                    };
                    if item(ui, entry.label, false, &suffix, false) {
                        let mut instance = entry.instance();
                        self.presets.apply_preferred(&mut instance);
                        self.draft.add(instance);
                        add = Some(Study::Script(self.draft.scripts.len() - 1));
                    }
                }
                if found == 0 {
                    subtle(ui, tr!("No matches"))
                }
            });
        if let Some(pick) = add {
            self.saved = false;
            self.search.clear();
            self.open_details(pick)
        }
    }
}
