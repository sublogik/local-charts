//! Read-only details of the chart the menu was opened on, independent of focus.
use crate::model::labels;
use crate::ui::chart::symbol_info::{self, Info};
use crate::workspace::ChartWorkspace;
use eframe::egui;
use local_charts_market_core::InstrumentId;

impl ChartWorkspace {
    /// Keep the modal open until dismissed or its chart disappears. Reading the
    /// in-memory snapshot only registers this window for a repaint. Never ask
    /// for a quote, contract lookup, SEC refresh or a new subscription here.
    pub(in crate::workspace) fn show_symbol_info(
        &self,
        ctx: &egui::Context,
        chart_id: u64,
    ) -> bool {
        let Some(chart) = self
            .charts
            .iter()
            .find(|c| c.id == chart_id && c.is_market())
        else {
            return false;
        };
        let source = chart.source;
        let symbol = &chart.symbol;
        let instrument = InstrumentId::new(source, symbol);
        let replay = self.replay.cut_ms().is_some();
        let snapshot = if !replay && source.is_us_stock(symbol) {
            self.fundamentals
                .as_ref()
                .and_then(|host| host.known(ctx, &instrument))
        } else {
            None
        };
        symbol_info::show(
            ctx,
            &Info {
                chart_id,
                instrument,
                name: chart.chart.symbol_name(symbol, source),
                listed: chart.chart.symbol_exchange(symbol, source),
                feed: labels::chart_feed(
                    source,
                    symbol,
                    chart.timeframe_in(self.shared_timeframe),
                    chart.shown_session,
                ),
                snapshot: snapshot.as_ref(),
                replay,
                now_ms: crate::clock::now_ms(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{fundamentals::FundamentalsHost, paper::PaperHost};
    use crate::ui::render_tests::Clicker;
    use crate::workspace::test_support::empty_workspace;
    use degenview_fundamentals::{
        Config, Fundamentals, Symbol,
        testing::{FakeAlpaca, FakeContact, FakeTransport, ManualClock, TempDir},
    };
    use local_charts_market_core::DataSource;
    use std::sync::Arc;

    #[test]
    fn symbol_info_targets_the_context_chart_without_registering_data_demand() {
        let cache = TempDir::new();
        let transport = Arc::new(FakeTransport::new());
        let service = Fundamentals::new(Config {
            cache_dir: cache.path().to_path_buf(),
            transport: transport.clone(),
            alpaca: Arc::new(FakeAlpaca::new(true)),
            sec: Arc::new(FakeContact::new(true)),
            product: "Local Charts/test".into(),
            clock: Arc::new(ManualClock::at(1_800_000_000_000)),
            on_change: Arc::new(|| {}),
        });
        let mut rig = Clicker::new(egui::vec2(740., 840.));
        let ctx = rig.context();
        let mut workspace = empty_workspace(7);
        let mut host = PaperHost::load(workspace.store.clone());
        // Build both cards without starting either chart's normal history fetch.
        let chart_id = 1;
        let other = 2;
        let mut stock = super::super::Chart::blank(chart_id, "AAPL", DataSource::Alpaca);
        stock.chart.set_title(Some("Apple Inc.".to_owned()));
        workspace.charts = vec![
            stock,
            super::super::Chart::blank(other, "BTCUSDT", DataSource::Binance),
        ];
        workspace.columns = vec![local_charts_chart_core::grid::ChartColumn::new(
            10,
            vec![chart_id, other],
        )];
        workspace.focused = Some(other);
        workspace.set_fundamentals(Some(&FundamentalsHost::over(service.clone())));
        workspace.context.symbol_info_chart = Some(chart_id);
        {
            let mut body = |ui: &mut egui::Ui| {
                assert!(workspace.show_context_ui(ui.ctx(), &mut host).is_empty());
            };
            for _ in 0..4 {
                rig.frame(vec![], &mut body);
            }
            let text = rig.words().join(" ");
            assert!(
                text.contains("Apple Inc.") && text.contains("AAPL"),
                "{text}"
            );
            assert!(!text.contains("BTCUSDT"), "{text}");
            rig.save("symbol-info-context", &mut body);
            rig.click("Close", &mut body);
        }
        assert!(workspace.context.symbol_info_chart.is_none());
        let held = service.snapshot(&Symbol::new("AAPL").unwrap());
        assert!(!held.actions.loading && !held.filings.loading && !held.facts.loading);
        assert!(transport.sent().is_empty());
        workspace.context.symbol_info_chart = Some(chart_id);
        workspace.remove_chart(chart_id);
        rig.frame(vec![], &mut |ui| {
            assert!(workspace.show_context_ui(ui.ctx(), &mut host).is_empty());
        });
        assert!(workspace.context.symbol_info_chart.is_none());
        assert!(!workspace.show_symbol_info(&ctx, chart_id));
    }
}
