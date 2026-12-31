use super::AppAction;
use super::LocalChartsApp;
use super::screener::{ScreenerTab, Surroundings};
use super::window::WindowEnv;
use crate::host::tab::link::TabLinkHost;
use crate::host::tab::title::TabTitleHost;
use crate::host::tab::window::TabWindowHost;
use crate::host::tradingview::Start;
use crate::i18n::tr;
use crate::model::setup::StepKey;
use crate::model::tab::link::LinkHub;
use crate::model::tab::windows::{LAST_WINDOW_QUITS, WindowId};
use crate::model::watchlist::WatchlistInstrument;
use crate::pine_studio::{ExitReason, PineStudio, PineStudioAction};
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::ui::account::{self, AccountTab};
use crate::ui::icons::Icon;
use crate::ui::news::NewsTab;
use crate::ui::portfolio::tab::PortfolioTab;
use crate::ui::window::tab_bar::TabView;
use crate::workspace::{
    ChartWorkspace, PersistedWorkspace, PineChartTarget, UnsavedLayout, WorkspaceAction,
};
use eframe::egui;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::Timeframe;
use local_charts_market_core::lock::lock;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub(super) enum TabContent {
    Chart(Box<ChartWorkspace>),
    Portfolio(Box<PortfolioTab>),
    Pine(Box<PineStudio>),
    Screener(Box<ScreenerTab>),
    Account(Box<AccountTab>),
    News(Box<NewsTab>),
    SidePanel(Box<super::side_panel::SidePanelTab>),
}

impl TabContent {
    pub(super) fn id(&self) -> u64 {
        match self {
            Self::Chart(workspace) => workspace.id(),
            Self::Portfolio(portfolio) => portfolio.id(),
            Self::Pine(pine) => pine.id(),
            Self::Screener(tab) => tab.id(),
            Self::Account(tab) => tab.id(),
            Self::News(tab) => tab.id(),
            Self::SidePanel(tab) => tab.id(),
        }
    }

    pub(super) fn title(&self) -> String {
        match self {
            Self::Chart(workspace) => workspace.title(),
            Self::Portfolio(portfolio) => portfolio.title().to_owned(),
            Self::Pine(pine) => pine.title(),
            Self::Screener(_) => tr!("Screener").to_owned(),
            Self::Account(tab) => tab.title().to_owned(),
            Self::News(_) => tr!("News").to_owned(),
            Self::SidePanel(tab) => tab.title(),
        }
    }

    pub(super) fn icon(&self) -> Icon {
        match self {
            Self::Chart(workspace) => workspace
                .leading_panel()
                .map_or(Icon::ChartLine, |kind| crate::ui::panel::icon(&kind)),
            Self::Portfolio(_) => Icon::Briefcase,
            Self::Pine(_) => Icon::AngleBrackets,
            Self::Screener(_) => Icon::Screener,
            Self::Account(tab) => tab.page().icon(),
            Self::News(_) => Icon::News,
            Self::SidePanel(tab) => tab.icon(),
        }
    }
}

pub(super) struct TabSlot {
    pub(super) content: Arc<Mutex<TabContent>>,
}

impl TabSlot {
    pub(super) fn new(content: TabContent) -> Self {
        Self {
            content: Arc::new(Mutex::new(content)),
        }
    }

    pub(super) fn id(&self) -> u64 {
        self.content.lock().map_or(0, |content| content.id())
    }
}

/// Every open tab's content by id. The window callbacks read it live (they outlive any one
/// frame's snapshot) because a dragged tab changes windows between frames.
type TabRegistry = Arc<Mutex<std::collections::HashMap<u64, Arc<Mutex<TabContent>>>>>;

/// The quote-demand owner for the markets the tab strips show: clear of the tab ids the sidebars
/// use, the portfolio cards (`1 << 61`), the alert sheet (`1 << 62`) and the alert runtime.
const TAB_QUOTE_OWNER: u64 = 1 << 60;

/// Session snapshots contain no bar caches, running scripts or subscriptions.
/// Closed charts stay in memory only and never become part of the saved session.
const CLOSED_CHART_LIMIT: usize = 8;

