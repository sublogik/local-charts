use super::*;
use crate::app::alert::AlertFxFeed;
use crate::app::tabs::{TabSlot, TabState, show_tab};
use crate::host::alert::AlertHost;
use crate::host::calendar::CalendarHost;
use crate::host::news::Saved as NewsSaved;
use crate::host::news::pages::tests::Rig as NewsFeeds;
use crate::host::paper::PaperHost;
use crate::host::pine::subscription::PineSubscriptionHost;
use crate::host::portfolio::PortfolioHost;
use crate::host::portfolio::card::PortfolioCardEnv;
use crate::host::setup::SetupAssistant;
use crate::host::snapshot::SnapshotHost;
use crate::host::tab::link::TabLinkHost;
use crate::host::tab::title::TabTitleHost;
use crate::host::tab::window::TabWindowHost;
use crate::host::trading::TradingHub;
use crate::host::update::UpdateHost;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::fx::FxRateService;
use crate::service::portfolio::quotes::PortfolioQuoteFeed;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::Store;
use crate::store::watchlist::WatchlistStore;
use crate::ui::render_tests::Clicker;
use crate::ui::window::tab_bar::TabBarEvent;
use crate::ui::workspace::quick_access::Tool;
use crate::workspace::ChartWorkspace;
use local_charts_market_core::{DataSource, Timeframe, lock::lock};
use std::sync::{Arc, Mutex};

struct Rig {
    tabs: TabState,
    env: WindowEnv,
    news_feeds: NewsFeeds,
}

impl Rig {
    fn new(ctx: &egui::Context, with_news: bool) -> Self {
        let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let watchlist = Arc::new(Mutex::new(WatchlistStore::new(store.clone())));
        let book = WatchlistQuoteBook::default();
        let coordinator = WatchlistQuoteCoordinator::offline(book.clone());
        let fx = Arc::new(FxRateService::offline());

        let blank = ChartWorkspace::empty(
            1,
            Timeframe::DAY_1,
            watchlist.clone(),
            book.clone(),
            coordinator.clone(),
            store.clone(),
        );
        let chart = ChartWorkspace::new_for_watchlist(
            2,
            &WatchlistInstrument::from_market(DataSource::Binance, "BTCUSDT", "BTCUSDT"),
            watchlist.clone(),
            book.clone(),
            coordinator.clone(),
            store.clone(),
            ctx,
        );
        let mut slots = vec![
            TabSlot::new(TabContent::Chart(Box::new(blank))),
            TabSlot::new(TabContent::Chart(Box::new(chart))),
        ];
        if with_news {
            slots.push(super::super::news::slot(3, &NewsSaved::default()));
        }
        let windows = TabWindowHost::restore(slots.iter().map(TabSlot::id), Default::default());
        let tabs = TabState::restore(
            slots,
            10,
            windows,
            TabTitleHost::load(store.clone()),
            TabLinkHost::load(store.clone()),
        );
        tabs.shared().note_focused_tab(1);

        let portfolio = Arc::new(Mutex::new(PortfolioHost::load(store.clone())));
        let paper = Arc::new(Mutex::new(PaperHost::load(store.clone())));
        let broker = crate::host::broker::BrokerHost::production(store.clone());
        let trading_hub = TradingHub::new(broker, paper.clone(), Some(store.clone()));
        let portfolio_quotes =
            PortfolioQuoteFeed::new(book.clone(), coordinator.clone(), fx.clone(), Arc::new(|| {}));
        let card_env = PortfolioCardEnv::new(portfolio.clone(), portfolio_quotes);
        let alert_host = Arc::new(Mutex::new(AlertHost::load(&lock(&store), 0)));
        let alert_scripts = Arc::new(Mutex::new(PineSubscriptionHost::load(&lock(&store))));
        let alert_fx = AlertFxFeed::new(fx.clone()).shared().clone();
        let news_feeds = NewsFeeds::new("side-panel-tabs");
        let news = news_feeds.host.clone();
        let account = crate::host::account::AccountHost::new(
            store.clone(),
            crate::service::ibkr::account_reader(ctx.into()),
            ctx.into(),
        );
        let updates = UpdateHost::default();
        let sync = crate::host::sync::SyncHost::for_app(
            store.clone(),
            None,
            None,
            std::env::temp_dir(),
            Arc::new(|| {}),
        );
        let link = crate::host::link::LinkHost::load(
            store.clone(),
            crate::service::notify::Notify::new(|| {}),
        );
        let setup = SetupAssistant::new(
            store.clone(),
            Default::default(),
            sync.clone(),
            link.clone(),
            ctx,
        );
        let mcp = crate::app::mcp::McpState::load(
            store.clone(),
            Arc::new(|| {}),
            crate::mcp::state::QuoteAccess {
                book: book.clone(),
                coordinator: coordinator.clone(),
            },
        );
        let env = WindowEnv {
            tabs: tabs.shared().clone(),
            portfolio_host: portfolio,
            card_env,
            paper_host: paper,
            trading_hub,
            alert_host,
            alert_scripts,
            alert_fx,
            app_actions: Default::default(),
            session_save_error: Default::default(),
            updates,
            setup,
            settings: crate::app::window::SettingsEnv {
                host: Default::default(),
                mcp_host: Arc::clone(mcp.host()),
                registration: crate::app::alert::AlertRegistration::dummy(),
                sync,
                link,
                watchlist: Arc::clone(&watchlist),
            },
            snapshots: SnapshotHost::load(store.clone()),
            liquidations: Default::default(),
            fundamentals: None,
            calendar: CalendarHost::default(),
            account,
            news,
            quote_access: crate::service::watchlist_quotes::QuoteAccess {
                book: book.clone(),
                coordinator,
            },
            taker_flow: crate::host::taker_flow::TakerFlowHost::new(
                crate::service::taker_flow::euro_rate(fx),
            ),
            depth: Default::default(),
            mcp_questions: mcp.questions().clone(),
            doji: mcp.doji().clone(),
            screener: crate::workspace::screener::Screener::new(store.clone(), watchlist),
            alert_banner: Default::default(),
            quote_book: book,
            store,
            side_panels: Default::default(),
        };
        Self {
            tabs,
            env,
            news_feeds,
        }
    }

    fn drain(&mut self, ctx: &egui::Context) {
        let queued = std::mem::take(&mut *lock(&self.env.side_panels));
        for action in queued {
            self.tabs.handle_side_panel_action(ctx, action);
        }
    }

    fn drain_watchlist(&mut self, ctx: &egui::Context) -> Vec<AppAction> {
        let mut leftover = Vec::new();
        let actions = std::mem::take(&mut *lock(&self.env.app_actions));
        for action in actions {
            match action {
                AppAction::WatchlistOpen {
                    panel_tab,
                    source_tab,
                    item,
                    how,
                } => {
                    self.tabs.open_from_detached_watchlist(
                        panel_tab,
                        source_tab,
                        item,
                        how,
                        &self.env.settings.watchlist,
                        &self.env.quote_book,
                        &self.env.quote_access.coordinator,
                        &self.env.store,
                        ctx,
                    );
                }
                other => leftover.push(other),
            }
        }
        leftover
    }

    fn drain_news(&mut self, ctx: &egui::Context) {
        let actions = std::mem::take(&mut *lock(&self.env.app_actions));
        for action in actions {
            match action {
                AppAction::ToggleNewsDock { tab } => {
                    self.tabs.toggle_news_dock(tab, &self.env.news, ctx);
                }
                AppAction::DockNews { page, chart } => {
                    self.tabs.dock_news(page, chart, ctx);
                }
                AppAction::OpenNewsTab { chart } => {
                    self.tabs.open_news_tab(chart, ctx);
                }
                AppAction::OpenNews { window } => {
                    self.tabs.open_news(window, ctx);
                }
                AppAction::ReadNews(target) => {
                    self.tabs.read_news(target, ctx);
                }
                other => lock(&self.env.app_actions).push(other),
            }
        }
    }

    fn drain_screener(&mut self, ctx: &egui::Context) {
        use crate::model::screener::place::Target;
        use crate::workspace::screener::{How, Request};
        let actions = std::mem::take(&mut *lock(&self.env.app_actions));
        let mut leftover = Vec::new();
        for action in actions {
            match action {
                AppAction::Screener(request) => {
                    let screener = self.env.screener.clone();
                    let store = self.env.store.clone();
                    let watchlist = self.env.settings.watchlist.clone();
                    let book = self.env.quote_book.clone();
                    let coordinator = self.env.quote_access.coordinator.clone();
                    let make_blank = |tabs: &mut TabState| {
                        TabSlot::new(TabContent::Chart(Box::new(ChartWorkspace::empty(
                            tabs.allocate_id(),
                            Timeframe::DAY_1,
                            watchlist.clone(),
                            book.clone(),
                            coordinator.clone(),
                            store.clone(),
                        ))))
                    };
                    match request {
                        Request::Toggle { keys } => {
                            self.tabs.toggle_screener(ctx, &screener, keys, make_blank);
                        }
                        Request::OpenTab { source } => {
                            self.tabs.move_screener_from(
                                ctx,
                                &screener,
                                crate::model::screener::place::Destination::Tab,
                                Some(source),
                                make_blank,
                            );
                        }
                        Request::Move(to) => {
                            self.tabs.move_screener(ctx, &screener, to, make_blank);
                        }
                        Request::Connect(Target::LastUsed) => screener.connect(None),
                        Request::Connect(Target::Tab(tab)) => screener.connect(Some(tab)),
                        Request::Connect(Target::New) => {
                            let slot = make_blank(&mut self.tabs);
                            self.tabs.connect_new_chart(&screener, slot);
                        }
                        Request::Open(pick) => {
                            let remaining = if pick.how == How::NewTab {
                                Some(pick)
                            } else {
                                self.tabs.open_screened(ctx, &screener, pick)
                            };
                            if let Some(pick) = remaining {
                                let window = self.tabs.window_for_new_chart();
                                let id = self.tabs.allocate_id();
                                let ws = ChartWorkspace::new_for_watchlist(
                                    id,
                                    &pick.item,
                                    watchlist.clone(),
                                    book.clone(),
                                    coordinator.clone(),
                                    store.clone(),
                                    ctx,
                                );
                                self.tabs
                                    .register(TabSlot::new(TabContent::Chart(Box::new(ws))), window);
                                self.tabs.show(ctx, id);
                            }
                        }
                        Request::SecSettings => {}
                    }
                    self.tabs.drop_closed(ctx);
                }
                other => leftover.push(other),
            }
        }
        lock(&self.env.app_actions).extend(leftover);
    }

