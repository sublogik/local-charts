//! The one way scripts are put on a chart and changed there: each call is one undo step.

use crate::model::pine::command::{NewScript, ScriptCommand};
use crate::model::pine::instance::PineInstance;
use crate::model::pine::script::SavedScript;
use crate::store::scripts::saved;
use crate::workspace::ChartWorkspace;
use crate::workspace::chart::Chart;
use crate::workspace::pine::setup::AddOutcome;
use crate::workspace::undo::Snapshot;

impl ChartWorkspace {
    /// Puts a script on a chart as it is given, after the ones already there, asking for
    /// nothing and using no personal defaults: an agent's explicit add. `None`
    /// when the chart is not one that takes indicators in this workspace.
    pub fn insert_script(&mut self, chart_id: u64, script: NewScript) -> Option<u64> {
        let chart = self
            .charts
            .iter_mut()
            .find(|chart| chart.id == chart_id && Chart::takes_indicators(chart))?;
        let before = Snapshot::scripts_of(chart);
        let id = chart
            .chart
            .add_pine_instance(script.script_id, &script.name, &script.source);
        chart.chart.set_pine_instance_inputs(id, &script.inputs);
        chart.chart.set_pine_visible(id, script.visible);
        self.history.record(chart_id, before);
        Some(id)
    }

    /// Adds a script to the focused chart (the Pine Studio's "Add to Chart").
    pub fn add_script_on_focused(&mut self, script: NewScript) -> AddOutcome {
        match self.resolved_focused_id() {
            Some(id) => self.add_script(id, script),
            None => AddOutcome::Refused,
        }
    }

    /// The editor's Apply command runs the text in the editor without saving it.
    /// Reapplying updates matching instances in place, preserving their style and inputs.
    pub fn apply_editor_script(&mut self, script: NewScript) -> AddOutcome {
        if let Some(chart_id) = self.resolved_focused_id()
            && let Some(id) = script.script_id.as_deref()
            && let Some(chart) = self
                .charts
                .iter_mut()
                .find(|chart| chart.id == chart_id && Chart::takes_indicators(chart))
            && let Some(existing) = chart
                .chart
                .pine_instances()
                .iter()
                .find(|instance| instance.script_id.as_deref() == Some(id))
                .map(|i| i.id)
        {
            let links: Vec<_> = chart
                .chart
                .pine_instances()
                .iter()
                .filter(|instance| instance.script_id.as_deref() == Some(id))
                .filter_map(PineInstance::link)
                .collect();
            let current = SavedScript {
                id: id.to_owned(),
                name: script.name,
                source: script.source,
            };
            // Applying an unsaved revision keeps linked copies on one
            // schema. Other charts' independent instances still run the library.
            let mut parts = Vec::new();
            for peer in &mut self.charts {
                let own = peer.id == chart_id;
                if !own && links.is_empty() {
                    continue;
                }
                let before = Snapshot::scripts_of(peer);
                if peer.chart.update_pine_instances(|instance| {
                    (own || instance.link().is_some_and(|group| links.contains(&group)))
                        && instance.take_saved(&current)
                }) {
                    parts.push((peer.id, before));
                }
            }
            self.history.record_change(chart_id, parts);
            return AddOutcome::Added(existing);
        }
        self.add_script_on_focused(script)
    }

    /// Runs a script's newly saved source on every chart it is on, where the person's inputs,
    /// style and layout stay. Not an undo step. Returns whether any chart changed.
    pub fn script_saved(&mut self, saved: &SavedScript) -> bool {
        let changed = self.update_scripts(|instance| instance.take_saved(saved));
        self.history.take_saved_script(saved);
        self.script_setups.take_saved_script(saved);
        changed
    }

    /// Charts just loaded from a layout or a session run their scripts as the library has them
    /// now, not as they were when the chart was stored.
    pub(in crate::workspace) fn take_library_scripts(&mut self) {
        self.update_scripts(|instance| {
            instance
                .saved_script_id()
                .and_then(saved::current)
                .is_some_and(|script| instance.take_saved(&script))
        });
    }

    pub(in crate::workspace) fn reload_attached_scripts(
        &mut self,
        ctx: &eframe::egui::Context,
        store: crate::store::scripts::ScriptStore,
    ) {
        let ids: std::collections::HashSet<_> = self
            .charts
            .iter()
            .flat_map(|chart| chart.chart.pine_instances())
            .filter_map(|instance| instance.saved_script_id().map(str::to_owned))
            .collect();
        if ids.is_empty() {
            self.script_reload = None;
            return;
        }
        self.script_reload = Some(
            crate::service::work_queue::SCRIPTS
                .start(Some(ctx.into()), move || saved::refresh_files(store, ids)),
        );
    }

    pub(in crate::workspace) fn poll_script_reload(&mut self) {
        let Some(files) = self
            .script_reload
            .as_mut()
            .and_then(|job| job.poll_or(Vec::new))
        else {
            return;
        };
        self.script_reload = None;
        self.update_scripts(|instance| {
            let Some(id) = instance.saved_script_id() else {
                return false;
            };
            // Check the current library and attached source again. A save or an
            // editor Apply may have arrived while the files were being checked.
            saved::replacement(id, &instance.source).is_some_and(|replacement| {
                files.contains(&replacement) && instance.take_saved(&replacement)
            })
        });
    }

    /// Lets `update` change each chart's scripts. Returns whether it changed any.
    fn update_scripts(&mut self, mut update: impl FnMut(&mut PineInstance) -> bool) -> bool {
        let mut changed = false;
        for chart in &mut self.charts {
            changed |= chart.chart.update_pine_instances(&mut update);
        }
        changed
    }

    /// The eye of an applied script: shows it, or hides it and keeps its settings.
    pub fn toggle_script(&mut self, chart_id: u64, instance_id: u64) {
        let visible = self
            .charts
            .iter()
            .find(|chart| chart.id == chart_id)
            .and_then(|chart| {
                chart
                    .chart
                    .pine_instances()
                    .iter()
                    .find(|instance| instance.id == instance_id)
            })
            .map(|instance| instance.visible);
        if let Some(visible) = visible {
            self.edit_script(chart_id, &ScriptCommand::show(instance_id, !visible));
        }
    }

    /// Changes a script on a chart. Returns whether anything differed (only then is there an undo
    /// step), or `None` when the chart has no such script.
    pub fn edit_script(&mut self, chart_id: u64, command: &ScriptCommand) -> Option<bool> {
        let chart = self.charts.iter_mut().find(|chart| chart.id == chart_id)?;
        let instance = command.instance();
        let old = chart
            .chart
            .pine_instances()
            .iter()
            .find(|candidate| candidate.id == instance)?;
        let old = old.link().map(|_| old.clone());
        let before = Snapshot::scripts_of(chart);
        let changed = chart.chart.apply_script_command(command);
        if changed {
            let mut parts = vec![(chart_id, before)];
            if let Some(old) = old
                && let Some(now) = chart
                    .chart
                    .pine_instances()
                    .iter()
                    .find(|s| s.id == instance)
                    .cloned()
            {
                parts.extend(self.follow_script_edits(chart_id, &old, &now));
            }
            self.history.record_change(chart_id, parts);
        }
        Some(changed)
    }
}
