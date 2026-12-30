//! The alert editor sheets opened from a chart or watchlist, and their workspace actions.

use super::chart::Chart;
use super::{ChartWorkspace, WorkspaceAction};
use crate::clock::now_ms;
use crate::model::alert::draft::Direction;
use crate::model::alert::{AlertAsset, AlertCurrency, PriceAlert, PriceUnit};
use crate::model::chart::currency::DisplayRates;
use crate::ui::alert::editor::{self, PriceAlertEditorOutcome, PriceAlertEditorState};
use crate::ui::alert::pine_editor::{
    self, PineAlertEditorOutcome, PineAlertEditorState, PineAlertMarket,
};
use eframe::egui;
use local_charts_market_core::DataSource;
use std::collections::HashMap;

/// A new price alert to start: the market, and the price a chart click suggests for it.
pub(super) struct AlertRequest {
    pub(super) asset: AlertAsset,
    /// The clicked price to prefill, when the request came from a chart point.
    pub(super) price: Option<f64>,
    /// The chart's last price, to choose the way the alert crosses.
    pub(super) last: Option<f64>,
}

impl AlertRequest {
    pub(super) fn market(asset: AlertAsset) -> Self {
        Self {
            asset,
            price: None,
            last: None,
        }
    }
}

/// The tab's side of price alerts: the bell's count, the sheet a bell or menu asked for, the sheet
/// that is open, and the FX rates it prices other currencies with.
#[derive(Default)]
pub(super) struct AlertUi {
    /// Alerts fired since the Alerts window was last looked at.
    unseen: usize,
    /// A chart's bell (or a watchlist row's menu) asked for a price alert this frame; the next
    /// `show_alert_editor` opens the sheet on it.
    request: Option<AlertRequest>,
    /// The "Create Price Alert" sheet, over this tab's window.
    editor: Option<PriceAlertEditorState>,
    editor_drawn: Option<std::time::Instant>,
    pine_editor: Option<PineAlertEditorState>,
    /// USD → currency rates for the sheet's currency menu, pushed in by the app.
    fx_rates: HashMap<AlertCurrency, f64>,
}

impl AlertUi {
    /// Asks for the sheet on a new alert; it opens with the next frame.
    pub(super) fn request(&mut self, request: AlertRequest) {
        self.request = Some(request);
    }

    /// Opens the sheet on an existing alert, to edit it.
    pub(super) fn edit(&mut self, alert: &PriceAlert) {
        self.editor = Some(PriceAlertEditorState::new(
            alert.asset.clone(),
            Some(alert.clone()),
        ));
    }

    /// One of the two alert sheets is up.
    pub(super) fn is_editing(&self) -> bool {
        self.editor.is_some() || self.pine_editor.is_some()
    }

    /// A detached panel can receive clicks before the chart draws its requested sheet.
    pub(super) fn has_draft(&self) -> bool {
        self.request.is_some() || self.is_editing()
    }

    /// How many alerts fired unseen, for the bell's badge.
    pub(super) fn unseen(&self) -> usize {
        self.unseen
    }

    /// USD → currency rates, to draw alert levels converted from their own unit.
    pub(super) fn fx_rates(&self) -> &HashMap<AlertCurrency, f64> {
        &self.fx_rates
    }

    #[cfg(test)]
    pub(super) fn take_request(&mut self) -> Option<AlertRequest> {
        self.request.take()
    }

    #[cfg(test)]
    pub(super) fn editor(&self) -> Option<&PriceAlertEditorState> {
        self.editor.as_ref()
    }
}

impl ChartWorkspace {
    /// How many alerts have fired since the Alerts window was last looked at, for the bell.
    pub fn set_unseen_alerts(&mut self, count: usize) {
        self.alerts.unseen = count;
    }

    /// The app's latest USD → currency rates, for the price-alert sheet.
    pub fn set_alert_fx_rates(&mut self, rates: &HashMap<AlertCurrency, f64>) {
        if self.alerts.fx_rates != *rates {
            self.alerts.fx_rates.clone_from(rates);
        }
    }