/// The tab showing in a window: its content, and the app actions that content asks for.
pub(super) fn show_tab(
    ui: &mut egui::Ui,
    env: &WindowEnv,
    id: u64,
    content: &Arc<Mutex<TabContent>>,
    chart_info: Option<crate::pine_studio::ChartInfo>,
    around: &Surroundings,
) {
    let Ok(mut content) = content.lock() else {
        return;
    };
    match &mut *content {
        TabContent::Chart(workspace) => {
            workspace.set_status_alerts(&env.alert_host);
            workspace.set_alert_dock_sources(&env.alert_host, &env.alert_scripts);
            workspace.set_account_host(&env.account);
            if let Ok(host) = env.alert_host.lock() {
                workspace.set_unseen_alerts(host.unseen().count());
                workspace.share_price_alerts(host.chart_rules());
            }
            env.alert_fx
                .with(|rates| workspace.set_alert_fx_rates(rates));
            workspace.update_chart_currencies(|| env.alert_fx.display(ui.ctx()));
            workspace.set_screener(&env.screener);
            workspace.set_card_env(&env.card_env);
            workspace.set_trading_hub(&env.trading_hub);
            workspace.set_snapshots(&env.snapshots);
            workspace.set_doji(env.doji.host());
            workspace.set_market_flow(&env.liquidations, &env.taker_flow, &env.depth);
            workspace.set_fundamentals(env.fundamentals.as_ref());
            workspace.set_news(&env.news);
            workspace.set_calendar(&env.calendar);
            workspace.set_link_host(env.tabs.links());
            let news_open = env.tabs.news_dock_open_in(id);
            workspace.set_news_dock_open(news_open);
            workspace.set_watchlist_detached(env.tabs.watchlist_detached());
            let news_prices = news_open
                .then(|| workspace.news_prices(crate::clock::now_ms()))
                .flatten();
            let news_grid_menu = news_open
                .then(|| workspace.right_slot_menu())
                .flatten()
                .map(|active| {
                    active.and_then(|(kind, span)| {
                        (kind == crate::model::panel::PanelKind::News).then_some(span)
                    })
                });
            let mut news_grid_pick = None;
            let actions = workspace.ui_with_extra_side_panel(ui, &env.paper_host, |ui| {
                news_grid_pick = super::news::show_dock_with_prices(
                    ui,
                    env,
                    id,
                    news_prices.as_ref(),
                    news_grid_menu,
                );
            });
            if let Some((target, saved)) = news_grid_pick {
                workspace.set_right_slot(
                    target.map(|span| (crate::model::panel::PanelKind::News, span)),
                    Some(saved),
                    ui.ctx(),
                );
            }
            workspace.set_news_dock_open(env.tabs.news_dock_open_in(id));
            let reclaim = workspace.take_reclaim_panels();
            let detached = workspace.take_detached_panels();
            if !reclaim.is_empty() || !detached.is_empty() {
                if let Ok(mut pending) = env.side_panels.lock() {
                    pending.extend(reclaim.into_iter().map(|reclaim| {
                        super::side_panel::SidePanelAction::Reclaim { tab: id, reclaim }
                    }));
                    pending.extend(detached.into_iter().map(|panel| {
                        super::side_panel::SidePanelAction::Detach {
                            source_tab: id,
                            panel,
                        }
                    }));
                }
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if workspace.take_close_anyway() {
                env.tabs.windows().close_tab(id);
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if workspace.has_link_signals() {
                // The root window collects them; it only draws when asked.
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if !actions.is_empty()
                && let Ok(mut pending) = env.app_actions.lock()
            {
                pending.extend(actions.into_iter().map(|action| match action {
                    WorkspaceAction::OpenPortfolio => AppAction::OpenPortfolio,
                    WorkspaceAction::OpenAccount(page) => AppAction::OpenAccount(page),
                    WorkspaceAction::ToggleNewsDock => AppAction::ToggleNewsDock { tab: id },
                    WorkspaceAction::ReadNews(target) => AppAction::ReadNews(target),
                    WorkspaceAction::OpenPineScripts => AppAction::OpenPine,
                    WorkspaceAction::ScriptsImported => AppAction::ScriptsImported,
                    WorkspaceAction::OpenPineSource(target) => AppAction::OpenPineSource(target),
                    WorkspaceAction::SavePineAlert(alert) => AppAction::SavePineAlert(alert),
                    WorkspaceAction::OpenAlerts => AppAction::OpenAlerts,
                    WorkspaceAction::ShowAlertCenter(target) => AppAction::ShowAlertCenter(target),
                    WorkspaceAction::Panel(request) => AppAction::Panel { tab: id, request },
                    WorkspaceAction::Screener(request) => AppAction::Screener(request),
                    WorkspaceAction::OpenFinancials(instrument, place) => {
                        AppAction::OpenFinancials(instrument, place)
                    }
                    WorkspaceAction::SavePriceAlert { alert, baseline } => {
                        AppAction::SavePriceAlert { alert, baseline }
                    }
                    WorkspaceAction::OpenSettings => AppAction::OpenSettings,
                    WorkspaceAction::OpenSetupAssistant => AppAction::OpenSetupAssistant,
                    WorkspaceAction::OpenWebhookSettings => AppAction::OpenWebhookSettings,
                    WorkspaceAction::OpenWatchlistInNewTab(item) => {
                        AppAction::OpenWatchlistInNewTab(item)
                    }
                    WorkspaceAction::OpenAlpacaSettings => AppAction::OpenAlpacaSettings,
                    WorkspaceAction::OpenStockSettings(source) => {
                        AppAction::OpenStockSettings(source)
                    }
                    WorkspaceAction::OpenSecSettings => AppAction::OpenSecSettings,
                    WorkspaceAction::OpenFinnhubSettings => AppAction::OpenFinnhubSettings,
                    WorkspaceAction::OpenOandaSettings => AppAction::OpenOandaSettings,
                    WorkspaceAction::OpenTiingoSettings => AppAction::OpenTiingoSettings,
                    WorkspaceAction::OpenBitpandaSettings => AppAction::OpenBitpandaSettings,
                    WorkspaceAction::OpenTwelveDataSettings => AppAction::OpenTwelveDataSettings,
                    WorkspaceAction::OpenDesktopUpdates => AppAction::OpenDesktopUpdates,
                    WorkspaceAction::OpenBrokerSettings => AppAction::OpenBrokerSettings,
                    WorkspaceAction::OpenSnapshotSettings => AppAction::OpenSnapshotSettings,
                    WorkspaceAction::OpenSyncSettings => AppAction::OpenSyncSettings,
                    WorkspaceAction::OpenShortcutSettings => AppAction::OpenShortcutSettings,
                    WorkspaceAction::SetAlertState { id, state } => {
                        AppAction::SetAlertState { id, state }
                    }
                    WorkspaceAction::DeleteAlert(original) => AppAction::DeleteAlert(original),
                    WorkspaceAction::MoveAlert { alert, baseline } => {
                        AppAction::MoveAlert { alert, baseline }
                    }
                }));
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        }
        TabContent::Portfolio(portfolio) => {
            if let Ok(mut host) = env.portfolio_host.lock() {
                portfolio.ui(ui, &mut host);
            }
            if let Some(item) = portfolio.take_chart()
                && let Ok(mut pending) = env.app_actions.lock()
            {
                pending.push(AppAction::OpenWatchlistInNewTab(item));
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        }
        TabContent::Account(tab) => {
            if let Some(wish) = tab.ui(ui, &env.account, &env.quote_access)
                && let Ok(mut pending) = env.app_actions.lock()
            {
                pending.push(match wish {
                    account::Wish::Chart(item) => AppAction::OpenWatchlistInNewTab(*item),
                    account::Wish::Settings => {
                        AppAction::OpenStockSettings(local_charts_market_core::DataSource::Ibkr)
                    }
                });
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        }
        TabContent::News(tab) => super::news::show(ui, tab, env),
        TabContent::SidePanel(tab) => tab.ui(ui, env),
        TabContent::Screener(tab) => {
            if let Some(request) = tab.ui(ui, around)
                && let Ok(mut pending) = env.app_actions.lock()
            {
                pending.push(AppAction::Screener(request));
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        }
        TabContent::Pine(pine) => {
            let pine_actions = pine.ui(ui, chart_info);
            if crate::store::scripts::saved::pending() {
                // The root window carries a save to the charts; it only draws when asked.
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if let Some(decision) = pine.take_exit_decision() {
                match decision.reason {
                    ExitReason::CloseTab if decision.proceed => {
                        env.tabs.windows().close_tab(id);
                    }
                    ExitReason::CloseTab => {}
                    ExitReason::Quit => {
                        if let Ok(mut pending) = env.app_actions.lock() {
                            pending.push(AppAction::QuitDecided {
                                proceed: decision.proceed,
                            });
                        }
                    }
                }
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if !pine_actions.is_empty()
                && let Ok(mut pending) = env.app_actions.lock()
            {
                pending.extend(pine_actions.into_iter().map(|action| match action {
                    PineStudioAction::NewEditor { window } => AppAction::NewEditor { window },
                    PineStudioAction::RevealSource(target) => AppAction::OpenPineSource(target),
                    PineStudioAction::FocusEditor(id) => AppAction::FocusEditor(id),
                    PineStudioAction::AddToChart {
                        update,
                        script_id,
                        name,
                        source,
                    } => AppAction::AddPineScript {
                        update,
                        script_id: Some(script_id),
                        name,
                        source,
                    },
                    PineStudioAction::SavePineAlert(alert) => AppAction::SavePineAlert(alert),
                    PineStudioAction::OpenOandaSettings => AppAction::OpenOandaSettings,
                    PineStudioAction::OpenTiingoSettings => AppAction::OpenTiingoSettings,
                    PineStudioAction::OpenBitpandaSettings => AppAction::OpenBitpandaSettings,
                    PineStudioAction::OpenTwelveDataSettings => AppAction::OpenTwelveDataSettings,
                    PineStudioAction::OpenAlpacaSettings => AppAction::OpenAlpacaSettings,
                    PineStudioAction::OpenStockSettings(source) => {
                        AppAction::OpenStockSettings(source)
                    }
                    PineStudioAction::OpenWebhookSettings => AppAction::OpenWebhookSettings,
                    PineStudioAction::OpenAiSettings => AppAction::OpenAiSettings,
                    PineStudioAction::OpenEditorThemeSettings => AppAction::OpenEditorThemeSettings,
                }));
            }
        }
    }
}

/// What the tab windows' callbacks share with the app: which tabs share a window, every tab's
/// content by id, the focused tab, and how tabs are titled and linked. Cheap to clone; each
/// deferred viewport holds one.
#[derive(Clone)]
pub(super) struct SharedTabs {
    /// Which tabs share a window; each window shows one tab strip over its active tab.
    windows: TabWindowHost,
    registry: TabRegistry,
    pub(super) news_dock: Arc<Mutex<Option<super::news::Dock>>>,
    /// Single backing `NewsTab` used while News is docked in a sidebar without a tab in any strip.
    /// Mutually exclusive with `TabContent::News` in `TabState::slots`.
    pub(super) news_sidebar: Arc<Mutex<Option<NewsTab>>>,
    /// Last saved News feed selection & filters, preserved across close/reopen cycles.
    pub(super) news_saved: Arc<Mutex<crate::host::news::Saved>>,
    /// Whether a detached Watchlist `SidePanelTab` currently exists.
    watchlist_detached: Arc<AtomicBool>,
    closed: Arc<Mutex<VecDeque<PersistedWorkspace>>>,
    /// The id of the tab whose window last had keyboard focus, for Save and other app-level
    /// commands.
    focused: Arc<AtomicU64>,
    /// The chart tabs that had the focus, the latest first. Tabs closed since may be among them.
    recent: Arc<Mutex<Vec<u64>>>,
    /// How chart tabs name themselves, shared by every window and Settings.
    titles: TabTitleHost,
    /// Tab Linking: the switches of every colour, and who is in which group.
    links: TabLinkHost,
}

impl SharedTabs {
    pub(super) fn windows(&self) -> &TabWindowHost {
        &self.windows
    }

    pub(super) fn watchlist_detached(&self) -> bool {
        self.watchlist_detached.load(Ordering::Acquire)
    }

    pub(super) fn set_watchlist_detached(&self, detached: bool) {
        self.watchlist_detached.store(detached, Ordering::Release);
    }

    pub(super) fn can_reopen(&self) -> bool {
        self.closed.lock().is_ok_and(|closed| !closed.is_empty())
    }

    pub(super) fn titles(&self) -> &TabTitleHost {
        &self.titles
    }

    pub(super) fn links(&self) -> &TabLinkHost {
        &self.links
    }

    /// The tab whose window last had keyboard focus (0 before any window had it).
    pub(super) fn focused_tab(&self) -> u64 {
        self.focused.load(Ordering::Acquire)
    }

    /// Notes `tab` as the focused window's active tab. True when that changed it.
    pub(super) fn note_focused_tab(&self, tab: u64) -> bool {
        let changed = self.focused.swap(tab, Ordering::AcqRel) != tab;
        if changed {
            self.note_recent(tab);
        }
        changed
    }

    pub(super) fn note_recent_chart(&self, tab: u64) {
        self.note_recent(tab);
    }

    fn note_recent(&self, tab: u64) {
        let chart = self.content(tab).is_some_and(|content| {
            content.lock().is_ok_and(
                |content| matches!(&*content, TabContent::Chart(tab) if tab.takes_charts()),
            )
        });
        if chart && let Ok(mut recent) = self.recent.lock() {
            recent.retain(|known| *known != tab);
            recent.insert(0, tab);
        }
    }

    /// Notes a chart tab used before all the known ones.
    pub(super) fn note_older_chart(&self, tab: u64) {
        if let Ok(mut recent) = self.recent.lock()
            && !recent.contains(&tab)
        {
            recent.push(tab);
        }
    }

    pub(super) fn recent_charts(&self) -> Vec<u64> {
        self.recent
            .lock()
            .map(|recent| recent.clone())
            .unwrap_or_default()
    }

    pub(super) fn content(&self, tab: u64) -> Option<Arc<Mutex<TabContent>>> {
        self.registry.lock().ok()?.get(&tab).cloned()
    }

    pub(super) fn view(&self, tab: u64) -> Option<TabView> {
        let content = self.content(tab)?;
        let content = content.lock().ok()?;
        let (chart, timeframe, link, linkable) = match &*content {
            TabContent::Chart(workspace) => (
                workspace.tab_chart(),
                workspace.timeframe().label(),
                workspace.link(),
                true,
            ),
            _ => (None, String::new(), None, false),
        };
        Some(TabView {
            id: tab,
            title: content.title(),
            icon: content.icon(),
            chart,
            timeframe,
            link,
            linkable,
            link_toggles: link
                .map(|color| self.links.toggles(color))
                .unwrap_or_default(),
        })
    }

    /// Tags a chart tab with a Tab Linking colour, or takes it out of its group. The chart is left
    /// as it is; the hub aligns a tab that joined a group on the next frame.
    pub(super) fn set_link(&self, tab: u64, color: Option<crate::model::tab::link::LinkColor>) {
        let Some(content) = self.content(tab) else {
            return;
        };
        if let Ok(mut content) = content.lock()
            && let TabContent::Chart(workspace) = &mut *content
            && workspace.set_link(color)
        {
            self.links.touch();
        }
    }

    /// Gives a chart tab its own title (or takes it away). Other tabs have none.
    pub(super) fn set_custom_title(&self, tab: u64, title: Option<String>) {
        let Some(content) = self.content(tab) else {
            return;
        };
        if let Ok(mut content) = content.lock()
            && let TabContent::Chart(workspace) = &mut *content
        {
            workspace.set_custom_title(title);
        }
    }
}

/// The open tabs: their contents, the windows they are in, the next tab id, and what the tab
/// windows were last repainted for. Tab Linking's hub runs here once a frame.
pub(super) struct TabState {
    slots: Vec<TabSlot>,
    shared: SharedTabs,
    next_id: u64,
    link_hub: LinkHub,
    /// The Tab Linking switches' revision the tab windows were last repainted for.
    link_revision: u64,
    /// The markets the tab strips asked quotes for last time (their keys), so the demand is only
    /// re-issued when a tab's focused chart changes.
    quote_keys: Vec<String>,
    /// The quote book's revision the tab windows were last repainted for.
    quote_revision: u64,
    /// The title style's revision they were last repainted for.
    title_revision: u64,
    name_mark_revision: u64,
    alert_look_revision: u64,
    /// The broker host's revision they were last repainted for.
    broker_revision: u64,
    /// The interface language's revision they were last repainted for.
    language_revision: u64,
    /// The chart time zone's revision they were last repainted for.
    timezone_revision: u64,
    /// The same for how the charts write dates and times.
    moment_revision: u64,
}

impl TabState {
    /// The tabs a session restored (or the first one), laid out in their saved windows. `next_id`
    /// is the id the next new tab gets.
    pub(super) fn restore(
        slots: Vec<TabSlot>,
        next_id: u64,
        windows: TabWindowHost,
        titles: TabTitleHost,
        links: TabLinkHost,
    ) -> Self {
        let focused = windows.focused_tab().unwrap_or_default();
        let registry: TabRegistry = Arc::new(Mutex::new(
            slots
                .iter()
                .map(|tab| (tab.id(), Arc::clone(&tab.content)))
                .collect(),
        ));
        let shared = SharedTabs {
            windows,
            registry,
            news_dock: Arc::default(),
            news_sidebar: Arc::default(),
            news_saved: Arc::default(),
            watchlist_detached: Arc::default(),
            closed: Arc::default(),
            focused: Arc::new(AtomicU64::new(focused)),
            recent: Arc::default(),
            titles,
            links,
        };
        shared.note_recent(focused);
        Self {
            slots,
            shared,
            next_id,
            link_hub: LinkHub::default(),
            link_revision: 0,
            quote_keys: Vec::new(),
            quote_revision: 0,
            title_revision: 0,
            name_mark_revision: crate::model::chart::name_mark::revision(),
            alert_look_revision: crate::model::chart::alert_look::revision(),
            broker_revision: 0,
            language_revision: 0,
            timezone_revision: 0,
            moment_revision: 0,
        }
    }

    pub(super) fn shared(&self) -> &SharedTabs {
        &self.shared
    }

    pub(super) fn windows(&self) -> &TabWindowHost {
        &self.shared.windows
    }

    pub(super) fn focused_tab(&self) -> u64 {
        self.shared.focused_tab()
    }

    pub(super) fn content(&self, tab: u64) -> Option<Arc<Mutex<TabContent>>> {
        self.shared.content(tab)
    }

    /// Every open tab, in the order they were opened.
    pub(super) fn slots(&self) -> &[TabSlot] {
        &self.slots
    }

    /// The chart scripts go to, and its tab: the focused one of the chart tab used last, passing
    /// over tabs whose focused chart takes no scripts, as a blank tab or a portfolio card.
    pub(super) fn pine_target(&self) -> Option<(u64, PineChartTarget)> {
        let opened = self.slots.iter().map(TabSlot::id);
        self.shared
            .recent_charts()
            .into_iter()
            .chain(opened)
            .find_map(|tab| {
                let content = self.content(tab)?;
                let content = content.lock().ok()?;
                let TabContent::Chart(workspace) = &*content else {
                    return None;
                };
                Some((tab, workspace.script_target()?))
            })
    }

    /// Every open tab in window order, then strip order: the order a restore lays them out in.
    pub(super) fn in_window_order(&self) -> Vec<&TabSlot> {
        let ordered = self.shared.windows.ordered_tabs();
        let position = |tab: &TabSlot| {
            ordered
                .iter()
                .position(|id| *id == tab.id())
                .unwrap_or(usize::MAX)
        };
        let mut slots: Vec<&TabSlot> = self.slots.iter().collect();
        slots.sort_by_key(|tab| position(tab));
        slots
    }

    /// The id the next new tab gets; saved with the session.
    pub(super) fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Takes the next tab id for a tab about to be opened.
    pub(super) fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Runs `f` on every chart tab's workspace, one tab locked at a time.
    pub(super) fn each_chart(&self, mut f: impl FnMut(&mut ChartWorkspace)) {
        for slot in &self.slots {
            if let Ok(mut content) = slot.content.lock()
                && let TabContent::Chart(workspace) = &mut *content
            {
                f(workspace);
            }
        }
    }

    /// Writes every layout Autosave holds edits of, even mid-debounce, and returns those that could
    /// not be written.
    pub(super) fn flush_autosave(&self) -> Vec<UnsavedLayout> {
        let mut unsaved = Vec::new();
        self.each_chart(|workspace| unsaved.extend(workspace.flush_for_exit().err()));
        unsaved
    }

    /// The id of the open tab `matches` picks, if any.
    pub(super) fn find(&self, matches: impl Fn(&TabContent) -> bool) -> Option<u64> {
        self.slots.iter().find_map(|tab| {
            let content = tab.content.lock().ok()?;
            matches(&content).then(|| content.id())
        })
    }

    pub(super) fn track(&mut self, slot: TabSlot) -> u64 {
        let id = slot.id();
        if let Ok(mut registry) = self.shared.registry.lock() {
            registry.insert(id, Arc::clone(&slot.content));
        }
        self.slots.push(slot);
        id
    }

    pub(super) fn remove_slot(&mut self, id: u64) {
        self.slots.retain(|slot| slot.id() != id);
        if let Ok(mut registry) = self.shared.registry.lock() {
            registry.remove(&id);
        }
    }

    /// Opens `slot` in `window`, or in the window in front, and shows it.
    pub(super) fn register(&mut self, slot: TabSlot, window: Option<WindowId>) {
        let id = self.track(slot);
        match window {
            Some(window) => self.shared.windows.add_tab_to(window, id),
            None => {
                self.shared.windows.add_tab(id);
            }
        }
    }

    /// A duplicate gets a fresh workspace id. Pane ids are local to the workspace.
    pub(super) fn duplicate_chart(&mut self, tab: u64) -> Option<PersistedWorkspace> {
        let content = self.content(tab)?;
        let mut content = content.lock().ok()?;
        let TabContent::Chart(workspace) = &mut *content else {
            return None;
        };
        if workspace.tab_chart().is_none() && !workspace.has_panels() {
            return None;
        }
        let mut saved = workspace.duplicate_snapshot();
        saved.id = self.allocate_id();
        Some(saved)
    }

    /// A reopened chart can keep its original id and alert bindings. The session's
    /// id allocator is monotonic, so a new tab cannot claim an earlier id.
    pub(super) fn reopen_chart(&self) -> Option<PersistedWorkspace> {
        let saved = self.shared.closed.lock().ok()?.pop_back()?;
        self.content(saved.id).is_none().then_some(saved)
    }

    pub(super) fn intercept_quit(&self) -> bool {
        !self.slots.is_empty()
    }

    /// The root close event can arrive after another edit, including while the
    /// "exit without saving open tabs" question was up. That answer only covers the session.
    pub(super) fn guard_root_close(&self, ctx: &egui::Context) -> bool {
        if ctx.input(|input| input.viewport().close_requested())
            && !self.flush_autosaves(ctx, &self.windows().ordered_tabs())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return false;
        }
        true
    }

    /// The toolbar only runs for the visible tab. Linked tabs and scripts can edit any of them.
    pub(super) fn tick_layouts(&self, ctx: &egui::Context, now: std::time::Instant) {
        self.each_chart(|workspace| {
            workspace.follow_shared_drawings();
            workspace.tick_autosave(ctx, now);
        });
    }

    /// Try every pending write before closing any tab. Show the first failed layout's alert
    /// after releasing the content lock so the tab can be selected and the save retried.
    pub(super) fn flush_autosaves(&self, ctx: &egui::Context, tabs: &[u64]) -> bool {
        let mut failed = None;
        for &tab in tabs {
            if let Some(content) = self.content(tab)
                && let TabContent::Chart(workspace) = &mut *lock(&content)
                && !workspace.flush_autosave()
            {
                failed.get_or_insert(tab);
            }
        }
        if let Some(tab) = failed {
            self.show(ctx, tab);
            return false;
        }
        true
    }

    pub(super) fn request_close(&self, ctx: &egui::Context, tab: u64) {
        self.request_close_tabs(ctx, &[tab]);
    }

    /// A Pine Studio with unsaved edits still asks before closing.
    pub(super) fn request_close_tabs(&self, ctx: &egui::Context, tabs: &[u64]) {
        // Keep the window together if even one layout cannot be saved.
        let mut failed = None;
        for &tab in tabs {
            if let Some(content) = self.content(tab)
                && let TabContent::Chart(workspace) = &mut *lock(&content)
                && !workspace.begin_close()
            {
                failed.get_or_insert(tab);
            }
        }
        if let Some(tab) = failed {
            self.show(ctx, tab);
            return;
        }
        for &tab in tabs {
            let asking = self
                .content(tab)
                .is_some_and(|content| match &mut *lock(&content) {
                    TabContent::Pine(pine) => pine.begin_exit(ExitReason::CloseTab),
                    _ => false,
                });
            if asking {
                self.show(ctx, tab);
            } else {
                self.shared.windows.close_tab(tab);
            }
        }
    }

    /// Forgets the contents of tabs the window host closed. Without a window left there is
    /// nothing to show, so Windows and Linux quit (`LAST_WINDOW_QUITS`); macOS stays in the Dock.
    pub(super) fn drop_closed(&mut self, ctx: &egui::Context) {
        let closed = self.shared.windows.take_closed();
        if closed.is_empty() {
            return;
        }
        // Remember only completed closures, in close order. Empty launchers,
        // Portfolio and Pine Studio never displace a chart from this history.
        let mut closed_charts = Vec::new();
        let mut cleared_data_windows = Vec::new();
        let mut closed_watchlists = Vec::new();
        for &id in &closed {
            let Some(content) = self.content(id) else {
                continue;
            };
            let Ok(content) = content.lock() else {
                continue;
            };
            match &*content {
                TabContent::Chart(workspace) => {
                    closed_charts.push(id);
                    if workspace.has_contents()
                        && let Ok(mut history) = self.shared.closed.lock()
                    {
                        if history.len() == CLOSED_CHART_LIMIT {
                            history.pop_front();
                        }
                        history.push_back(workspace.persisted());
                    }
                }
                TabContent::Screener(tab) => tab.screener().tab_closed(),
                TabContent::News(tab) => {
                    *lock(&self.shared.news_saved) = tab.saved();
                }
                TabContent::SidePanel(tab) => {
                    if let Some(chart_tab) = tab.detached_data_window_tab() {
                        cleared_data_windows.push(chart_tab);
                    }
                    if let Some(state) = tab.detached_watchlist_state() {
                        closed_watchlists.push(state);
                    }
                }
                _ => {}
            }
        }
        {
            let mut dock = lock(&self.shared.news_dock);
            if dock.is_some_and(|d| closed.contains(&d.page) || closed.contains(&d.chart)) {
                *dock = None;
            }
        }
        if let Ok(mut recent) = self.shared.recent.lock() {
            recent.retain(|tab| !closed.contains(tab));
        }
        self.slots.retain(|slot| !closed.contains(&slot.id()));
        if let Ok(mut registry) = self.shared.registry.lock() {
            for id in &closed {
                registry.remove(id);
            }
        }
        for chart_tab in cleared_data_windows {
            if let Some(content) = self.content(chart_tab)
                && let Ok(mut content) = content.lock()
                && let TabContent::Chart(workspace) = &mut *content
            {
                workspace.set_data_window_detached(false);
            }
        }
        if !closed_watchlists.is_empty() {
            self.shared.set_watchlist_detached(false);
        }
        for (source_tab, selected_list, shows_detail) in closed_watchlists {
            if let Some(content) = self.content(source_tab)
                && let Ok(mut content) = content.lock()
                && let TabContent::Chart(workspace) = &mut *content
            {
                workspace.note_closed_detached_watchlist(selected_list, shows_detail);
            }
        }
        if !closed_charts.is_empty() {
            let orphans: Vec<u64> = self
                .slots
                .iter()
                .filter_map(|slot| {
                    let content = slot.content.lock().ok()?;
                    let TabContent::SidePanel(panel) = &*content else {
                        return None;
                    };
                    panel
                        .bound_chart_tab()
                        .filter(|tab| closed_charts.contains(tab))
                        .map(|_| panel.id())
                })
                .collect();
            for orphan in &orphans {
                self.shared.windows.close_tab(*orphan);
            }
            if !orphans.is_empty() {
                let _ = self.shared.windows.take_closed();
                self.slots.retain(|slot| !orphans.contains(&slot.id()));
                if let Ok(mut registry) = self.shared.registry.lock() {
                    for id in &orphans {
                        registry.remove(id);
                    }
                }
            }
        }
        if self.shared.windows.is_empty() && LAST_WINDOW_QUITS {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    /// Brings `tab` to the front of its window and focuses the window.
    pub(super) fn show(&self, ctx: &egui::Context, tab: u64) {
        if let Some(window) = self.shared.windows.select_tab(tab) {
            let viewport = TabWindowHost::viewport_id(window);
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
            ctx.request_repaint_of(viewport);
        }
    }

    /// Asks every tab window for a frame: they are viewports of their own, and one with nothing
    /// animating would not show a change made elsewhere.
    pub(super) fn repaint_windows(&self, ctx: &egui::Context) {
        for (window, _) in self.shared.windows.snapshot() {
            ctx.request_repaint_of(TabWindowHost::viewport_id(window.id));
        }
    }

    /// Keeps quotes coming for the market each chart tab shows, and repaints the tab windows
    /// when any quote moved. One owner asks for all of them, however many tabs and windows
    /// there are: the coordinator merges demand by market, so a market a sidebar, an alert or a
    /// portfolio card already follows costs nothing more. Unlike a sidebar's lease it does not
    /// lapse, so a tab in the background keeps its price. `broker_revision` is the broker host's.
    pub(super) fn tick_quotes(
        &mut self,
        ctx: &egui::Context,
        quote_book: &WatchlistQuoteBook,
        quote_coordinator: &WatchlistQuoteCoordinator,
        broker_revision: u64,
    ) {
        let mut wanted: Vec<InstrumentId> = Vec::new();
        for slot in &self.slots {
            let Ok(content) = slot.content.lock() else {
                continue;
            };
            if let TabContent::Chart(workspace) = &*content
                && let Some(instrument) = workspace.focused_instrument()
                && crate::model::tab::title::wants_quote(instrument.source)
            {
                wanted.push(instrument);
            }
        }
        wanted.sort_by_key(InstrumentId::key);
        wanted.dedup_by_key(|instrument| instrument.key());
        let keys: Vec<String> = wanted.iter().map(InstrumentId::key).collect();
        if keys != self.quote_keys {
            if wanted.is_empty() {
                quote_coordinator.release(TAB_QUOTE_OWNER);
            } else {
                quote_coordinator.set_demand(TAB_QUOTE_OWNER, wanted, true);
            }
            self.quote_keys = keys;
        }
        // The coordinator asks the root window for a frame when quotes move; the tab windows are
        // their own viewports and need asking.
        // The same for a new title style from Settings or another window: each window repaints
        // on its own schedule, and one with nothing animating would show the old titles.
        // A broker's orders and balances change on their own threads; every window shows them.
        // A new language is every word in every window.
        let revision = quote_book.revision();
        let style_revision = self.shared.titles.revision();
        let language_revision = crate::i18n::revision();
        let timezone_revision = crate::model::timezone::revision();
        let moment_revision = crate::model::chart::moment_format::revision();
        let name_mark_revision = crate::model::chart::name_mark::revision();
        let alert_look_revision = crate::model::chart::alert_look::revision();
        if revision != self.quote_revision
            || style_revision != self.title_revision
            || broker_revision != self.broker_revision
            || language_revision != self.language_revision
            || timezone_revision != self.timezone_revision
            || moment_revision != self.moment_revision
            || name_mark_revision != self.name_mark_revision
            || alert_look_revision != self.alert_look_revision
        {
            self.quote_revision = revision;
            self.title_revision = style_revision;
            self.broker_revision = broker_revision;
            self.language_revision = language_revision;
            self.timezone_revision = timezone_revision;
            self.moment_revision = moment_revision;
            self.name_mark_revision = name_mark_revision;
            self.alert_look_revision = alert_look_revision;
            self.repaint_windows(ctx);
        }
    }

    /// Routes Open / AddChart / OpenInNewTab from a detached Watchlist tab on the root frame
    /// (zero tab lock contention). Keeps focus in a standalone Watchlist window when updating a
    /// visible chart beside it, never pollutes a standalone Watchlist window with new chart tabs,
    /// and opens a full-sized chart window if all chart tabs were closed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_from_detached_watchlist(
        &mut self,
        panel_tab: u64,
        source_tab: u64,
        item: WatchlistInstrument,
        how: super::side_panel::WatchlistOpenHow,
        watchlist: &Arc<Mutex<crate::store::watchlist::WatchlistStore>>,
        quote_book: &WatchlistQuoteBook,
        quote_coordinator: &WatchlistQuoteCoordinator,
        store: &crate::store::SharedStore,
        ctx: &egui::Context,
    ) {
        use super::side_panel::{WatchlistOpenHow, chart_tab_for_dock};
        if how != WatchlistOpenHow::NewTab
            && let Some(tab) = chart_tab_for_dock(self.shared(), panel_tab, source_tab)
            && let Some(content) = self.content(tab)
            && let Ok(mut guard) = content.lock()
            && let TabContent::Chart(ws) = &mut *guard
        {
            match how {
                WatchlistOpenHow::FocusedChart => ws.show_market(&item, ctx),
                WatchlistOpenHow::AddChart => ws.add_chart_from_instrument(&item, ctx),
                WatchlistOpenHow::NewTab => unreachable!(),
            }
            drop(guard);
            if self.windows().is_showing(tab) {
                if let Some(window) = self.window_of(tab) {
                    ctx.request_repaint_of(TabWindowHost::viewport_id(window));
                }
            } else {
                self.show(ctx, tab);
            }
            return;
        }
        let make_slot = |tabs: &mut Self| {
            let id = tabs.allocate_id();
            let workspace = ChartWorkspace::new_for_watchlist(
                id,
                &item,
                Arc::clone(watchlist),
                quote_book.clone(),
                quote_coordinator.clone(),
                store.clone(),
                ctx,
            );
            (id, TabSlot::new(TabContent::Chart(Box::new(workspace))))
        };
        let panel_win = self.window_of(panel_tab);
        let standalone = panel_win.is_some_and(|w| self.windows().tabs_of(w).len() == 1);
        if standalone {
            if let Some(chart_win) = panel_win.and_then(|w| self.charts_window(w)) {
                let (id, slot) = make_slot(self);
                self.register(slot, Some(chart_win));
                self.show(ctx, id);
            } else {
                let (id, slot) = make_slot(self);
                self.track(slot);
                self.windows()
                    .new_window_sized(id, crate::host::tab::window::Placement::DEFAULT_SIZE);
                self.show(ctx, id);
            }
        } else {
            let (id, slot) = make_slot(self);
            self.register(slot, panel_win);
            self.show(ctx, id);
        }
        self.repaint_windows(ctx);
    }

    /// Tab Linking, once per frame of the root window: reads who is in which group from the tabs,
    /// collects what the users did since the last frame, and applies what the groups answer.
    ///
    /// Membership comes from the tabs themselves each frame (never from a second list), so a tab
    /// that was closed, moved to another window or recoloured is already right. Tabs are locked
    /// one at a time and never while another is: a delivery is applied after every tab has been
    /// read. Nothing here waits on the network; a delivery starts the same fetch the user's own
    /// choice would have.
    pub(super) fn tick_links(&mut self, ctx: &egui::Context) {
        let mut members = Vec::new();
        let mut signals = Vec::new();
        let mut slots = Vec::new();
        let mut table = self.shared.links.table();
        for (index, slot) in self.slots.iter().enumerate() {
            let Ok(mut content) = slot.content.lock() else {
                continue;
            };
            if let TabContent::Chart(workspace) = &mut *content {
                signals.extend(workspace.take_all_link_signals());
                members.extend(workspace.link_members());
                slots.push((workspace.id(), index));
                for (number, toggles) in workspace.group_toggles() {
                    table.note_layout_group(workspace.link_home(), number, toggles);
                }
            }
        }
        let deliveries = self.link_hub.tick(&members, &table, signals);
        let mut moved = false;
        for delivery in deliveries {
            let Some(&(_, index)) = slots.iter().find(|(tab, _)| *tab == delivery.target.tab())
            else {
                continue;
            };
            let Ok(mut content) = self.slots[index].content.lock() else {
                continue;
            };
            if let TabContent::Chart(workspace) = &mut *content
                && workspace.deliver_link(delivery.target, delivery.sequence, &delivery.signal, ctx)
            {
                moved = true;
            }
        }
        // The tab windows are viewports of their own: a changed chart, a new colour dot or a
        // changed switch is only seen by a window that is asked to draw.
        let revision = self.shared.links.revision();
        if moved || revision != self.link_revision {
            self.link_revision = revision;
            self.repaint_windows(ctx);
        }
    }
}

impl LocalChartsApp {
    fn blank_tab(&mut self) -> TabSlot {
        self.blank_tabs()(&mut self.tabs)
    }

    /// Makes an empty chart tab, for a caller that has the tabs borrowed.
    pub(super) fn blank_tabs(&self) -> impl FnOnce(&mut TabState) -> TabSlot + use<> {
        let watchlist = Arc::clone(&self.watchlist);
        let quote_book = self.quote_book.clone();
        let coordinator = self.quote_coordinator.clone();
        let store = self.store.clone();
        move |tabs| {
            TabSlot::new(TabContent::Chart(Box::new(ChartWorkspace::empty(
                tabs.allocate_id(),
                Timeframe::DAY_1,
                watchlist,
                quote_book,
                coordinator,
                store,
            ))))
        }
    }

    /// Adds an empty chart tab and returns its id.
    pub(super) fn add_tab(&mut self, window: Option<WindowId>) -> u64 {
        let slot = self.blank_tab();
        let id = slot.id();
        self.tabs.register(slot, window);
        id
    }

    pub(super) fn new_window(&mut self, source: WindowId, ctx: &egui::Context) {
        let slot = self.blank_tab();
        let id = self.tabs.track(slot);
        self.tabs.windows().new_window(source, id);
        self.tabs.show(ctx, id);
    }

    pub(super) fn restore_chart_tab(
        &mut self,
        window: WindowId,
        saved: PersistedWorkspace,
        ctx: &egui::Context,
    ) {
        let workspace = ChartWorkspace::restored(
            saved,
            Arc::clone(&self.watchlist),
            self.quote_book.clone(),
            self.quote_coordinator.clone(),
            self.store.clone(),
            ctx,
        );
        let id = workspace.id();
        self.tabs.register(
            TabSlot::new(TabContent::Chart(Box::new(workspace))),
            Some(window),
        );
        self.tabs.show(ctx, id);
    }

    /// File ▸ Import from TradingView, and the Setup Assistant's import step: over the focused
    /// chart tab, else over a new one.
    pub(super) fn import_tradingview(&mut self, start: Start, ctx: &egui::Context) {
        self.setup.step_aside(StepKey::TradingView);
        let focused = self.tabs.focused_tab();
        let is_chart = self
            .tabs
            .find(|content| matches!(content, TabContent::Chart(tab) if tab.id() == focused))
            .is_some();
        let target = if is_chart {
            focused
        } else {
            let window = self.tabs.windows().focused_window();
            self.add_tab(window)
        };
        self.tabs.each_chart(|workspace| {
            if workspace.id() == target {
                workspace.open_tradingview_import(start, ctx);
            }
        });
    }

    pub(super) fn add_watchlist_tab(&mut self, item: WatchlistInstrument, ctx: &egui::Context) {
        self.add_market_tab(item, None, None, ctx);
    }

    pub(super) fn open_from_detached_watchlist(
        &mut self,
        panel_tab: u64,
        source_tab: u64,
        item: WatchlistInstrument,
        how: super::side_panel::WatchlistOpenHow,
        ctx: &egui::Context,
    ) {
        self.tabs.open_from_detached_watchlist(
            panel_tab,
            source_tab,
            item,
            how,
            &self.watchlist,
            &self.quote_book,
            &self.quote_coordinator,
            &self.store,
            ctx,
        );
    }

    pub(super) fn open_alert_chart(
        &mut self,
        symbol_key: &str,
        timeframe: &str,
        ctx: &egui::Context,
    ) {
        let (key, session) = crate::model::chart::session_choice::split(symbol_key);
        if let Some((source, symbol)) = local_charts_market_core::market::venue::resolve(
            key,
            crate::service::keychain::api_keys::stock_source(),
        ) && let Ok(timeframe) = Timeframe::parse(timeframe)
        {
            let item =
                WatchlistInstrument::from_market(source, &source.display_symbol(&symbol), &symbol);
            self.add_market_tab(item, Some((timeframe, session)), None, ctx);
        }
    }

    /// Opens a chart tab of `item` in `window`, or in the one in front, and returns its id.
    pub(super) fn add_market_tab(
        &mut self,
        item: WatchlistInstrument,
        context: Option<(
            Timeframe,
            local_charts_market_core::market::session::SessionMode,
        )>,
        window: Option<WindowId>,
        ctx: &egui::Context,
    ) -> u64 {
        let id = self.tabs.allocate_id();
        let mut workspace = ChartWorkspace::new_for_watchlist(
            id,
            &item,
            Arc::clone(&self.watchlist),
            self.quote_book.clone(),
            self.quote_coordinator.clone(),
            self.store.clone(),
            ctx,
        );
        if let Some((timeframe, session)) = context {
            workspace.set_timeframe_for_mcp(timeframe, ctx);
            if let Some(target) = workspace.focused_pine_target() {
                let _ = workspace.set_session(target.on.chart_id, session, ctx);
            }
        }
        let slot = TabSlot::new(TabContent::Chart(Box::new(workspace)));
        self.tabs.register(slot, window);
        id
    }

    /// Shows the tab of `page`, or opens one.
    pub(super) fn open_account(&mut self, page: account::Page, ctx: &egui::Context) {
        if let Some(id) = self
            .tabs
            .find(|content| matches!(content, TabContent::Account(tab) if tab.page() == page))
        {
            self.tabs.show(ctx, id);
            return;
        }
        let tab = AccountTab::new(self.tabs.allocate_id(), page);
        self.tabs
            .register(TabSlot::new(TabContent::Account(Box::new(tab))), None);
    }

    /// Takes in what the account's reader heard and starts what is due.
    pub(super) fn tick_account(&mut self, ctx: &egui::Context) {
        self.account.tick();
        let revision = self.account.revision();
        if self.account_seen != revision {
            self.account_seen = revision;
            self.tabs.repaint_windows(ctx);
        }
        let now = super::now_ms();
        for slot in self.tabs.slots() {
            if let Ok(mut content) = slot.content.try_lock()
                && let TabContent::Account(tab) = &mut *content
            {
                tab.rest(now);
            }
        }
    }

    pub(super) fn open_portfolio(&mut self, ctx: &egui::Context) {
        if let Some(id) = self
            .tabs
            .find(|content| matches!(content, TabContent::Portfolio(_)))
        {
            self.tabs.show(ctx, id);
            return;
        }

        let id = self.tabs.allocate_id();
        let slot = TabSlot::new(TabContent::Portfolio(Box::new(PortfolioTab::new(
            id,
            self.portfolio_quotes.clone(),
        ))));
        self.tabs.register(slot, None);
    }
}
