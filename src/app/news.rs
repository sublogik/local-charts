//! The News page among the tabs: opening it, what it follows, and letting its feeds go.

use super::tabs::{SharedTabs, TabContent, TabSlot, TabState};
use super::window::WindowEnv;
use super::{AppAction, LocalChartsApp};
use crate::host::news::{Around, Listing, NewsHost, Saved, Settings, Symbol};
use crate::model::watchlist::WatchlistInstrument;
use crate::trading::ibkr::snapshot::Position;
use crate::ui::news::{NewsTab, Wish};
use crate::ui::window::tab_bar::TabBarEvent;
use eframe::egui;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// How often the page is told what the rest of the app looks at.
const FOLLOW_EVERY: Duration = Duration::from_millis(250);

/// What the windows have drawn of News, and when it was last told what is around it.
#[derive(Default)]
pub(super) struct Seen {
    revision: u64,
    followed: Option<Instant>,
}

pub(super) fn slot(id: u64, saved: &Saved) -> TabSlot {
    let tab = NewsTab::new(id, Settings::from(saved));
    TabSlot::new(TabContent::News(Box::new(tab)))
}

pub(super) fn show(ui: &mut egui::Ui, tab: &mut NewsTab, env: &WindowEnv) {
    let page = tab.id();
    if !env.tabs.windows().is_showing(page) {
        return;
    }
    let Some((window, _)) = env
        .tabs
        .windows()
        .snapshot()
        .into_iter()
        .find(|(w, _)| w.tabs.contains(&page))
    else {
        return;
    };
    env.tabs.undock(page);
    let chart = env.tabs.news_target(page, &window.tabs);
    let prices = env
        .tabs
        .recent_charts()
        .first()
        .copied()
        .or(chart)
        .and_then(|id| env.tabs.news_prices(id));
    if let Some(wish) = tab.ui(
        ui,
        &env.news,
        window.tabs.len() == 1,
        chart.is_some(),
        prices.as_ref(),
    ) {
        handle(ui, env, page, chart, wish);
    }
}

/// Transient placement only. The tab owns the page and remains the destination of
/// footer and watchlist clicks. Both surfaces are mutually exclusive in one window.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Dock {
    page: u64,
    chart: u64,
}

impl SharedTabs {
    fn undock(&self, page: u64) {
        let mut dock = lock(&self.news_dock);
        if dock.is_some_and(|d| d.page == page) {
            *dock = None;
        }
    }

    fn news_target(&self, page: u64, tabs: &[u64]) -> Option<u64> {
        self.recent_charts()
            .into_iter()
            .chain(tabs.iter().copied())
            .find(|id| {
                *id != page
                    && tabs.contains(id)
                    && self.content(*id).is_some_and(|slot| {
                        slot.try_lock()
                            .is_ok_and(|tab| matches!(&*tab, TabContent::Chart(_)))
                    })
            })
    }

    fn place_news(&self, dock: Option<Dock>, select: Option<u64>) {
        *lock(&self.news_dock) = dock;
        if let Some(id) = select {
            self.windows().select_tab(id);
        }
    }

    /// Moving or closing either tab ends its placement, even if the
    /// previous owner will never draw another frame.
    fn placed_news(&self) -> Option<Dock> {
        let dock = (*lock(&self.news_dock))?;
        if self
            .windows()
            .snapshot()
            .iter()
            .any(|(w, _)| w.tabs.contains(&dock.page) && w.tabs.contains(&dock.chart))
        {
            return Some(dock);
        }
        let mut current = lock(&self.news_dock);
        if *current == Some(dock) {
            *current = None;
        }
        None
    }

    fn news_prices(&self, id: u64) -> Option<crate::model::news::Prices> {
        let slot = self.content(id)?;
        let content = slot.try_lock().ok()?;
        let TabContent::Chart(chart) = &*content else {
            return None;
        };
        chart.news_prices(crate::clock::now_ms())
    }

