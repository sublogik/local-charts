//! The News page among the tabs: opening it, what it follows, and letting its feeds go.

use super::tabs::{SharedTabs, TabContent, TabSlot, TabState};
use super::window::WindowEnv;
use super::{AppAction, LocalChartsApp};
use crate::host::news::{Around, Listing, NewsHost, Saved, Settings, Symbol};
use crate::model::watchlist::WatchlistInstrument;
use crate::trading::ibkr::snapshot::Position;
use crate::ui::news::{NewsTab, Wish};
use eframe::egui;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Initial size for a standalone detached News `TabWindow`.
const NEWS_WINDOW_SIZE: egui::Vec2 = egui::vec2(560.0, 700.0);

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
    let chart = env
        .tabs
        .news_target(page, &window.tabs)
        .or_else(|| super::side_panel::chart_tab_for_dock(&env.tabs, page, 0));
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

/// Transient placement only. The single `NewsTab` lives either in `TabContent::News` (when shown
/// as a tab or standalone window) or in `SharedTabs::news_sidebar` (when docked without a strip
/// tab). Both surfaces are mutually exclusive so `NewsHost` never opens duplicate subscriptions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Dock {
    pub(super) page: u64,
    pub(super) chart: u64,
}

impl SharedTabs {
    pub(super) fn news_dock_open_in(&self, chart: u64) -> bool {
        self.placed_news().is_some_and(|dock| dock.chart == chart)
    }

    fn undock(&self, page: u64) {
        let mut dock = lock(&self.news_dock);
        if dock.is_some_and(|d| d.page == page) {
            *dock = None;
        }
    }

    fn can_dock_news(&self, id: u64) -> bool {
        self.content(id).is_some_and(|slot| {
            slot.try_lock().is_ok_and(|tab| {
                matches!(&*tab, TabContent::Chart(ws) if ws.shows_chart_tools())
            })
        })
    }

