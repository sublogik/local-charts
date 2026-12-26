use super::view::{item, subtle, title};
use super::*;
use crate::model::indicators::VisibleProfile;
use crate::ui::pine::settings_popover::Outcome;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Ui, vec2};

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
            edit.set_docked(true);
            edit.set_undockable();
            edit.set_compact(true);
            self.edits = Some(edit);
        }
    }

    pub(super) fn details(&mut self, ui: &mut Ui) {
        let Some(study) = self.active else {
            self.catalog(ui);
            return;
        };
        let mut back = false;
        ui.horizontal_wrapped(|ui| {
            if kit::sheet_button(ui, tr!("Back"), false, true).clicked() {
                back = true
            }
            if !self.book.entries.is_empty()
                && !self.read_only
                && kit::sheet_button(ui, tr!("Apply to all templates"), false, true).clicked()
            {
                self.confirm = Some(Confirm::Copy(study))
            }
        });
        match study {
            Study::Profile => {
                egui::ScrollArea::vertical()
                    .id_salt("profile")
                    .show(ui, |ui| {
                        title(ui, tr!("Visible range volume profile"));
                        let saved = self.draft.native.profile;
                        profile_controls(ui, &mut self.draft.native.profile);
                        if saved != self.draft.native.profile {
                            self.saved = false;
                        }
                        if kit::sheet_button(ui, tr!("Remove"), false, true).clicked() {
                            self.draft.native.visible_volume_profile = false;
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
                        self.saved = false;
                        shift = Some(i);
                    }
                });
                if let Some(editor) = &mut self.edits {
                    editor.follow(script);
                    match editor.show_docked(ui) {
                        Outcome::Open => {}
                        Outcome::Cancel => back = true,
                        Outcome::Apply { inputs, style } | Outcome::Live { inputs, style } => {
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
                    self.draft.scripts.swap(i, j);
                    self.open_details(Study::Script(j));
                    self.saved = false;
                }
            }
        }
        if back {
            self.show_catalog()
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
                let p = tr!("Visible range volume profile");
                let hints = format!("{p} VRVP VPVR visible range volume profile").to_lowercase();
                if self
                    .search
                    .to_lowercase()
                    .split_whitespace()
                    .all(|q| hints.contains(q))
                {
                    found += 1;
                    let present = self.draft.native.visible_volume_profile;
                    if item(ui, p, false, if present { "✓" } else { "+" }, false) {
                        self.draft.native.visible_volume_profile = true;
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
                        self.draft.add(entry.instance());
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

pub fn profile_controls(ui: &mut Ui, p: &mut VisibleProfile) {
    let max = crate::model::forecast::volume_profile::MAX_ROWS.min(500);
    ui.spacing_mut().item_spacing.y = 10.0;
    ui.horizontal_wrapped(|ui| {
        title(ui, tr!("Rows"));
        ui.add(egui::DragValue::new(&mut p.rows).range(1..=max));
        title(ui, tr!("Width"));
        ui.add(
            egui::DragValue::new(&mut p.width)
                .range(5..=100)
                .suffix(" %"),
        );
    });
    ui.horizontal_wrapped(|ui| {
        subtle(ui, tr!("Value area volume"));
        ui.add(
            egui::DragValue::new(&mut p.value_area)
                .range(0..=100)
                .suffix(" %"),
        );
    });
    kit::switch_row(ui, tr!("Right"), &mut p.right);
    kit::switch_row(ui, tr!("Point of control"), &mut p.poc);
    for (label, color) in [
        (tr!("Up volume"), &mut p.up),
        (tr!("Down volume"), &mut p.down),
        (tr!("Point of control"), &mut p.poc_color),
    ] {
        ui.horizontal(|ui| {
            if let Some(new) = kit::color_well(
                ui,
                vec2(36.0, 23.0),
                label,
                *color,
                egui::color_picker::Alpha::OnlyBlend,
            ) {
                *color = new;
            }
            subtle(ui, label);
        });
    }
    if kit::sheet_button(ui, tr!("Reset"), false, true).clicked() {
        *p = VisibleProfile::default()
    }
}