    /// Only a displayed, absolute price scale can request fiat rates. Resolve from the
    /// current market on every change so a prior symbol's rate cannot follow a switch.
    pub fn update_chart_currencies(&mut self, fetch: impl FnOnce() -> DisplayRates) {
        let rates = std::cell::LazyCell::new(fetch);
        let focused = self
            .solo_chart
            .then(|| self.resolved_focused_id())
            .flatten();
        for chart in &mut self.charts {
            let requested = chart.chart.display_currency();
            if !requested.is_native()
                && chart.is_market()
                && focused.is_none_or(|id| chart.id == id)
                && !chart.scale_mode.is_relative()
                && requested.request(chart.source, &chart.symbol).is_some()
            {
                chart.chart.set_display_rates(*rates);
            } else {
                chart.chart.set_display_rates(DisplayRates::Loading);
            }
        }
    }

    pub(super) fn start_drawing_alert(
        &mut self,
        chart_id: u64,
        mut levels: Vec<crate::ui::alert::drawing::Level>,
    ) {
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let chart = &self.charts[index];
        let asset = Self::alert_asset(chart);
        levels.retain_mut(|row| {
            if let Some(axis) = &mut row.axis {
                axis.session = chart.shown_session;
            }
            asset.accepts_level(row.reference)
        });
        let Some(first) = levels.first() else {
            self.say(crate::i18n::tr!("There is no price at that point."), true);
            return;
        };
        if let Some(request) = self.chart_alert_request(chart_id, Some(first.reference)) {
            let mut editor = PriceAlertEditorState::new(request.asset, None);
            editor.select_drawing(levels);
            self.alerts.editor = Some(editor);
        }
    }

    /// The open price-alert sheet is in a currency that needs FX rates.
    pub fn alert_editor_needs_fx_rates(&self) -> bool {
        self.alerts
            .editor
            .as_ref()
            .is_some_and(|editor| editor.draft.needs_fx_rates())
            && self.alerts.editor_drawn.is_some_and(|at| {
                at.elapsed().as_millis()
                    <= crate::service::watchlist_quotes::SIDEBAR_LEASE_MS as u128
            })
    }

    /// Keeps the open sheet's market priced: it asks for the quote for as long as it is open.
    pub(super) fn show_alert_editor(&mut self, ctx: &egui::Context) -> Vec<WorkspaceAction> {
        let owner = editor::quote_owner(self.id);
        if let Some(request) = self.alerts.request.take() {
            let mut editor = PriceAlertEditorState::new(request.asset, None);
            // A chart point prefills the level and the way to cross it; the user still reviews
            // and saves, so nothing is created here.
            if let Some(price) = request.price {
                let target = PriceUnit::Quote.plain_price_text(editor.draft.asset(), price);
                editor.draft.target = target;
                editor.draft.direction =
                    match crate::model::chart::context::alert_side(price, request.last) {
                        Some(crate::model::chart::context::AlertSide::Below) => Direction::Below,
                        _ => Direction::Above,
                    };
            }
            self.alerts.editor = Some(editor);
        }
        let Some(state) = self.alerts.editor.as_mut() else {
            return Vec::new();
        };
        self.alerts.editor_drawn = Some(std::time::Instant::now());
        self.quote_coordinator.set_sidebar_demand(
            owner,
            vec![state.draft.asset().instrument.clone()],
            true,
        );
        state.feed_from_book(&self.quote_book, &self.alerts.fx_rates);
        let endpoints = self
            .store
            .lock()
            .map(|store| store.webhook_endpoints_cached())
            .unwrap_or_default();
        let mut actions = Vec::new();
        let mut finished = false;
        match editor::show(ctx, state, &endpoints, &self.store, now_ms()) {
            Some(PriceAlertEditorOutcome::Save(alert)) => {
                actions.push(WorkspaceAction::SavePriceAlert {
                    alert,
                    baseline: state.draft.current_price(),
                });
                finished = true;
            }
            Some(PriceAlertEditorOutcome::Delete(original)) => {
                actions.push(WorkspaceAction::DeleteAlert(original));
                finished = true;
            }
            Some(PriceAlertEditorOutcome::OpenMarketSettings(source)) => {
                actions.extend(Self::alert_market_settings(source));
            }
            Some(PriceAlertEditorOutcome::Cancel) => finished = true,
            Some(PriceAlertEditorOutcome::OpenWebhookSettings) => {
                actions.push(WorkspaceAction::OpenWebhookSettings);
            }
            None => {}
        }
        if finished {
            self.alerts.editor = None;
            self.alerts.editor_drawn = None;
            self.quote_coordinator.release(owner);
        }
        actions
    }

