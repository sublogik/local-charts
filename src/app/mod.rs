/// How long the window must hold still before its frame is written: a drag changes it every tick.
const WINDOW_FRAME_SETTLE_MS: u64 = 1_000;

mod alert;
mod background;
mod commands;
mod financials;
mod mcp;
mod news;
mod panels;
mod personal;
mod pine;
mod screener;
mod session;
mod side_panel;
mod tabs;
mod window;

use crate::app::alert::AlertCoordinator;
use crate::app::mcp::McpState;
use crate::app::screener::ScreenerTab;
use crate::app::session::PersistedSpecialTab;
use crate::app::session::PersistedSpecialTabKind;
use crate::app::session::PersistedTab;
use crate::app::session::SessionState;
use crate::app::session::{keep_one_screener, next_tab_id};
use crate::app::tabs::TabContent;
use crate::app::tabs::TabSlot;
use crate::app::tabs::TabState;
use crate::clock::now_ms;
use crate::host::alert::AlertHost;
use crate::host::app_theme::AppThemeHost;
use crate::host::editor_theme::EditorThemeHost;
use crate::host::paper::PaperHost;
use crate::host::pine::subscription::PineSubscriptionHost;
use crate::host::portfolio::PortfolioHost;
use crate::host::portfolio::card::PortfolioCardEnv;
use crate::host::settings::SettingsHost;
use crate::host::settings::forms::SharedForms;
use crate::host::setup::SetupAssistant;
use crate::host::snapshot::SnapshotHost;
use crate::host::tab::link::TabLinkHost;
use crate::host::tab::title::TabTitleHost;
use crate::host::tab::window::TabWindowHost;
use crate::host::update::UpdateHost;
use crate::model::alert::AlertState;

