//! One picker session owns its destination choices. Only real market charts
//! appear. Actions recheck eligibility on the chosen charts before editing.
use super::{
    BuiltIn, Chart, ChartWorkspace, EntryKey, NewScript, Snapshot, WorkspaceAction, bundled_script,
};
use crate::model::indicators::{
    intervals::{Intervals, Rule},
    native::NativeStyle,
};
use crate::ui::chart::indicator_action::Action;
use crate::ui::chart::indicator_host::{self, Candidate, Destinations, Output, Target};
use eframe::egui;
use std::num::NonZeroU64;

#[cfg(test)]
mod tests;

impl Chart {
    /// Some indices and futures publish volume only on intraday bars. An
    /// addition to a layout must still reach those charts on a daily view.
    pub(in crate::workspace) fn has_layout_volume(&self) -> bool {
        self.chart.has_volume(self.source)
            || self
                .source
                .provides_volume(&self.symbol, local_charts_market_core::Timeframe::HOUR_1)
    }

    /// A plain, one-time add keeps its original check on the current interval.
    fn volume_for_choice(&self, whole_layout: bool, intervals: &Intervals) -> bool {
        if whole_layout {
            return self.has_layout_volume();
        }
        let has = |tf| self.source.provides_volume(&self.symbol, tf);
        match intervals {
            Intervals::Only(chosen) => chosen.iter().copied().any(has),
            Intervals::Groups(groups) if !groups.is_all() => {
                local_charts_market_core::Timeframe::PRESETS
                    .into_iter()
                    .any(|tf| groups.shows(tf) && has(tf))
            }
            _ => self.chart.has_volume(self.source),
        }
    }
}

impl ChartWorkspace {
    pub(super) fn picker_target(chart: &Chart) -> Target {
        Target {
            config: chart.indicators.clone(),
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
        destinations.refresh(self.places_key(|_, _| {}), || {
            self.chart_selection(
                self.resolved_focused_id().unwrap_or_default(),
                Chart::takes_indicators,
            )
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
                volume: chart.volume_for_choice(destinations.whole_layout, &destinations.intervals),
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
            Some(Output::ApplyTo { action, charts }) => {
                if destinations.whole_layout || destinations.intervals != Intervals::default() {
                    let link = destinations.whole_layout.then(|| self.fresh_study_link());
                    let rule = Rule {
                        intervals: destinations.intervals.clone(),
                        link,
                    };
                    self.apply_scoped_choice(&charts, &action, rule);
                } else {
                    self.apply_picker_choice(&charts, &action);
                }
            }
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

    /// A named layout may have been reopened in a different tab, with another
    /// chart id allocator. Never join one of its existing groups by accident.
    pub(in crate::workspace) fn fresh_study_link(&mut self) -> NonZeroU64 {
        loop {
            let Some(id) = NonZeroU64::new(self.fresh_id()) else {
                continue;
            };
            if !self.charts.iter().any(|chart| {
                chart
                    .chart
                    .pine_instances()
                    .iter()
                    .any(|s| s.link() == Some(id))
                    || BuiltIn::ALL
                        .into_iter()
                        .any(|kind| kind.link(&chart.indicators) == Some(id))
            }) {
                return id;
            }
        }
    }

    fn apply_picker_choice(&mut self, ids: &[u64], action: &Action) {
        self.apply_scoped_choice(ids, action, Rule::default());
    }

    fn apply_scoped_choice(&mut self, ids: &[u64], action: &Action, rule: Rule) {
        match action {
            Action::Add(kind) => {
                self.apply_native_with_rule(ids, *kind, true, rule);
            }
            Action::Remove(kind) => {
                self.apply_native_to(ids, *kind, false);
            }
            Action::AddScript(script) => {
                let script = NewScript::new(Some(script.id.clone()), &script.name, &script.source);
                self.add_script_with_rule(ids, script, rule);
            }
            Action::AddBundled(indicator) => {
                self.add_script_with_rule(ids, bundled_script(indicator), rule);
            }
            _ => debug_assert!(false, "the picker only offers indicator library actions"),
        }
    }

    pub(super) fn apply_native_to(&mut self, ids: &[u64], kind: BuiltIn, add: bool) -> bool {
        self.apply_native_with_rule(ids, kind, add, Rule::default())
    }

    fn apply_native_with_rule(
        &mut self,
        ids: &[u64],
        kind: BuiltIn,
        add: bool,
        mut rule: Rule,
    ) -> bool {
        let default = add
            .then(|| {
                super::presets::read(&local_charts_market_core::lock::lock(&self.store))
                    .ok()
                    .and_then(|book| book.native_default(kind, false))
            })
            .flatten();
        // A built-in is a singleton. When joining existing copies, take the
        // focused one's look (or the first already applied) as the common one.
        let linked = rule.link.is_some();
        let focused = self.resolved_focused_id();
        let style = if linked {
            let existing = self
                .charts
                .iter()
                .filter(|c| {
                    ids.contains(&c.id) && c.takes_indicators() && kind.applied(&c.indicators)
                })
                .min_by_key(|c| Some(c.id) != focused);
            if let Some(chart) = existing {
                rule.link = kind.link(&chart.indicators).or(rule.link);
            }
            existing
                .map(|c| NativeStyle::of(kind, &c.indicators))
                .or(default)
                .or_else(|| Some(NativeStyle::of(kind, &Default::default())))
        } else {
            default
        };
        let mut previous = Vec::new();
        for chart in &mut self.charts {
            let applied = kind.applied(&chart.indicators);
            if !ids.contains(&chart.id) || !linked && applied == add {
                continue;
            }
            if add
                && (!chart.takes_indicators()
                    || !applied
                        && !kind.supports_line_charts()
                        && !chart.volume_for_choice(linked, &rule.intervals))
            {
                continue;
            }
            let mut next = chart.indicators.clone();
            if !applied || !add {
                kind.set_applied(&mut next, add);
            }
            if let Some(settings) = style {
                settings.apply(&mut next, None);
            }
            if add && rule != Rule::default() {
                kind.set_rule(&mut next, rule.clone());
            }
            if next != chart.indicators {
                previous.push((chart.id, Snapshot::built_ins_of(chart)));
                chart.indicators = next;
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