    /// Prefill the independent script alert with this applied instance's configuration.
    pub(super) fn open_pine_alert(&mut self, chart_id: u64, instance_id: u64) {
        let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id) else {
            return;
        };
        let Some(instance) = chart
            .chart
            .pine_instances()
            .iter()
            .find(|instance| instance.id == instance_id)
        else {
            return;
        };
        let origin = crate::model::alert::pine::ChartKey {
            workspace_id: self.id(),
            chart_id,
        };
        let market = PineAlertMarket {
            symbol_key: super::pine::alert_key(chart),
            timeframe: chart
                .timeframe_in(self.shared_timeframe)
                .interval()
                .to_owned(),
            construction: chart.chart.construction(chart.source),
        };
        self.alerts.pine_editor = Some(PineAlertEditorState::from_chart(
            self.store.clone(),
            origin,
            instance,
            market,
        ));
    }

    pub(super) fn show_pine_alert_editor(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<WorkspaceAction> {
        let state = self.alerts.pine_editor.as_mut()?;
        let endpoints =
            local_charts_market_core::lock::lock(&self.store).webhook_endpoints_cached();
        match pine_editor::show_sheet(ctx, state, &endpoints)? {
            PineAlertEditorOutcome::Save(alert) => {
                self.alerts.pine_editor = None;
                Some(WorkspaceAction::SavePineAlert(alert))
            }
            PineAlertEditorOutcome::Cancel => {
                self.alerts.pine_editor = None;
                None
            }
            PineAlertEditorOutcome::OpenWebhookSettings => {
                Some(WorkspaceAction::OpenWebhookSettings)
            }
            PineAlertEditorOutcome::OpenMarketSettings(source) => {
                Self::alert_market_settings(source)
            }
        }
    }

    fn alert_market_settings(source: DataSource) -> Option<WorkspaceAction> {
        match source {
            DataSource::Alpaca => Some(WorkspaceAction::OpenAlpacaSettings),
            DataSource::Schwab | DataSource::Massive | DataSource::Ibkr => {
                Some(WorkspaceAction::OpenStockSettings(source))
            }
            DataSource::Oanda => Some(WorkspaceAction::OpenOandaSettings),
            DataSource::Tiingo => Some(WorkspaceAction::OpenTiingoSettings),
            DataSource::Bitpanda => Some(WorkspaceAction::OpenBitpandaSettings),
            DataSource::TwelveData => Some(WorkspaceAction::OpenTwelveDataSettings),
            _ => None,
        }
    }

    /// The market a chart's bell starts an alert on: its identity, the ticker and a name.
    pub(super) fn alert_asset(chart: &Chart) -> AlertAsset {
        Self::alert_asset_for(&chart.symbol, chart.source)
    }

    pub fn alert_asset_for(symbol: &str, source: DataSource) -> AlertAsset {
        AlertAsset::from_instrument(local_charts_market_core::InstrumentId::new(source, symbol))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui;

    #[test]
    fn a_hidden_chart_editor_stops_quotes_until_it_is_drawn_again() {
        let mut w = crate::workspace::test_support::empty_workspace(1);
        w.quote_coordinator = crate::service::watchlist_quotes::WatchlistQuoteCoordinator::offline(
            w.quote_book.clone(),
        );
        let asset = ChartWorkspace::alert_asset_for("BTCUSDT", DataSource::Binance);
        w.alerts.request(AlertRequest::market(asset));
        let mut screen = crate::ui::render_tests::Screen::new(egui::vec2(960., 720.));
        let mut draw = |w: &mut ChartWorkspace| {
            screen.run(Vec::new(), |ui| {
                w.show_alert_editor(ui.ctx());
            });
        };
        draw(&mut w);
        assert!(w.quote_coordinator.has_subscriptions());
        assert!(!w.alert_editor_needs_fx_rates());
        w.alerts
            .editor
            .as_mut()
            .unwrap()
            .draft
            .set_unit(PriceUnit::Converted(AlertCurrency::Eur));
        assert!(w.alert_editor_needs_fx_rates());

        // Advance both consumers past the same sidebar lease without sleeping.
        let elapsed = std::time::Duration::from_millis(
            crate::service::watchlist_quotes::SIDEBAR_LEASE_MS as u64 + 1,
        );
        w.alerts.editor_drawn = Some(std::time::Instant::now() - elapsed);
        w.quote_coordinator.expire_hidden_views();
        assert!(!w.quote_coordinator.has_subscriptions());
        assert!(!w.alert_editor_needs_fx_rates());
        draw(&mut w);
        assert!(w.quote_coordinator.has_subscriptions());
        assert!(w.alert_editor_needs_fx_rates());
    }

    #[test]
    fn deleting_from_the_editor_confirms_the_saved_alert_and_releases_its_quote() {
        let mut w = crate::workspace::test_support::empty_workspace(1);
        w.quote_coordinator = crate::service::watchlist_quotes::WatchlistQuoteCoordinator::offline(
            w.quote_book.clone(),
        );
        let saved = PriceAlert::new(
            ChartWorkspace::alert_asset_for("BTCUSDT", DataSource::Binance),
            crate::model::alert::AlertCondition::Crosses { target: 200. },
            1,
        );
        w.alerts.edit(&saved);
        let mut screen = crate::ui::render_tests::Clicker::new(egui::vec2(960., 820.));
        let mut actions = Vec::new();
        let mut draw = |ui: &mut egui::Ui| actions.extend(w.show_alert_editor(ui.ctx()));
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("Delete…", &mut draw);
        screen.click_top_text("Cancel", &mut draw);
        screen.click_text("Delete…", &mut draw);
        screen.click_top_text("Delete", &mut draw);
        assert_eq!(actions.len(), 1);
        let WorkspaceAction::DeleteAlert(confirmed) = actions.pop().unwrap() else {
            panic!("confirmation must request a deletion")
        };
        let command = {
            let store = w.store.lock().unwrap();
            store.enqueue_alert_delete(confirmed, 3).unwrap();
            store.pending_alert_commands().pop().unwrap()
        };
        let mut replacement = saved.clone();
        replacement.asset = ChartWorkspace::alert_asset_for("ETHUSDT", DataSource::Binance);
        replacement.condition = crate::model::alert::AlertCondition::Crosses { target: 300. };
        for current in [saved.clone(), replacement.clone()] {
            let mut engine = crate::model::alert::engine::AlertEngine::new(None);
            engine.save_alert(current.clone(), None, 2);
            engine.apply(&command, 4);
            if current.same_definition(&saved) {
                assert!(engine.snapshot().alerts.is_empty());
            } else {
                assert_eq!(engine.snapshot().alerts.len(), 1, "deleted the replacement");
                assert!(engine.snapshot().alerts[0].same_definition(&replacement));
            }
        }
        assert!(w.alerts.editor().is_none());
        assert!(!w.quote_coordinator.has_subscriptions());
    }

    #[test]
    fn the_bell_starts_an_alert_on_the_charts_market() {
        let btc = ChartWorkspace::alert_asset_for("BTCUSDT", DataSource::Binance);
        assert_eq!(btc.symbol, "BTC");
        assert_eq!(btc.instrument.symbol, "BTCUSDT");
        assert_eq!(btc.key(), "BINANCE:BTCUSDT");
        // A perpetual's alerts are told apart from its spot pair's wherever they are listed.
        let perp = ChartWorkspace::alert_asset_for("BTCUSDT.P", DataSource::Binance);
        assert_eq!(
            (perp.symbol.as_str(), perp.name.as_str()),
            ("BTC.P", "BTC.P")
        );
        let coinbase = ChartWorkspace::alert_asset_for("ETH-USD", DataSource::Coinbase);
        assert_eq!(coinbase.symbol, "ETH");
        assert!(ui::supports_alerts(DataSource::Binance));
        assert!(ui::supports_alerts(DataSource::Alpaca));
        assert!(!ui::supports_alerts(DataSource::CoinMarketCap));
        assert!(!ui::supports_alerts(DataSource::Polymarket));
        assert!(!ui::supports_alerts(DataSource::Kalshi));
    }
}
