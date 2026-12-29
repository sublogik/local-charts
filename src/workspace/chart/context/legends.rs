//! Commands shared by the legend's menu and the chart background menu.

use super::*;
use crate::model::chart::context::{LegendAction, LegendFacts};
use crate::model::pine::{bundled, instance::PineInstance};
use crate::ui::chart::scope::Selection;

pub(super) struct Pending {
    origin: u64,
    action: LegendAction,
    pub(super) selection: Selection,
}

/// Moving a compared market to its own pane converts it to a bundled script.
/// It remains a comparison for the purposes of clearing studies.
fn comparison_pane(instance: &PineInstance) -> bool {
    instance
        .script_id
        .as_deref()
        .and_then(|id| id.strip_prefix(bundled::SCRIPT_ID_PREFIX))
        == Some(bundled::SYMBOL_PANE)
}

pub(super) fn comparisons(chart: &Chart) -> usize {
    chart.overlays.len()
        + chart
            .chart
            .pine_instances()
            .iter()
            .filter(|instance| comparison_pane(instance))
            .count()
}

/// Visibility is deliberately irrelevant. A hidden study is still applied.
pub(super) fn studies(chart: &Chart) -> usize {
    chart.indicators.study_count()
        + chart
            .chart
            .pine_instances()
            .iter()
            .filter(|instance| !comparison_pane(instance))
            .count()
}

impl ChartWorkspace {
    pub(super) fn legend_facts(&self, target: &Chart) -> LegendFacts {
        let mut facts = LegendFacts {
            has_comparisons: comparisons(target) > 0,
            ..LegendFacts::default()
        };
        for chart in self.charts.iter().filter(|chart| chart.takes_indicators()) {
            if chart.chart.legend_collapsed() {
                facts.collapsed += 1;
            } else {
                facts.expanded += 1;
            }
            facts.studies += studies(chart);
        }
        facts
    }

    fn legend_selection(&self, origin: u64, action: LegendAction) -> Selection {
        self.chart_selection(origin, |chart| {
            chart.takes_indicators()
                && match action {
                    LegendAction::Collapse => !chart.chart.legend_collapsed(),
                    LegendAction::Expand => chart.chart.legend_collapsed(),
                    LegendAction::Clear => studies(chart) > 0,
                }
        })
    }

    pub(super) fn start_legend_action(&mut self, origin: u64, action: LegendAction) {
        let selection = self.legend_selection(origin, action);
        self.context.legend_action = (!selection.choices().is_empty()).then_some(Pending {
            origin,
            action,
            selection,
        });
    }

    pub(super) fn show_legend_action(&mut self, ctx: &Context) {
        let Some(pending) = &mut self.context.legend_action else {
            return;
        };
        let (title, message, button) = match pending.action {
            LegendAction::Collapse => (
                tr!("Collapse legends"),
                tr!("Choose which legends to collapse. Indicator plots stay visible."),
                tr!("Apply"),
            ),
            LegendAction::Expand => (
                tr!("Expand legends"),
                tr!("Choose which collapsed legends to show again."),
                tr!("Apply"),
            ),
            LegendAction::Clear => (
                tr!("Clear indicators?"),
                tr!(
                    "This clears indicators and strategies on the selected charts. Drawings, alerts, comparisons and saved scripts stay. You can undo it in one step."
                ),
                tr!("Clear"),
            ),
        };
        let outcome = pending.selection.dialog(
            ctx,
            Id::unique(("legend-selection", self.id)),
            title,
            message,
            button,
            pending.action == LegendAction::Clear,
        );
        if let Some(confirmed) = outcome {
            self.finish_legend_action(confirmed);
            ctx.request_repaint();
        }
    }

    pub(super) fn finish_legend_action(&mut self, confirmed: bool) {
        let Some(Pending {
            origin,
            action,
            selection,
        }) = self.context.legend_action.take()
        else {
            return;
        };
        if !confirmed || selection.is_empty() {
            return;
        }
        // An edit from outside the dialog must never make a selected index
        // refer to a different chart, interval or symbol.
        if self.chart_index(origin).is_none()
            || self.legend_selection(origin, action).choices() != selection.choices()
        {
            self.say(
                tr!("The chart list changed. Choose the charts again."),
                true,
            );
            return;
        }
        if action == LegendAction::Clear {
            self.remove_studies(origin, &selection.selected(), false);
            return;
        }
        let collapsed = action == LegendAction::Collapse;
        let mut previous = Vec::new();
        for chart in &mut self.charts {
            if selection.contains(chart.id) && chart.chart.legend_collapsed() != collapsed {
                previous.push((chart.id, Snapshot::Legend(chart.chart.legend_collapsed())));
                chart.chart.set_legend_collapsed(collapsed);
            }
        }
        self.history.record_change(origin, previous);
    }

    /// Keep source files, saved presets, alerts, drawings and unrelated popovers.
    /// Comparisons belong only to the separate, single-chart cleanup command.
    pub(super) fn remove_studies(&mut self, origin: u64, selected: &[u64], comparisons: bool) {
        let mut previous = Vec::new();
        for chart in &mut self.charts {
            if !selected.contains(&chart.id) {
                continue;
            }
            let mut parts = Vec::new();
            if studies(chart) > 0 || (comparisons && !chart.chart.pine_instances().is_empty()) {
                let kept: Vec<_> = chart
                    .chart
                    .pine_instances()
                    .iter()
                    .filter(|instance| !comparisons && comparison_pane(instance))
                    .cloned()
                    .collect();
                self.script_setups.forget_chart(chart.id);
                if self.script_popover.as_ref().is_some_and(|popup| {
                    popup.chart_id() == chart.id
                        && !kept
                            .iter()
                            .any(|instance| instance.id == popup.instance_id())
                }) {
                    self.script_popover = None;
                    self.history.end_live_settings();
                }
                parts.push(Snapshot::built_ins_of(chart));
                parts.push(Snapshot::scripts_of(chart));
                chart.indicators.clear_studies();
                if kept.is_empty() {
                    chart.chart.restore_panes();
                }
                chart.chart.set_pine_instances(kept);
            }
            if comparisons && !chart.overlays.is_empty() {
                let reverts = reverts_to_regular(chart.scale_mode);
                parts.push(Snapshot::Overlays {
                    list: std::mem::replace(
                        &mut chart.overlays,
                        crate::model::overlay::OverlayList::new(),
                    ),
                    scale_mode: reverts.then_some(chart.scale_mode),
                });
                if reverts {
                    chart.scale_mode = PriceScaleMode::Regular;
                }
            }
            if !parts.is_empty() {
                previous.push((chart.id, Snapshot::All(parts)));
            }
        }
        self.reconcile_selection();
        self.history.record_change(origin, previous);
    }
}