    fn draw_news_dock(
        &self,
        ui: &mut egui::Ui,
        host: &NewsHost,
        chart: u64,
    ) -> Option<(u64, Wish)> {
        let Dock { page, chart: owner } = self.placed_news()?;
        if chart != owner || !self.windows().is_showing(chart) {
            return None;
        }
        let prices = self.news_prices(chart);
        let slot = self.content(page)?;
        let mut content = slot.try_lock().ok()?;
        let TabContent::News(tab) = &mut *content else {
            return None;
        };
        tab.panel(ui, host, prices.as_ref())
            .map(|wish| (page, wish))
    }
}

pub(super) fn show_dock(ui: &mut egui::Ui, env: &WindowEnv, chart: u64) {
    if let Some((page, wish)) = env.tabs.draw_news_dock(ui, &env.news, chart) {
        handle(ui, env, page, Some(chart), wish);
    }
}

fn handle(ui: &egui::Ui, env: &WindowEnv, page: u64, chart: Option<u64>, wish: Wish) {
    ui.ctx().request_repaint();
    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    let action = match wish {
        Wish::Dock => {
            return env
                .tabs
                .place_news(chart.map(|chart| Dock { page, chart }), chart);
        }
        Wish::Tab => return env.tabs.place_news(None, Some(page)),
        Wish::Close => return env.tabs.place_news(None, None),
        Wish::Chart(instrument) => {
            let label = instrument.source.display_symbol(&instrument.symbol);
            AppAction::OpenWatchlistInNewTab(WatchlistInstrument::new(
                instrument,
                label.clone(),
                label,
            ))
        }
        Wish::Finnhub => AppAction::OpenFinnhubSettings,
        Wish::Window => AppAction::OpenNews { window: true },
    };
    lock(&env.app_actions).push(action);
}

impl TabState {
    /// Shows the News tab, or opens one; `window` gives it a window to itself.
    pub(super) fn open_news(&mut self, window: bool, ctx: &egui::Context) {
        let id = self
            .find(|content| matches!(content, TabContent::News(_)))
            .unwrap_or_else(|| {
                let id = self.allocate_id();
                self.register(slot(id, &Saved::default()), None);
                id
            });
        if window
            && let Some(own) = self.window_of(id)
            && self.windows().tabs_of(own).len() > 1
        {
            self.windows()
                .apply(own, vec![TabBarEvent::MoveToNewWindow(id)]);
        }
        self.show(ctx, id);
        self.repaint_windows(ctx);
    }

    /// Wake the reader the headline came from, even if it was in another window.
    pub(super) fn read_news(&self, target: crate::model::news::StoryTarget, ctx: &egui::Context) {
        let id = target.page;
        let Some(content) = self.content(id) else {
            return;
        };
        {
            let mut content = lock(&content);
            let TabContent::News(tab) = &mut *content else {
                return;
            };
            tab.read(target);
        }
        self.show(ctx, id);
    }

    /// Puts pages out of sight to sleep and lets closed ones go. Says whether a page is open.
    pub(super) fn keep_news(&self, host: &NewsHost, now_ms: i64) -> bool {
        let dock = self.shared().placed_news();
        let mut open = Vec::new();
        for slot in self.slots() {
            // A tab that is being drawn this moment is open and in sight.
            match slot.content.try_lock().as_deref_mut() {
                Ok(TabContent::News(tab)) => {
                    let visible = self.windows().is_showing(tab.id())
                        || dock.is_some_and(|d| {
                            d.page == tab.id() && self.windows().is_showing(d.chart)
                        });
                    tab.rest(host, now_ms, visible);
                    open.push(tab.id());
                }
                Ok(_) => {}
                Err(_) => open.push(slot.id()),
            }
        }
        host.keep(&open);
        !open.is_empty()
    }
}