    fn find_screener(&self) -> Option<u64> {
        self.tabs
            .find(|content| matches!(content, TabContent::Screener(_)))
    }

    fn around_for(&self, tab: u64) -> super::super::screener::Surroundings {
        let is_screener = self.tabs.content(tab).is_some_and(|c| {
            c.lock()
                .is_ok_and(|c| matches!(&*c, TabContent::Screener(_)))
        });
        if is_screener && let Some(window_id) = self.tabs.window_of(tab) {
            self.tabs
                .shared()
                .note_screener_window(window_id, &self.env.screener);
            self.tabs
                .shared()
                .around_screener(window_id, &self.env.screener)
        } else {
            Default::default()
        }
    }

    fn find_news(&self) -> Option<u64> {
        self.tabs
            .find(|content| matches!(content, TabContent::News(_)))
    }

    fn save_shot(&mut self, screen: &mut Clicker, tab: u64, name: &str) {
        if crate::ui::render_tests::gallery_dir().is_none() {
            return;
        }
        let content = self.tabs.content(tab).unwrap();
        let around = self.around_for(tab);
        screen.save(name, &mut |ui| {
            show_tab(ui, &self.env, tab, &content, None, &around);
        });
    }

    fn select_tab(&self, tab: u64) {
        self.tabs.windows().select_tab(tab);
        self.tabs.shared().note_focused_tab(tab);
    }

    fn draw_tab(&mut self, screen: &mut Clicker, tab: u64) {
        let content = self.tabs.content(tab).unwrap();
        let around = self.around_for(tab);
        screen.frame(vec![], &mut |ui| {
            show_tab(ui, &self.env, tab, &content, None, &around);
        });
        self.drain(&screen.context());
        self.drain_screener(&screen.context());
    }

    fn click_in_tab(&mut self, screen: &mut Clicker, tab: u64, label: &str) {
        let content = self.tabs.content(tab).unwrap();
        let around = self.around_for(tab);
        screen.click(label, &mut |ui| {
            show_tab(ui, &self.env, tab, &content, None, &around);
        });
        self.drain(&screen.context());
        self.drain_screener(&screen.context());
    }

    fn click_rail_in_tab(&mut self, screen: &mut Clicker, tab: u64, label: &str) {
        let center = screen.rightmost_rect_of(label).center();
        let content = self.tabs.content(tab).unwrap();
        let around = self.around_for(tab);
        screen.click_at(center, &mut |ui| {
            show_tab(ui, &self.env, tab, &content, None, &around);
        });
        self.drain(&screen.context());
        self.drain_screener(&screen.context());
    }

    fn find_side_panel(&self, kind: Kind) -> Option<u64> {
        self.tabs
            .find(|content| matches!(content, TabContent::SidePanel(tab) if tab.kind() == kind))
    }

    fn with_chart<R>(&self, tab: u64, f: impl FnOnce(&mut ChartWorkspace) -> R) -> R {
        let content = self.tabs.content(tab).unwrap();
        let mut guard = content.lock().unwrap();
        let TabContent::Chart(ws) = &mut *guard else {
            panic!("tab {tab} is not a chart");
        };
        f(ws)
    }
}

#[test]
fn alerts_detaches_into_tab_window_merges_into_chart_window_redocks_and_repeats_twice() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(1).unwrap();

    // Repeat the full cycle twice: starting from blank tab (1), then chart tab (2).
    for (start_tab, other_tab) in [(1, 2), (2, 1)] {
        rig.select_tab(start_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Alerts");
        assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Alerts)));
        rig.draw_tab(&mut tab_screen, start_tab);

        // Detach: opens a dedicated TabWindow containing ONLY the Alerts tab (no blank tab).
        rig.click_in_tab(&mut tab_screen, start_tab, "Open in a window");
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Alerts)));
        let alerts_tab = rig.find_side_panel(Kind::Alerts).expect("Alerts tab");
        let alerts_win = rig.tabs.window_of(alerts_tab).unwrap();
        assert_ne!(alerts_win, main_window);
        assert_eq!(rig.tabs.windows().tabs_of(alerts_win), [alerts_tab]);
        assert!(rig.tabs.shared().is_page_window(alerts_win));

        // Drag/move Alerts tab into the chart window as a tab, then tear it back out.
        rig.tabs.windows().apply(
            alerts_win,
            vec![TabBarEvent::MoveToWindow {
                tab: alerts_tab,
                window: main_window,
            }],
        );
        assert_eq!(rig.tabs.window_of(alerts_tab), Some(main_window));
        assert!(rig.tabs.windows().tabs_of(main_window).contains(&alerts_tab));
        assert!(!rig.tabs.shared().is_page_window(main_window));

        // Switch source tabs while Alerts tab exists; it stays open and can redock in 1 click
        // even when merged inside the chart window!
        rig.select_tab(other_tab);
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.select_tab(alerts_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut panel_screen, alerts_tab);
        }
        rig.click_in_tab(&mut panel_screen, alerts_tab, "Dock in sidebar");
        assert_eq!(rig.find_side_panel(Kind::Alerts), None);
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Alerts)));

        // Detach again into its own TabWindow, then test right-rail reclaim (never stuck).
        rig.select_tab(other_tab);
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.click_in_tab(&mut tab_screen, other_tab, "Open in a window");
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Alerts)));
        assert!(rig.find_side_panel(Kind::Alerts).is_some());
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Alerts");
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Alerts)));
        assert_eq!(rig.find_side_panel(Kind::Alerts), None);
        // Clicking the rail icon again closes it cleanly.
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Alerts");
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Alerts)));

        // Detach, add a tab via `+` (turns off is_page_window), then close the Alerts tab via tab X.
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Alerts");
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.click_in_tab(&mut tab_screen, other_tab, "Open in a window");
        let alerts_tab = rig.find_side_panel(Kind::Alerts).expect("Alerts tab");
        let alerts_win = rig.tabs.window_of(alerts_tab).unwrap();
        assert!(rig.tabs.shared().is_page_window(alerts_win));
        rig.tabs.request_close(&tab_screen.context(), alerts_tab);
        rig.tabs.drop_closed(&tab_screen.context());
        assert_eq!(rig.find_side_panel(Kind::Alerts), None);
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Alerts)));
    }
}

#[test]
fn calendar_detaches_preserves_week_redocks_and_repeats_twice() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(1).unwrap();

    for (start_tab, other_tab) in [(1, 2), (2, 1)] {
        rig.select_tab(start_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Economic calendar");
        assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Calendar)));
        rig.draw_tab(&mut tab_screen, start_tab);
        rig.click_in_tab(&mut tab_screen, start_tab, "Next week");
        rig.click_in_tab(&mut tab_screen, start_tab, "Open in a window");
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Calendar)));

        let cal_tab = rig.find_side_panel(Kind::Calendar).expect("Calendar tab");
        let cal_win = rig.tabs.window_of(cal_tab).unwrap();
        assert_ne!(cal_win, main_window);
        assert_eq!(rig.tabs.windows().tabs_of(cal_win), [cal_tab]);
        assert!(rig.tabs.shared().is_page_window(cal_win));

        // Switch source tab, draw detached Calendar tab, then 1-click redock into active tab.
        rig.select_tab(other_tab);
        rig.draw_tab(&mut tab_screen, other_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut panel_screen, cal_tab);
        }
        rig.click_in_tab(&mut panel_screen, cal_tab, "Dock in sidebar");
        assert_eq!(rig.find_side_panel(Kind::Calendar), None);
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Calendar)));

        // Detach again and close via panel header X, then reopen via rail icon cleanly.
        rig.select_tab(other_tab);
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.click_in_tab(&mut tab_screen, other_tab, "Open in a window");
        let cal_tab = rig.find_side_panel(Kind::Calendar).expect("Calendar tab");
        for _ in 0..2 {
            rig.draw_tab(&mut panel_screen, cal_tab);
        }
        rig.click_in_tab(&mut panel_screen, cal_tab, "Close economic calendar");
        assert_eq!(rig.find_side_panel(Kind::Calendar), None);
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Calendar)));

        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Economic calendar");
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Calendar)));
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Economic calendar");
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Calendar)));
    }
}

#[test]
fn switching_to_tab_with_docked_alerts_or_calendar_keeps_detached_tab_windows() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    tab_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);

    rig.select_tab(1);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 1);
    }
    rig.click_rail_in_tab(&mut tab_screen, 1, "Alerts");
    rig.click_rail_in_tab(&mut tab_screen, 1, "Economic calendar");

    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "Alerts");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    rig.click_rail_in_tab(&mut tab_screen, 2, "Economic calendar");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    assert!(rig.find_side_panel(Kind::Alerts).is_some());
    assert!(rig.find_side_panel(Kind::Calendar).is_some());

    rig.select_tab(1);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 1);
    }
    assert!(rig.find_side_panel(Kind::Alerts).is_some());
    assert!(rig.find_side_panel(Kind::Calendar).is_some());
    assert!(rig.with_chart(1, |ws| ws.rail_tool_open(Tool::Alerts)));
    assert!(rig.with_chart(1, |ws| ws.rail_tool_open(Tool::Calendar)));
}