use crate::model::tab::saved_window::{self, SavedWindow};
use crate::model::watchlist::WatchlistInstrument;
use crate::native_bridge;
use crate::pine_studio::PineStudio;
use crate::service::alert::macos_notifications::{self, Notifier};
use crate::service::fx::FxRateService;
use crate::service::portfolio::quotes::PortfolioQuoteFeed;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use crate::ui::account::AccountTab;
use crate::ui::portfolio::tab::PortfolioTab;
use crate::workspace::ChartWorkspace;
use crate::workspace::screener::Screener;
use eframe::egui;
use local_charts_market_core::Timeframe;
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
enum AppAction {
    /// An import added Pine scripts to the library.
    ScriptsImported,
    /// Quit, after asking about unsaved scripts.
    Quit,
    /// Quit, after asking about unsaved scripts, and open the app again.
    Restart,
    /// A Pine Studio answered the "save changes?" question a quit raised.
    QuitDecided {
        proceed: bool,
    },
    OpenPortfolio,
    /// A page of the person's IBKR account.
    OpenAccount(crate::ui::account::Page),
    /// The News page, or its own window for it.
    OpenNews {
        window: bool,
    },
    /// Toggle the right-rail News sidebar on `tab` in place.
    ToggleNewsDock {
        tab: u64,
    },
    /// Dock an existing News tab (`page`) into `chart`'s sidebar in one click.
    DockNews {
        page: u64,
        chart: u64,
    },
    /// Promote the sidebar-backed News panel into a News tab in `chart`'s window.
    OpenNewsTab {
        chart: u64,
    },
    ReadNews(crate::model::news::StoryTarget),
    /// The card for Finnhub's key in Settings.
    OpenFinnhubSettings,
    /// The slots of a tab ask to move, close or show something.
    Panel {
        tab: u64,
        request: crate::workspace::panel::Request,
    },
    /// The stock screener goes somewhere, or shows a row on a chart.
    Screener(crate::workspace::screener::Request),
    OpenPine,
    NewEditor {
        window: bool,
    },
    FocusEditor(u64),
    /// Open the Pine Studio on the source of a Pine logs message.
    OpenPineSource(crate::model::pine::logs_view::SourceTarget),
    /// The Setup Assistant's "Choose What to Import": the import, started past its welcome.
    ChooseTradingViewImport,
    /// Open the Setup Assistant (Settings ▸ About), in the window the person last worked in.
    OpenSetupAssistant,
    /// Open Settings in the focused tab window.
    OpenSettings,
    /// Open Settings on the Alpaca page.
    OpenAlpacaSettings,
    OpenStockSettings(local_charts_market_core::DataSource),
    OpenSecSettings,
    OpenDesktopUpdates,
    /// Open Settings on the Oanda page.
    OpenOandaSettings,
    /// Open Settings on the Tiingo page.
    OpenTiingoSettings,
    /// Open Settings on the Bitpanda page.
    OpenBitpandaSettings,
    /// Open Settings on the Twelve Data page.
    OpenTwelveDataSettings,
    OpenBrokerSettings,
    /// Open Settings on the AI Assistant page.
    OpenAiSettings,
    /// Settings ▸ Graphics saved new present prefs; apply on the next root frame.
    ApplyGraphics(crate::graphics::prefs::GraphicsPrefs),
    /// Open Settings on the Snapshots page.
    OpenSnapshotSettings,
    OpenShortcutSettings,
    OpenSyncSettings,
    /// Open Settings on the Pine Studio page, where the editor's themes are.
    OpenEditorThemeSettings,
    OpenAlerts,
    ShowAlertCenter(crate::ui::alert::center::Destination),
    /// "Edit alert" on the card of a price alert that fired.
    EditPriceAlert(crate::model::alert::AlertId),
    AlertFromCard {
        event_id: u64,
        snooze: bool,
    },
    /// Show a stock's financials.
    OpenFinancials(
        local_charts_market_core::InstrumentId,
        Option<crate::ui::fundamentals::financials::Place>,
    ),
    /// The price-alert sheet in a chart window saved an alert.
    SavePriceAlert {
        alert: Box<crate::model::alert::PriceAlert>,
        baseline: Option<f64>,
    },
    /// The price-alert sheet's "Add in Settings".
    OpenWebhookSettings,
    /// A chart's alert line was paused or resumed.
    SetAlertState {
        id: crate::model::alert::AlertId,
        state: AlertState,
    },
    /// Delete only the definition shown in the chart or its alert editor.
    DeleteAlert(Box<crate::model::alert::PriceAlert>),
    /// A chart's alert line was dragged to a new level.
    MoveAlert {
        alert: Box<crate::model::alert::PriceAlert>,
        baseline: Option<f64>,
    },
    OpenWatchlistInNewTab(WatchlistInstrument),
    /// A detached Watchlist tab asked to open a market in a chart tab.
    WatchlistOpen {
        panel_tab: u64,
        source_tab: u64,
        item: WatchlistInstrument,
        how: side_panel::WatchlistOpenHow,
    },
    /// A detached Watchlist tab asked to create a price alert for a market.
    CreateWatchlistAlert {
        panel_tab: u64,
        source_tab: u64,
        item: WatchlistInstrument,
    },
    /// Add a Pine script to the focused chart (the Pine Studio's "Add to Chart").
    AddPineScript {
        update: bool,
        script_id: Option<String>,
        name: String,
        source: String,
    },
    SavePineAlert(Box<crate::model::alert::pine::PineAlertSubscription>),
    OpenPineAlertChart {
        symbol_key: String,
        timeframe: String,
    },
}

