//! Chart Settings applies live edits to chosen market cards in this layout.
//! A complete look is copied only on an explicit template or copy action.

use crate::model::BuiltIn;
use crate::model::chart::preferences::Preferences;
use crate::model::indicators::catalog::EntryKey;
use crate::ui::chart::settings::{self, ChartSettingsAction, ChartSettingsContext};
use crate::workspace::undo::Snapshot;
use crate::workspace::{ChartWorkspace, WorkspaceAction, events};
use eframe::egui;
use local_charts_market_core::{DataSource, InstrumentId};

impl ChartWorkspace {
    /// The chart settings sheet over the focused window; returns what the workspace's host should
    /// do (opening the Pine Studio).
    pub(in crate::workspace) fn show_settings_window(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<WorkspaceAction> {
        let Some(chart_id) = self.settings_chart else {
            return Vec::new();
        };
        if !self.settings_state.has_targets(chart_id) {
            let edit = self.chart_selection(chart_id, |chart| chart.is_market());
            let copy =
                self.chart_selection(chart_id, |chart| chart.is_market() && chart.id != chart_id);
            self.settings_state.setup_targets(chart_id, edit, copy);
        }
        let Some(chart) = self
            .charts
            .iter_mut()
            .find(|chart| chart.id == chart_id && chart.is_market())
        else {
            self.settings_chart = None;
            return Vec::new();
        };
        let title = chart.display_title();
        let event_data = if self.settings_state.tab == settings::Tab::Events {
            let instrument = InstrumentId::new(chart.source, &chart.symbol);
            events::event_data(
                self.fundamentals.as_ref(),
                self.calendar.as_ref(),
                ctx,
                &instrument,
                &chart.chart,
                self.replay.cut_ms().is_some(),
            )
        } else {
            settings::EventData::default()
        };
        let before = Preferences {
            appearance: chart.chart.appearance(),
            indicators: chart.indicators.clone(),
        };
        let outcome = settings::show(
            ctx,
            &mut self.settings_state,
            ChartSettingsContext {
                preview: settings::templates::Preview::new(
                    &chart.symbol,
                    chart.timeframe_in(self.shared_timeframe),
                    chart.adjustment.display(
                        &chart.candles,
                        self.replay.cut_for(chart, self.shared_timeframe),
                    ),
                ),
                title: &title,
                symbol: &chart.symbol,
                source: chart.source,
                indicators: &mut chart.indicators,
                card: &mut chart.chart,
                scale_mode: chart.scale_mode,
                scale_inverted: chart.scale_inverted,
                store: &self.store,
                event_data,
            },
        );
        // A direct switch and a library add use the same saved preference.
        if BuiltIn::ALL
            .into_iter()
            .any(|kind| !kind.applied(&before.indicators) && kind.applied(&chart.indicators))
            && let Ok(presets) = crate::workspace::pine::presets::read(
                &local_charts_market_core::lock::lock(&self.store),
            )
        {
            for kind in BuiltIn::ALL {
                if !kind.applied(&before.indicators)
                    && kind.applied(&chart.indicators)
                    && let Some(style) = presets.native_default(kind, false)
                {
                    style.apply(&mut chart.indicators, None);
                }
            }
        }
        // The sheet switches built-in indicators on in place.
        let after = Preferences {
            appearance: chart.chart.appearance(),
            indicators: chart.indicators.clone(),
        };
        if let Some(scope) = self.settings_state.take_applied_template() {
            let targets = self.settings_state.targets(chart_id);
            if targets.len() > 1 {
                let text = self.apply_appearance_to(chart_id, &after.appearance, scope, &targets);
                self.settings_state.say(text);
            }
        } else if before != after {
            self.apply_preference_edit(chart_id, &before, &after);
        }
        for kind in BuiltIn::ALL {
            if kind.applied(&after.indicators) && !kind.applied(&before.indicators) {
                self.used_indicator(&EntryKey::Native(kind));
            }
        }
        let mut actions = Vec::new();
        match outcome {
            Some(ChartSettingsAction::Done) => {
                self.settings_chart = None;
                self.dismiss_script_popover();
                self.overlay_popover = None;
            }
            Some(ChartSettingsAction::RemoveChart) => {
                self.settings_chart = None;
                self.script_popover = None;
                self.overlay_popover = None;
                self.remove_chart(chart_id);
            }
            // Leave this chart's sheet in place while the Settings window is open. On
            // return it will show the source's new status without losing any switch edits.
            Some(ChartSettingsAction::OpenAlpacaSettings) => {
                actions.push(WorkspaceAction::OpenAlpacaSettings);
            }
            Some(ChartSettingsAction::OpenSecSettings) => {
                actions.push(WorkspaceAction::OpenSecSettings);
            }
            Some(ChartSettingsAction::OpenPineStudio) => {
                self.settings_chart = None;
                self.dismiss_script_popover();
                self.overlay_popover = None;
                actions.push(WorkspaceAction::OpenPineScripts);
            }
            Some(ChartSettingsAction::ConfigureVolumeProfile) => {
                self.settings_chart = None;
                self.dismiss_script_popover();
                self.overlay_popover = None;
                self.open_profile_settings(chart_id);
            }
            Some(ChartSettingsAction::ConfigureScript(id, anchor)) => {
                self.toggle_script_popover(chart_id, id, anchor);
            }
            Some(ChartSettingsAction::AddScript(script)) => {
                self.add_script(chart_id, script);
            }
            Some(ChartSettingsAction::Script(command)) => {
                self.edit_script(chart_id, &command);
            }
            Some(ChartSettingsAction::SetScaleMode(mode)) => {
                for id in self.settings_state.targets(chart_id) {
                    self.set_scale_mode(id, mode);
                }
            }
            Some(ChartSettingsAction::SetScaleInverted(on)) => {
                for id in self.settings_state.targets(chart_id) {
                    self.set_scale_inverted(id, on);
                }
            }
            Some(ChartSettingsAction::SetMomentFormat(format)) => {
                // Applied in memory even when the save fails, like the time zone.
                crate::model::chart::moment_format::set_active(format);
                let _ = local_charts_market_core::lock::lock(&self.store).set_moment_format(format);
            }
            Some(ChartSettingsAction::SetAlertLook(look)) => self.change_alert_look(ctx, look),
            Some(ChartSettingsAction::Overlay(command)) => {
                self.apply_overlay_command(chart_id, command);
            }
            Some(ChartSettingsAction::AddOverlay) => {
                // The picker is a modal of its own: the sheet gives way to it.
                self.settings_chart = None;
                self.dismiss_script_popover();
                self.overlay_popover = None;
                self.focus_chart(chart_id);
                self.open_compare_picker();
            }
            Some(choice @ (ChartSettingsAction::ResetLabels | ChartSettingsAction::ResetLines)) => {
                let labels = matches!(choice, ChartSettingsAction::ResetLabels);
                self.edit_target_charts(chart_id, |chart| {
                    chart.chart.appearance_mut().canvas.reset_axis_marks(labels);
                });
            }
            Some(ChartSettingsAction::ResetCanvas) => {
                self.edit_target_charts(chart_id, |chart| {
                    let canvas = &mut chart.chart.appearance_mut().canvas;
                    *canvas = canvas.canvas_defaults();
                });
            }
            Some(ChartSettingsAction::ResetColors) => {
                self.edit_target_charts(chart_id, |chart| {
                    let appearance = chart.chart.appearance_mut();
                    appearance.bullish = None;
                    appearance.bearish = None;
                });
            }
            Some(ChartSettingsAction::ResetStyle(kind)) => {
                self.edit_target_charts(chart_id, |chart| {
                    if chart.chart.appearance().style.chart_type == kind
                        && kind.supported_by(chart.source, chart.chart.has_volume(chart.source))
                    {
                        chart.chart.chart_style_mut().reset_selected();
                    }
                });
            }
            Some(ChartSettingsAction::CandlePreset(preset)) => {
                self.edit_target_charts(chart_id, |chart| {
                    use crate::model::ChartType::{Candles, HollowCandles};
                    if chart.source.trades_us_session()
                        && matches!(
                            chart.chart.appearance().style.chart_type,
                            Candles | HollowCandles
                        )
                    {
                        preset.apply(chart.chart.appearance_mut());
                    }
                });
            }
            Some(ChartSettingsAction::CopyAppearance(scope, targets)) => {
                let appearance = self
                    .charts
                    .iter()
                    .find(|chart| chart.id == chart_id)
                    .map(|chart| chart.chart.appearance());
                if let Some(appearance) = appearance {
                    let message = self.apply_appearance_to(chart_id, &appearance, scope, &targets);
                    self.settings_state.say(message);
                }
            }
            None => {}
        }
        actions
    }

    fn edit_target_charts(&mut self, chart_id: u64, mut apply: impl FnMut(&mut super::Chart)) {
        let selected = self.settings_state.targets(chart_id);
        for chart in &mut self.charts {
            if chart.is_market() && selected.contains(&chart.id) {
                apply(chart);
            }
        }
    }

    /// An ordinary toggle, color change or drag edits just those controls.
    /// Use the destination's own type setter for synthetic-series invalidation.
    fn apply_preference_edit(&mut self, chart_id: u64, before: &Preferences, after: &Preferences) {
        let selected = self.settings_state.targets(chart_id);
        let mut edits = Vec::new();
        if before.indicators != after.indicators {
            edits.push((
                chart_id,
                before.indicators.clone(),
                after.indicators.clone(),
            ));
        }
        for chart in &mut self.charts {
            if !chart.is_market() || chart.id == chart_id || !selected.contains(&chart.id) {
                continue;
            }
            let original = chart.chart.appearance();
            let mut target = Preferences {
                appearance: original,
                indicators: chart.indicators.clone(),
            };
            target.edit(
                before,
                after,
                chart.source,
                &chart.symbol,
                chart.chart.has_volume(chart.source),
            );
            if chart.indicators != target.indicators {
                edits.push((
                    chart.id,
                    chart.indicators.clone(),
                    target.indicators.clone(),
                ));
                chart.indicators = target.indicators;
            }
            let next = target.appearance.style.chart_type;
            target.appearance.style.chart_type = original.style.chart_type;
            if target.appearance != original {
                chart.chart.set_appearance(target.appearance);
            }
            if next != original.style.chart_type {
                chart.chart.set_chart_type(next);
            }
        }
        // A colour or period can also change here, outside the study's own
        // editor. Peers already reached by the sheet must only be saved once.
        let mut parts = Vec::new();
        for (id, was, now) in edits {
            parts.extend(self.follow_native_edits(id, &was, &now));
            parts.push((id, Snapshot::BuiltIns(was)));
        }
        self.history.record_change(chart_id, parts);
    }

    /// Gives the chosen charts of this workspace `appearance`. The plan is made first, for every
    /// chart, so none is left half-restyled; each chart then takes it through its own card, so a
    /// new chart type resets that chart's scroll and bars the way a pick in its selector does.
    /// Other workspaces, saved layouts and everything else a chart holds are not touched.
    fn apply_appearance_to(
        &mut self,
        source_chart: u64,
        appearance: &crate::model::ChartAppearance,
        scope: crate::model::chart::template::ApplyScope,
        targets: &[u64],
    ) -> String {
        let markets: Vec<(u64, DataSource, bool)> = self
            .charts
            .iter()
            .filter(|chart| chart.is_market() && targets.contains(&chart.id))
            .map(|chart| {
                let has_volume = chart.chart.has_volume(chart.source);
                (chart.id, chart.source, has_volume)
            })
            .collect();
        let plan = crate::model::chart::template::plan_apply_to_all(
            &markets,
            appearance,
            scope,
            source_chart,
        );
        for (id, step) in &plan.steps {
            if let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == *id) {
                chart.chart.apply_template(appearance, *step);
            }
        }
        plan.message(crate::model::labels::chart_type(
            appearance.style.chart_type,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::test_support::empty_workspace;
    use local_charts_market_core::InstrumentId;

    #[test]
    fn events_follow_the_sheet_target_even_if_another_chart_is_focused() {
        use crate::ui::render_tests::Clicker;
        use crate::workspace::chart::Chart;
        let mut workspace = empty_workspace(37);
        workspace
            .charts
            .push(Chart::blank(1, "BTCUSDT", DataSource::Binance));
        workspace
            .charts
            .push(Chart::blank(2, "AAPL", DataSource::Ibkr));
        workspace.focused = Some(1);
        workspace.settings_chart = Some(2);
        workspace.settings_state.tab = settings::Tab::Events;
        let mut screen = Clicker::new(egui::vec2(900.0, 860.0));
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut |ui| {
                assert!(workspace.show_settings_window(ui.ctx()).is_empty());
            });
        }
        let words = screen.words();
        assert!(words.iter().any(|s| s == "Earnings"));
        assert!(
            words
                .iter()
                .any(|s| s == "Local storage for company events is unavailable.")
        );
        assert!(!words.iter().any(|s| s == "Set up Alpaca"));
        assert_eq!(workspace.focused, Some(1));
        assert_eq!(workspace.settings_chart, Some(2));
    }

    #[test]
    fn preferences_stay_on_the_chosen_market_cards_and_instance_pages_stay_local() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(3);
        let ids = ["BTCUSDT", "ETHUSDT", "SOLUSDT"].map(|symbol| {
            workspace
                .add_chart_for(&InstrumentId::new(DataSource::Binance, symbol), &ctx)
                .chart_id
        });
        let choose = |workspace: &mut ChartWorkspace, also: &[u64]| {
            let mut edit = workspace.chart_selection(ids[0], |chart| chart.is_market());
            for &id in also {
                edit.set_selected(id, true);
            }
            let copy =
                workspace.chart_selection(ids[0], |chart| chart.is_market() && chart.id != ids[0]);
            workspace.settings_state.setup_targets(ids[0], edit, copy);
        };
        workspace.settings_state.tab = settings::Tab::Canvas;
        let original = workspace.charts[1].chart.appearance();
        let before = Preferences {
            appearance: workspace.charts[0].chart.appearance(),
            indicators: workspace.charts[0].indicators.clone(),
        };
        let mut after = before.clone();
        after.appearance.canvas.scale_left = !before.appearance.canvas.scale_left;
        after.appearance.canvas.alert_lines = false;
        let mut selected_look = original;
        selected_look.canvas.alert_lines = false;
        selected_look.canvas.scale_left = after.appearance.canvas.scale_left;
        choose(&mut workspace, &[]);
        workspace.apply_preference_edit(ids[0], &before, &after);
        assert_eq!(workspace.charts[1].chart.appearance(), original);
        choose(&mut workspace, &ids[1..2]);
        workspace.apply_preference_edit(ids[0], &before, &after);
        assert_eq!(workspace.charts[1].chart.appearance(), selected_look);
        assert_eq!(workspace.charts[2].chart.appearance(), original);
        for tab in [settings::Tab::Scripts, settings::Tab::Overlays] {
            workspace.settings_state.tab = tab;
            assert_eq!(workspace.settings_state.targets(ids[0]), vec![ids[0]]);
        }
        workspace.settings_state.tab = settings::Tab::Appearance;
        assert_eq!(workspace.settings_state.targets(ids[0]).len(), 2);
        choose(&mut workspace, &ids[1..]);
        workspace.apply_preference_edit(ids[0], &before, &after);
        assert_eq!(workspace.charts[2].chart.appearance(), selected_look);
        assert_eq!(workspace.charts[1].symbol, "ETHUSDT");
        assert_eq!(workspace.charts[2].symbol, "SOLUSDT");
    }

