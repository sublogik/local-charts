//! The hours of its day a stock chart shows: TradingView's Regular, Extended, 24 hours and
//! 23 hours. The choice is the chart's; a market or timeframe that cannot show it shows the most
//! of it that it can, and the choice waits for one that has all of it.
//!
//! Candles of a day and longer have a choice of their own, off unless asked for: whether they hold
//! the extended hours too ([`SessionMode::ExtendedDays`]). Whatever is not this chart and its scripts
//! goes on reading regular days.

use super::super::*;
use crate::service::keychain::api_keys::alpaca_credentials;
use crate::ui::chart::session_menu::Pick;
use crate::workspace::undo::Snapshot;
use local_charts_market_core::VenueSymbol;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::futures::{CloseBasis, ContinuousAdjustment};
use local_charts_market_core::market::session::SessionMode;

impl Chart {
    /// Takes up the hours, continuous adjustment, and daily close basis the chart shows at
    /// `timeframe`, which a fetch for it asks for.
    pub(in crate::workspace) fn show_session_of(&mut self, timeframe: Timeframe) {
        self.shown_session = self.session_at(timeframe);
        self.shown_continuous_adjustment = self.continuous_adjustment_at();
        self.shown_close_basis = self.close_basis_at(timeframe);
        self.chart.set_session(self.shown_session);
        self.chart
            .set_futures_view(self.shown_continuous_adjustment, self.shown_close_basis);
    }

    pub(in crate::workspace) fn continuous_adjustment_at(&self) -> ContinuousAdjustment {
        self.source
            .continuous_adjustment_shown(&self.symbol, self.continuous_adjustment)
    }

    pub(in crate::workspace) fn close_basis_at(&self, timeframe: Timeframe) -> CloseBasis {
        self.source
            .close_basis_shown(&self.symbol, timeframe, self.close_basis)
    }

    /// Whether continuous futures as-traded / back-adjusted switching is offered on this chart.
    pub(in crate::workspace) fn continuous_adjustment_offered(&self) -> Option<ContinuousAdjustment> {
        (self.is_market()
            && self.pm_series.is_empty()
            && self.source.supports_continuous_adjustment(&self.symbol))
        .then_some(self.continuous_adjustment)
    }

    /// Whether daily settlement vs. last-trade close switching is offered at `timeframe`.
    pub(in crate::workspace) fn close_basis_offered(
        &self,
        timeframe: Timeframe,
    ) -> Option<CloseBasis> {
        (self.is_market()
            && self.pm_series.is_empty()
            && !timeframe.is_intraday()
            && self.source.supports_settlement_close(&self.symbol))
        .then_some(self.close_basis)
    }

    /// The hours the chart is to show at `timeframe`. Dividend-adjusted prices exist for the regular
    /// session alone, so days asked for adjusted are regular ones and the choice waits.
    fn session_at(&self, timeframe: Timeframe) -> SessionMode {
        let wanted = if timeframe.is_intraday() {
            self.session
        } else if self.extended_days && !self.adjustment.requested {
            SessionMode::ExtendedDays
        } else {
            SessionMode::Regular
        };
        self.source.session_shown(&self.symbol, timeframe, wanted)
    }

    /// The hours the chart can be switched between at its timeframe.
    pub(in crate::workspace) fn sessions_offered(
        &self,
        shared: Timeframe,
    ) -> &'static [SessionMode] {
        if !self.is_market() {
            &[]
        } else if self.timeframe_in(shared).is_intraday() {
            self.source.session_choices(&self.symbol)
        } else {
            self.source.day_sessions(&self.symbol)
        }
    }

    /// Of [`Self::sessions_offered`], the ones the chart's own provider has.
    pub(in crate::workspace) fn own_sessions(&self, shared: Timeframe) -> &'static [SessionMode] {
        if self.timeframe_in(shared).is_intraday() {
            self.source.sessions(&self.symbol)
        } else {
            self.source.day_sessions(&self.symbol)
        }
    }

    /// Takes `session` as the choice for charts of the length of `timeframe`. Returns what undoes
    /// it, `None` when it was the choice already.
    fn choose_session(&mut self, timeframe: Timeframe, session: SessionMode) -> Option<Snapshot> {
        if timeframe.is_intraday() {
            (self.session != session)
                .then(|| Snapshot::Session(std::mem::replace(&mut self.session, session)))
        } else {
            let extended = session == SessionMode::ExtendedDays;
            (self.extended_days != extended).then(|| {
                Snapshot::ExtendedDays(std::mem::replace(&mut self.extended_days, extended))
            })
        }
    }

    /// Where the candles held are cut.
    pub(in crate::workspace) fn grid(&self) -> Grid {
        self.source.session_grid(&self.symbol, self.shown_session)
    }

    /// What a request for this chart's candles names.
    pub(in crate::workspace) fn venue_symbol(&self) -> VenueSymbol {
        VenueSymbol::new(self.source, &self.symbol)
            .in_session(self.shown_session)
            .with_continuous_adjustment(self.shown_continuous_adjustment)
            .with_close_basis(self.shown_close_basis)
    }
}