#[test]
fn object_tree_and_data_window_detach_clear_table_wanted_and_prune_on_tab_close() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(2).unwrap();

    // Object tree detach -> survive tab switch -> 1-click redock.
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "Object tree");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    assert!(!rig.with_chart(2, |ws| ws.rail_tool_open(Tool::Tree)));
    let tree_tab = rig.find_side_panel(Kind::ObjectTree { tab: 2 }).unwrap();
    rig.select_tab(1);
    for _ in 0..2 {
        rig.draw_tab(&mut panel_screen, tree_tab);
    }
    rig.click_in_tab(&mut panel_screen, tree_tab, "Dock in sidebar");
    assert_eq!(rig.find_side_panel(Kind::ObjectTree { tab: 2 }), None);
    assert!(rig.with_chart(2, |ws| ws.rail_tool_open(Tool::Tree)));
    rig.select_tab(2);
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_rail_in_tab(&mut tab_screen, 2, "Object tree");

    // Data window detach -> keeps table_wanted -> close on inactive tab clears table_wanted
    // without switching main_window away from tab 1.
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_rail_in_tab(&mut tab_screen, 2, "Data window");
    rig.draw_tab(&mut tab_screen, 2);
    assert!(rig.with_chart(2, |ws| ws.any_chart_table_wanted()));
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    rig.draw_tab(&mut tab_screen, 2);
    assert!(!rig.with_chart(2, |ws| ws.rail_tool_open(Tool::Data)));
    assert!(rig.with_chart(2, |ws| ws.any_chart_table_wanted()));
    let data_tab = rig.find_side_panel(Kind::DataWindow { tab: 2 }).unwrap();
    rig.select_tab(1);
    rig.tabs.request_close(&tab_screen.context(), data_tab);
    rig.tabs.drop_closed(&tab_screen.context());
    assert_eq!(rig.find_side_panel(Kind::DataWindow { tab: 2 }), None);
    assert_eq!(rig.tabs.windows().window(main_window).unwrap().active, 1);
    assert!(!rig.with_chart(2, |ws| ws.any_chart_table_wanted()));

    // Closing tab 2 automatically prunes bound side-panel tabs.
    rig.select_tab(2);
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_rail_in_tab(&mut tab_screen, 2, "Object tree");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    assert!(rig.find_side_panel(Kind::ObjectTree { tab: 2 }).is_some());
    rig.select_tab(1);
    rig.tabs.request_close(&tab_screen.context(), 2);
    rig.tabs.drop_closed(&tab_screen.context());
    assert_eq!(rig.find_side_panel(Kind::ObjectTree { tab: 2 }), None);
}

#[test]
fn news_docked_panel_open_in_window_uses_news_tab_window() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    tab_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), true);
    rig.select_tab(2);
    // Dock News beside chart 2, then click "Open in a window".
    rig.tabs.open_news(false, &tab_screen.context());
    rig.select_tab(3);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 3);
    }
    rig.click_in_tab(&mut tab_screen, 3, "Dock in sidebar");
    rig.drain_news(&tab_screen.context());
    assert!(lock(&rig.tabs.shared().news_dock).is_some());
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    assert!(lock(&rig.tabs.shared().news_dock).is_none());
    let actions = std::mem::take(&mut *lock(&rig.env.app_actions));
    assert!(actions.contains(&AppAction::OpenNews { window: true }));
    rig.tabs.open_news(true, &tab_screen.context());
    let news_win = rig.tabs.window_of(3).unwrap();
    assert_eq!(rig.tabs.windows().tabs_of(news_win), [3]);
    assert!(rig.tabs.shared().is_page_window(news_win));
}

#[test]
fn focusing_a_detached_side_panel_window_does_not_overwrite_saved_main_window_frame() {
    use crate::model::tab::saved_window::WindowState;

    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    tab_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(1).unwrap();

    // Establish main window's remembered frame at 1400x900.
    rig.tabs.windows().note_focused(main_window);
    rig.tabs.windows().publish_view(
        main_window,
        Some(egui::pos2(100.0, 100.0)),
        egui::vec2(1400.0, 900.0),
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 1_000);
    let before = rig
        .tabs
        .windows()
        .unsaved_frame(1_000, 0)
        .expect("main window frame recorded");
    assert_eq!(before.size, [1400.0, 900.0]);
    rig.tabs.windows().mark_saved(before.clone());

    // Detach Alerts into its own 460x680 TabWindow and focus it.
    rig.select_tab(1);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 1);
    }
    rig.click_rail_in_tab(&mut tab_screen, 1, "Alerts");
    rig.draw_tab(&mut tab_screen, 1);
    rig.click_in_tab(&mut tab_screen, 1, "Open in a window");
    let alerts_tab = rig.find_side_panel(Kind::Alerts).unwrap();
    let alerts_win = rig.tabs.window_of(alerts_tab).unwrap();
    rig.tabs.windows().note_focused(alerts_win);
    rig.tabs.windows().publish_view(
        alerts_win,
        Some(egui::pos2(300.0, 200.0)),
        INITIAL_WINDOW_SIZE,
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 5_000);

    // The narrow side-panel window must NOT overwrite the remembered main window frame.
    assert_eq!(rig.tabs.windows().unsaved_frame(5_000, 0), None);
}

#[test]
fn open_in_window_pops_an_existing_merged_side_panel_tab_back_into_its_own_window() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    tab_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(1).unwrap();

    // Detach Alerts from Tab 1, then merge its tab into Main Window.
    rig.select_tab(1);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 1);
    }
    rig.click_rail_in_tab(&mut tab_screen, 1, "Alerts");
    rig.draw_tab(&mut tab_screen, 1);
    rig.click_in_tab(&mut tab_screen, 1, "Open in a window");
    let alerts_tab = rig.find_side_panel(Kind::Alerts).unwrap();
    let first_win = rig.tabs.window_of(alerts_tab).unwrap();
    rig.tabs.windows().apply(
        first_win,
        vec![TabBarEvent::MoveToWindow {
            tab: alerts_tab,
            window: main_window,
        }],
    );
    assert_eq!(rig.tabs.window_of(alerts_tab), Some(main_window));
    assert!(rig.tabs.windows().tabs_of(main_window).len() > 1);

    // On Tab 2, open Alerts in sidebar (or have it already docked) and click "Open in a window".
    // Simulate Tab 2 already having Alerts docked when Alerts tab is merged in Main Window.
    rig.with_chart(2, |ws| ws.dock_alerts(Default::default()));
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");

    // Must pop the existing Alerts tab back out into its own TabWindow instead of leaving it merged.
    assert_eq!(rig.find_side_panel(Kind::Alerts), Some(alerts_tab));
    let popped_win = rig.tabs.window_of(alerts_tab).unwrap();
    assert_ne!(popped_win, main_window);
    assert_eq!(rig.tabs.windows().tabs_of(popped_win), [alerts_tab]);
    assert!(rig.tabs.shared().is_page_window(popped_win));
}

#[test]
fn settings_preview_stays_on_owning_windows_chart_when_another_window_is_focused() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    tab_screen.frame(vec![], &mut |_| {});
    let rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(1).unwrap();
    // Tab 2 is BTCUSDT chart; detach Tab 1 (blank) into Window B and focus Window B.
    rig.select_tab(2);
    rig.tabs
        .windows()
        .apply(main_window, vec![TabBarEvent::MoveToNewWindow(1)]);
    let blank_window = rig.tabs.window_of(1).unwrap();
    assert_ne!(blank_window, main_window);
    rig.tabs.windows().note_focused(blank_window);
    rig.tabs.shared().note_focused_tab(1);

    // Even while the blank window has global focus, Settings owned by `main_window`
    // still previews `main_window`'s active chart (BTCUSDT).
    let preview = crate::app::window::settings_preview(
        rig.tabs.shared(),
        &rig.env.quote_book,
        main_window,
    );
    assert!(
        preview.is_some(),
        "Settings owned by the chart window must keep its live preview when another window is focused"
    );
    // Meanwhile, a blank window with a non-chart focused tab falls back cleanly to None.
    assert!(
        crate::app::window::settings_preview(
            rig.tabs.shared(),
            &rig.env.quote_book,
            blank_window,
        )
        .is_none()
    );
}

#[test]
fn news_right_rail_toggles_sidebar_in_place_on_blank_and_chart_tabs() {
    use crate::service::work_queue::wait_until;
    use std::sync::atomic::Ordering;

    let mut screen = Clicker::new(egui::vec2(1200., 760.));
    screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&screen.context(), false);
    rig.news_feeds.world.key.store(true, Ordering::SeqCst);
    rig.news_feeds.world.connected.store(true, Ordering::SeqCst);
    let main_window = rig.tabs.window_of(1).unwrap();

    for (tab, shot_name) in [(1, "news-rail-blank-tab"), (2, "news-rail-chart-tab")] {
        let other = if tab == 1 { 2 } else { 1 };
        rig.select_tab(tab);
        for _ in 0..2 {
            rig.draw_tab(&mut screen, tab);
        }
        assert!(!rig.with_chart(tab, |ws| ws.rail_tool_open(Tool::News)));
        assert_eq!(rig.tabs.windows().tabs_of(main_window), [1, 2]);
        assert_eq!(rig.find_news(), None);

        // 1st click on right-rail News opens News sidebar in place without adding a strip tab.
        rig.click_rail_in_tab(&mut screen, tab, "News");
        rig.drain_news(&screen.context());
        for _ in 0..2 {
            rig.draw_tab(&mut screen, tab);
        }
        assert!(rig.tabs.shared().news_dock_open_in(tab));
        assert!(!rig.tabs.shared().news_dock_open_in(other));
        assert!(rig.with_chart(tab, |ws| ws.rail_tool_open(Tool::News)));
        assert_eq!(rig.tabs.windows().tabs_of(main_window), [1, 2]);
        assert_eq!(rig.find_news(), None, "no stray News tab in tab strip");
        assert_eq!(
            rig.tabs.windows().focused_tab(),
            Some(tab),
            "source tab stays active"
        );
        // News sidebar must sit INSIDE (left of) the right quick-access rail.
        let rail_x = screen.rightmost_rect_of("News").left();
        let panel_btn_x = screen.rect_of("Open in a window").right();
        assert!(
            panel_btn_x < rail_x,
            "News sidebar ({panel_btn_x}) must draw to the left of the right rail ({rail_x})"
        );
        let page_id = lock(&rig.tabs.shared().news_dock).unwrap().page;
        wait_until("synthetic news loads in sidebar", || {
            rig.news_feeds
                .host
                .snapshot(page_id)
                .is_some_and(|s| !s.page.rows.is_empty())
        });
        rig.draw_tab(&mut screen, tab);
        assert_eq!(rig.news_feeds.world.lines.load(Ordering::SeqCst), 1);
        rig.save_shot(&mut screen, tab, shot_name);

        // 2nd click on right-rail News closes the sidebar and clears the highlight.
        rig.click_rail_in_tab(&mut screen, tab, "News");
        rig.drain_news(&screen.context());
        rig.draw_tab(&mut screen, tab);
        assert!(!rig.tabs.shared().news_dock_open_in(tab));
        assert!(!rig.with_chart(tab, |ws| ws.rail_tool_open(Tool::News)));
        assert!(!rig.tabs.keep_news(&rig.news_feeds.host, crate::clock::now_ms()));
        assert!(!rig.news_feeds.host.is_awake());
        assert_eq!(rig.tabs.windows().tabs_of(main_window), [1, 2]);
        assert!(rig.with_chart(2, |ws| ws.tab_chart().is_some()), "chart intact");
    }
}

