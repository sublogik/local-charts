//! One picker session owns its destination choices. Only real market charts
//! appear. Actions recheck eligibility on the chosen charts before editing.
use super::{
    BuiltIn, Chart, ChartWorkspace, EntryKey, NewScript, Snapshot, WorkspaceAction, bundled_script,
};
use crate::ui::chart::indicator_action::Action;
use crate::ui::chart::indicator_host::{self, Candidate, Destinations, Output, Target};
use eframe::egui;

#[cfg(test)]
mod tests;

impl ChartWorkspace {
    pub(super) fn picker_target(chart: &Chart) -> Target {
        Target {
            config: chart.indicators,
            source: chart.source,
            on_chart: chart
                .chart
                .pine_instances()
                .iter()
                .filter_map(|instance| instance.script_id.clone())
                .collect(),
        }
    }

    pub(in crate::workspace) fn show_indicator_picker(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<WorkspaceAction> {
        if !self.indicator_picker.is_open() {
            self.indicator_destinations = None;
            return None;
        }
        let mut destinations = self.indicator_destinations.take().unwrap_or_else(|| {
            let focused = self.resolved_focused_id().unwrap_or_default();
            Box::new(Destinations::new(
                self.chart_selection(focused, Chart::takes_indicators),
            ))
        });
        // Selection is in visible grid order, which may differ from storage order.
        let candidates: Vec<_> = destinations
            .selected()
            .into_iter()
            .filter_map(|id| {
                self.charts
                    .iter()
                    .find(|chart| chart.id == id && chart.takes_indicators())
            })
            .map(|chart| Candidate {
                id: chart.id,
                chart: Self::picker_target(chart),
                volume: chart.chart.has_volume(chart.source),
            })
            .collect();
        let result = if destinations.has_choices() {
            indicator_host::show_selected(
                &mut self.indicator_picker,
                ctx,
                &mut destinations,
                &candidates,
            )
        } else {
            let target = self.indicator_target();
            indicator_host::show(&mut self.indicator_picker, ctx, target.as_ref())
        };
        let mut outgoing = None;
        match result {
            Some(Output::ApplyTo { action, charts }) => self.apply_picker_choice(&charts, &action),
            Some(Output::Apply { action, .. }) => {
                if let Some(chart_id) = self.resolved_focused_id() {
                    self.apply_indicator_action(chart_id, &action);
                }
            }
            Some(Output::OpenPineStudio) => outgoing = Some(WorkspaceAction::OpenPineScripts),
            None => {}
        }
        if self.indicator_picker.is_open() {
            self.indicator_destinations = Some(destinations);
        }
        outgoing
    }

    fn apply_picker_choice(&mut self, ids: &[u64], action: &Action) {
        if let [id] = ids {
            self.apply_indicator_action(*id, action);
            return;
        }
        match action {
            Action::Add(kind) => {
                self.apply_native_to(ids, *kind, true);
            }
            Action::Remove(kind) => {
                self.apply_native_to(ids, *kind, false);
            }
            Action::AddScript(script) => {
                let script = NewScript::new(Some(script.id.clone()), &script.name, &script.source);
                self.add_script_to(ids, script);
            }
            Action::AddBundled(indicator) => {
                self.add_script_to(ids, bundled_script(indicator));
            }
            _ => debug_assert!(false, "the picker only offers indicator library actions"),
        }
    }

    pub(super) fn apply_native_to(&mut self, ids: &[u64], kind: BuiltIn, add: bool) -> bool {
        let default = add
            .then(|| {
                super::presets::read(&local_charts_market_core::lock::lock(&self.store))
                    .ok()
                    .and_then(|book| book.native_default(kind, false))
            })
            .flatten();
        let mut previous = Vec::new();
        for chart in &mut self.charts {
            if !ids.contains(&chart.id) || kind.applied(&chart.indicators) == add {
                continue;
            }
            if add
                && (!chart.takes_indicators()
                    || !indicator_host::supported(kind, chart.chart.has_volume(chart.source)))
            {
                continue;
            }
            previous.push((chart.id, Snapshot::built_ins_of(chart)));
            kind.set_applied(&mut chart.indicators, add);
            if let Some(settings) = default {
                settings.apply(&mut chart.indicators, None);
            }
        }
        let Some((first, _)) = previous.first() else {
            return false;
        };
        self.history.record_change(*first, previous);
        if add {
            self.used_indicator(&EntryKey::Native(kind));
        }
        true
    }
}
