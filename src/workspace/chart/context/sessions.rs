//! Edit trading hours without moving another chart to a different provider.
use crate::i18n::tr;
use crate::model::chart::session_choice::hours;
use crate::model::labels::session_name;
use crate::ui::chart::scope::Selection;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, dialog};
use crate::ui::theme;
use crate::workspace::ChartWorkspace;
use eframe::egui::{Context, Id};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{InstrumentId, Timeframe};

/// A tab link can replace the market or interval while the picker is open.
/// Keep an immutable snapshot and check the identity of each chosen chart at apply.
#[derive(Clone, PartialEq)]
struct Target {
    id: u64,
    market: InstrumentId,
    timeframe: Timeframe,
    /// What was chosen for its intraday candles and for its days.
    hours: (SessionMode, bool),
}

pub(super) struct Pending {
    origin: u64,
    modes: &'static [SessionMode],
    mode: SessionMode,
    targets: Selection,
    original: Vec<Target>,
    selected: Vec<u64>,
}

impl Pending {
    fn start(workspace: &ChartWorkspace, origin: u64) -> Option<Self> {
        let chart = &workspace.charts[workspace.chart_index(origin)?];
        if chart
            .sessions_offered(workspace.shared_timeframe)
            .is_empty()
        {
            return None;
        }
        let shared = workspace.shared_timeframe;
        let modes = chart.own_sessions(shared);
        let intraday = chart.timeframe_in(shared).is_intraday();
        let mode = chart.shown_session;
        if !modes.contains(&mode) {
            return None;
        }
        let original = workspace
            .charts_in_grid()
            .filter(|(_, c)| {
                c.timeframe_in(shared).is_intraday() == intraday
                    && !c.sessions_offered(shared).is_empty()
                    // Adjusted days are regular ones: there is nothing to choose.
                    && (intraday || !c.adjustment.requested)
            })
            .map(|(_, c)| Target {
                id: c.id,
                market: InstrumentId::new(c.source, &c.symbol),
                timeframe: c.timeframe_in(workspace.shared_timeframe),
                hours: (c.session, c.extended_days),
            })
            .collect::<Vec<_>>();
        if original.len() < 2 {
            return None;
        }
        let mut pending = Self {
            selected: original.iter().map(|t| t.id).collect(),
            origin,
            modes,
            mode,
            original,
            targets: Selection::new(Vec::new(), origin),
        };
        pending.change_mode(workspace, mode);
        Some(pending)
    }

    fn change_mode(&mut self, workspace: &ChartWorkspace, mode: SessionMode) {
        let mut choices = Vec::new();
        for (index, chart) in workspace.charts_in_grid() {
            if self.original.iter().any(|t| t.id == chart.id)
                && chart
                    .own_sessions(workspace.shared_timeframe)
                    .contains(&mode)
            {
                let detail = format!(
                    "{} · {}",
                    chart.source.name_beside(&chart.symbol),
                    session_name(chart.shown_session)
                );
                choices.push(workspace.chart_choice(index, chart, chart.id, detail));
            }
        }
        let mut next = Selection::new(choices, self.origin);
        // Preserve explicit deselections if a narrower session temporarily
        // filters out part of the list. Never assume "all" from a smaller set.
        self.selected
            .retain(|id| !self.targets.choices().iter().any(|row| row.id == *id));
        self.selected.extend(self.targets.selected());
        for t in &self.original {
            next.set_selected(t.id, self.selected.contains(&t.id));
        }
        self.mode = mode;
        self.targets = next;
    }

    fn valid(&self, workspace: &ChartWorkspace) -> bool {
        self.original
            .iter()
            .filter(|t| t.id == self.origin || self.targets.contains(t.id))
            .all(|t| {
                workspace.charts.iter().any(|c| {
                    c.id == t.id
                        && c.is_market()
                        && c.source == t.market.source
                        && c.symbol == t.market.symbol
                        && c.timeframe_in(workspace.shared_timeframe) == t.timeframe
                        && (c.session, c.extended_days) == t.hours
                        && c.own_sessions(workspace.shared_timeframe)
                            .contains(&self.mode)
                })
            })
    }

