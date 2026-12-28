//! An indicator edit changes neither other built-ins nor the Pine scripts on a target.
use super::*;
use crate::model::indicators::{catalog::EntryKey, native::NativeStyle};
use crate::ui::chart::scope::Selection;
use crate::workspace::pine::presets;
use local_charts_market_core::lock::lock;

pub(super) struct Editor {
    pub(super) origin: u64,
    pub(super) draft: IndicatorConfig,
    pub(super) targets: Selection,
    pub(super) panel: crate::ui::workspace::studies::ProfilePanel,
}

impl ChartWorkspace {
    fn profile_targets(&self, origin: u64, kind: BuiltIn) -> Selection {
        self.chart_selection(origin, |chart| {
            // Keep existing profiles editable while volume is temporarily unavailable.
            chart.takes_indicators()
                && (kind.supports_line_charts()
                    || chart.chart.has_volume(chart.source)
                    || kind.applied(&chart.indicators))
        })
    }

    pub(in crate::workspace) fn open_profile_settings(&mut self, origin: u64) {
        self.open_native_settings(origin, BuiltIn::Vrvp);
    }
    pub(in crate::workspace) fn open_native_settings(&mut self, origin: u64, kind: BuiltIn) {
        let Some(index) = self.chart_index(origin) else {
            return;
        };
        let targets = self.profile_targets(origin, kind);
        if !targets.contains(origin) {
            self.say(tr!("No volume data"), true);
            return;
        }
        let chart = &self.charts[index];
        let draft = chart.indicators;
        let candles = crate::ui::theme::candle_colors(&chart.chart.appearance());
        let mut panel = crate::ui::workspace::studies::ProfilePanel::new(
            NativeStyle::of(kind, &draft),
            candles,
            presets::read(&lock(&self.store)),
        );
        panel.docked = self
            .context
            .profile_editor
            .as_ref()
            .is_some_and(|e| e.panel.docked);
        self.context.profile_editor = Some(Editor {
            origin,
            draft,
            targets,
            panel,
        });
    }

    pub(super) fn show_profile_settings(&mut self, ctx: &Context) {
        let Some(editor) = &mut self.context.profile_editor else {
            return;
        };
        if editor.panel.docked {
            return;
        }
        let id = Id::unique(("vrvp-settings", self.id, editor.origin));
        if let Some(accepted) = editor
            .panel
            .sheet(ctx, id, &mut editor.draft, &mut editor.targets)
        {
            self.finish_profile_settings(accepted);
            ctx.request_repaint();
        }
    }

    pub(in crate::workspace) fn show_profile_dock(&mut self, ui: &mut eframe::egui::Ui) {
        use eframe::egui;
        let Some(editor) = self
            .context
            .profile_editor
            .as_mut()
            .filter(|editor| editor.panel.docked)
        else {
            return;
        };
        let id = Id::unique(("vrvp-dock", self.id));
        let result = egui::Panel::right(id)
            .resizable(true)
            .default_size(390.)
            .min_size(320.)
            .max_size(520.)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::theme::chrome())
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                editor.panel.body(
                    ui,
                    id,
                    ui.available_height(),
                    &mut editor.draft,
                    &mut editor.targets,
                )
            })
            .inner;
        if let Some(accepted) = result {
            self.finish_profile_settings(accepted);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn finish_profile_settings(&mut self, accepted: bool) {
        if !accepted {
            self.context.profile_editor = None;
            return;
        }
        let Some(editor) = self.context.profile_editor.as_ref() else {
            return;
        };
        if editor.targets.is_empty() {
            return;
        }
        let kind = editor.panel.original.kind();
        let origin = editor.origin;
        let targets = &editor.targets;
        // A background layout replacement or symbol change must not retarget a draft.
        if self.profile_targets(origin, kind).choices() != targets.choices() {
            self.context.profile_editor = None;
            self.say(
                tr!("The chart list changed. Choose the charts again."),
                true,
            );
            return;
        }
        if let Some((before, after)) = editor.panel.library.pending() {
            let result = presets::write(&lock(&self.store), before, after);
            if let Err(error) = result {
                self.say(&error, true);
                return;
            }
        }
        let Some(Editor {
            draft,
            targets,
            panel,
            ..
        }) = self.context.profile_editor.take()
        else {
            return;
        };
        let style = NativeStyle::of(kind, &draft);
        let mut before = Vec::new();
        let mut added = false;
        for chart in &mut self.charts {
            if !targets.contains(chart.id) {
                continue;
            }
            let mut config = chart.indicators;
            let new = !kind.applied(&config);
            if new {
                kind.set_applied(&mut config, true);
                added = true;
            }
            style.apply(
                &mut config,
                (!new && !panel.copy_all).then_some(panel.original),
            );
            if config != chart.indicators {
                before.push((chart.id, Snapshot::built_ins_of(chart)));
                chart.indicators = config;
            }
        }
        self.history.record_change(origin, before);
        if added {
            self.used_indicator(&EntryKey::Native(kind));
        }
    }
}