pub struct LocalChartsApp {
    preload: crate::ui::chart::symbol_picker::feeds::Preload,
    tabs: TabState,
    store: SharedStore,
    watchlist: Arc<Mutex<WatchlistStore>>,
    quote_book: WatchlistQuoteBook,
    quote_coordinator: WatchlistQuoteCoordinator,
    portfolio_quotes: PortfolioQuoteFeed,
    /// How portfolio cards on chart grids reach the portfolios.
    card_env: PortfolioCardEnv,
    portfolio: Arc<Mutex<PortfolioHost>>,
    /// The one stock screener, wherever it is shown.
    screener: Screener,
    paper: Arc<Mutex<PaperHost>>,
    /// Live broker connections, shared by every window (never reachable from MCP or scripts).
    broker_host: Arc<crate::host::broker::BrokerHost>,
    /// The venues the user trades on (paper and each connected broker), shared by every window and
    /// Settings: the one owner of a venue's lifecycle.
    trading_hub: Arc<crate::host::trading::TradingHub>,
    settings_host: Arc<Mutex<SettingsHost>>,
    /// What the user chose about chart snapshots, shared by every window and Settings.
    snapshots: SnapshotHost,
    /// The forced-liquidation feed every window's panel reads.
    liquidations: crate::host::liquidation::LiquidationHost,
    /// The Financials window.
    financials: financials::FinancialsWindow,
    /// Pending detach/reclaim/dock/close transitions for detached side-panel tabs.
    side_panels: side_panel::SidePanelQueue,
    /// Corporate events for every window's stock charts; absent without a cache folder.
    fundamentals: Option<crate::host::fundamentals::FundamentalsHost>,
    /// Economic releases for every window's charts.
    calendar: crate::host::calendar::CalendarHost,
    account: crate::host::account::AccountHost,
    news: crate::host::news::NewsHost,
    news_seen: news::Seen,
    /// What of the account the windows have drawn.
    account_seen: (u64, u64),
    /// The taker-flow feed every window's panel reads.
    taker_flow: crate::host::taker_flow::TakerFlowHost,
    /// The order-book feeds, one per market a panel is looking at.
    depth: crate::host::depth::DepthHost,
    /// The editor's themes and typography, shared by every window and Settings.
    app_themes: AppThemeHost,
    editor_themes: EditorThemeHost,
    editor_tabs: crate::pine_studio::Editors,
    /// The MCP server, the questions its clients raise, and what the app remembers between
    /// their requests.
    mcp: McpState,
    /// The user's own phone, reading charts from this computer.
    link: crate::host::link::LinkHost,
    /// Price and script alerts: the host, the runtime, FX rates, the Alerts window, the banner.
    alerts: AlertCoordinator,
    pine_host: Arc<Mutex<PineSubscriptionHost>>,
    _pine_worker: crate::host::alert::pine_worker::PineWorker,
    check_legacy_alerts: bool,
    /// Looks for a newer release on a schedule; the tab bar and Settings ▸ About draw it.
    updates: UpdateHost,
    /// The Setup Assistant: asks about keys and accounts the first time, and when a step is new.
    setup: SetupAssistant,
    /// Set by Settings' Restart: open the app again when it exits, so a choice that applies at
    /// startup takes effect. Cleared when the quit is called off.
    reopen_on_exit: bool,
    /// iCloud Sync: applies other Macs' changes and carries out the Settings page's requests.
    sync: crate::host::sync::SyncHost,
    /// The Pine Studio's library as last seen by sync, to notice a save.
    script_signature: u64,
    notifier: Arc<dyn Notifier>,
    actions: Arc<Mutex<Vec<AppAction>>>,
    /// What the sleeping panels of every tab keep.
    larder: crate::workspace::panel::SharedLarder,
    session: SessionState,
    /// Present / backend prefs from Settings ▸ Graphics; applied to the surface each logic frame.
    graphics_prefs: crate::graphics::prefs::GraphicsPrefs,
}

