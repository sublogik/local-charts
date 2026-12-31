//! What every panel is to the tab that holds it, and the panels there are.

pub(crate) mod benchmarks;
mod depth;
mod futures;
pub(super) mod news;
pub(crate) mod options;
mod order_chains;
mod performance;
mod screener;
mod tape;
pub(crate) mod trading;
mod watchlist;

use crate::host::depth::DepthHost;
use crate::host::fundamentals::FundamentalsHost;
use crate::host::news::NewsHost;
use crate::host::portfolio::card::PortfolioCardEnv;
use crate::model::news::{Prices, StoryTarget};
use crate::model::panel::sleep::Kept;
use crate::model::panel::{Panel, PanelKind};
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use crate::ui::watchlist::sidebar::WatchlistAction;
use crate::workspace::screener::Screener;
use crate::workspace::watchlist::WatchlistPane;
use eframe::egui;
use local_charts_market_core::InstrumentId;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// What a panel may read while it is drawn. It takes no lock another panel holds.
#[derive(Clone, Copy)]
pub(in crate::workspace) struct Snapshots<'a> {
    pub(in crate::workspace) watchlist: &'a Arc<Mutex<WatchlistStore>>,
    pub(in crate::workspace) quotes: &'a WatchlistQuoteBook,
    pub(in crate::workspace) coordinator: &'a WatchlistQuoteCoordinator,
    pub(in crate::workspace) account: Option<&'a crate::host::account::AccountHost>,
    pub(in crate::workspace) paper: Option<(&'a crate::model::paper::PaperTradingSnapshot, u64)>,
    pub(in crate::workspace) alerts: &'a Arc<[crate::model::alert::PriceAlert]>,
    pub(in crate::workspace) rates: &'a crate::model::alert::FxRates,
    pub(in crate::workspace) news: Option<&'a NewsHost>,
    pub(in crate::workspace) news_prices: Option<&'a Prices>,
    pub(in crate::workspace) depth: Option<&'a DepthHost>,
    pub(in crate::workspace) replaying: bool,
    pub(in crate::workspace) charts: &'a [crate::workspace::chart::Chart],
    pub(in crate::workspace) shared_timeframe: local_charts_market_core::Timeframe,
    /// The app's own screener, for the averages the watchlist's stock card shares with it.
    pub(in crate::workspace) screener: &'a Screener,
    pub(in crate::workspace) fundamentals: Option<&'a FundamentalsHost>,
    pub(in crate::workspace) cards: Option<&'a PortfolioCardEnv>,
    pub(in crate::workspace) store: &'a SharedStore,
    /// The market of what the panel is linked to.
    pub(in crate::workspace) market: Option<&'a InstrumentId>,
    /// A click on a row has somewhere to go.
    pub(in crate::workspace) linked: bool,
    /// The panel is all there is of its tab, so the keys are its own.
    pub(in crate::workspace) keys: bool,
}

/// What a panel needs of the market data while it is drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Wants {
    /// The rows in view.
    pub(super) quotes: Vec<InstrumentId>,
    /// The row the person is on.
    pub(super) focus: Option<InstrumentId>,
}

/// What a drawn panel asks of its tab.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::workspace) enum PanelAction {
    /// The person went to a market: it goes to whatever the slot is linked to.
    Open(WatchlistInstrument),
    /// Load a market directly into a specific chart cell in this workspace (e.g. Option Chain
    /// row context menu `Open in chart ▸`).
    OpenInChart {
        chart_id: u64,
        item: WatchlistInstrument,
    },
    /// The same, in a chart tab of its own.
    OpenInNewTab(WatchlistInstrument),
    /// The same, as one more chart of the layout.
    AddChart(WatchlistInstrument),
    /// Add a market (such as an option contract) to the Favorites watchlist.
    AddToWatchlist(WatchlistInstrument),
    /// Edits of the lists.
    Lists(Vec<WatchlistAction>),
    /// A choice to keep with the layout.
    Keep {
        key: &'static str,
        value: Value,
    },
    SecSettings,
    FinnhubSettings,
    /// Something to tell the person, and whether it is a failure.
    Say(String, bool),
}