    fn show(&mut self, workspace: &ChartWorkspace, ctx: &Context) -> Option<bool> {
        let id = Id::unique(("session-targets", workspace.id));
        let mut spec = dialog::Dialog::new(
            Icon::Layers,
            theme::text_secondary(),
            tr!("Trading session"),
            if self.modes.contains(&SessionMode::ExtendedDays) {
                tr!("Only daily and longer charts whose feed has these hours are listed.")
            } else {
                tr!(
                    "Only intraday charts that support these hours on their current feed are listed."
                )
            },
            tr!("Apply"),
        );
        spec.accept_enabled = !self.targets.is_empty();
        let result = dialog::show(ctx, id, &spec, |ui| {
            ui.add_space(12.);
            let mut mode = self.mode;
            let width = ui.available_width();
            let tips: Vec<_> = self
                .modes
                .iter()
                .map(|&m| tr!("{hours} New York time", hours = hours(m)))
                .collect();
            let options: Vec<_> = self
                .modes
                .iter()
                .zip(&tips)
                .map(|(&m, tip)| kit::Segment::new(m, session_name(m)).tooltip(tip))
                .collect();
            let columns = if kit::segments_width(ui, &options) > width {
                2
            } else {
                options.len()
            };
            for (row, chunk) in options.chunks(columns).enumerate() {
                if row > 0 {
                    ui.add_space(4.);
                }
                if let Some(pick) =
                    kit::segments_filling(ui, id.with(("mode", row)), chunk, self.mode, width)
                {
                    mode = pick;
                }
            }
            if mode != self.mode {
                self.change_mode(workspace, mode);
            }
            ui.add_space(14.);
            self.targets.show(ui);
        });
        result.map(|answer| answer == dialog::Outcome::Accepted && !self.targets.is_empty())
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn open_session_targets(&mut self, origin: u64) {
        self.context.apply_sessions = Pending::start(self, origin);
    }

    pub(super) fn confirm_session_targets(&mut self, ctx: &Context) {
        let Some(mut pending) = self.context.apply_sessions.take() else {
            return;
        };
        match pending.show(self, ctx) {
            None => self.context.apply_sessions = Some(pending),
            Some(false) => {}
            Some(true) if pending.valid(self) => {
                self.apply_session_to(
                    pending.origin,
                    &pending.targets.selected(),
                    pending.mode,
                    ctx,
                );
                ctx.request_repaint();
            }
            Some(true) => self.say(
                tr!("The charts changed. Reopen Trading session to choose them again."),
                true,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::chart::Chart;
    use crate::workspace::test_support::empty_workspace;
    use SessionMode::{Extended, Hours24, Regular};
    use local_charts_market_core::DataSource::{Binance, Ibkr, Yahoo};

    fn layout() -> ChartWorkspace {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::MINUTE_5;
        for (source, symbol) in [
            (Ibkr, "AAPL"),
            (Ibkr, "MSFT"),
            (Yahoo, "NVDA"),
            (Ibkr, "SPY"),
            (Binance, "ETHUSDT"),
        ] {
            let id = workspace.fresh_id();
            let mut chart = Chart::blank(id, symbol, source);
            if symbol == "SPY" {
                chart.own_timeframe = Some(Timeframe::DAY_1);
            }
            workspace.charts.push(chart);
            workspace.place_in_grid(id);
        }
        workspace
    }

    #[test]
    fn session_picker_respects_eligibility_and_rechecks_the_selection() {
        let mut workspace = layout();
        let current = workspace.charts[0].id;
        let mut edit = Pending::start(&workspace, current).unwrap();
        assert_eq!(edit.targets.len(), 3);
        edit.targets.set_selected(workspace.charts[2].id, false);
        edit.change_mode(&workspace, Hours24);
        edit.change_mode(&workspace, Extended);
        assert!(
            !edit.targets.contains(workspace.charts[2].id),
            "a hidden deselection must survive"
        );
        edit.change_mode(&workspace, Hours24);
        assert_eq!(edit.targets.len(), 2);
        assert!(!edit.targets.contains(workspace.charts[2].id));
        edit.targets.set_selected(current, false);
        edit.change_mode(&workspace, Extended);
        assert_eq!(edit.targets.selected(), [workspace.charts[1].id]);
        assert!(edit.valid(&workspace));
        workspace.charts[1].symbol = "TSLA".into();
        assert!(!edit.valid(&workspace));
    }

    #[test]
    fn days_are_picked_among_charts_of_days() {
        let mut workspace = layout();
        let daily = workspace.charts[3].id;
        assert!(Pending::start(&workspace, daily).is_none(), "the only one");
        workspace.charts[1].own_timeframe = Some(Timeframe::WEEK_1);
        let edit = Pending::start(&workspace, daily).unwrap();
        assert_eq!(edit.modes, [Regular, SessionMode::ExtendedDays]);
        assert_eq!(edit.targets.selected(), [workspace.charts[1].id, daily]);
        // Prices adjusted for dividends are regular ones, so that chart has no choice to make.
        workspace.charts[1].adjustment.requested = true;
        assert!(Pending::start(&workspace, daily).is_none());
    }

    #[test]
    fn session_changes_reload_only_the_chosen_charts_and_undo_in_one_step() {
        let ctx = Context::default();
        let mut workspace = layout();
        let ids: Vec<_> = workspace.charts.iter().map(|c| c.id).collect();
        workspace.apply_session_to(ids[1], &[ids[0], ids[2], ids[3], ids[4]], Extended, &ctx);
        let modes = |w: &ChartWorkspace| {
            w.charts
                .iter()
                .map(|c| c.chart.session())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            modes(&workspace),
            [Extended, Regular, Extended, Regular, Regular]
        );
        workspace.undo(&ctx);
        assert_eq!(modes(&workspace), [Regular; 5]);
        workspace.redo(&ctx);
        assert_eq!(
            modes(&workspace),
            [Extended, Regular, Extended, Regular, Regular]
        );
        workspace.set_session(ids[1], Extended, &ctx);
        assert_eq!(
            modes(&workspace),
            [Extended, Extended, Extended, Regular, Regular]
        );
        workspace.undo(&ctx);
        assert_eq!(
            modes(&workspace),
            [Extended, Regular, Extended, Regular, Regular]
        );
    }

    fn try_dialog(save: bool) {
        use crate::ui::render_tests::Clicker;
        let mut workspace = layout();
        workspace.open_session_targets(workspace.charts[0].id);
        let mut screen = Clicker::new(eframe::egui::vec2(660., 540.));
        let mut show = |ui: &mut eframe::egui::Ui| workspace.confirm_session_targets(ui.ctx());
        for _ in 0..4 {
            screen.frame(vec![], &mut show);
        }
        if save {
            screen.save("chart-session-open", &mut show);
        }
        screen.click_text("Extended", &mut show);
        screen.click_text("MSFT", &mut show);
        if save {
            screen.save("chart-session-targets", &mut show);
        }
        screen.click_text("Cancel", &mut show);
        assert!(workspace.context.apply_sessions.is_none());
        assert!(workspace.charts.iter().all(|c| c.session == Regular));
    }

    #[test]
    fn cancel_leaves_all_sessions_intact() {
        try_dialog(false);
    }

    #[test]
    #[ignore = "writes an off-screen image with synthetic charts"]
    fn gallery_of_session_targets() {
        if crate::ui::render_tests::gallery_dir().is_some() {
            try_dialog(true);
        }
    }
}