impl LocalChartsApp {
    pub fn new(
        creation: &eframe::CreationContext<'_>,
        store: SharedStore,
        sync_factory: Option<Arc<dyn crate::sync::transport::TransportFactory>>,
    ) -> Self {
        // The saved theme is worn before anything is drawn.
        let loaded_themes = lock(&store).load_app_themes();
        let mode = loaded_themes.mode;
        let app_themes = AppThemeHost::new(loaded_themes);
        crate::ui::theme::install(&creation.egui_ctx, mode);
        app_themes.attach(&creation.egui_ctx);
        crate::ui::kit::window_text::install(&creation.egui_ctx);
        crate::ui::window::digits::install(&creation.egui_ctx);
        egui_extras::install_image_loaders(&creation.egui_ctx);
        crate::service::annotation::asset_host::install(
            &creation.egui_ctx,
            crate::service::annotation::asset_host::AssetHost::new(store.clone()),
        );
        crate::service::cache::control::launch(&creation.egui_ctx);
        crate::ui::kit::logo_loader::install(&creation.egui_ctx);
        crate::service::archive::set_enabled(
            store
                .lock()
                .ok()
                .and_then(|store| store.setting(crate::service::archive::SETTING_KEY))
                .unwrap_or(false),
        );
        crate::service::archive::launch();
        if let Ok(store) = store.lock() {
            if crate::paths::PERSONAL {
                personal::initial_settings(&store, crate::paths::IBKR_START);
                crate::service::work_queue::submit(|| {
                    for &source in crate::model::screener::SOURCES {
                        crate::service::keychain::api_keys::sample_key(source);
                    }
                });
            }
            crate::ui::shortcut::custom::install(
                store
                    .setting(crate::model::shortcuts::SETTING)
                    .unwrap_or_default(),
            );
            crate::service::ibkr::load(&store);
        }
        background::adopt_script_favorites(&store);
        // Before the tabs are restored: their charts take the scripts as the library has them.
        if let Some(mut scripts) = crate::store::scripts::ScriptStore::default_location() {
            let _ = scripts.all_scripts();
        }
        native_bridge::install(&creation.egui_ctx);
        if crate::ui::window::chrome::rounded_corners()
            && let Some(render_state) = creation.wgpu_render_state.as_ref()
        {
            crate::ui::window::corners::install(render_state);
        }

        let watchlist = Arc::new(Mutex::new(WatchlistStore::new(store.clone())));
        let quote_book = WatchlistQuoteBook::default();
        let repaint_ctx = creation.egui_ctx.clone();
        let quote_coordinator = WatchlistQuoteCoordinator::new(
            quote_book.clone(),
            Arc::new(move || repaint_ctx.request_repaint()),
        );
        crate::ui::chart::symbol_picker::install_quotes(
            &creation.egui_ctx,
            crate::service::watchlist_quotes::QuoteAccess {
                book: quote_book.clone(),
                coordinator: quote_coordinator.clone(),
            },
        );
        let fx_rates = Arc::new(FxRateService::live(
            crate::service::cache::disk::global().directory(crate::service::cache::disk::Kind::Fx),
        ));
        let portfolio_repaint = creation.egui_ctx.clone();
        let portfolio_quotes = PortfolioQuoteFeed::new(
            quote_book.clone(),
            quote_coordinator.clone(),
            fx_rates.clone(),
            Arc::new(move || portfolio_repaint.request_repaint()),
        );

        let portfolio = Arc::new(Mutex::new(PortfolioHost::load(store.clone())));
        let paper = Arc::new(Mutex::new(PaperHost::load(store.clone())));
        // Live trading: shared by every window, outside the paper lock. A broker with saved
        // credentials connects now (on its own thread), so an account is live when it is wanted.
        let broker_host = crate::host::broker::BrokerHost::production(store.clone());
        broker_host.attach(&creation.egui_ctx);
        // The venues the user chose: connects every saved key and each chosen broker that needs none.
        let trading_hub = crate::host::trading::TradingHub::new(
            broker_host.clone(),
            paper.clone(),
            Some(store.clone()),
        );
        trading_hub.connect_enabled();
        let snapshots = SnapshotHost::load(store.clone());
        {
            // The secure storage is asked off the window's thread; a window that showed "checking"
            // is drawn again when it answers.
            let repaint = creation.egui_ctx.clone();
            snapshots
                .secrets()
                .set_on_ready(Arc::new(move || repaint.request_repaint()));
        }
        let tab_title_host = TabTitleHost::load(store.clone());
        let tab_link_host = TabLinkHost::load(store.clone());
        let editor_themes = {
            let loaded = lock(&store).load_editor_themes();
            let repaint = creation.egui_ctx.clone();
            let catalog = crate::service::editor_theme::fonts::FontCatalog::start(
                crate::service::editor_theme::fonts::system_font_dirs(),
                move || repaint.request_repaint(),
            );
            let host = EditorThemeHost::new(loaded, catalog);
            host.attach(&creation.egui_ctx);
            host
        };
        let updates = UpdateHost::load(&store);
        let graphics_prefs = store
            .lock()
            .ok()
            .map(|store| crate::host::settings::graphics::load(&store))
            .unwrap_or_default();
        let forms = SharedForms::default();
        let account = crate::host::account::AccountHost::new(
            store.clone(),
            crate::service::ibkr::account_reader((&creation.egui_ctx).into()),
            (&creation.egui_ctx).into(),
        );
        forms.attach_account(account.clone());
        let news = crate::host::news::NewsHost::new(store.clone(), (&creation.egui_ctx).into());
        let settings_host = Arc::new(Mutex::new(SettingsHost::new(
            forms.clone(),
            snapshots.clone(),
            editor_themes.clone(),
            app_themes.clone(),
            tab_title_host.clone(),
        )));
        if let Some(state) = creation.wgpu_render_state.as_ref() {
            let info = state.adapter.get_info();
            let adapter = if info.name.is_empty() {
                format!("{:?}", info.device_type)
            } else {
                info.name.clone()
            };
            let backend = format!("{:?}", info.backend);
            if let Ok(mut host) = settings_host.lock() {
                host.set_graphics_info(adapter, backend, graphics_prefs.backend);
            }
        }
        let mcp = {
            let ctx = creation.egui_ctx.clone();
            McpState::load(
                store.clone(),
                Arc::new(move || ctx.request_repaint()),
                crate::mcp::state::QuoteAccess {
                    book: quote_book.clone(),
                    coordinator: quote_coordinator.clone(),
                },
            )
        };
        let link = {
            // Its work is done in the main window's frame, whichever window asked for it.
            let ctx = creation.egui_ctx.clone();
            crate::host::link::LinkHost::load(
                store.clone(),
                crate::service::notify::Notify::new(move || {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }),
            )
        };
        let alert_host = {
            let store = lock(&store);
            AlertHost::load(&store, now_ms())
        };
        let pine_host = Arc::new(Mutex::new({
            let store = lock(&store);
            PineSubscriptionHost::load(&store)
        }));
        let sync = {
            let ctx = creation.egui_ctx.clone();
            let sync_settings = Arc::clone(&settings_host);
            let backups = crate::paths::data_dir().map(|dir| dir.join("SyncBackups"));
            crate::host::sync::SyncHost::for_app(
                store.clone(),
                sync_factory,
                crate::store::scripts::ScriptStore::default_location(),
                backups,
                // The sync page lives in the Settings overlay inside its owning tab window:
                // waking only the root leaves that page showing stale state until the mouse moves.
                Arc::new(move || {
                    ctx.request_repaint();
                    if let Some(owner) = sync_settings.lock().ok().and_then(|host| host.owner()) {
                        crate::host::repaint_live(&ctx, TabWindowHost::viewport_id(owner));
                    }
                }),
            )
        };
        if sync.is_device_sync() {
            link.attach_workspace(Arc::new(sync.clone()));
        }
        let setup = SetupAssistant::new(
            store.clone(),
            forms,
            sync.clone(),
            link.clone(),
            &creation.egui_ctx,
        );
        let actions = Arc::new(Mutex::new(Vec::new()));
        creation
            .egui_ctx
            .add_plugin(commands::RestartShortcut(Arc::clone(&actions)));
        let notifier = macos_notifications::default_notifier();
        let alerts = AlertCoordinator::new(
            alert_host,
            Arc::clone(&notifier),
            Arc::clone(&fx_rates),
            !lock(&pine_host).subscriptions().is_empty(),
        );
        let pine_worker = crate::host::alert::pine_worker::PineWorker::start(
            store.clone(),
            notifier.clone(),
            Some(pine_host.clone()),
        );

        let (mut saved_tabs, saved_next_id) = {
            let store = lock(&store);
            (
                store.documents::<PersistedTab>("tab"),
                store.setting::<u64>("session.next_id").unwrap_or(2),
            )
        };

        if crate::paths::IBKR_START && saved_tabs.is_empty() {
            let mut tab = personal::desk();
            if let PersistedTab::Chart(layout) = &mut tab {
                let store = lock(&store);
                for chart in &mut layout.charts {
                    crate::workspace::preferred_studies(&store, chart);
                }
            }
            saved_tabs.push(tab);
        }
        let desktop = panels::stored_desktop(&lock(&store), &saved_tabs);
        // Rows a newer version wrote stay in the table untouched; see `UnknownTab`.
        let next_id = next_tab_id(saved_next_id, &saved_tabs);
        let (kept, mut saved_tabs): (Vec<_>, Vec<_>) = saved_tabs
            .into_iter()
            .partition(|tab| matches!(tab, PersistedTab::Unknown(_)));

        let screener = Screener::restore(
            store.clone(),
            Arc::clone(&watchlist),
            keep_one_screener(&mut saved_tabs),
        );
        let editor_tabs = crate::pine_studio::Editors::default();
        let (slots, next_id) = if saved_tabs.is_empty() {
            let (first_id, next_id) = if kept.iter().any(|tab| tab.id() == 1) {
                (next_id, next_id + 1)
            } else {
                (1, next_id)
            };
            (
                vec![TabSlot::new(TabContent::Chart(Box::new(
                    ChartWorkspace::empty(
                        first_id,
                        Timeframe::DAY_1,
                        Arc::clone(&watchlist),
                        quote_book.clone(),
                        quote_coordinator.clone(),
                        store.clone(),
                    ),
                )))],
                next_id,
            )
        } else {
            let mut has_portfolio = false;
            let restore = |workspace| {
                TabSlot::new(TabContent::Chart(Box::new(ChartWorkspace::restored(
                    workspace,
                    Arc::clone(&watchlist),
                    quote_book.clone(),
                    quote_coordinator.clone(),
                    store.clone(),
                    &creation.egui_ctx,
                ))))
            };
            let tabs = saved_tabs
                .into_iter()
                .filter_map(|saved| match saved {
                    PersistedTab::Chart(workspace) => Some(restore(*workspace)),
                    PersistedTab::Panels(tab) => Some(restore(tab.into_workspace())),
                    PersistedTab::Special(PersistedSpecialTab {
                        id,
                        kind: PersistedSpecialTabKind::Portfolio,
                        ..
                    }) if !has_portfolio => {
                        has_portfolio = true;
                        Some(TabSlot::new(TabContent::Portfolio(Box::new(
                            PortfolioTab::new(id, portfolio_quotes.clone()),
                        ))))
                    }
                    PersistedTab::Special(PersistedSpecialTab {
                        id,
                        kind: PersistedSpecialTabKind::Pine,
                        editor,
                        ..
                    }) => {
                        let studio = PineStudio::new(id, store.clone(), editor_themes.clone())
                            .in_tabs(&editor_tabs, editor);
                        Some(TabSlot::new(TabContent::Pine(Box::new(studio))))
                    }
                    PersistedTab::Special(PersistedSpecialTab {
                        id,
                        kind: PersistedSpecialTabKind::Screener,
                        ..
                    }) => {
                        let tab = ScreenerTab::new(id, screener.clone());
                        Some(TabSlot::new(TabContent::Screener(Box::new(tab))))
                    }
                    PersistedTab::Special(PersistedSpecialTab {
                        id,
                        kind: PersistedSpecialTabKind::News,
                        news,
                        ..
                    }) => Some(news::slot(id, &news.unwrap_or_default())),
                    PersistedTab::Special(PersistedSpecialTab { id, kind, .. }) => {
                        let tab = AccountTab::new(id, kind.account_page()?);
                        Some(TabSlot::new(TabContent::Account(Box::new(tab))))
                    }
                    PersistedTab::Unknown(_) => None,
                })
                .collect();
            (tabs, next_id)
        };

        let work_area = native_bridge::main_work_area().map(|[x, y, width, height]| {
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, height))
        });
        // Where the user left the window, if that still fits these displays.
        let saved_window = lock(&store).setting::<SavedWindow>(saved_window::KEY);
        let windows = TabWindowHost::restore_desktop(
            slots.iter().map(TabSlot::id),
            desktop,
            saved_window,
            &native_bridge::screen_layout(),
            work_area,
        );
        let tabs = TabState::restore(slots, next_id, windows, tab_title_host, tab_link_host);
        tabs.resume_last_chart(&screener);
        let sec_contact = lock(&store)
            .setting::<String>(crate::service::fundamentals::CONTACT_KEY)
            .unwrap_or_default();
        let fundamentals =
            crate::host::fundamentals::FundamentalsHost::start(&creation.egui_ctx, &sec_contact);
        if let Some(fundamentals) = &fundamentals {
            mcp.attach_fundamentals(fundamentals);
        }
        Self {
            preload: Default::default(),
            tabs,
            store,
            watchlist,
            quote_book,
            quote_coordinator,
            card_env: PortfolioCardEnv::new(Arc::clone(&portfolio), portfolio_quotes.clone()),
            portfolio_quotes,
            portfolio,
            screener,
            paper,
            broker_host,
            trading_hub,
            settings_host,
            snapshots,
            liquidations: crate::host::liquidation::LiquidationHost::default(),
            fundamentals,
            calendar: Default::default(),
            account,
            account_seen: Default::default(),
            news,
            news_seen: Default::default(),
            financials: Default::default(),
            side_panels: Default::default(),
            taker_flow: crate::host::taker_flow::TakerFlowHost::new(
                crate::service::taker_flow::euro_rate(fx_rates),
            ),
            depth: crate::host::depth::DepthHost::default(),
            app_themes,
            editor_themes,
            editor_tabs,
            mcp,
            link,
            alerts,
            pine_host,
            _pine_worker: pine_worker,
            check_legacy_alerts: true,
            updates,
            setup,
            reopen_on_exit: false,
            sync,
            script_signature: 0,
            notifier,
            actions,
            session: SessionState::new(kept),
            larder: Default::default(),
            graphics_prefs,
        }
    }
}