impl ChartWorkspace {
    /// Whether several charts have a choice of hours of the kind one at `timeframe` has.
    pub(in crate::workspace) fn has_multiple_session_charts(&self, timeframe: Timeframe) -> bool {
        self.charts
            .iter()
            .filter(|chart| {
                chart.timeframe_in(self.shared_timeframe).is_intraday() == timeframe.is_intraday()
                    && !chart.sessions_offered(self.shared_timeframe).is_empty()
            })
            .nth(1)
            .is_some()
    }

    pub(in crate::workspace) fn pick_session(
        &mut self,
        chart_id: u64,
        pick: Pick,
        ctx: &egui::Context,
    ) -> Option<WorkspaceAction> {
        match pick {
            Pick::This(mode) => self.set_session(chart_id, mode, ctx),
            Pick::ChooseCharts => {
                self.open_session_targets(chart_id);
                None
            }
        }
    }

    /// Switches the hours a chart shows and loads their candles: the one place the chart's session
    /// button and its menu end up. Hours the chart's provider lacks move it to Alpaca, or ask for
    /// Alpaca's key, which is what the returned action opens.
    pub(crate) fn set_session(
        &mut self,
        chart_id: u64,
        session: SessionMode,
        ctx: &egui::Context,
    ) -> Option<WorkspaceAction> {
        self.set_session_with(chart_id, session, ctx, || alpaca_credentials().is_some())
    }

    /// [`Self::set_session`], with whether Alpaca can be asked given by the caller: reading it
    /// goes to the Keychain.
    fn set_session_with(
        &mut self,
        chart_id: u64,
        session: SessionMode,
        ctx: &egui::Context,
        alpaca_ready: impl FnOnce() -> bool,
    ) -> Option<WorkspaceAction> {
        let chart = self
            .charts
            .iter()
            .find(|chart| chart.id == chart_id && chart.is_market())?;
        let (source, symbol) = chart.source.session_market(&chart.symbol, session)?;
        if source != chart.source {
            if !alpaca_ready() {
                return Some(WorkspaceAction::OpenAlpacaSettings);
            }
            let mut item = self.favorite_item(chart);
            item.instrument = InstrumentId::new(source, &symbol);
            self.replace_market_showing(chart_id, &item, session, ctx);
            return None;
        }
        self.apply_session_to(chart_id, &[chart_id], session, ctx);
        None
    }

    /// Keep the feed and market fixed. One undo entry contains only changed charts.
    pub(in crate::workspace) fn apply_session_to(
        &mut self,
        origin: u64,
        ids: &[u64],
        session: SessionMode,
        ctx: &egui::Context,
    ) {
        self.settle_live_settings();
        let mut changes = Vec::new();
        let shared = self.shared_timeframe;
        for chart in &mut self.charts {
            let timeframe = chart.timeframe_in(shared);
            // Days adjusted for dividends are regular ones: the choice kept for them waits.
            let waits = chart.adjustment.requested && !timeframe.is_intraday();
            if ids.contains(&chart.id)
                && !waits
                && !chart.sessions_offered(shared).is_empty()
                && chart.own_sessions(shared).contains(&session)
                && let Some(before) = chart.choose_session(timeframe, session)
            {
                changes.push((chart.id, before));
            }
        }
        if changes.is_empty() {
            return;
        }
        for &(id, _) in &changes {
            self.reload_session(id, ctx);
        }
        self.history.record_change(origin, changes);
    }

    pub(crate) fn set_continuous_adjustment(
        &mut self,
        chart_id: u64,
        adjustment: ContinuousAdjustment,
        ctx: &egui::Context,
    ) -> bool {
        let Some(chart) = self
            .charts
            .iter_mut()
            .find(|chart| chart.id == chart_id && chart.continuous_adjustment_offered().is_some())
        else {
            return false;
        };
        if chart.continuous_adjustment == adjustment {
            return false;
        }
        let before = Snapshot::ContinuousAdjustment(std::mem::replace(
            &mut chart.continuous_adjustment,
            adjustment,
        ));
        self.history.record_change(chart_id, vec![(chart_id, before)]);
        self.reload_session(chart_id, ctx);
        ctx.request_repaint();
        true
    }