#[test]
fn news_sidebar_detaches_preserves_filters_redocks_in_one_click_and_repeats_twice() {
    use crate::model::news::{Action, Scope, Source};
    use crate::model::tab::saved_window::WindowState;
    use crate::service::work_queue::wait_until;
    use std::sync::atomic::Ordering;

    let disabled_feed = Source::Sec;
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut win_screen = Clicker::new(egui::vec2(560., 700.));
    tab_screen.frame(vec![], &mut |_| {});
    win_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    rig.news_feeds.world.key.store(true, Ordering::SeqCst);
    rig.news_feeds.world.connected.store(true, Ordering::SeqCst);
    let main_window = rig.tabs.window_of(1).unwrap();

    // Establish main window's saved frame so we can prove detached News window won't overwrite it.
    rig.tabs.windows().note_focused(main_window);
    rig.tabs.windows().publish_view(
        main_window,
        Some(egui::pos2(100.0, 100.0)),
        egui::vec2(1400.0, 900.0),
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 1_000);
    let saved = rig.tabs.windows().unsaved_frame(1_000, 0).unwrap();
    rig.tabs.windows().mark_saved(saved);

    // Open News sidebar from right rail on chart tab 2 and apply custom feed/filters.
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "News");
    rig.drain_news(&tab_screen.context());
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    let page_id = lock(&rig.tabs.shared().news_dock).unwrap().page;
    wait_until("initial news snapshot", || {
        rig.news_feeds.host.snapshot(page_id).is_some()
    });
    rig.news_feeds
        .host
        .act(page_id, Action::Scope(Scope::Watchlist));
    rig.news_feeds.host.act(page_id, Action::Unread(true));
    rig.news_feeds
        .host
        .act(page_id, Action::Source(disabled_feed.clone(), false));
    wait_until("filters reflected in snapshot", || {
        rig.news_feeds.host.snapshot(page_id).is_some_and(|s| {
            s.settings.scope == Scope::Watchlist
                && s.settings.unread
                && s.settings.disabled.contains(&disabled_feed)
        })
    });
    rig.draw_tab(&mut tab_screen, 2);

    // Detach via "Open in a window": clears rail highlight immediately, opens visible TabWindow.
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    assert!(!rig.tabs.shared().news_dock_open_in(2));
    assert!(!rig.with_chart(2, |ws| ws.rail_tool_open(Tool::News)));
    rig.drain_news(&tab_screen.context());
    let news_id = rig.find_news().expect("News tab opened");
    assert_eq!(news_id, page_id, "same NewsTab id promoted without churn");
    let news_win = rig.tabs.window_of(news_id).unwrap();
    assert_ne!(news_win, main_window);
    assert_eq!(rig.tabs.windows().tabs_of(news_win), [news_id]);
    assert!(rig.tabs.shared().is_page_window(news_win));
    assert!(
        rig.news_feeds.world.lines.load(Ordering::SeqCst) <= 1,
        "never duplicate feed subscriptions"
    );

    // Focusing the narrow News TabWindow must NOT overwrite remembered main window.frame.
    rig.tabs.windows().set_frame_excluded(vec![news_win]);
    rig.tabs.windows().note_focused(news_win);
    rig.tabs.windows().publish_view(
        news_win,
        Some(egui::pos2(300.0, 200.0)),
        egui::vec2(560.0, 700.0),
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 5_000);
    assert_eq!(rig.tabs.windows().unsaved_frame(5_000, 0), None);

    // Draw detached News TabWindow: same filters preserved, "Dock in sidebar" works in 1 click.
    for _ in 0..2 {
        rig.draw_tab(&mut win_screen, news_id);
    }
    rig.save_shot(&mut win_screen, news_id, "news-detached-window");
    let snap = rig.news_feeds.host.snapshot(news_id).unwrap();
    assert_eq!(snap.settings.scope, Scope::Watchlist);
    assert!(snap.settings.unread);
    assert!(snap.settings.disabled.contains(&disabled_feed));

    rig.click_in_tab(&mut win_screen, news_id, "Dock in sidebar");
    rig.drain_news(&tab_screen.context());
    assert_eq!(rig.find_news(), None, "standalone News window closed in 1 click");
    assert_eq!(rig.tabs.windows().snapshot().len(), 1);
    assert!(rig.tabs.shared().news_dock_open_in(2));
    rig.draw_tab(&mut tab_screen, 2);
    assert!(rig.with_chart(2, |ws| ws.rail_tool_open(Tool::News)));
    assert!(rig.news_feeds.world.lines.load(Ordering::SeqCst) <= 1);

    // Detach again, drag detached News tab into main chart window, then 1-click "Dock in sidebar".
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    rig.drain_news(&tab_screen.context());
    let news_id = rig.find_news().unwrap();
    let news_win = rig.tabs.window_of(news_id).unwrap();
    rig.tabs.windows().apply(
        news_win,
        vec![TabBarEvent::MoveToWindow {
            tab: news_id,
            window: main_window,
        }],
    );
    assert_eq!(rig.tabs.window_of(news_id), Some(main_window));
    rig.select_tab(news_id);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, news_id);
    }
    rig.click_in_tab(&mut tab_screen, news_id, "Dock in sidebar");
    rig.drain_news(&tab_screen.context());
    assert_eq!(rig.find_news(), None, "merged News tab docked cleanly");
    assert_eq!(rig.tabs.windows().tabs_of(main_window), [1, 2]);
    assert!(rig.tabs.shared().news_dock_open_in(2));
    assert!(rig.news_feeds.world.lines.load(Ordering::SeqCst) <= 1);

    // Detach -> switch source tabs -> close News window -> reopen twice (preserving settings).
    for cycle in 0..2 {
        let host_tab = if cycle == 0 { 2 } else { 1 };
        rig.select_tab(host_tab);
        if !rig.tabs.shared().news_dock_open_in(host_tab) {
            for _ in 0..2 {
                rig.draw_tab(&mut tab_screen, host_tab);
            }
            rig.click_rail_in_tab(&mut tab_screen, host_tab, "News");
            rig.drain_news(&tab_screen.context());
        }
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, host_tab);
        }
        let docked_id = lock(&rig.tabs.shared().news_dock).unwrap().page;
        wait_until("reopened sidebar preserves filters", || {
            rig.news_feeds.host.snapshot(docked_id).is_some_and(|s| {
                s.settings.scope == Scope::Watchlist
                    && s.settings.unread
                    && s.settings.disabled.contains(&disabled_feed)
            })
        });
        assert!(rig.news_feeds.world.lines.load(Ordering::SeqCst) <= 1);

        rig.click_in_tab(&mut tab_screen, host_tab, "Open in a window");
        rig.drain_news(&tab_screen.context());
        let detached_id = rig.find_news().unwrap();
        let detached_win = rig.tabs.window_of(detached_id).unwrap();
        assert_ne!(detached_win, main_window);

        // Switch source tabs while detached News window stays open & live.
        rig.select_tab(1);
        rig.draw_tab(&mut tab_screen, 1);
        rig.select_tab(2);
        rig.draw_tab(&mut tab_screen, 2);
        assert_eq!(rig.tabs.window_of(detached_id), Some(detached_win));
        rig.draw_tab(&mut win_screen, detached_id);

        // Close detached News window completely.
        rig.tabs.request_close(&win_screen.context(), detached_id);
        rig.tabs.drop_closed(&win_screen.context());
        assert_eq!(rig.find_news(), None);
        assert!(!rig.tabs.keep_news(&rig.news_feeds.host, crate::clock::now_ms()));
        assert!(!rig.news_feeds.host.is_running());
    }
}

#[test]
fn news_right_rail_reuses_existing_news_tab_in_same_or_other_window_without_duplicate_feeds() {
    use crate::model::news::Action;
    use crate::service::work_queue::wait_until;
    use std::sync::atomic::Ordering;

    let mut screen = Clicker::new(egui::vec2(1200., 760.));
    screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&screen.context(), false);
    rig.news_feeds.world.key.store(true, Ordering::SeqCst);
    rig.news_feeds.world.connected.store(true, Ordering::SeqCst);
    let main_window = rig.tabs.window_of(1).unwrap();

    // Case A: Explicit News tab already exists in the SAME window (inactive).
    rig.tabs.open_news(false, &screen.context());
    let news_id = rig.find_news().expect("explicit News tab preserved");
    assert_eq!(rig.tabs.window_of(news_id), Some(main_window));
    for _ in 0..2 {
        rig.draw_tab(&mut screen, news_id);
    }
    wait_until("explicit news tape", || {
        rig.news_feeds.world.lines.load(Ordering::SeqCst) == 1
    });
    rig.news_feeds.host.act(news_id, Action::Unread(true));
    wait_until("explicit news filters applied", || {
        rig.news_feeds
            .host
            .snapshot(news_id)
            .is_some_and(|s| s.settings.unread)
    });
    rig.draw_tab(&mut screen, news_id);

    // Switch to chart tab 2 and click News on the right rail: reuses same id & filters, 1 tape.
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut screen, 2);
    }
    rig.click_rail_in_tab(&mut screen, 2, "News");
    rig.drain_news(&screen.context());
    rig.draw_tab(&mut screen, 2);
    assert_eq!(lock(&rig.tabs.shared().news_dock).unwrap().page, news_id);
    assert!(rig.with_chart(2, |ws| ws.rail_tool_open(Tool::News)));
    assert_eq!(rig.news_feeds.world.lines.load(Ordering::SeqCst), 1);
    let snap = rig.news_feeds.host.snapshot(news_id).unwrap();
    assert!(snap.settings.unread);

    // Case B: Explicit News tab already exists in ANOTHER window (active).
    rig.tabs.open_news(true, &screen.context());
    assert_eq!(rig.find_news(), Some(news_id));
    let other_win = rig.tabs.window_of(news_id).unwrap();
    assert_ne!(other_win, main_window);
    assert!(!rig.tabs.shared().news_dock_open_in(2));

    // Focus blank tab 1 in main window and click News on right rail: reclaims cleanly, 1 tape.
    rig.select_tab(1);
    for _ in 0..2 {
        rig.draw_tab(&mut screen, 1);
    }
    rig.click_rail_in_tab(&mut screen, 1, "News");
    rig.drain_news(&screen.context());
    rig.draw_tab(&mut screen, 1);
    assert_eq!(rig.find_news(), None, "other window closed on reclaim");
    assert_eq!(rig.tabs.windows().snapshot().len(), 1);
    assert_eq!(lock(&rig.tabs.shared().news_dock).unwrap().page, news_id);
    assert!(rig.with_chart(1, |ws| ws.rail_tool_open(Tool::News)));
    assert_eq!(rig.news_feeds.world.lines.load(Ordering::SeqCst), 1);
    let snap = rig.news_feeds.host.snapshot(news_id).unwrap();
    assert!(snap.settings.unread);
}

