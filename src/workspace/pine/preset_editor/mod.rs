//! Editing matching copies is one explicit layout action. The ordinary Apply
//! path and every auto-applied edit still affect only the open indicator.
use super::*;
use crate::model::chart::legend::inputs_text;
use crate::model::pine::instance::PineInstance;
use crate::model::pine::presets::{copy_changes, copy_settings, same_indicator};
use crate::ui::pine::settings_popover::Outcome;
use local_charts_pine::compiler::program::InputSchema;

impl ChartWorkspace {
    pub(super) fn prepare_preset_targets(
        &self,
        editor: &mut PineSettingsPopover,
        current: &PineInstance,
    ) {
        // The docked panel can stay up all day. Only build display strings when asked.
        if !editor.choosing_targets() {
            let multiple = self.charts_in_grid().any(|(_, chart)| {
                chart.takes_indicators()
                    && chart.chart.pine_instances().iter().any(|other| {
                        !editor.is_for(chart.id, other.id) && same_indicator(current, other)
                    })
            });
            editor.set_multiple(multiple);
            return;
        }
        let mut options = Vec::new();
        for (index, chart) in self.charts_in_grid() {
            if !chart.takes_indicators() {
                continue;
            }
            for (position, instance) in chart.chart.pine_instances().iter().enumerate() {
                if !same_indicator(current, instance) {
                    continue;
                }
                let inputs = inputs_text(editor.input_schema(), &instance.input_values());
                // Match the legend, with the script's position for otherwise identical rows.
                let detail = format!("{} · {}  {}", position + 1, inputs.trim(), instance.name);
                options.push(self.chart_choice(
                    index,
                    chart,
                    (chart.id, instance.id),
                    detail.trim_end().to_owned(),
                ));
            }
        }
        editor.set_choices(options);
    }

    /// Never commit the chart half of a manual Apply if the preset half would
    /// overwrite another editor. Keep the draft open and let the user reload.
    pub(super) fn commit_presets(
        &self,
        editor: &mut PineSettingsPopover,
        outcome: &Outcome,
    ) -> bool {
        if *outcome == Outcome::Cancel {
            return true;
        }
        if editor.reload_requested() {
            editor.reloaded_presets(presets::read(&lock(&self.store)));
        }
        if *outcome == Outcome::Open && !editor.is_live() {
            return true;
        }
        if editor.preset_conflict() && !matches!(outcome, Outcome::Apply { .. }) {
            return false;
        }
        if let Some((before, book)) = editor.pending_presets() {
            let result = presets::write(&lock(&self.store), before, book);
            return editor.presets_written(result);
        }
        true
    }

    /// Reuse ordinary script commands, snapshot each chart once and produce
    /// just one undo step. A style-only edit never forces an input rewrite.
    pub(super) fn apply_preset_targets(
        &mut self,
        editor: &PineSettingsPopover,
        targets: &[(u64, u64)],
        mut draft: PineInstance,
        outcome: &Outcome,
    ) {
        match outcome {
            Outcome::Cancel => return,
            Outcome::Open => {}
            Outcome::Apply { inputs, style } | Outcome::Live { inputs, style } => {
                if let Some(inputs) = inputs {
                    draft.set_input_values(inputs);
                }
                if let Some(style) = style {
                    draft.style_overrides.clone_from(style);
                }
            }
        }
        let mut parts = vec![];
        for chart in &mut self.charts {
            if !chart.takes_indicators() {
                continue;
            }
            let changes = chart
                .chart
                .pine_instances()
                .iter()
                .filter_map(|instance| {
                    if !targets.contains(&(chart.id, instance.id))
                        || !same_indicator(&draft, instance)
                    {
                        return None;
                    }
                    let current = editor.is_for(chart.id, instance.id);
                    let change = change_for(
                        &draft,
                        instance,
                        current,
                        editor.preset_baseline(),
                        editor.input_schema(),
                    )?;
                    Some(ScriptCommand::Change(instance.id, change))
                })
                .collect::<Vec<_>>();
            if changes.is_empty() {
                continue;
            }
            let before = Snapshot::scripts_of(chart);
            let mut changed = false;
            for command in changes {
                changed |= chart.chart.apply_script_command(&command);
            }
            if changed {
                parts.push((chart.id, before));
            }
        }
        self.history.record_change(editor.chart_id(), parts);
    }
}

fn change_for(
    draft: &PineInstance,
    instance: &PineInstance,
    current: bool,
    baseline: Option<&PineInstance>,
    schema: &InputSchema,
) -> Option<ScriptChange> {
    // Only the script edited directly can receive its own chart-specific inputs.
    let mut next;
    let next = if current {
        draft
    } else {
        next = instance.clone();
        let changed = match baseline {
            Some(start) => copy_changes(start, draft, &mut next, schema),
            None => copy_settings(draft, &mut next, schema),
        };
        if !changed {
            return None;
        }
        &next
    };
    let inputs = (instance.inputs != next.inputs).then(|| next.input_values());
    let style =
        (instance.style_overrides != next.style_overrides).then(|| next.style_overrides.clone());
    (inputs.is_some() || style.is_some()).then_some(ScriptChange {
        inputs,
        style,
        ..ScriptChange::default()
    })
}

#[cfg(test)]
mod tests;
