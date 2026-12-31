//! The symbol picker on a workspace: opening it on the focused chart, sharing prices for
//! the rows it can see, and what a pick does to the charts.

use crate::host::portfolio::card::PortfolioCardEnv;
use crate::model::portfolio::card::PortfolioCard;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::QuoteAccess;
use crate::ui::chart::symbol_picker::{self, Env, Output};
use crate::workspace::{ChartWorkspace, WorkspaceAction};
use eframe::egui;
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;

impl ChartWorkspace {
    /// A seed from the chart or the empty tab has already been read from the event
    /// stream. A simultaneous Enter must travel with it through the provider lookup.
    pub(in crate::workspace) fn open_typed_picker(&mut self, query: &str, enter: bool) {
        self.studies.pick_desk = self.charts.is_empty();
        if enter {
            self.symbol_picker.open_submitted(query);
        } else {
            self.symbol_picker.open_typed(query);
        }
    }

    /// Opens the picker searching for the focused chart's market (nothing with no chart).
    pub(in crate::workspace) fn open_symbol_picker(&mut self) {
        let chart = self.focused_market_chart();
        let current = chart.map(super::Chart::picker_query).unwrap_or_default();
        let source = chart.map(|chart| chart.source);
        self.symbol_picker.open(&current, source);
    }

    /// A session popup may extend over another pane. Always target its owner.
    pub(in crate::workspace) fn open_contract_picker(
        &mut self,
        chart_id: u64,
        ctx: &egui::Context,
    ) {
        if let Some(index) = self.chart_index(chart_id) {
            let chart = &self.charts[index];
            if chart.source.is_continuous_future(&chart.symbol) {
                self.symbol_picker.open_contracts(ctx, &chart.symbol);
                self.focus_chart(chart_id);
            }
        }
    }

    /// Opens the picker to add a chart (the new-tab page's search).
    pub(in crate::workspace) fn open_add_picker(&mut self) {
        self.studies.pick_desk = self.charts.is_empty();
        self.symbol_picker.open_add();
    }

    /// Opens the picker to compare markets on the focused chart. Does nothing for a chart that
    /// cannot take another market (a line-only source, a price-based chart type).
    pub(in crate::workspace) fn open_compare_picker(&mut self) {
        if let Some(chart) = self.focused_market_chart()
            && self.can_compare(chart.id)
        {
            self.symbol_picker.open_compare();
        }
    }