#[test]
fn watchlist_detaches_into_tab_window_merges_redocks_and_repeats_twice() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(1).unwrap();
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT");
    {
        let mut store = lock(&rig.env.settings.watchlist);
        let fav = store.lists()[0].id;
        store
            .add_to_list(
                fav,
                WatchlistInstrument::from_market(DataSource::Binance, "BTCUSDT", "BTCUSDT"),
            )
            .unwrap();
        store
            .add_to_list(
                fav,
                WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT"),
            )
            .unwrap();
    }

    // Repeat the full cycle twice: starting from blank tab (1), then chart tab (2).
    for (start_tab, other_tab) in [(1, 2), (2, 1)] {
        rig.select_tab(start_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Watchlists");
        assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        assert_eq!(rig.env.quote_access.coordinator.subscriber_count(&btc), 1);

        // Detach: opens a dedicated TabWindow with ONLY the Watchlist tab (no blank tab),
        // clears right-rail highlight immediately, and releases source sidebar quote demand.
        rig.click_in_tab(&mut tab_screen, start_tab, "Open in a window");
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        assert!(
            !rig.env.quote_access.coordinator.has_subscriptions(),
            "source sidebar demand released immediately on detach"
        );
        let wl_tab = rig.find_side_panel(Kind::Watchlist).expect("Watchlist tab");
        let wl_win = rig.tabs.window_of(wl_tab).unwrap();
        assert_ne!(wl_win, main_window);
        assert_eq!(rig.tabs.windows().tabs_of(wl_win), [wl_tab]);
        assert!(rig.tabs.shared().is_page_window(wl_win));

        // Draw detached Watchlist window -> subscribes once (zero duplicates).
        for _ in 0..2 {
            rig.draw_tab(&mut panel_screen, wl_tab);
        }
        assert_eq!(rig.env.quote_access.coordinator.subscriber_count(&btc), 1);
        assert_eq!(rig.env.quote_access.coordinator.subscriber_count(&eth), 1);

        // Drag/merge Watchlist tab into the chart window, switch source tabs, then 1-click redock.
        rig.tabs.windows().apply(
            wl_win,
            vec![TabBarEvent::MoveToWindow {
                tab: wl_tab,
                window: main_window,
            }],
        );
        assert_eq!(rig.tabs.window_of(wl_tab), Some(main_window));
        assert!(!rig.tabs.shared().is_page_window(main_window));

        rig.select_tab(other_tab);
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.select_tab(wl_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut panel_screen, wl_tab);
        }
        rig.click_in_tab(&mut panel_screen, wl_tab, "Dock in sidebar");
        assert_eq!(rig.find_side_panel(Kind::Watchlist), None);
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        rig.select_tab(other_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, other_tab);
        }
        assert_eq!(rig.env.quote_access.coordinator.subscriber_count(&btc), 1);

        // Detach again, then test 1-click right-rail reclaim (never stuck).
        rig.click_in_tab(&mut tab_screen, other_tab, "Open in a window");
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        assert!(rig.find_side_panel(Kind::Watchlist).is_some());
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Watchlists");
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        assert_eq!(rig.find_side_panel(Kind::Watchlist), None);

        // Close sidebar -> releases subscriptions.
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Watchlists");
        rig.draw_tab(&mut tab_screen, other_tab);
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        assert!(!rig.env.quote_access.coordinator.has_subscriptions());

        // Detach, draw, then close detached tab via tab X -> releases all quote subscriptions.
        rig.click_rail_in_tab(&mut tab_screen, other_tab, "Watchlists");
        rig.draw_tab(&mut tab_screen, other_tab);
        rig.click_in_tab(&mut tab_screen, other_tab, "Open in a window");
        let wl_tab = rig.find_side_panel(Kind::Watchlist).expect("Watchlist tab");
        rig.draw_tab(&mut panel_screen, wl_tab);
        assert!(rig.env.quote_access.coordinator.has_subscriptions());
        rig.tabs.request_close(&tab_screen.context(), wl_tab);
        rig.tabs.drop_closed(&tab_screen.context());
        assert_eq!(rig.find_side_panel(Kind::Watchlist), None);
        assert!(!rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Watchlist)));
        assert!(
            !rig.env.quote_access.coordinator.has_subscriptions(),
            "closing detached Watchlist must release quote subscriptions"
        );
    }
}

#[test]
fn watchlist_edits_list_switch_sort_details_favorites_and_picker_stay_live_across_detach_and_dock() {
    use crate::model::watchlist::{WatchlistSort, WatchlistSortKey};

    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);

    let (fav_id, tech_id, msft_entry) = {
        let mut store = lock(&rig.env.settings.watchlist);
        let fav = store.lists()[0].id;
        store
            .add_to_list(
                fav,
                WatchlistInstrument::from_market(DataSource::Binance, "BTCUSDT", "BTCUSDT"),
            )
            .unwrap();
        let tech = store.create_list("Tech", None).unwrap();
        store
            .add_to_list(
                tech,
                WatchlistInstrument::from_market(DataSource::Binance, "SOLUSDT", "SOLUSDT"),
            )
            .unwrap();
        let eth_item =
            WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT");
        let msft = eth_item.id;
        store.add_to_list(tech, eth_item).unwrap();
        store
            .set_sort(
                tech,
                WatchlistSort {
                    key: WatchlistSortKey::Symbol,
                    ascending: true,
                },
            )
            .unwrap();
        (fav, tech, msft)
    };

    // Tab 1 stays on Favorites; Tab 2 selects Tech, hides details, then detaches.
    rig.select_tab(2);
    rig.with_chart(2, |ws| {
        ws.dock_watchlist({
            let mut pane = crate::workspace::WatchlistPane::default();
            pane.restore_selected_list(Some(tech_id));
            pane.set_shows_detail(false);
            pane
        });
    });
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    let wl_tab = rig.find_side_panel(Kind::Watchlist).unwrap();
    for _ in 0..2 {
        rig.draw_tab(&mut panel_screen, wl_tab);
    }

    // Verify detached Watchlist kept exact list ID ("Tech") and shows_detail=false.
    {
        let content = rig.tabs.content(wl_tab).unwrap();
        let guard = content.lock().unwrap();
        let TabContent::SidePanel(panel) = &*guard else {
            panic!("expected side panel");
        };
        assert_eq!(panel.detached_watchlist_state(), Some((2, Some(tech_id), false)));
    }

    // Click "+" Add Symbol in detached Watchlist: must pin `tech_id`, NEVER silently retarget Favorites!
    rig.click_in_tab(&mut panel_screen, wl_tab, "Add Symbol");
    {
        let content = rig.tabs.content(wl_tab).unwrap();
        let mut guard = content.lock().unwrap();
        let TabContent::SidePanel(panel) = &mut *guard else {
            panic!("expected side panel");
        };
        let State::Watchlist(wl) = &mut panel.state else {
            panic!("expected watchlist");
        };
        assert_eq!(wl.pane.picker_target(), Some(tech_id));
        assert!(wl.picker.as_ref().is_some_and(|p| p.is_open()));
        let added = WatchlistInstrument::from_market(DataSource::Binance, "ADAUSDT", "ADAUSDT");
        wl.pane
            .add_to_picker_target(&rig.env.settings.watchlist, added)
            .unwrap()
            .unwrap();
        wl.picker.as_mut().unwrap().close();
    }
    {
        let store = lock(&rig.env.settings.watchlist);
        let fav = store.lists().iter().find(|l| l.id == fav_id).unwrap();
        let tech = store.lists().iter().find(|l| l.id == tech_id).unwrap();
        assert!(
            !fav.contains(&InstrumentId::new(DataSource::Binance, "ADAUSDT")),
            "picker must never silently retarget Favorites"
        );
        assert!(tech.contains(&InstrumentId::new(DataSource::Binance, "ADAUSDT")));
    }

    // Live edits on Favorites & Tech (add/remove/reorder) via WatchlistStore stay shared with zero copies.
    {
        let mut store = lock(&rig.env.settings.watchlist);
        store
            .add_to_list(
                fav_id,
                WatchlistInstrument::from_market(DataSource::Binance, "DOGEUSDT", "DOGEUSDT"),
            )
            .unwrap();
        store.remove_entry(tech_id, msft_entry).unwrap();
        store
            .set_sort(tech_id, WatchlistSort::MANUAL)
            .unwrap();
        let entries: Vec<_> = store
            .lists()
            .iter()
            .find(|l| l.id == tech_id)
            .unwrap()
            .instruments()
            .map(|i| i.id)
            .collect();
        assert_eq!(entries.len(), 2);
        store.move_entries(tech_id, &[entries[1]], Some(entries[0])).unwrap();
    }

    // Dock back in 1 click -> chart tab receives the same live Tech list, detail toggle, and order.
    for _ in 0..2 {
        rig.draw_tab(&mut panel_screen, wl_tab);
    }
    rig.click_in_tab(&mut panel_screen, wl_tab, "Dock in sidebar");
    assert_eq!(rig.find_side_panel(Kind::Watchlist), None);
    assert_eq!(rig.with_chart(2, |ws| ws.selected_watchlist()), Some(tech_id));
    let persisted = rig.with_chart(2, |ws| ws.persisted());
    assert!(persisted.watchlist_visible);
    assert!(!persisted.watchlist_shows_detail);
    assert_eq!(persisted.watchlist_selected_list, Some(tech_id));
    let tech_symbols: Vec<_> = lock(&rig.env.settings.watchlist)
        .lists()
        .iter()
        .find(|l| l.id == tech_id)
        .unwrap()
        .instruments()
        .map(|i| i.instrument.symbol.clone())
        .collect();
    assert_eq!(tech_symbols, vec!["ADAUSDT", "SOLUSDT"]);
}