impl eframe::App for LocalChartsApp {
    /// Clear where windows round their corners (`ui::window::corners`); otherwise eframe's default.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if crate::ui::window::chrome::rounded_corners() {
            [0.0; 4]
        } else {
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        crate::ui::theme::sync(ctx);
        crate::graphics::observe_tick();
        self.process_commands(ctx);
        crate::graphics::apply_surface(frame, self.graphics_prefs);
        self.sync_viewports(ctx);
        self.sync_doji_viewport(ctx);
        self.sync_alerts_viewport(ctx);
        if self.financials.sync_viewport(
            ctx,
            self.fundamentals
                .clone()
                .map(|fundamentals| financials::Sources {
                    fundamentals,
                    quotes: self.quote_book.clone(),
                    coordinator: self.quote_coordinator.clone(),
                }),
            &self.updates.desktop,
        ) {
            self.open_settings_page(ctx, SettingsHost::open_sec_edgar);
        }
        self.tick_alerts(ctx);
        // Runs once per frame (not in `ui`, which also fires for the root viewport).
        self.migrate_pine_alerts();
        self.tick_mcp(ctx);
        if crate::platform::has_phone_link() {
            if let Some(again) = self.link.tick() {
                ctx.request_repaint_after(again);
            }
        }
        crate::ingest::follow(&self.store);
        let mark = self.updates.desktop.mark();
        self.updates.tick(ctx);
        if mark != self.updates.desktop.mark() {
            self.tabs.repaint_windows(ctx);
        }
        if self.setup.poll() {
            self.tabs.repaint_windows(ctx);
        }
        self.tick_sync(ctx);
        // After MCP and sync, whose saves it carries in this same frame.
        self.tick_saved_scripts(ctx);
        self.tick_themes();
        self.tabs.tick_quotes(
            ctx,
            &self.quote_book,
            &self.quote_coordinator,
            self.broker_host.revision(),
        );
        self.tick_account(ctx);
        self.tick_news(ctx);
        self.preload.tick(&self.store);
        self.tick_broker_notices();
        self.tick_paper_sound();
        self.broker_host.tick_quotes();
        self.tabs.meet_homes();
        self.tabs.note_own_windows();
        self.tabs.tick_links(ctx);
        let now = std::time::Instant::now();
        self.tabs.tick_layouts(ctx, now);
        self.tabs.rest_hidden(ctx, &self.larder, now);
        self.sync_frame_excluded();
        self.tabs.windows().restore_frames(
            ctx,
            native_bridge::screen_layout(),
            now_ms().max(0) as u64,
        );
        self.save_window_frame(WINDOW_FRAME_SETTLE_MS);
        if self.session.is_due() {
            self.save_session();
        }
        if !self.tabs.guard_root_close(ctx) {
            self.call_off_quit();
        }
        ctx.request_repaint_after(Duration::from_millis(1_000));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.process_commands(&ctx);
        self.sync_viewports(&ctx);
        self.sync_doji_viewport(&ctx);
        self.sync_alerts_viewport(&ctx);
        self.tick_alerts(&ctx);
    }

    /// The app is going: start the new version if "Restart Now" was chosen for an update and the quit
    /// was not called off. Only here is exit certain; starting it earlier left a second instance
    /// beside this one whenever the quit was cancelled or slow.
    fn on_exit(&mut self) {
        // Stops the MCP server and writes the activity log's last rows (they are otherwise
        // written about once a second, so a quit would lose the final moments).
        self.mcp.shutdown();
        self.link.stop();
        // Everything is saved by now: a layout's autosave may be waiting to go with later ones.
        self.sync.flush_before_exit(Duration::from_secs(4));
        // A Settings restart reopens the current executable. Installing at the same time
        // could replace a running program or race the process reopening its workspace.
        let result = if self.reopen_on_exit {
            crate::service::update::install::relaunch_running_app()
        } else {
            self.updates.relaunch_if_armed()
        };
        if let Err(error) = result {
            eprintln!("{error}");
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        // A failure shows by itself, and the edits stay in their tabs.
        let _ = self.flush_desktop();
    }
}