/// One panel, drawn alike in a slot, a tab and a window.
pub(super) trait PanelView: Send {
    fn wants(&self) -> Wants;
    /// Draws it over all the room `ui` has.
    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction>;
    /// Gives up every request, and keeps the data.
    fn release(&mut self, quotes: &WatchlistQuoteCoordinator);
    /// Gives up the data too, and says what it last showed.
    fn sleep(&mut self, shots: &Snapshots<'_>) -> Kept;
    /// It is about to be drawn again, after `kept`.
    fn wake(&mut self, kept: Option<&Kept>);
    /// Takes out of what it kept what may not be shown any more. Asked before each time it is
    /// drawn.
    fn censor(&self, _kept: &mut Kept, _shots: &Snapshots<'_>) {}
    /// Whether it has something newer to draw than what it kept.
    fn is_ready(&mut self, shots: &Snapshots<'_>, ctx: &egui::Context) -> bool;
    /// Whether it waits for the person before it fetches anything again; what it kept stays until
    /// they have asked.
    fn waits_to_run(&self) -> bool {
        false
    }
    /// The person asked it to fetch again.
    fn run(&mut self, _ctx: &egui::Context) {}
    /// The name its price demand goes under, if it has any.
    fn quote_owner(&self) -> Option<u64> {
        None
    }
    /// The sidebar's side of a watchlist, for the edits it asks for.
    fn lists(&mut self) -> Option<&mut WatchlistPane> {
        None
    }
    /// Keeps an embedded News panel's page alive on `NewsHost` (and sleeps it while hidden).
    fn keep_news(&mut self, _host: &NewsHost, _now_ms: i64, _visible: bool) -> Option<u64> {
        None
    }
    /// Opens a headline clicked elsewhere in this embedded News panel, if its page matches.
    fn read_news(&mut self, _target: &StoryTarget) -> bool {
        false
    }
}

/// The view of a panel, or `None` for a kind this version cannot draw.
pub(super) fn open(
    panel: &Panel,
    store: &SharedStore,
    watchlist: &Arc<Mutex<WatchlistStore>>,
) -> Option<Box<dyn PanelView>> {
    match &panel.kind {
        PanelKind::Watchlist => Some(Box::new(watchlist::WatchlistPanel::new(panel))),
        PanelKind::Screener => Some(Box::new(screener::ScreenerPanel::new(
            panel,
            store.clone(),
            Arc::clone(watchlist),
        ))),
        PanelKind::Performance => Some(Box::new(performance::PerformancePanel::new(panel))),
        PanelKind::News => Some(Box::new(news::NewsPanel::new(panel))),
        PanelKind::OptionChain => Some(Box::new(options::OptionChainPanel::new(
            panel,
            store.clone(),
        ))),
        PanelKind::OrderChains => Some(Box::new(order_chains::OrderChainsPanel::new(panel))),
        PanelKind::Benchmarks => Some(Box::new(benchmarks::BenchmarksPanel::new(
            panel,
            store.clone(),
        ))),
        PanelKind::Positions
        | PanelKind::Orders
        | PanelKind::Trades
        | PanelKind::Balances => trading::TradingGridPanel::new(panel)
            .map(|view| Box::new(view) as Box<dyn PanelView>),
        PanelKind::Depth => Some(Box::new(depth::DepthPanel::new(panel))),
        PanelKind::TimeAndSales => Some(Box::new(tape::TimeAndSalesPanel::new(panel))),
        PanelKind::Futures => Some(Box::new(futures::FuturesPanel::new(panel))),
        PanelKind::OrderTicket | PanelKind::BookTrader | PanelKind::Unknown(_) => None,
    }
}

/// Quote-demand owners for panels: clear of the tab ids the sidebars use, the tab strips
/// (`1 << 60`), the portfolio cards (`1 << 61`) and the alert sheet (`1 << 62`).
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1 << 59);

fn quote_owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}