#[test]
fn watchlist_detached_opens_symbol_in_chart_tab_when_source_exists_and_when_closed() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(2).unwrap();

    let eth = WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT");
    let sol = WatchlistInstrument::from_market(DataSource::Binance, "SOLUSDT", "SOLUSDT");
    {
        let mut store = lock(&rig.env.settings.watchlist);
        let fav = store.lists()[0].id;
        store.add_to_list(fav, eth.clone()).unwrap();
        store.add_to_list(fav, sol.clone()).unwrap();
    }

    // Open Watchlist on chart tab 2 and detach it.
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "Watchlists");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    let wl_tab = rig.find_side_panel(Kind::Watchlist).unwrap();
    let wl_win = rig.tabs.window_of(wl_tab).unwrap();
    rig.tabs.windows().note_focused(wl_win);
    rig.tabs.shared().note_focused_tab(wl_tab);
    for _ in 0..2 {
        rig.draw_tab(&mut panel_screen, wl_tab);
    }

    // (a) Source chart tab 2 exists & is visible: Open updates tab 2 WITHOUT moving Watchlist window;
    //     OpenInNewTab opens in main_window (never polluting the standalone 460x680 Watchlist window!).
    lock(&rig.env.app_actions).push(AppAction::WatchlistOpen {
        panel_tab: wl_tab,
        source_tab: 2,
        item: eth.clone(),
        how: WatchlistOpenHow::FocusedChart,
    });
    assert!(rig.drain_watchlist(&tab_screen.context()).is_empty());
    assert_eq!(
        rig.with_chart(2, |ws| ws.focused_instrument()),
        Some(eth.instrument.clone())
    );
    assert_eq!(rig.tabs.windows().tabs_of(wl_win), [wl_tab]);

    lock(&rig.env.app_actions).push(AppAction::WatchlistOpen {
        panel_tab: wl_tab,
        source_tab: 2,
        item: sol.clone(),
        how: WatchlistOpenHow::NewTab,
    });
    assert!(rig.drain_watchlist(&tab_screen.context()).is_empty());
    assert_eq!(
        rig.tabs.windows().tabs_of(wl_win),
        [wl_tab],
        "standalone Watchlist window must not be polluted by Open in New Tab"
    );
    let main_tabs = rig.tabs.windows().tabs_of(main_window);
    assert_eq!(main_tabs.len(), 3);
    let new_chart_tab = *main_tabs.last().unwrap();
    assert_eq!(
        rig.with_chart(new_chart_tab, |ws| ws.focused_instrument()),
        Some(sol.instrument.clone())
    );

    // (b) Close source chart tab 2 & new_chart_tab: detached Watchlist survives (not bound/pruned),
    //     and opening a symbol targets surviving blank tab 1.
    rig.tabs.request_close_tabs(&tab_screen.context(), &[2, new_chart_tab]);
    rig.tabs.drop_closed(&tab_screen.context());
    assert_eq!(rig.find_side_panel(Kind::Watchlist), Some(wl_tab));
    lock(&rig.env.app_actions).push(AppAction::WatchlistOpen {
        panel_tab: wl_tab,
        source_tab: 2,
        item: sol.clone(),
        how: WatchlistOpenHow::FocusedChart,
    });
    rig.drain_watchlist(&tab_screen.context());
    assert_eq!(
        rig.with_chart(1, |ws| ws.focused_instrument()),
        Some(sol.instrument.clone())
    );

    // (c) Close ALL chart tabs (tab 1 too): Watchlist remains open, and opening a symbol spawns
    //     a new full-sized chart tab in its own window (not inside Watchlist's narrow window).
    rig.tabs.request_close(&tab_screen.context(), 1);
    rig.tabs.drop_closed(&tab_screen.context());
    assert_eq!(rig.find_side_panel(Kind::Watchlist), Some(wl_tab));
    assert_eq!(rig.tabs.windows().snapshot().len(), 1);
    // Docking with 0 chart tabs keeps the Watchlist tab intact (no crash or lost state).
    rig.click_in_tab(&mut panel_screen, wl_tab, "Dock in sidebar");
    assert_eq!(rig.find_side_panel(Kind::Watchlist), Some(wl_tab));

    lock(&rig.env.app_actions).push(AppAction::WatchlistOpen {
        panel_tab: wl_tab,
        source_tab: 2,
        item: eth.clone(),
        how: WatchlistOpenHow::FocusedChart,
    });
    rig.drain_watchlist(&tab_screen.context());
    assert_eq!(rig.tabs.windows().snapshot().len(), 2);
    assert_eq!(rig.tabs.windows().tabs_of(wl_win), [wl_tab]);
    let spawned_chart = rig
        .tabs
        .find(|c| matches!(c, TabContent::Chart(_)))
        .expect("new chart tab spawned");
    assert_eq!(
        rig.with_chart(spawned_chart, |ws| ws.focused_instrument()),
        Some(eth.instrument)
    );
}

#[test]
fn watchlist_detached_preserves_window_frame_and_keyboard_browsing_focus() {
    use crate::model::tab::saved_window::WindowState;

    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let main_window = rig.tabs.window_of(2).unwrap();

    let (btc_entry, eth_entry) = {
        let mut store = lock(&rig.env.settings.watchlist);
        let fav = store.lists()[0].id;
        let btc_item =
            WatchlistInstrument::from_market(DataSource::Binance, "BTCUSDT", "BTCUSDT");
        let eth_item =
            WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT");
        let (a, b) = (btc_item.id, eth_item.id);
        store.add_to_list(fav, btc_item).unwrap();
        store.add_to_list(fav, eth_item).unwrap();
        (a, b)
    };

    // Remember main window frame at 1400x900.
    rig.tabs.windows().note_focused(main_window);
    rig.tabs.windows().publish_view(
        main_window,
        Some(egui::pos2(100.0, 100.0)),
        egui::vec2(1400.0, 900.0),
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 1_000);
    let before = rig.tabs.windows().unsaved_frame(1_000, 0).unwrap();
    rig.tabs.windows().mark_saved(before);

    // Detach Watchlist and focus its narrow window.
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "Watchlists");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    let wl_tab = rig.find_side_panel(Kind::Watchlist).unwrap();
    let wl_win = rig.tabs.window_of(wl_tab).unwrap();
    rig.tabs.windows().note_focused(wl_win);
    rig.tabs.windows().publish_view(
        wl_win,
        Some(egui::pos2(300.0, 200.0)),
        INITIAL_WINDOW_SIZE,
        WindowState::Normal,
    );
    rig.tabs.windows().note_views(&Default::default(), 5_000);
    assert_eq!(
        rig.tabs.windows().unsaved_frame(5_000, 0),
        None,
        "narrow detached Watchlist window must not overwrite saved main window frame"
    );

    // Draw detached Watchlist, verify keyboard ArrowDown moves selection from BTC to ETH and
    // emits WatchlistOpen without losing keyboard focus.
    for _ in 0..2 {
        rig.draw_tab(&mut panel_screen, wl_tab);
    }
    {
        let content = rig.tabs.content(wl_tab).unwrap();
        let guard = content.lock().unwrap();
        let TabContent::SidePanel(panel) = &*guard else {
            panic!("expected side panel");
        };
        let State::Watchlist(wl) = &panel.state else {
            panic!("expected watchlist");
        };
        assert_eq!(wl.pane.selected_entry(), Some(btc_entry));
    }
    let content = rig.tabs.content(wl_tab).unwrap();
    let around = Default::default();
    panel_screen.press_key(egui::Key::ArrowDown, &mut |ui| {
        show_tab(ui, &rig.env, wl_tab, &content, None, &around);
    });
    {
        let guard = content.lock().unwrap();
        let TabContent::SidePanel(panel) = &*guard else {
            panic!("expected side panel");
        };
        let State::Watchlist(wl) = &panel.state else {
            panic!("expected watchlist");
        };
        assert_eq!(wl.pane.selected_entry(), Some(eth_entry));
    }
    assert!(rig.drain_watchlist(&tab_screen.context()).is_empty());
    assert_eq!(
        rig.with_chart(2, |ws| ws.focused_instrument()),
        Some(InstrumentId::new(DataSource::Binance, "ETHUSDT"))
    );
}

#[test]
fn watchlist_header_layouts_and_offscreen_shots_at_narrow_and_normal_widths() {
    use crate::host::sidebar;
    use crate::ui::watchlist::appearance::Look;

    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    tab_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let fav_id = {
        let mut store = lock(&rig.env.settings.watchlist);
        let fav = store.lists()[0].id;
        for sym in ["BTCUSDT", "ETHUSDT", "SOLUSDT", "ADAUSDT"] {
            store
                .add_to_list(
                    fav,
                    WatchlistInstrument::from_market(DataSource::Binance, sym, sym),
                )
                .unwrap();
        }
        fav
    };

    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "Watchlists");

    // Docked sidebar at true minimum (200), narrow (220, 300), and normal (360) panel widths.
    for width in [200_u16, 220, 300, 360] {
        {
            let db = lock(&rig.env.store);
            let before = sidebar::load(&db).unwrap();
            let mut next = before.clone();
            next.set_width(Some(fav_id), width);
            let _ = Look::preset(crate::ui::watchlist::appearance::Density::Compact);
            sidebar::save(&db, &before, &next).unwrap();
        }
        for _ in 0..3 {
            rig.draw_tab(&mut tab_screen, 2);
        }
        let selector = tab_screen.rect_of("Watchlist: Favorites");
        let open_btn = tab_screen.rect_of("Open in a window");
        let add_btn = tab_screen.rect_of("Add Symbol");
        let opts_btn = tab_screen.rect_of("Watchlist options");
        assert!(
            selector.right() <= add_btn.left() + 0.5
                && add_btn.right() <= opts_btn.left()
                && opts_btn.right() <= open_btn.left() + 1.0,
            "header selector/icons must not overlap at width {width}: selector={selector:?} add={add_btn:?} opts={opts_btn:?} open={open_btn:?}"
        );
        rig.save_shot(&mut tab_screen, 2, &format!("watchlist-docked-{width}"));
    }

    // Detach and capture detached Watchlist window at 360x680 and 460x680.
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    let wl_tab = rig.find_side_panel(Kind::Watchlist).unwrap();
    for width in [360_f32, 460.0] {
        let mut win_screen = Clicker::new(egui::vec2(width, 680.));
        win_screen.frame(vec![], &mut |_| {});
        for _ in 0..3 {
            rig.draw_tab(&mut win_screen, wl_tab);
        }
        let dock_btn = win_screen.rect_of("Dock in sidebar");
        let opts_btn = win_screen.rect_of("Watchlist options");
        assert!(
            opts_btn.right() <= dock_btn.left() + 1.0,
            "detached header icons must not overlap at width {width}: opts={opts_btn:?} dock={dock_btn:?}"
        );
        rig.save_shot(
            &mut win_screen,
            wl_tab,
            &format!("watchlist-detached-{}", width as u16),
        );
    }
}

