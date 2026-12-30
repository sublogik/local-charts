//! Bringing the tab's charts into one of the grid's named shapes: which charts stay, which go (once
//! confirmed) and which are copied to fill the places left. The shapes and the choice of charts are
//! `local_charts_chart_core::grid`'s.

use crate::i18n::{tr, tr_n};
use crate::model::panel::slot::Content;
use crate::workspace::ChartWorkspace;
use eframe::egui;
use local_charts_chart_core::grid::{PRESET_GROUPS, Preset};

impl ChartWorkspace {
    /// How many places the grid has.
    fn places(&self) -> usize {
        self.columns
            .iter()
            .map(|column| column.chart_ids().len())
            .sum()
    }

    /// The place of the chart in use.
    fn place_in_use(&self) -> Option<u64> {
        let focused = self.resolved_focused_id()?;
        Some(self.panels.slots.place_of(focused))
    }

    /// The preset the grid is in, if it is in one.
    pub(in crate::workspace) fn current_preset(&self) -> Option<Preset> {
        PRESET_GROUPS
            .into_iter()
            .flatten()
            .copied()
            .find(|preset| preset.matches(&self.columns))
    }

    /// The most charts a preset can ask for here: short of charts, it copies one, and a tab of
    /// cards and gauges alone has none to copy.
    pub(in crate::workspace) fn most_preset_charts(&self) -> usize {
        match self.preset_source() {
            Some(_) => usize::MAX,
            None => self.places(),
        }
    }

    /// The chart copied into places no chart is there to take.
    fn preset_source(&self) -> Option<u64> {
        let focused = self.resolved_focused_id();
        let market = |id: Option<u64>| {
            self.charts
                .iter()
                .find(|chart| chart.can_copy() && id.is_none_or(|id| chart.id == id))
                .map(|chart| chart.id)
        };
        focused
            .and_then(|id| market(Some(id)))
            .or_else(|| market(None))
    }

    /// Takes a preset picked in the toolbar. One that closes charts asks first: a closed chart
    /// cannot be undone.
    pub(in crate::workspace) fn pick_preset(&mut self, preset: Preset, ctx: &egui::Context) {
        if preset.matches(&self.columns) || preset.charts() > self.most_preset_charts() {
            return;
        }
        if preset
            .plan(&self.columns, self.place_in_use())
            .close
            .is_empty()
        {
            self.apply_preset(preset, ctx);
        } else {
            self.applying_preset = Some(preset);
        }
    }

    pub(in crate::workspace) fn confirm_preset(&mut self, ctx: &egui::Context, preset: Preset) {
        let closing = preset.plan(&self.columns, self.place_in_use()).close;
        if closing.is_empty() {
            // The charts it would have closed are gone already.
            self.applying_preset = None;
            return;
        }
        let names: Vec<String> = closing
            .iter()
            .map(|place| self.place_title(*place))
            .collect();
        let charts_alone = closing
            .iter()
            .all(|place| matches!(self.panels.slots.shown_at(*place), Content::Chart(_)));
        let (title, message) = if charts_alone {
            (
                tr_n!(
                    names.len(),
                    "Remove {count} chart?",
                    "Remove {count} charts?"
                ),
                tr!(
                    "These leave this tab: {charts}. You can add them again from the symbol search.",
                    charts = names.join(", ")
                ),
            )
        } else {
            (
                tr_n!(names.len(), "Remove {count} slot?", "Remove {count} slots?"),
                tr!("These leave this tab: {names}.", names = names.join(", ")),
            )
        };
        let result = crate::ui::kit::confirm(
            ctx,
            egui::Id::unique("grid-preset"),
            &crate::ui::kit::Confirm {
                icon: crate::ui::icons::Icon::Trash,
                title: &title,
                message: &message,
                destructive: tr!("Remove"),
            },
        );
        if result == Some(crate::ui::kit::ConfirmOutcome::Confirmed) {
            self.apply_preset(preset, ctx);
        }
        if result.is_some() {
            self.applying_preset = None;
        }
    }

    pub(in crate::workspace) fn apply_preset(&mut self, preset: Preset, ctx: &egui::Context) {
        let source = self.preset_source();
        let plan = preset.plan(&self.columns, self.place_in_use());
        for place in plan.close {
            self.close_place(place);
        }
        let mut charts = plan.keep;
        if let Some(source) = source {
            charts.extend((0..plan.missing).filter_map(|_| self.copy_chart(source, ctx)));
        }
        self.columns = preset.arrange(&charts, &mut self.next_id);
        self.follow_shared_drawings();
    }
}