    /// Draws the picker while it is open and applies what it picked.
    pub(in crate::workspace) fn show_symbol_picker(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<WorkspaceAction> {
        let owner = symbol_picker::quote_owner(self.id);
        if !self.symbol_picker.is_open() {
            symbol_picker::watchlists::warm(ctx, &self.watchlist);
            // A watchlist the picker was opened for is only the target while it is open.
            self.watchlist_pane.clear_picker_target();
            self.studies.pick_desk = false;
            return Vec::new();
        }
        if self.symbol_picker.wants_watchlists() {
            self.symbol_picker.update_watchlists(ctx, &self.watchlist);
        }
        if self.symbol_picker.wants_home() {
            let account = self.ibkr.as_ref().map(|host| host.view());
            self.symbol_picker.set_account(account.as_ref());
        }
        if self.symbol_picker.wants_portfolios()
            && let Some(env) = &self.card_env
        {
            self.symbol_picker.set_portfolios(env.portfolios());
        }
        if self.symbol_picker.wants_own_series() {
            self.symbol_picker
                .set_own_series(symbol_picker::search::own_series());
        }
        self.symbol_picker.set_chart_slot(
            self.focused_market_chart()
                .map(|chart| chart.chart.body_rect()),
        );
        self.symbol_picker.attach_quotes(
            QuoteAccess {
                book: self.quote_book.clone(),
                coordinator: self.quote_coordinator.clone(),
            },
            owner,
        );
        let on_tab: Vec<InstrumentId> = self
            .charts
            .iter()
            .filter(|chart| chart.is_market())
            .map(Self::chart_instrument)
            .collect();
        let cards_on_tab: Vec<PortfolioCard> =
            self.charts.iter().filter_map(|chart| chart.card).collect();
        let replacing = self.focused_market_chart().map(super::Chart::display_title);
        // The focused chart's own market and what is compared on it, which cannot be drawn again.
        let overlaid: Vec<InstrumentId> = self
            .focused_market_chart()
            .map(|chart| {
                std::iter::once(Self::chart_instrument(chart))
                    .chain(chart.overlays.instruments().cloned())
                    .collect()
            })
            .unwrap_or_default();
        let can_overlay = self
            .focused_market_chart()
            .is_some_and(|chart| self.can_compare(chart.id));
        let in_list = self.picker_list_instruments();
        let focused = self.focused_market_chart().map(|chart| chart.id);
        let overlays = self
            .charts
            .iter()
            .find(|c| Some(c.id) == focused)
            .map_or(&[][..], |chart| chart.overlays.as_slice());
        self.symbol_picker.set_overlay_styles(overlays);
        let output = self.symbol_picker.show(
            ctx,
            &Env {
                on_tab: &on_tab,
                quote: None,
                replacing: replacing.as_deref(),
                overlaid: &overlaid,
                can_overlay,
                cards_on_tab: &cards_on_tab,
                in_list: &in_list,
            },
        );
        let mut actions = Vec::new();
        match output {
            Some(Output::Replace(result)) => self.finish_market_pick(&result, true, ctx),
            Some(Output::Add(result)) => self.finish_market_pick(&result, false, ctx),
            Some(Output::Overlay(result)) => self.overlay_from_search(&result),
            Some(Output::RemoveOverlay(market)) => self.remove_from_search(&market),
            Some(Output::AddCard(card)) => {
                self.add_card(card);
            }
            Some(Output::Watchlist(result)) => self.add_pick_to_watchlist(&result),
            Some(Output::WatchlistCard(card)) => {
                let scope = self
                    .card_env
                    .as_ref()
                    .map_or_else(Vec::new, PortfolioCardEnv::portfolios);
                self.add_to_picker_watchlist(WatchlistInstrument::for_card(
                    card,
                    &card.scope_name(&scope),
                ));
            }
            Some(Output::OpenAlpacaSettings) => actions.push(WorkspaceAction::OpenAlpacaSettings),
            Some(Output::OpenStockSettings(source)) => {
                actions.push(WorkspaceAction::OpenStockSettings(source))
            }
            Some(Output::OpenOandaSettings) => actions.push(WorkspaceAction::OpenOandaSettings),
            Some(Output::OpenTiingoSettings) => actions.push(WorkspaceAction::OpenTiingoSettings),
            Some(Output::OpenBitpandaSettings) => {
                actions.push(WorkspaceAction::OpenBitpandaSettings)
            }
            Some(Output::OpenTwelveDataSettings) => {
                actions.push(WorkspaceAction::OpenTwelveDataSettings)
            }
            None => {}
        }
        if !self.symbol_picker.is_open() {
            self.studies.pick_desk = false;
            self.quote_coordinator.release(owner);
        }
        actions
    }

    pub(in crate::workspace) fn finish_market_pick(
        &mut self,
        result: &SearchResult,
        replace: bool,
        ctx: &egui::Context,
    ) {
        crate::service::discovery::names::restore_ibkr_company(result);
        if std::mem::take(&mut self.studies.pick_desk)
            && self.charts.is_empty()
            && self.layout.active_view_id().is_none()
            && crate::model::screener::SOURCES.contains(&result.source)
            && result.event.is_none()
            && !result.source.is_opaque(&result.full_symbol)
        {
            self.start_resolved_desk(result.source, &result.full_symbol, ctx);
        } else if replace {
            self.replace_focused_market(result, ctx);
        } else {
            self.add_from_search(result, ctx);
        }
    }

    /// What the watchlist the picker was opened for already holds (nothing for any other mode).
    fn picker_list_instruments(&self) -> Vec<InstrumentId> {
        let Some(list_id) = self.watchlist_pane.picker_target() else {
            return Vec::new();
        };
        let store = lock(&self.watchlist);
        store
            .lists()
            .iter()
            .find(|list| list.id == list_id)
            .map(|list| {
                list.instruments()
                    .map(|item| item.instrument.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Follows `result` in the watchlist the picker was opened for.
    fn add_pick_to_watchlist(&mut self, result: &SearchResult) {
        let mut item =
            WatchlistInstrument::from_market(result.source, &result.symbol, &result.full_symbol);
        item.image_url = result
            .event
            .as_ref()
            .and_then(|event| event.image_url.clone());
        self.add_to_picker_watchlist(item);
    }

    fn remove_from_search(&mut self, market: &InstrumentId) {
        let Some(chart) = self.focused_market_chart() else {
            return;
        };
        if let Some(overlay) = chart.overlays.iter().find(|o| o.instrument == *market) {
            self.apply_overlay_command(
                chart.id,
                crate::model::overlay::OverlayCommand::Remove(overlay.id),
            );
        }
    }

    /// Draws `result` over the focused chart.
    pub(in crate::workspace) fn overlay_from_search(&mut self, result: &SearchResult) {
        let Some(chart_id) = self.focused_market_chart().map(|chart| chart.id) else {
            return;
        };
        let instrument = InstrumentId::new(result.source, &result.full_symbol);
        // A pair is named by its pair, not the address or number it is fetched by.
        let title = result
            .source
            .is_opaque(&result.full_symbol)
            .then(|| result.symbol.clone());
        self.add_overlay(chart_id, instrument, title);
    }

    /// Shows `result` on the focused market chart as one undo step, keeping the chart's settings
    /// and drawings and, on a market that takes them, its indicators; with no market chart
    /// focused it adds one instead. A prediction market takes its event's title and artwork, and
    /// the lines of the choices ticked to chart together.
    pub(in crate::workspace) fn replace_focused_market(
        &mut self,
        result: &SearchResult,
        ctx: &egui::Context,
    ) {
        let Some(chart_id) = self.focused_market_chart().map(|chart| chart.id) else {
            self.add_from_search(result, ctx);
            return;
        };
        let mut item =
            WatchlistInstrument::from_market(result.source, &result.symbol, &result.full_symbol);
        if result.source.is_prediction_market()
            && let Some(event) = &result.event
        {
            if !event.title.is_empty() {
                item.display_name = Some(event.title.clone());
            }
            item.image_url = event.image_url.clone();
        }
        let choices = result
            .event
            .as_ref()
            .is_some_and(|event| event.series.len() > 1);
        self.replace_chart_market(chart_id, &item, choices.then_some(result), ctx);
        self.announce_market(&item);
    }
}

#[cfg(test)]
mod tests {
    use crate::model::portfolio::card::PortfolioCard;
    use crate::model::watchlist::WatchlistInstrument;
    use crate::workspace::ChartWorkspace;
    use crate::workspace::test_support::{chart_with_drawings, empty_workspace};
    use eframe::egui;
    use local_charts_market::venue::search::SearchResult;
    use local_charts_market_core::DataSource;

    #[test]
    fn removing_a_comparison_from_search_targets_one_listing_and_is_undoable() {
        use local_charts_market_core::InstrumentId;
        let mut workspace = empty_workspace(1);
        let id = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.focus_chart(id);
        let main = InstrumentId::new(DataSource::Binance, "BTCUSDT");
        let first = InstrumentId::new(DataSource::Ibkr, "ABC@TSE.CAD.12");
        let second = InstrumentId::new(DataSource::Ibkr, "ABC@NYSE.USD.34");
        for m in [&first, &second] {
            workspace.add_overlay(id, m.clone(), None).expect("added");
        }
        let snapshot = workspace.charts[0].overlays.clone();
        workspace.remove_from_search(&main);
        assert_eq!(workspace.charts[0].overlays, snapshot);
        workspace.remove_from_search(&first);
        assert_eq!(
            workspace.charts[0]
                .overlays
                .instruments()
                .collect::<Vec<_>>(),
            [&second]
        );
        workspace.undo(&egui::Context::default());
        assert_eq!(workspace.charts[0].overlays, snapshot);
    }

    fn pair(source: DataSource, symbol: &str, base: &str, quote: &str) -> SearchResult {
        SearchResult::new(source, symbol, symbol).pair(base, quote)
    }

    #[test]
    fn typing_on_an_empty_tab_opens_the_picker_even_with_immediate_enter() {
        for seed in ["NVDA", "IBKR:MESH7", "000660", "BINANCE:BTCUSDT"] {
            let ctx = egui::Context::default();
            let mut workspace = empty_workspace(1);
            let input = egui::RawInput {
                events: vec![
                    egui::Event::Text(seed.into()),
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                workspace.handle_keyboard(ui);
                assert!(!ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            output.textures_delta.clear();
            assert!(workspace.symbol_picker.is_open());
            assert_eq!(workspace.symbol_picker.query(), seed);
            assert!(workspace.interval_jump.is_none());
            assert!(workspace.charts.is_empty());
        }
    }

    #[test]
    fn a_stock_start_pick_preserves_the_resolved_venue_contract_and_layout_choice() {
        let ctx = egui::Context::default();
        for (feed, ticker, single) in [
            (DataSource::Ibkr, "NVDA", false),
            (DataSource::Ibkr, "MESH7@CME.USD.FUT.1234", true),
            (DataSource::Ibkr, "MES@CME.USD.CONTFUT.1234", false),
            (DataSource::Yahoo, "BRK-B", false),
        ] {
            let mut workspace = empty_workspace(1);
            workspace.studies.pick_desk = true;
            workspace.studies.single = single;
            let result = SearchResult::new(feed, "Display title", ticker);
            workspace.finish_market_pick(&result, false, &ctx);
            assert_eq!(workspace.charts.len(), if single { 1 } else { 3 });
            assert!(
                workspace
                    .charts
                    .iter()
                    .all(|c| c.symbol == ticker && c.source == feed)
            );
            assert!(!workspace.studies.pick_desk);
        }
        let mut workspace = empty_workspace(1);
        workspace.studies.pick_desk = true;
        workspace.symbol_picker.close();
        workspace.show_symbol_picker(&ctx);
        assert!(!workspace.studies.pick_desk);
        let result = SearchResult::new(DataSource::Ibkr, "NVDA", "NVDA");
        workspace.finish_market_pick(&result, false, &ctx);
        assert_eq!(
            workspace.charts.len(),
            1,
            "cancelling releases the stock layout"
        );
    }

    #[test]
    fn the_picker_opens_searching_for_the_focused_charts_market() {
        let mut workspace = empty_workspace(1);
        workspace.open_symbol_picker();
        assert!(workspace.symbol_picker.is_open());
        assert_eq!(workspace.symbol_picker.query(), "");

        let btc = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let eth = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        workspace.focused = Some(btc);
        workspace.open_symbol_picker();
        assert_eq!(workspace.symbol_picker.query(), "BTCUSDT");
        workspace.focused = Some(eth);
        workspace.open_symbol_picker();
        assert_eq!(workspace.symbol_picker.query(), "ETHUSDT");
    }

    #[test]
    fn a_continuous_charts_header_and_its_session_panel_both_reach_its_contracts() {
        use crate::workspace::chart::snapshot::select_tests::Rig;
        for via_session in [false, true] {
            let mut grid = Rig::new(&["BTCUSDT", "ETHUSDT"]).with_studio();
            let chart = &mut grid.workspace.charts[1];
            chart.source = DataSource::Ibkr;
            chart.symbol = "MES@CME.USD.CONTFUT.1".to_owned();
            grid.workspace.focus_chart(grid.ids[0]);
            grid.settle();
            let click = |grid: &mut Rig, at| {
                grid.press(at);
                grid.release(at);
                grid.settle();
            };
            if via_session {
                let session = ["Market open", "Market closed"]
                    .iter()
                    .filter_map(|name| grid.labels.get(*name))
                    .map(|rect| rect.center())
                    .find(|at| {
                        grid.card(1)
                            .header_control_rects()
                            .iter()
                            .any(|rect| rect.contains(*at))
                    })
                    .unwrap_or_else(|| panic!("no CME session control in {:?}", grid.labels));
                click(&mut grid, session);
                assert!(egui::Popup::is_any_open(&grid.ctx));
                grid.escape();
                grid.settle();
                assert!(!egui::Popup::is_any_open(&grid.ctx));
                click(&mut grid, session);
                grid.workspace.focus_chart(grid.ids[0]);
            }
            let at = grid.label_at(if via_session {
                "Show contracts"
            } else {
                "Continuous"
            });
            click(&mut grid, at);
            assert!(!egui::Popup::is_any_open(&grid.ctx));
            assert!(grid.workspace.symbol_picker.is_open());
            assert_eq!(grid.workspace.symbol_picker.query(), "IBKR:MES");
            assert_eq!(grid.workspace.resolved_focused_id(), Some(grid.ids[1]));
            assert_eq!(grid.workspace.charts[0].symbol, "BTCUSDT");
            assert_eq!(grid.workspace.charts[1].symbol, "MES@CME.USD.CONTFUT.1");
        }
    }

    #[test]
    fn continuous_star_chooses_a_contract_for_favorites_and_can_remove_a_legacy_bookmark() {
        use crate::ui::chart::symbol_picker::PickMode;
        use crate::workspace::chart::snapshot::select_tests::Rig;
        let mut grid = Rig::new(&["BTCUSDT"]).with_studio();
        let root = "MES@CME.USD.CONTFUT.1";
        let chart = &mut grid.workspace.charts[0];
        chart.source = DataSource::Ibkr;
        chart.symbol = root.to_owned();
        grid.settle();
        let id = grid.workspace.watchlist.lock().unwrap().favorites();
        let at = grid.label_at("Add to watchlist");
        grid.press(at);
        grid.release(at);
        assert_eq!(grid.workspace.watchlist_pane.picker_target(), Some(id));
        assert_eq!(grid.workspace.symbol_picker.mode(), PickMode::Watchlist);
        assert_eq!(grid.workspace.symbol_picker.query(), "IBKR:MES");
        grid.workspace.symbol_picker.close();
        grid.workspace.show_symbol_picker(&grid.ctx);
        assert!(grid.workspace.watchlist_pane.picker_target().is_none());
        let item = grid.workspace.favorite_item(&grid.workspace.charts[0]);
        {
            let mut store = grid.workspace.watchlist.lock().unwrap();
            assert!(
                !store
                    .lists()
                    .iter()
                    .any(|list| list.contains(&item.instrument))
            );
            store.add_to_list(id, item.clone()).unwrap();
        }
        grid.settle();
        let at = grid.label_at("Remove from watchlist");
        grid.press(at);
        grid.release(at);
        assert!(!grid.workspace.symbol_picker.is_open());
        assert_eq!(grid.workspace.charts[0].symbol, root);
        let store = grid.workspace.watchlist.lock().unwrap();
        assert!(
            !store
                .lists()
                .iter()
                .any(|list| list.contains(&item.instrument))
        );
    }

    #[test]
    fn continuous_watchlist_add_keeps_its_list_and_never_switches_linked_charts() {
        use crate::ui::chart::symbol_picker::PickMode;
        use crate::ui::watchlist::sidebar::WatchlistAction;
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        let root = "MES@CME.USD.CONTFUT.1";
        let first = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        for chart in &mut workspace.charts {
            chart.source = DataSource::Ibkr;
            chart.symbol = root.to_owned();
        }
        workspace.focus_chart(first);
        workspace.sync.symbol = true;
        let item = workspace.favorite_item(&workspace.charts[0]);
        let named = workspace
            .watchlist
            .lock()
            .unwrap()
            .create_list("Futures", None)
            .unwrap();
        let dated = pair(DataSource::Ibkr, "MESH7@CME.USD.FUT.1", "MESH7", "USD");
        let other = pair(DataSource::Ibkr, "MESM7@CME.USD.FUT.2", "MESM7", "USD");
        workspace.watchlist_pane.restore_selected_list(Some(named));
        let input = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                egui::Event::Key {
                    key: egui::Key::W,
                    physical_key: Some(egui::Key::W),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::ALT,
                },
            ],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            workspace.handle_watchlist_keys(ui);
        })
        .textures_delta
        .clear();
        assert_eq!(workspace.watchlist_pane.picker_target(), Some(named));
        assert_eq!(workspace.symbol_picker.query(), "IBKR:MES");
        workspace.symbol_picker.close();
        workspace.show_symbol_picker(&ctx);

        // Choosing a destination from the membership menu follows the same route.
        let action = WatchlistAction::AddToList {
            list: named,
            item: item.clone(),
        };
        workspace.apply_watchlist_actions(vec![action], &ctx);
        assert_eq!(workspace.symbol_picker.mode(), PickMode::Watchlist);
        assert_eq!(workspace.watchlist_pane.picker_target(), Some(named));
        assert!(workspace.picker_list_instruments().is_empty());
        workspace.add_pick_to_watchlist(&dated);
        assert_eq!(
            workspace.picker_list_instruments()[0].symbol,
            dated.full_symbol
        );
        workspace.symbol_picker.close();
        workspace.show_symbol_picker(&ctx);

        // The new-list path commits only after a pick. Cancel must not create an empty list.
        let create = WatchlistAction::CreateList {
            name: "Roll".into(),
            with: Some(item.clone()),
        };
        workspace.apply_watchlist_actions(vec![create.clone()], &ctx);
        assert!(workspace.symbol_picker.is_open());
        workspace.symbol_picker.close();
        workspace.show_symbol_picker(&ctx);
        assert!(
            !workspace
                .watchlist
                .lock()
                .unwrap()
                .lists()
                .iter()
                .any(|list| list.name == "Roll")
        );
        workspace.apply_watchlist_actions(vec![create], &ctx);
        workspace.add_pick_to_watchlist(&dated);
        workspace.add_pick_to_watchlist(&other);
        let target = workspace.watchlist_pane.picker_target().unwrap();
        assert_ne!(named, target);
        assert_eq!(workspace.picker_list_instruments().len(), 2);
        let store = workspace.watchlist.lock().unwrap();
        assert_eq!(
            store
                .lists()
                .iter()
                .filter(|list| list.name == "Roll")
                .count(),
            1
        );
        assert!(
            !store
                .lists()
                .iter()
                .any(|list| list.contains(&item.instrument))
        );
        assert_eq!(workspace.resolved_focused_id(), Some(first));
        assert!(workspace.charts.iter().all(|chart| chart.symbol == root));
    }

    #[test]
    fn a_pick_replaces_the_focused_chart_alone() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        let first = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let second = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        workspace.focused = Some(second);
        workspace
            .replace_focused_market(&pair(DataSource::Coinbase, "SOL-USD", "SOL", "USD"), &ctx);

        let market = |id: u64| {
            let chart = workspace
                .charts
                .iter()
                .find(|chart| chart.id == id)
                .unwrap();
            (chart.source, chart.symbol.clone())
        };
        assert_eq!(market(second), (DataSource::Coinbase, "SOL-USD".to_owned()));
        assert_eq!(market(first), (DataSource::Binance, "BTCUSDT".to_owned()));
        assert_eq!(workspace.chart_count(), 2);
        assert_eq!(workspace.focused, Some(second));
    }

    #[test]
    fn a_pick_with_no_chart_adds_one() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        workspace
            .replace_focused_market(&pair(DataSource::Binance, "BTCUSDT", "BTC", "USDT"), &ctx);
        assert_eq!(workspace.chart_count(), 1);
    }

    #[test]
    fn a_dex_pick_keeps_its_pair_name_as_the_title() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.focused = Some(chart);
        let dex =
            SearchResult::new(DataSource::DexScreener, "PEPE/WETH", "0xpair").pair("PEPE", "WETH");
        workspace.replace_focused_market(&dex, &ctx);
        let chart = workspace.charts.iter().find(|c| c.id == chart).unwrap();
        assert_eq!(chart.display_title(), "PEPE/WETH");
        assert_eq!(chart.symbol, "0xpair");
    }

    fn choice(event: &str, label: &str, chance: f64) -> SearchResult {
        SearchResult {
            etf: false,
            future: None,
            price: Some(chance),
            event: Some(local_charts_market::venue::search::EventInfo {
                title: event.into(),
                image_url: Some("https://example.com/fed.png".into()),
                ..local_charts_market::venue::search::EventInfo::default()
            }),
            ..SearchResult::new(DataSource::Polymarket, label, format!("{event}/{label}"))
        }
    }

    fn chart(workspace: &ChartWorkspace, id: u64) -> &crate::workspace::Chart {
        workspace.charts.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn replacing_with_a_prediction_market_keeps_the_events_title_and_artwork() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        let id = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.focused = Some(id);
        workspace.replace_focused_market(&choice("Fed decision", "Hold", 0.7), &ctx);
        let replaced = chart(&workspace, id);
        assert_eq!(replaced.source, DataSource::Polymarket);
        assert_eq!(replaced.display_title(), "Fed decision");
        assert_eq!(
            replaced.image_url.as_deref(),
            Some("https://example.com/fed.png")
        );
        assert!(replaced.pm_series.is_empty());
    }

    #[test]
    fn replacing_with_ticked_choices_draws_them_as_the_lines_of_the_chart() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        let id = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.focused = Some(id);
        let mut pick = choice("Fed decision", "Hold", 0.7);
        pick.event.as_mut().unwrap().series = vec![
            local_charts_market_core::PmSeries {
                token_id: "Fed decision/Hold".into(),
                label: "Hold".into(),
            },
            local_charts_market_core::PmSeries {
                token_id: "Fed decision/Cut".into(),
                label: "Cut".into(),
            },
        ];
        workspace.replace_focused_market(&pick, &ctx);
        let replaced = chart(&workspace, id);
        assert_eq!(replaced.pm_series.len(), 2);
        assert_eq!(replaced.display_title(), "Fed decision");
        assert_eq!(
            workspace.chart_count(),
            1,
            "the chart was replaced, not added"
        );
    }

    #[test]
    fn a_new_prediction_chart_is_titled_on_the_chart_it_made_not_the_last_one() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        workspace.add_from_search(&choice("Fed decision", "Hold", 0.7), &ctx);
        let first = workspace.charts[0].id;
        // Another chart is added after; titling the first must not land on it.
        let other = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.title_prediction(first, &choice("Rain", "Yes", 0.4), &ctx);
        assert_eq!(chart(&workspace, first).display_title(), "Rain");
        assert_eq!(chart(&workspace, other).display_title(), "BTCUSDT");
    }