#[test]
fn add_to_watchlist_shortcut_targets_reclaimed_detached_list_not_stale_shell() {
    let mut tab_screen = Clicker::new(egui::vec2(1200., 760.));
    let mut panel_screen = Clicker::new(egui::vec2(460., 680.));
    tab_screen.frame(vec![], &mut |_| {});
    panel_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    let (fav_id, tech_id) = {
        let mut store = lock(&rig.env.settings.watchlist);
        let fav = store.lists()[0].id;
        let tech = store.create_list("Tech", None).unwrap();
        (fav, tech)
    };

    // Tab 2 shows BTCUSDT chart and starts Watchlist on Favorites, then detaches.
    rig.select_tab(2);
    for _ in 0..2 {
        rig.draw_tab(&mut tab_screen, 2);
    }
    rig.click_rail_in_tab(&mut tab_screen, 2, "Watchlists");
    rig.draw_tab(&mut tab_screen, 2);
    rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
    let wl_tab = rig.find_side_panel(Kind::Watchlist).unwrap();
    assert!(rig.tabs.shared().watchlist_detached());

    // Switch the detached Watchlist window to "Tech" (leaving Tab 2's hidden shell on Favorites).
    {
        let content = rig.tabs.content(wl_tab).unwrap();
        let mut guard = content.lock().unwrap();
        let TabContent::SidePanel(panel) = &mut *guard else {
            panic!("expected side panel");
        };
        let State::Watchlist(wl) = &mut panel.state else {
            panic!("expected watchlist");
        };
        wl.pane.restore_selected_list(Some(tech_id));
    }
    rig.draw_tab(&mut panel_screen, wl_tab);

    // Focus Tab 2 and press Alt+W (ADD_TO_WATCHLIST): must reclaim "Tech" first and add BTCUSDT
    // to "Tech", NOT the stale "Favorites" shell!
    rig.draw_tab(&mut tab_screen, 2);
    let alt_w = vec![
        egui::Event::Key {
            key: egui::Key::W,
            physical_key: Some(egui::Key::W),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        },
        egui::Event::Key {
            key: egui::Key::W,
            physical_key: Some(egui::Key::W),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        },
    ];
    let content = rig.tabs.content(2).unwrap();
    let around = Default::default();
    tab_screen.frame(alt_w, &mut |ui| {
        show_tab(ui, &rig.env, 2, &content, None, &around);
    });
    rig.drain(&tab_screen.context());

    assert_eq!(rig.find_side_panel(Kind::Watchlist), None);
    assert!(!rig.tabs.shared().watchlist_detached());
    assert!(rig.with_chart(2, |ws| ws.rail_tool_open(Tool::Watchlist)));
    assert_eq!(rig.with_chart(2, |ws| ws.selected_watchlist()), Some(tech_id));
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let store = lock(&rig.env.settings.watchlist);
    let fav = store.lists().iter().find(|l| l.id == fav_id).unwrap();
    let tech = store.lists().iter().find(|l| l.id == tech_id).unwrap();
    assert!(
        tech.contains(&btc),
        "ADD_TO_WATCHLIST must add focused chart to the reclaimed detached list (Tech)"
    );
    assert!(
        !fav.contains(&btc),
        "ADD_TO_WATCHLIST must NOT silently add to the stale Favorites shell"
    );
}

fn synthetic_screener_rows(tickers: &[&str]) -> Vec<local_charts_market_core::screener::Row> {
    use local_charts_market_core::Kline;
    use local_charts_market_core::screener::{Candidate, Cap, Metrics, Row};
    let day = 86_400_000;
    tickers
        .iter()
        .enumerate()
        .map(|(n, ticker)| {
            let slope = 0.06 + n as f64 * 0.015;
            let bars: Vec<_> = (1..=260)
                .map(|i| {
                    let close = 35.0 + n as f64 * 19.0 + slope * i as f64;
                    Kline {
                        open_time: i * day,
                        close_time: (i + 1) * day - 1,
                        open: close - 0.4,
                        close: close + ((i * 7 + n as i64 * 3) % 11) as f64 * 0.09 - 0.4,
                        high: close + 1.1,
                        low: close - 0.9,
                        volume: 950_000.0 + ((i * 37) % 23) as f64 * 75_000.0,
                    }
                })
                .collect();
            Row {
                stock: Candidate {
                    ticker: (*ticker).into(),
                    name: format!("{ticker} Inc."),
                    cap: Cap::AtLeast(450.0 + n as f64 * 220.0),
                },
                data: Metrics::calculate(&bars, 6).unwrap(),
                extended: Default::default(),
            }
        })
        .collect()
}

#[test]
fn screener_right_rail_toggles_detaches_merges_reclaims_and_reopens_twice() {
    use crate::model::tab::saved_window::{SavedWindow, WindowMode, WindowState};
    use crate::model::tab::windows::WindowClose;
    use local_charts_market_core::screener::Preset;

    let mut tab_screen = Clicker::new(egui::vec2(1280., 780.));
    let mut win_screen = Clicker::new(egui::vec2(560., 720.));
    tab_screen.frame(vec![], &mut |_| {});
    win_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    // Keep watchlist hidden so Screener has full sidebar room.
    for tab in [1, 2] {
        rig.with_chart(tab, |ws| {
            if ws.rail_tool_open(Tool::Watchlist) {
                ws.launch_tool_for_test(Tool::Watchlist);
            }
        });
    }

    let main_win = rig.tabs.windows().snapshot()[0].0.id;
    let initial_frame = SavedWindow {
        position: Some([80.0, 60.0]),
        size: [1440.0, 900.0],
        mode: WindowMode::Normal,
        screens: Default::default(),
    };
    rig.tabs.windows().seed_saved(initial_frame);
    rig.tabs.windows().publish_view(
        main_win,
        Some(egui::pos2(80.0, 60.0)),
        egui::vec2(1440.0, 900.0),
        WindowState::Normal,
    );

    // Seed synthetic filters & results.
    rig.env.screener.test_edit_prefs(|prefs| {
        prefs.preset = Preset::Breakout;
        let mut filters = prefs.filters();
        filters.price = 30.0;
        prefs.set_filters(filters);
    });
    rig.env
        .screener
        .test_seed_rows(synthetic_screener_rows(&["NVDA", "AMD", "PLTR", "AVGO"]));
    let expected_prefs = rig.env.screener.test_prefs();

    // Test both blank tab (1) and chart tab (2).
    for start_tab in [1_u64, 2_u64] {
        let other_tab = if start_tab == 1 { 2 } else { 1 };
        rig.select_tab(start_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));

        // 1. Right rail opens Screener sidebar in place; clicking again closes it.
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Stock screener");
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
        assert_eq!(rig.find_screener(), None, "no extra tab created");
        assert_eq!(rig.tabs.windows().snapshot().len(), 1);

        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Stock screener");
        rig.draw_tab(&mut tab_screen, start_tab);
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
        assert_eq!(rig.env.screener.test_prefs(), expected_prefs);

        // 2. Open again -> click "Open in a window": visible dedicated TabWindow, no extra blank
        //    tab, is_page_window == true, window.frame untouched, rail highlight cleared.
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Stock screener");
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        rig.click_in_tab(&mut tab_screen, start_tab, "Open in a window");
        let scr_tab = rig.find_screener().expect("detached Screener tab");
        let windows = rig.tabs.windows().snapshot();
        assert_eq!(windows.len(), 2);
        let scr_win = windows[1].0.id;
        assert_eq!(windows[1].0.tabs, vec![scr_tab], "no extra blank tab");
        assert!(rig.tabs.shared().is_page_window(scr_win));
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
        assert_eq!(rig.env.screener.test_prefs(), expected_prefs);
        assert_eq!(
            rig.env.screener.test_row_tickers(),
            vec!["NVDA", "AMD", "PLTR", "AVGO"]
        );

        // Narrow detached Screener window must NOT clobber window.frame.
        rig.tabs.windows().note_focused(scr_win);
        rig.tabs.windows().publish_view(
            scr_win,
            Some(egui::pos2(420.0, 140.0)),
            egui::vec2(560.0, 720.0),
            WindowState::Normal,
        );
        rig.tabs.windows().note_views(&Default::default(), 5_000);
        assert_eq!(rig.tabs.windows().unsaved_frame(5_000, 0), None);

        // Switching tabs in main window leaves detached Screener window open.
        rig.select_tab(other_tab);
        rig.draw_tab(&mut tab_screen, other_tab);
        assert_eq!(rig.find_screener(), Some(scr_tab));
        assert_eq!(rig.tabs.windows().snapshot().len(), 2);

        // 3. One-click "Dock in sidebar" from standalone detached window returns to sidebar.
        for _ in 0..2 {
            rig.draw_tab(&mut win_screen, scr_tab);
        }
        rig.click_in_tab(&mut win_screen, scr_tab, "Dock in sidebar");
        assert_eq!(rig.find_screener(), None);
        assert_eq!(rig.tabs.windows().snapshot().len(), 1);
        assert!(rig.with_chart(other_tab, |ws| ws.rail_tool_open(Tool::Screener)));
        assert_eq!(rig.env.screener.test_prefs(), expected_prefs);

        // 4. Detach again, drag Screener tab into main chart window, switch tabs, 1-click Dock.
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, other_tab);
        }
        rig.click_in_tab(&mut tab_screen, other_tab, "Open in a window");
        let scr_tab = rig.find_screener().expect("re-detached");
        let scr_win = rig.tabs.window_of(scr_tab).unwrap();
        rig.tabs.windows().apply(
            scr_win,
            vec![TabBarEvent::MoveToWindow {
                tab: scr_tab,
                window: main_win,
            }],
        );
        assert_eq!(rig.tabs.windows().snapshot().len(), 1);
        rig.select_tab(start_tab);
        rig.draw_tab(&mut tab_screen, start_tab);
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
        rig.select_tab(scr_tab);
        for _ in 0..2 {
            rig.draw_tab(&mut win_screen, scr_tab);
        }
        rig.click_in_tab(&mut win_screen, scr_tab, "Dock in sidebar");
        assert_eq!(rig.find_screener(), None);
        assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
        assert_eq!(rig.env.screener.test_prefs(), expected_prefs);

        // 5. Detach again, reclaim in 1 click via right rail.
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, start_tab);
        }
        rig.click_in_tab(&mut tab_screen, start_tab, "Open in a window");
        assert!(rig.find_screener().is_some());
        rig.draw_tab(&mut tab_screen, start_tab);
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Stock screener");
        assert_eq!(rig.find_screener(), None);
        assert_eq!(rig.tabs.windows().snapshot().len(), 1);
        assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));

        // 6. Close detached window and reopen twice cleanly.
        for _ in 0..2 {
            for _ in 0..2 {
                rig.draw_tab(&mut tab_screen, start_tab);
            }
            rig.click_in_tab(&mut tab_screen, start_tab, "Open in a window");
            let scr_tab = rig.find_screener().expect("detached");
            let scr_win = rig.tabs.window_of(scr_tab).unwrap();
            assert_eq!(
                rig.tabs.windows().close_window(scr_win),
                WindowClose::CloseTabs
            );
            rig.tabs.request_close(&tab_screen.context(), scr_tab);
            rig.tabs.drop_closed(&tab_screen.context());
            assert_eq!(rig.find_screener(), None);
            assert_eq!(rig.tabs.windows().snapshot().len(), 1);
            assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
            // Right rail reopens Screener sidebar in place (not a window!).
            rig.draw_tab(&mut tab_screen, start_tab);
            rig.click_rail_in_tab(&mut tab_screen, start_tab, "Stock screener");
            assert_eq!(rig.find_screener(), None);
            assert!(rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
            assert_eq!(rig.env.screener.test_prefs(), expected_prefs);
        }
        // Cleanly close sidebar before next loop iteration.
        rig.click_rail_in_tab(&mut tab_screen, start_tab, "Stock screener");
        assert!(!rig.with_chart(start_tab, |ws| ws.rail_tool_open(Tool::Screener)));
    }
}