    fn news_target(&self, page: u64, tabs: &[u64]) -> Option<u64> {
        self.recent_charts()
            .into_iter()
            .chain(tabs.iter().copied())
            .find(|id| *id != page && tabs.contains(id) && self.can_dock_news(*id))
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
        let in_sidebar = self
            .news_sidebar
            .try_lock()
            .ok()
            .is_some_and(|sidebar| sidebar.as_ref().is_some_and(|tab| tab.id() == dock.page));
        let windows = self.windows().snapshot();
        let valid = if in_sidebar {
            windows.iter().any(|(w, _)| w.tabs.contains(&dock.chart))
        } else {
            windows
                .iter()
                .any(|(w, _)| w.tabs.contains(&dock.page) && w.tabs.contains(&dock.chart))
        };
        if valid {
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

    #[cfg(test)]
    fn draw_news_dock(
        &self,
        ui: &mut egui::Ui,
        host: &NewsHost,
        chart: u64,
    ) -> Option<(u64, Wish)> {
        let prices = self.news_prices(chart);
        self.draw_news_dock_with_prices(ui, host, chart, prices.as_ref(), None)
            .map(|(page, wish, _)| (page, wish))
    }

    fn draw_news_dock_with_prices(
        &self,
        ui: &mut egui::Ui,
        host: &NewsHost,
        chart: u64,
        prices: Option<&crate::model::news::Prices>,
        grid_news: Option<Option<crate::model::panel::RightSlotSpan>>,
    ) -> Option<(u64, Wish, Saved)> {
        let Dock { page, chart: owner } = self.placed_news()?;
        if chart != owner || !self.windows().is_showing(chart) {
            return None;
        }
        if let Ok(mut sidebar) = self.news_sidebar.try_lock()
            && let Some(tab) = sidebar.as_mut().filter(|tab| tab.id() == page)
        {
            let wish = tab.panel_with_grid(ui, host, prices, grid_news);
            let saved = tab.saved();
            if matches!(wish, Some(Wish::Close | Wish::Grid(_))) {
                *lock(&self.news_saved) = saved.clone();
            }
            return wish.map(|wish| (page, wish, saved));
        }
        let slot = self.content(page)?;
        let mut content = slot.try_lock().ok()?;
        let TabContent::News(tab) = &mut *content else {
            return None;
        };
        let wish = tab.panel_with_grid(ui, host, prices, grid_news);
        let saved = tab.saved();
        if matches!(wish, Some(Wish::Close | Wish::Grid(_))) {
            *lock(&self.news_saved) = saved.clone();
        }
        wish.map(|wish| (page, wish, saved))
    }
}

pub(super) fn show_dock_with_prices(
    ui: &mut egui::Ui,
    env: &WindowEnv,
    chart: u64,
    prices: Option<&crate::model::news::Prices>,
    grid_news: Option<Option<crate::model::panel::RightSlotSpan>>,
) -> Option<(Option<crate::model::panel::RightSlotSpan>, Saved)> {
    let (page, wish, saved) =
        env.tabs
            .draw_news_dock_with_prices(ui, &env.news, chart, prices, grid_news)?;
    if let Wish::Grid(target) = wish {
        env.tabs.place_news(None, None);
        ui.ctx().request_repaint();
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        return Some((target, saved));
    }
    handle(ui, env, page, Some(chart), wish);
    None
}

fn handle(ui: &egui::Ui, env: &WindowEnv, page: u64, chart: Option<u64>, wish: Wish) {
    ui.ctx().request_repaint();
    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    let action = match wish {
        Wish::Dock => {
            let Some(chart) = chart else { return };
            AppAction::DockNews { page, chart }
        }
        Wish::Tab => {
            if env.tabs.content(page).is_some() {
                return env.tabs.place_news(None, Some(page));
            }
            AppAction::OpenNewsTab {
                chart: chart.unwrap_or(0),
            }
        }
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
        Wish::Window => {
            env.tabs.place_news(None, None);
            AppAction::OpenNews { window: true }
        }
        Wish::Grid(_) => return,
    };
    lock(&env.app_actions).push(action);
}

impl TabState {
    /// Extracts a `TabContent::News` slot out of the tab strip & window host while preserving its
    /// exact `NewsTab` state (`id`, view/reader, settings, filters) for sidebar reuse.
    fn take_news_tab(&mut self, page: u64, ctx: &egui::Context) -> Option<NewsTab> {
        let content = self.content(page)?;
        let is_news = content
            .lock()
            .is_ok_and(|c| matches!(&*c, TabContent::News(_)));
        if !is_news {
            return None;
        }
        // Flush any unrelated pending closed tabs first so `take_closed()` below only drains `page`.
        self.drop_closed(ctx);
        self.windows().close_tab(page);
        let _ = self.windows().take_closed();
        self.remove_slot(page);
        let mut guard = lock(&content);
        let TabContent::News(tab) = &mut *guard else {
            return None;
        };
        let extracted = std::mem::replace(tab.as_mut(), NewsTab::new(0, Settings::default()));
        *lock(&self.shared().news_saved) = extracted.saved();
        Some(extracted)
    }

    /// Toggles the News sidebar in place on `tab` (blank tab or chart tab), creating no stray tab
    /// in any strip and reusing/reclaiming any existing `NewsTab` so `NewsHost` never duplicates
    /// feed subscriptions.
    pub(super) fn toggle_news_dock(&mut self, tab: u64, host: &NewsHost, ctx: &egui::Context) {
        if self.shared().news_dock_open_in(tab) {
            let page = lock(&self.shared().news_dock).map(|d| d.page);
            if let Some(page) = page {
                if let Some(sidebar) = lock(&self.shared().news_sidebar)
                    .as_mut()
                    .filter(|n| n.id() == page)
                {
                    *lock(&self.shared().news_saved) = sidebar.saved();
                    sidebar.sleep(host);
                } else if let Some(content) = self.content(page)
                    && let TabContent::News(news) = &mut *lock(&content)
                {
                    *lock(&self.shared().news_saved) = news.saved();
                    news.sleep(host);
                }
            }
            *lock(&self.shared().news_dock) = None;
            self.repaint_windows(ctx);
            return;
        }
        if self.window_of(tab).is_none() || !self.shared().can_dock_news(tab) {
            return;
        }
        let page = if let Some(existing) =
            self.find(|content| matches!(content, TabContent::News(_)))
        {
            if let Some(news_tab) = self.take_news_tab(existing, ctx) {
                *lock(&self.shared().news_sidebar) = Some(news_tab);
                existing
            } else {
                return;
            }
        } else if let Some(existing) = lock(&self.shared().news_sidebar).as_ref().map(NewsTab::id) {
            existing
        } else {
            let id = self.allocate_id();
            let saved = lock(&self.shared().news_saved).clone();
            *lock(&self.shared().news_sidebar) = Some(NewsTab::new(id, Settings::from(&saved)));
            id
        };
        *lock(&self.shared().news_dock) = Some(Dock { page, chart: tab });
        self.repaint_windows(ctx);
    }

    /// Docks an existing `TabContent::News` tab (`page`) into `preferred_chart`'s sidebar in one
    /// click, closing its standalone `TabWindow` or removing the dragged tab cleanly while
    /// preserving feed selection, filters, and reader state.
    pub(super) fn dock_news(&mut self, page: u64, preferred_chart: u64, ctx: &egui::Context) {
        let target = if preferred_chart != page
            && self.window_of(preferred_chart).is_some()
            && self.shared().can_dock_news(preferred_chart)
        {
            Some(preferred_chart)
        } else {
            super::side_panel::chart_tab_for_dock(self.shared(), page, preferred_chart)
        };
        let Some(chart) = target else { return };
        let Some(news_tab) = self.take_news_tab(page, ctx) else {
            return;
        };
        *lock(&self.shared().news_sidebar) = Some(news_tab);
        *lock(&self.shared().news_dock) = Some(Dock { page, chart });
        self.show(ctx, chart);
        self.repaint_windows(ctx);
    }

    /// Promotes the sidebar-backed News panel into a `TabContent::News` tab in `chart`'s window.
    pub(super) fn open_news_tab(&mut self, chart: u64, ctx: &egui::Context) {
        *lock(&self.shared().news_dock) = None;
        if let Some(existing) = self.find(|content| matches!(content, TabContent::News(_))) {
            self.show(ctx, existing);
            self.repaint_windows(ctx);
            return;
        }
        let Some(news_tab) = lock(&self.shared().news_sidebar).take() else {
            return;
        };
        let id = news_tab.id();
        let window = self.window_of(chart);
        self.register(TabSlot::new(TabContent::News(Box::new(news_tab))), window);
        self.show(ctx, id);
        self.repaint_windows(ctx);
    }

    /// Shows the News tab, or opens one; `window` gives it a window to itself.
    pub(super) fn open_news(&mut self, window: bool, ctx: &egui::Context) {
        *lock(&self.shared().news_dock) = None;
        if let Some(id) = self.find(|content| matches!(content, TabContent::News(_))) {
            if window
                && let Some(own) = self.window_of(id)
                && self.windows().tabs_of(own).len() > 1
            {
                self.windows().detach_tab_sized(id, NEWS_WINDOW_SIZE);
            }
            self.show(ctx, id);
            self.repaint_windows(ctx);
            return;
        }
        let (id, slot) = if let Some(news_tab) = lock(&self.shared().news_sidebar).take() {
            let id = news_tab.id();
            (id, TabSlot::new(TabContent::News(Box::new(news_tab))))
        } else {
            let id = self.allocate_id();
            let saved = lock(&self.shared().news_saved).clone();
            (id, slot(id, &saved))
        };
        if window {
            self.track(slot);
            self.windows().new_window_sized(id, NEWS_WINDOW_SIZE);
        } else {
            self.register(slot, None);
        }
        self.show(ctx, id);
        self.repaint_windows(ctx);
    }

    /// Wake the reader the headline came from, even if it was in another window or in the sidebar.
    pub(super) fn read_news(
        &mut self,
        target: crate::model::news::StoryTarget,
        ctx: &egui::Context,
    ) {
        let id = target.page;
        if let Some(content) = self.content(id) {
            {
                let mut content = lock(&content);
                let TabContent::News(tab) = &mut *content else {
                    return;
                };
                tab.read(target);
            }
            self.show(ctx, id);
            return;
        }
        let handled = {
            let mut sidebar = lock(&self.shared().news_sidebar);
            if let Some(tab) = sidebar.as_mut().filter(|tab| tab.id() == id) {
                tab.read(target.clone());
                true
            } else {
                false
            }
        };
        if handled {
            if let Some(dock) = self.shared().placed_news().filter(|d| d.page == id) {
                self.show(ctx, dock.chart);
                self.repaint_windows(ctx);
            } else {
                self.open_news(false, ctx);
            }
            return;
        }
        let target_tab = self.slots().iter().find_map(|slot| {
            let mut content = slot.content.lock().ok()?;
            let TabContent::Chart(workspace) = &mut *content else {
                return None;
            };
            workspace.read_news(&target).then_some(workspace.id())
        });
        if let Some(tab_id) = target_tab {
            self.show(ctx, tab_id);
            self.repaint_windows(ctx);
        }
    }

    /// Puts pages out of sight to sleep and lets closed ones go. Says whether a page is open.
    pub(super) fn keep_news(&self, host: &NewsHost, now_ms: i64) -> bool {
        let dock = self.shared().placed_news();
        let mut open = Vec::new();
        let mut chart_locked = false;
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
                Ok(TabContent::Chart(workspace)) => {
                    let visible = self.windows().is_showing(workspace.id());
                    open.extend(workspace.keep_news(host, now_ms, visible));
                }
                Ok(_) => {}
                Err(_) => {
                    chart_locked = true;
                    open.push(slot.id());
                }
            }
        }
        match self.shared().news_sidebar.try_lock() {
            Ok(mut sidebar) => {
                if let Some(tab) = sidebar.as_mut() {
                    let docked = dock.is_some_and(|d| d.page == tab.id());
                    let visible = docked
                        && dock.is_some_and(|d| self.windows().is_showing(d.chart));
                    tab.rest(host, now_ms, visible);
                    if docked {
                        open.push(tab.id());
                    }
                }
            }
            Err(_) => {
                if let Some(d) = dock {
                    open.push(d.page);
                }
            }
        }
        if !chart_locked {
            host.keep(&open);
        }
        !open.is_empty() || chart_locked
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
        let dock = self.tabs.shared().placed_news();
        let (chart, list) = dock
            .map(|d| d.chart)
            .filter(|id| self.tabs.content(*id).is_some())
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
        let detached_list = self.tabs.slots().iter().find_map(|slot| {
            let guard = slot.content.try_lock().ok()?;
            let TabContent::SidePanel(panel) = &*guard else {
                return None;
            };
            panel.detached_watchlist_state().map(|(_, list, _)| list)
        });
        let list = detached_list.unwrap_or(list);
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