impl LocalChartsApp {
    pub(super) fn tick_news(&mut self, ctx: &egui::Context) {
        let open = self.tabs.keep_news(&self.news, super::now_ms());
        if !open || !self.news.is_awake() {
            // No background rebuilding of the watchlist and positions.
            if !open && self.news_seen.followed.take().is_some() {
                self.news.follow(Around::default());
            }
            return;
        }
        if self
            .news_seen
            .followed
            .is_none_or(|at| at.elapsed() >= FOLLOW_EVERY)
        {
            self.news_seen.followed = Some(Instant::now());
            self.news.follow(self.around_news());
        }
        let revision = self.news.revision();
        if self.news_seen.revision != revision {
            self.news_seen.revision = revision;
            self.tabs.repaint_windows(ctx);
        }
    }

    /// The market and the watchlist of the chart tab used last, and what the account holds.
    fn around_news(&self) -> Around {
        let dock = *lock(&self.tabs.shared().news_dock);
        let (chart, list) = dock
            .map(|d| d.chart)
            .or_else(|| self.tabs.shared().last_chart())
            .and_then(|id| self.tabs.content(id))
            .and_then(|content| match &*content.lock().ok()? {
                TabContent::Chart(workspace) => Some((
                    workspace
                        .focused_pine_target()
                        .map(|target| target.instrument),
                    workspace.selected_watchlist(),
                )),
                _ => None,
            })
            .unwrap_or_default();
        let watchlist = {
            let store = lock(&self.watchlist);
            let lists = store.lists();
            list.and_then(|id| lists.iter().find(|list| list.id == id))
                .or_else(|| lists.iter().find(|list| list.is_favorites))
                .or_else(|| lists.first())
                .into_iter()
                .flat_map(|list| list.entries.iter())
                .filter_map(|entry| entry.instrument())
                .filter(|item| item.card.is_none())
                .filter_map(|item| listing(&item.instrument))
                .collect()
        };
        Around {
            canadian: chart.as_ref().is_some_and(is_canadian),
            chart: chart.as_ref().and_then(listing),
            watchlist,
            positions: held(&self.account.view().snapshot.positions),
        }
    }
}

fn is_canadian(instrument: &InstrumentId) -> bool {
    instrument.source == DataSource::Ibkr
        && ibkr_listing::parse(&instrument.symbol).is_some_and(|listing| {
            listing.currency == "CAD" && listing.kind == ibkr_listing::Kind::Stock
        })
}

/// What a market is to the feeds. A market none of them knows, a coin for one, is still named, so
/// that the page says it has nothing on it instead of showing everything.
fn listing(instrument: &InstrumentId) -> Option<Listing> {
    let ticker = instrument.source.display_symbol(&instrument.symbol);
    let share = crate::host::fundamentals::security(instrument);
    let numbered = (instrument.source == DataSource::Ibkr)
        .then(|| ibkr_listing::parse(&instrument.symbol))
        .flatten()
        .and_then(|listing| Symbol::new(listing.con_id, listing.ticker));
    let mut symbol = numbered.or_else(|| Symbol::unnumbered(&ticker))?;
    symbol.us_ticker = share.as_ref().map(|share| share.as_str().into());
    let lookup = (symbol.conid == 0)
        .then(|| match &share {
            Some(share) => Some(share.as_str()),
            None if instrument.source == DataSource::Ibkr => Some(instrument.symbol.as_str()),
            None => None,
        })
        .flatten()
        .map(|name| local_charts_market::ports::gateway::ticker(name).into());
    Some(Listing {
        symbol,
        lookup,
        instrument: Some(instrument.clone()),
    })
}

/// Each contract that is held, once, whichever accounts hold it.
fn held(positions: &[Position]) -> Vec<Listing> {
    let mut seen = HashSet::new();
    positions
        .iter()
        .filter(|position| position.closed_ms.is_none() && position.news.quantity != 0.0)
        .filter_map(|position| {
            let contract = &position.news.contract;
            let mut symbol = Symbol::new(contract.id.conid, &contract.symbol)?;
            let instrument = contract.instrument();
            symbol.us_ticker = instrument
                .as_ref()
                .and_then(crate::host::fundamentals::security)
                .map(|share| share.as_str().into());
            seen.insert(symbol.conid).then_some(Listing {
                symbol,
                lookup: None,
                instrument,
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "news_tests.rs"]
mod tests;