#[test]
fn screener_toolbar_tab_source_chart_close_and_result_open_preserve_filters() {
    use local_charts_market_core::screener::Preset;

    let mut tab_screen = Clicker::new(egui::vec2(1280., 780.));
    let mut win_screen = Clicker::new(egui::vec2(560., 720.));
    tab_screen.frame(vec![], &mut |_| {});
    win_screen.frame(vec![], &mut |_| {});
    let mut rig = Rig::new(&tab_screen.context(), false);
    for tab in [1, 2] {
        rig.with_chart(tab, |ws| {
            if ws.rail_tool_open(Tool::Watchlist) {
                ws.launch_tool_for_test(Tool::Watchlist);
            }
        });
    }

    rig.env.screener.test_edit_prefs(|prefs| {
        prefs.preset = Preset::Leaders;
        let mut filters = prefs.filters();
        filters.price = 40.0;
        prefs.set_filters(filters);
    });
    rig.env
        .screener
        .test_seed_rows(synthetic_screener_rows(&["NVDA", "AMD", "PLTR"]));
    let expected_prefs = rig.env.screener.test_prefs();

    // Open Screener tab from Chart Tab 2 via top-toolbar Screener action (distinct from right rail).
    rig.select_tab(2);
    rig.draw_tab(&mut tab_screen, 2);
    let req = rig.with_chart(2, |ws| ws.open_screener_tab_for_test()).unwrap();
    lock(&rig.env.app_actions).push(AppAction::Screener(req));
    rig.drain_screener(&tab_screen.context());

    let scr_tab = rig.find_screener().expect("toolbar opens Screener tab");
    assert_eq!(rig.tabs.windows().snapshot().len(), 1, "tab in same window");
    assert!(!rig.with_chart(2, |ws| ws.rail_tool_open(Tool::Screener)));
    assert_eq!(rig.env.screener.test_prefs(), expected_prefs);

    // Double-click / open a Screener result in the Screener tab -> loads into source chart Tab 2.
    let pick = crate::workspace::screener::Pick {
        item: WatchlistInstrument::from_market(DataSource::Ibkr, "PLTR", "PLTR"),
        how: crate::workspace::screener::How::Show,
    };
    lock(&rig.env.app_actions).push(AppAction::Screener(
        crate::workspace::screener::Request::Open(pick),
    ));
    rig.drain_screener(&tab_screen.context());
    assert_eq!(
        rig.with_chart(2, |ws| ws.focused_instrument()),
        Some(InstrumentId::new(DataSource::Ibkr, "PLTR"))
    );

    // Detach Screener tab into standalone window, then close source chart Tab 2.
    rig.select_tab(scr_tab);
    for _ in 0..2 {
        rig.draw_tab(&mut win_screen, scr_tab);
    }
    rig.click_in_tab(&mut win_screen, scr_tab, "Move the screener to a window of its own");
    assert_eq!(rig.tabs.windows().snapshot().len(), 2);
    rig.tabs.request_close(&tab_screen.context(), 2);
    rig.tabs.drop_closed(&tab_screen.context());
    assert!(rig.tabs.content(2).is_none());
    assert_eq!(rig.env.screener.test_prefs(), expected_prefs);

    // Opening a Screener result after source tab closed falls back cleanly to Tab 1.
    let pick = crate::workspace::screener::Pick {
        item: WatchlistInstrument::from_market(DataSource::Ibkr, "AMD", "AMD"),
        how: crate::workspace::screener::How::Show,
    };
    lock(&rig.env.app_actions).push(AppAction::Screener(
        crate::workspace::screener::Request::Open(pick),
    ));
    rig.drain_screener(&tab_screen.context());
    assert_eq!(
        rig.with_chart(1, |ws| ws.focused_instrument()),
        Some(InstrumentId::new(DataSource::Ibkr, "AMD"))
    );

    // Close ALL chart tabs, then 1-click "Dock in sidebar": creates a blank chart tab cleanly
    // without crashing or losing filters.
    rig.tabs.request_close(&tab_screen.context(), 1);
    rig.tabs.drop_closed(&tab_screen.context());
    assert_eq!(rig.tabs.windows().snapshot().len(), 1);
    for _ in 0..2 {
        rig.draw_tab(&mut win_screen, scr_tab);
    }
    rig.click_in_tab(&mut win_screen, scr_tab, "Dock in sidebar");
    assert_eq!(rig.find_screener(), None);
    let windows = rig.tabs.windows().snapshot();
    assert_eq!(windows.len(), 1);
    let [fresh_tab] = windows[0].0.tabs[..] else {
        panic!("expected one fresh chart tab: {:?}", windows[0].0.tabs);
    };
    assert!(rig.env.screener.docked_in(fresh_tab));
    assert_eq!(rig.env.screener.test_prefs(), expected_prefs);
}

#[test]
fn screener_header_layouts_and_offscreen_shots_at_narrow_and_normal_widths() {
    use crate::ui::theme::{self, AppTheme};

    let _restore = theme::RestoreDefaultTheme;
    for (look, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut tab_screen = Clicker::new(egui::vec2(1280., 780.));
        theme::install(&tab_screen.context(), app_theme);
        tab_screen.frame(vec![], &mut |_| {});
        let mut rig = Rig::new(&tab_screen.context(), false);
        rig.with_chart(2, |ws| {
            if ws.rail_tool_open(Tool::Watchlist) {
                ws.launch_tool_for_test(Tool::Watchlist);
            }
        });
        rig.env.screener.test_seed_rows(synthetic_screener_rows(&[
            "NVDA", "AMD", "PLTR", "AVGO", "MSFT", "META", "TSLA", "CRWD",
        ]));

        rig.select_tab(2);
        for _ in 0..2 {
            rig.draw_tab(&mut tab_screen, 2);
        }
        rig.click_rail_in_tab(&mut tab_screen, 2, "Stock screener");

        for width in [360.0_f32, 520.0] {
            rig.env.screener.set_width(width);
            for _ in 0..3 {
                rig.draw_tab(&mut tab_screen, 2);
            }
            let close = tab_screen.rect_of("Close");
            let more = tab_screen.rect_of("More");
            let open_win = tab_screen.rect_of("Open in a window");
            let open_tab = tab_screen.rect_of("Open in its own tab");
            let run = tab_screen.rect_of("Refresh");
            assert!(
                run.right() <= open_tab.left() + 0.5
                    && open_tab.right() <= open_win.left() + 0.5
                    && open_win.right() <= more.left() + 0.5
                    && more.right() <= close.left() + 0.5,
                "docked Screener header controls overlapped at {width} ({look}): run={run:?} tab={open_tab:?} win={open_win:?} more={more:?} close={close:?}"
            );
            rig.save_shot(
                &mut tab_screen,
                2,
                &format!("screener-docked-{}-{look}", width as u16),
            );
        }

        // Detach into dedicated window and capture 560x720 offscreen PNG.
        rig.click_in_tab(&mut tab_screen, 2, "Open in a window");
        let scr_tab = rig.find_screener().expect("detached screener");
        let mut win_screen = Clicker::new(egui::vec2(560., 720.));
        theme::install(&win_screen.context(), app_theme);
        win_screen.frame(vec![], &mut |_| {});
        for _ in 0..3 {
            rig.draw_tab(&mut win_screen, scr_tab);
        }
        let target_btn = win_screen.rect_of("Choose the chart tab that a result opens in");
        let to_tab = win_screen.rect_of("Move the screener to a tab of the main window");
        let dock_btn = win_screen.rect_of("Dock in sidebar");
        assert!(
            target_btn.right() <= to_tab.left() + 0.5 && to_tab.right() <= dock_btn.left() + 0.5,
            "detached Screener bar controls overlapped ({look}): target={target_btn:?} to_tab={to_tab:?} dock={dock_btn:?}"
        );
        rig.save_shot(&mut win_screen, scr_tab, &format!("screener-window-560-{look}"));
    }
}

