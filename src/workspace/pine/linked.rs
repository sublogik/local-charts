//! A link lives on each copy, so a saved chart, an undo step and a chart
//! copied inside the layout all carry it. Nothing is polled on a frame.
use super::preset_editor::copy_for_another_chart;
use super::{BuiltIn, ChartWorkspace, IndicatorConfig, Snapshot};
use crate::model::indicators::native::NativeStyle;
use crate::model::pine::instance::PineInstance;
use crate::model::pine::presets::{copy_changes, same_indicator};
use crate::model::pine::setup::InputSetup;
use std::collections::HashSet;

impl ChartWorkspace {
    /// New charts in this layout start with its linked studies. The ordinary
    /// chart defaults and other copies of the same script stay independent.
    pub(in crate::workspace) fn inherit_studies(&mut self, id: u64) {
        let Some((chart, sources)) = self.charts.split_last_mut() else {
            return;
        };
        debug_assert_eq!(chart.id, id);
        if !chart.takes_indicators() {
            return;
        }
        let defaults = chart.indicators.clone();
        let mut pending = Vec::new();
        for kind in BuiltIn::ALL {
            if !kind.supports_line_charts() && !chart.has_layout_volume() {
                continue;
            }
            let Some(source) = sources
                .iter()
                .map(|c| &c.indicators)
                .find(|config| kind.applied(config) && kind.link(config).is_some())
            else {
                continue;
            };
            kind.set_applied(&mut chart.indicators, true);
            NativeStyle::of(kind, source).apply(&mut chart.indicators, None);
            kind.set_rule(&mut chart.indicators, kind.rule(source));
        }
        let mut seen = HashSet::new();
        for from in sources.iter() {
            for source in from.chart.pine_instances() {
                let Some(link) = source.link() else { continue };
                if !seen.insert(link) {
                    continue;
                }
                let declaration = from.chart.declaration(source);
                // Interactive copies first need the user to choose their
                // points on the new chart. Never run them with invented points.
                let mut copy = copy_for_another_chart(source, &declaration.schema);
                if InputSetup::adding(&declaration.schema).is_some() {
                    pending.push((copy, declaration));
                    continue;
                }
                copy.id = chart.chart.reserve_instance_id();
                chart.chart.insert_pine_instance(copy);
            }
        }
        self.history.include_linked_chart(chart, sources, &defaults);
        for (copy, declaration) in pending {
            self.place_copies(&[id], copy, declaration);
        }
    }

    /// An edit outside the settings popover, e.g. a legend shortcut.
    pub(in crate::workspace) fn follow_native_edits(
        &mut self,
        origin: u64,
        before: &IndicatorConfig,
        now: &IndicatorConfig,
    ) -> Vec<(u64, Snapshot)> {
        let mut previous = Vec::new();
        for kind in BuiltIn::ALL {
            let Some(group) = kind.link(now) else {
                continue;
            };
            let style = NativeStyle::of(kind, now);
            let old = NativeStyle::of(kind, before);
            if old == style || !kind.applied(now) {
                continue;
            }
            for chart in &mut self.charts {
                if chart.id == origin
                    || !kind.applied(&chart.indicators)
                    || kind.link(&chart.indicators) != Some(group)
                {
                    continue;
                }
                let mut next = chart.indicators.clone();
                style.apply(&mut next, Some(old));
                if next != chart.indicators {
                    if !previous.iter().any(|(id, _)| *id == chart.id) {
                        previous.push((chart.id, Snapshot::built_ins_of(chart)));
                    }
                    chart.indicators = next;
                }
            }
        }
        previous
    }

    /// The eye, pane geometry, table location and chart-specific inputs stay
    /// local. Apply reusable input and plot changes to this group alone.
    pub(super) fn follow_script_edits(
        &mut self,
        origin: u64,
        old: &PineInstance,
        current: &PineInstance,
    ) -> Vec<(u64, Snapshot)> {
        let Some(link) = old.link() else {
            return Vec::new();
        };
        if old.inputs == current.inputs
            && old.style_overrides == current.style_overrides
            && old.visual_order == current.visual_order
            && old.study_rule == current.study_rule
        {
            return Vec::new();
        }
        let mut previous = Vec::new();
        let Some(source) = self.charts.iter().find(|c| c.id == origin) else {
            return previous;
        };
        let declaration = source.chart.declaration(current);
        for chart in self
            .charts
            .iter_mut()
            .filter(|c| c.id != origin && c.takes_indicators())
        {
            let peer = |instance: &PineInstance| {
                instance.link() == Some(link) && same_indicator(current, instance)
            };
            if chart
                .chart
                .pine_instances()
                .iter()
                .filter(|s| peer(s))
                .count()
                != 1
            {
                continue;
            }
            let before = Snapshot::scripts_of(chart);
            let changed = chart.chart.update_pine_instances(|instance| {
                if !peer(instance) {
                    return false;
                }
                let mut changed = copy_changes(old, current, instance, &declaration.schema);
                if old.visual_order != current.visual_order {
                    changed |= instance.visual_order != current.visual_order;
                    instance.visual_order = current.visual_order;
                }
                if old.study_rule != current.study_rule {
                    changed |= instance.study_rule != current.study_rule;
                    instance.study_rule.clone_from(&current.study_rule);
                }
                changed
            });
            if changed {
                previous.push((chart.id, before));
            }
        }
        previous
    }
}