    #[test]
    fn native_edits_outside_the_study_editor_keep_linked_periods_in_step_and_undo_together() {
        use crate::model::indicators::intervals::Rule;
        let ctx = egui::Context::default();
        let mut w = empty_workspace(7);
        let [a, b, _] = ["BTCUSDT", "ETHUSDT", "SOLUSDT"].map(|symbol| {
            w.add_chart_for(&InstrumentId::new(DataSource::Binance, symbol), &ctx)
                .chart_id
        });
        let kind = BuiltIn::Ema;
        let group = Some(w.fresh_study_link());
        for chart in &mut w.charts {
            kind.set_applied(&mut chart.indicators, true);
            if chart.id == a || chart.id == b {
                kind.set_rule(
                    &mut chart.indicators,
                    Rule {
                        link: group,
                        ..Rule::default()
                    },
                );
            }
        }
        let before = Preferences {
            appearance: w.charts[0].chart.appearance(),
            indicators: w.charts[0].indicators.clone(),
        };
        let mut after = before.clone();
        after.indicators.ema_period = 50;
        w.charts[0].indicators = after.indicators.clone();
        let steps = w.history.steps();
        w.apply_preference_edit(a, &before, &after);
        let periods = |w: &ChartWorkspace| {
            w.charts
                .iter()
                .map(|c| c.indicators.ema_period)
                .collect::<Vec<_>>()
        };
        assert_eq!(periods(&w), [50, 50, 20]);
        w.apply_indicator(b, kind, Some(200)).unwrap();
        assert_eq!(periods(&w), [200, 200, 20]);
        assert_eq!(w.history.steps(), steps + 2);
        w.undo(&ctx);
        assert_eq!(periods(&w), [50, 50, 20]);
        w.undo(&ctx);
        assert_eq!(periods(&w), [20; 3]);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn apply_to_all_restyles_the_other_charts_of_this_workspace_only() {
        use crate::model::chart::canvas::BackgroundMode;
        use crate::model::chart::template::ApplyScope;
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(3);
        let mut control = empty_workspace(4);
        let ids: Vec<u64> = ["BTCUSDT", "ETHUSDT", "SOLUSDT"]
            .iter()
            .map(|symbol| {
                workspace
                    .add_chart_for(&InstrumentId::new(DataSource::Binance, *symbol), &ctx)
                    .chart_id
            })
            .collect();
        let other = control
            .add_chart_for(&InstrumentId::new(DataSource::Binance, "XRPUSDT"), &ctx)
            .chart_id;
        let untouched = control.charts[0].chart.appearance();
        // The second chart carries a script and a Kagi type of its own.
        workspace.charts[1].chart.add_pine_instance(
            None,
            "RSI",
            "//@version=6\nindicator(\"x\")\nplot(close)\n",
        );
        workspace.charts[1]
            .chart
            .set_chart_type(crate::model::ChartType::Kagi);
        workspace.mark_clean();

        let mut look = crate::model::ChartAppearance::default();
        look.bullish = Some([9, 8, 7]);
        look.canvas.background.mode = BackgroundMode::Gradient;
        look.canvas.margins.right = 21;
        look.canvas.bar_countdown = false;
        look.style.chart_type = crate::model::ChartType::Renko;
        let message =
            workspace.apply_appearance_to(ids[0], &look, ApplyScope::ColorsAndCanvas, &ids);
        assert_eq!(message, "Applied the appearance to 2 charts.");
        for chart in &workspace.charts[1..] {
            let appearance = chart.chart.appearance();
            assert_eq!(appearance.bullish, Some([9, 8, 7]));
            assert_eq!(appearance.canvas, look.canvas);
        }
        // Colours and canvas only: each chart keeps the type it had.
        assert_eq!(
            workspace.charts[1].chart.appearance().style.chart_type,
            crate::model::ChartType::Kagi
        );
        assert_eq!(
            workspace.charts[2].chart.appearance().style.chart_type,
            crate::model::ChartType::Candles
        );
        assert_eq!(
            workspace
                .charts
                .iter()
                .map(|c| c.symbol.as_str())
                .collect::<Vec<_>>(),
            ["BTCUSDT", "ETHUSDT", "SOLUSDT"]
        );
        assert_eq!(workspace.charts[1].chart.pine_instances().len(), 1);
        assert!(workspace.is_dirty(), "the layout notices the new look");
        // The source chart and the other workspace are untouched.
        assert_eq!(
            workspace.charts[0].chart.appearance().bullish,
            crate::model::ChartAppearance::default().bullish
        );
        assert_eq!(control.charts[0].chart.appearance(), untouched);
        assert_eq!(control.charts[0].id, other);

        // An explicit whole-look copy can select a single destination.
        workspace.apply_appearance_to(ids[0], &look, ApplyScope::AppearanceAndCanvas, &ids[1..2]);
        assert_eq!(
            workspace.charts[1].chart.appearance().style.chart_type,
            crate::model::ChartType::Renko
        );
        assert_eq!(
            workspace.charts[2].chart.appearance().style.chart_type,
            crate::model::ChartType::Candles
        );

        // With the type too, charts whose market can draw it take it.
        workspace.apply_appearance_to(ids[0], &look, ApplyScope::AppearanceAndCanvas, &ids);
        assert_eq!(
            workspace.charts[2].chart.appearance().style.chart_type,
            crate::model::ChartType::Renko
        );
        let alone =
            control.apply_appearance_to(other, &look, ApplyScope::AppearanceAndCanvas, &[other]);
        assert_eq!(alone, "There are no other charts in this workspace.");
    }
}