    #[test]
    fn a_picked_portfolio_view_is_added_once_and_never_replaces_a_chart() {
        let mut workspace = empty_workspace(1);
        let card = PortfolioCard::new(crate::model::portfolio::card::CardKind::Allocation, None);
        let market = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        workspace.focused = Some(market);
        workspace.add_card(card);
        workspace.add_card(card);
        assert_eq!(
            workspace.chart_count(),
            2,
            "the same view is focused, not added twice"
        );
        assert_eq!(chart(&workspace, market).symbol, "BTCUSDT");
        // With the card focused there is no market chart to replace.
        assert!(workspace.focused_market_chart().is_none());
    }

    #[test]
    fn a_pick_for_a_watchlist_lands_in_that_list_and_not_on_the_grid() {
        let mut workspace = empty_workspace(1);
        let id = {
            let mut store = workspace.watchlist.lock().unwrap();
            store.create_list("Bets", None).unwrap()
        };
        workspace.watchlist_pane.set_picker_target(Some(id));
        workspace.add_pick_to_watchlist(&choice("Fed decision", "Hold", 0.7));
        workspace.add_to_picker_watchlist(WatchlistInstrument::for_card(
            PortfolioCard::new(crate::model::portfolio::card::CardKind::Value, None),
            "All Portfolios",
        ));
        let store = workspace.watchlist.lock().unwrap();
        let list = store.lists().iter().find(|list| list.id == id).unwrap();
        let items: Vec<_> = list.instruments().collect();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].image_url.as_deref(),
            Some("https://example.com/fed.png")
        );
        assert!(items[1].card.is_some());
        drop(store);
        assert_eq!(workspace.chart_count(), 0);
    }

    #[test]
    fn the_watchlist_target_lasts_only_while_the_picker_is_open() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        workspace.watchlist_pane.set_picker_target(Some(7));
        workspace.symbol_picker.open_for_watchlist("Bets");
        let frame = |workspace: &mut ChartWorkspace| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                workspace.show_symbol_picker(ui.ctx());
            });
            output.textures_delta.clear();
        };
        frame(&mut workspace);
        assert_eq!(workspace.watchlist_pane.picker_target(), Some(7));
        workspace.symbol_picker.close();
        frame(&mut workspace);
        assert_eq!(workspace.watchlist_pane.picker_target(), None);
    }

    #[test]
    fn the_add_button_opens_the_picker_to_add_not_to_replace() {
        let mut workspace = empty_workspace(1);
        workspace.open_add_picker();
        assert!(workspace.symbol_picker.is_open());
        assert_eq!(
            workspace.symbol_picker.mode(),
            crate::ui::chart::symbol_picker::PickMode::Add
        );
    }
}