impl LocalChartsApp {
    /// Called both by eframe and before our explicit exit command. Saving
    /// must not depend on the timer or on eframe having a storage backend.
    fn flush_desktop(&mut self) -> Result<(), session::ExitQuestion> {
        if let Ok(store) = self.store.lock() {
            self.editor_themes.flush(&store);
            self.app_themes.flush(&store);
        }
        self.alerts.flush(&self.store);
        // A layout with Autosave on is written before the session goes, even mid-debounce.
        let layouts = self.tabs.flush_autosave();
        self.save_window_frame(0);
        if !self.save_session() {
            Err(session::ExitQuestion::Tabs)
        } else if !layouts.is_empty() {
            Err(session::ExitQuestion::Layouts(layouts))
        } else {
            Ok(())
        }
    }
    /// Keeps lone page / detached side-panel windows from overwriting `window.frame`.
    fn sync_frame_excluded(&self) {
        let excluded: Vec<_> = self
            .tabs
            .windows()
            .snapshot()
            .into_iter()
            .filter_map(|(w, _)| self.tabs.shared().is_page_window(w.id).then_some(w.id))
            .collect();
        self.tabs.windows().set_frame_excluded(excluded);
    }

    /// Writes the window's frame for the next launch once it has held still for `settle_ms`; a
    /// failed write is offered again on the next tick.
    fn save_window_frame(&self, settle_ms: u64) {
        let now = now_ms().max(0) as u64;
        self.sync_frame_excluded();
        // The windows draw between ticks: read them again, so a change just before Quit is kept.
        self.tabs
            .windows()
            .note_views(&native_bridge::screen_layout(), now);
        let Some(saved) = self.tabs.windows().unsaved_frame(now, settle_ms) else {
            return;
        };
        if lock(&self.store)
            .set_setting(saved_window::KEY, &saved)
            .is_ok()
        {
            self.tabs.windows().mark_saved(saved);
        }
    }
}

#[cfg(test)]
mod tests;