    pub(crate) fn set_close_basis(
        &mut self,
        chart_id: u64,
        basis: CloseBasis,
        ctx: &egui::Context,
    ) -> bool {
        let shared = self.shared_timeframe;
        let Some(chart) = self.charts.iter_mut().find(|chart| {
            chart.id == chart_id
                && chart
                    .close_basis_offered(chart.timeframe_in(shared))
                    .is_some()
        }) else {
            return false;
        };
        if chart.close_basis == basis {
            return false;
        }
        let before = Snapshot::CloseBasis(std::mem::replace(&mut chart.close_basis, basis));
        self.history.record_change(chart_id, vec![(chart_id, before)]);
        self.reload_session(chart_id, ctx);
        ctx.request_repaint();
        true
    }

    pub(in crate::workspace) fn reload_session(&mut self, chart_id: u64, ctx: &egui::Context) {
        let shared = self.shared_timeframe;
        let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id) else {
            return;
        };
        let timeframe = chart.timeframe_in(shared);
        if chart.session_at(timeframe) == chart.shown_session
            && chart.continuous_adjustment_at() == chart.shown_continuous_adjustment
            && chart.close_basis_at(timeframe) == chart.shown_close_basis
        {
            return;
        }
        chart.last_paper_quote = None;
        chart.drop_rulers();
        chart.chart.refresh_indicators();
        chart.reload(timeframe, ctx);
        self.replay.rebase_on_new_bars(Some(chart_id));
        self.forget_views(Some(chart_id));
        self.link_state.series_changed();
    }

    /// Applies the sessions picked on the charts since the last frame. The chart picked on is the
    /// focused one from then on, as after any click on it.
    pub(in crate::workspace) fn apply_session_requests(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<WorkspaceAction> {
        let picks: Vec<(u64, Pick)> = self
            .charts
            .iter_mut()
            .filter_map(|chart| Some((chart.id, chart.chart.take_session_request()?)))
            .collect();
        let mut actions = Vec::new();
        for (chart_id, session) in picks {
            actions.extend(self.pick_session(chart_id, session, ctx));
            self.focused = Some(chart_id);
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::test_support::{candle, empty_workspace};
    use local_charts_market_core::{DataSource, InstrumentId};

    fn rig(ctx: &egui::Context, source: DataSource, symbol: &str) -> (ChartWorkspace, u64) {
        let mut workspace = empty_workspace(1);
        let id = workspace
            .add_chart_for(&InstrumentId::new(source, symbol), ctx)
            .chart_id;
        workspace.reload_for_timeframe(Timeframe::HOUR_1, ctx);
        (workspace, id)
    }

    #[test]
    fn a_chosen_session_loads_its_own_bars_and_is_saved_with_the_chart() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Yahoo, "AAPL");
        workspace.charts[0].candles = vec![candle(0, 1.0)].into();
        assert_eq!(workspace.charts[0].grid(), Grid::UsEquities);

        workspace.set_session(id, SessionMode::Extended, &ctx);

        let chart = &workspace.charts[0];
        assert!(chart.candles.is_empty(), "the regular bars are not these");
        assert_eq!(chart.grid(), Grid::UsExtended);
        assert_eq!(chart.chart.session(), SessionMode::Extended);
        assert_eq!(chart.persisted().session, SessionMode::Extended);
        let restored = Chart::restored(chart.persisted(), Timeframe::HOUR_1, &ctx);
        assert_eq!(restored.grid(), Grid::UsExtended);
    }

    #[test]
    fn a_daily_chart_shows_the_regular_session_and_keeps_the_choice() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Yahoo, "AAPL");
        workspace.set_session(id, SessionMode::Extended, &ctx);

        workspace.pick_timeframe(Timeframe::DAY_1, &ctx);
        let shared = workspace.shared_timeframe;
        assert_eq!(workspace.charts[0].chart.session(), SessionMode::Regular);
        assert!(workspace.charts[0].sessions_offered(shared).is_empty());

        workspace.pick_timeframe(Timeframe::HOUR_1, &ctx);
        assert_eq!(workspace.charts[0].chart.session(), SessionMode::Extended);
    }

    #[test]
    fn extended_days_are_a_choice_of_their_own_saved_with_the_chart_and_undone() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Ibkr, "AAPL");
        workspace.set_session(id, SessionMode::Hours24, &ctx);
        workspace.pick_timeframe(Timeframe::DAY_1, &ctx);
        let shared = workspace.shared_timeframe;
        let chart = &workspace.charts[0];
        assert_eq!(chart.shown_session, SessionMode::Regular, "off by default");
        assert_eq!(
            chart.sessions_offered(shared),
            [SessionMode::Regular, SessionMode::ExtendedDays]
        );
        let row = serde_json::to_value(chart.persisted()).unwrap();
        assert!(
            row.get("extended_days").is_none(),
            "an old layout has no such field and opens with it off"
        );
        let regular = chart.venue_symbol();
        let before = workspace.layout_snapshot();

        workspace.charts[0].candles = vec![candle(0, 1.0)].into();
        workspace.set_session(id, SessionMode::ExtendedDays, &ctx);

        let chart = &workspace.charts[0];
        assert!(chart.candles.is_empty(), "the regular days are not these");
        assert_eq!(chart.grid(), Grid::UsExtendedDays);
        assert_ne!(chart.venue_symbol(), regular);
        assert_ne!(workspace.layout_snapshot(), before);
        // An alert made here names the market, whose days are regular.
        assert_eq!(crate::workspace::pine::alert_key(chart), "IBKR:AAPL");
        let row = serde_json::to_value(chart.persisted()).unwrap();
        let restored = Chart::from_session(serde_json::from_value(row).unwrap(), shared);
        assert_eq!(restored.shown_session, SessionMode::ExtendedDays);
        assert_eq!(restored.session, SessionMode::Hours24);

        // The hours of shorter candles are as they were, and both come back.
        workspace.pick_timeframe(Timeframe::HOUR_1, &ctx);
        assert_eq!(workspace.charts[0].shown_session, SessionMode::Hours24);
        workspace.pick_timeframe(Timeframe::WEEK_1, &ctx);
        assert_eq!(workspace.charts[0].shown_session, SessionMode::ExtendedDays);
        workspace.set_session(id, SessionMode::Regular, &ctx);
        assert_eq!(workspace.charts[0].shown_session, SessionMode::Regular);
        assert_eq!(workspace.charts[0].session, SessionMode::Hours24);
        workspace.undo(&ctx);
        assert_eq!(workspace.charts[0].shown_session, SessionMode::ExtendedDays);
    }

    #[test]
    fn dividend_adjustment_keeps_days_regular_until_it_is_off() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Ibkr, "AAPL");
        workspace.pick_timeframe(Timeframe::DAY_1, &ctx);
        workspace.set_session(id, SessionMode::ExtendedDays, &ctx);
        workspace.charts[0].candles = vec![candle(0, 1.0)].into();

        assert!(workspace.set_dividend_adjustment(id, true, &ctx));
        let chart = &workspace.charts[0];
        assert_eq!(chart.shown_session, SessionMode::Regular);
        assert!(
            chart.candles.is_empty(),
            "no extended day under regular adjusted ones"
        );
        assert!(chart.extended_days, "the choice waits");

        assert!(workspace.set_dividend_adjustment(id, false, &ctx));
        assert_eq!(workspace.charts[0].shown_session, SessionMode::ExtendedDays);
    }

    #[test]
    fn a_market_without_other_hours_offers_none() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Binance, "BTCUSDT");
        workspace.set_session(id, SessionMode::Extended, &ctx);
        let shared = workspace.shared_timeframe;
        assert!(workspace.charts[0].sessions_offered(shared).is_empty());
        assert_eq!(workspace.charts[0].grid(), Grid::Utc);
    }

    #[test]
    fn hours_the_provider_lacks_move_the_chart_to_alpaca_and_undo_puts_both_back() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Yahoo, "BRK-B");
        workspace.set_session(id, SessionMode::Extended, &ctx);
        let shared = workspace.shared_timeframe;
        assert_eq!(workspace.charts[0].sessions_offered(shared).len(), 4);

        let action = workspace.set_session_with(id, SessionMode::Hours24, &ctx, || true);

        assert!(action.is_none());
        let chart = &workspace.charts[0];
        assert_eq!(
            (chart.source, chart.symbol.as_str()),
            (DataSource::Alpaca, "BRK.B")
        );
        assert_eq!(chart.chart.session(), SessionMode::Hours24);

        workspace.undo(&ctx);
        let chart = &workspace.charts[0];
        assert_eq!(
            (chart.source, chart.symbol.as_str()),
            (DataSource::Yahoo, "BRK-B")
        );
        assert_eq!(chart.chart.session(), SessionMode::Extended);
    }

    #[test]
    fn without_an_alpaca_key_the_night_asks_for_one_and_leaves_the_chart() {
        let ctx = egui::Context::default();
        let (mut workspace, id) = rig(&ctx, DataSource::Yahoo, "AAPL");

        let action = workspace.set_session_with(id, SessionMode::Hours23, &ctx, || false);

        assert!(matches!(action, Some(WorkspaceAction::OpenAlpacaSettings)));
        let chart = &workspace.charts[0];
        assert_eq!(chart.source, DataSource::Yahoo);
        assert_eq!(chart.session, SessionMode::Regular);
    }
}
