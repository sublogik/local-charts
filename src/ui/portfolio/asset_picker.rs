//! A search sheet that picks one market for a portfolio: the first step of "Add Transaction"
//! (which asset is it for?) and of "Match…" in the CoinMarketCap import. Searches the crypto
//! sources or the stock source as you type (debounced, off the UI thread) and hands back the
//! chosen `SearchResult`; the host turns it into a `PortfolioAsset`.

use super::dialog;
use crate::i18n::tr;
use crate::service::provider_message;
use crate::service::work_queue::{self, PendingAll};
use crate::store::SharedStore;
use crate::ui::chart::picker_kit::recents::{self, RecentMarket};
use crate::ui::chart::picker_kit::suggestions::{self, Chip, prediction_topics};
use crate::ui::chart::picker_kit::{self, art, results, widgets};
use crate::ui::chart::symbol_picker::feeds::Feeds;
use crate::ui::icons::Icon;
use crate::ui::kit;
use eframe::egui::{self, Id, Ui, vec2};
use local_charts_market::error::ProviderError;
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::DataSource;
use local_charts_market_core::market::well_known;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEBOUNCE: Duration = Duration::from_millis(300);
pub const CRYPTO_SOURCES: [DataSource; 17] = [
    DataSource::Binance,
    DataSource::Coinbase,
    DataSource::Okx,
    DataSource::Kraken,
    DataSource::Bybit,
    DataSource::Bitget,
    DataSource::KuCoin,
    DataSource::BingX,
    DataSource::Gate,
    DataSource::Mexc,
    DataSource::Bitvavo,
    DataSource::Bitstamp,
    DataSource::Bitpanda,
    DataSource::Robinhood,
    DataSource::Hyperliquid,
    DataSource::CoinGecko,
    DataSource::DexScreener,
];
pub const STOCK_SOURCES: [DataSource; 3] = [DataSource::Alpaca, DataSource::Yahoo, DataSource::Vci];

/// A provider's ticker search: results, or why there are none.
pub type SearchFn =
    Arc<dyn Fn(DataSource, &str) -> Result<Vec<SearchResult>, ProviderError> + Send + Sync>;

type Answer = Result<Vec<SearchResult>, ProviderError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickerTab {
    Crypto,
    Stocks,
    Predictions,
}

impl PickerTab {
    const ALL: [Self; 3] = [Self::Crypto, Self::Stocks, Self::Predictions];

    /// The section whose search covers `source`: the one a recent market of it belongs to.
    fn searching(source: DataSource) -> Option<Self> {
        if STOCK_SOURCES.contains(&source) {
            Some(Self::Stocks)
        } else if CRYPTO_SOURCES.contains(&source) {
            Some(Self::Crypto)
        } else {
            None
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Crypto => tr!("Crypto"),
            Self::Stocks => tr!("Stocks"),
            Self::Predictions => tr!("Predictions"),
        }
    }

    fn scene(self) -> art::Scene {
        match self {
            Self::Crypto => art::Scene::Crypto,
            Self::Stocks => art::Scene::Stocks,
            Self::Predictions => art::Scene::Predictions,
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Crypto => Icon::BitcoinCircle,
            Self::Stocks => Icon::BuildingColumns,
            Self::Predictions => Icon::Percent,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Crypto => tr!("Ticker symbol (e.g. BTC or PEPE)"),
            Self::Stocks => tr!("US stock symbol or company name (e.g. AAPL)"),
            Self::Predictions => tr!("Search markets (e.g. Bitcoin, Fed, election)"),
        }
    }
}

pub struct AssetPickerState {
    pub title: String,
    pub subtitle: String,
    pub action_label: String,
    pub tab: PickerTab,
    /// The sections offered.
    tabs: &'static [PickerTab],
    /// The prediction-market provider the Predictions section searches.
    pub provider: DataSource,
    pub query: String,
    pub selected: Option<SearchResult>,
    results: Vec<(DataSource, Answer)>,
    searched_query: String,
    searched_tab: Option<PickerTab>,
    /// The search under way, one job per provider.
    inbox: Option<PendingAll<(DataSource, Answer)>>,
    debounce: Option<Instant>,
    search: SearchFn,
    focus: bool,
    /// The markets picked before (the symbol picker's list); loaded when the sheet first draws.
    recents: Vec<RecentMarket>,
    feeds: Option<Feeds>,
    /// The list changed in the sheet and still has to be saved.
    recents_dirty: bool,
    /// Which markets the caller can take.
    offers: fn(&SearchResult) -> bool,
}

#[derive(Clone, Debug)]
pub enum AssetPickerOutcome {
    Choose(Box<SearchResult>),
    Cancel,
}

impl AssetPickerState {
    pub fn new(title: &str, subtitle: &str, action_label: &str) -> Self {
        Self::with_search(
            title,
            subtitle,
            action_label,
            Arc::new(crate::service::search),
        )
    }

    pub fn with_search(title: &str, subtitle: &str, action_label: &str, search: SearchFn) -> Self {
        Self {
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            action_label: action_label.to_owned(),
            tab: PickerTab::Crypto,
            tabs: &PickerTab::ALL,
            provider: DataSource::Polymarket,
            query: String::new(),
            selected: None,
            results: Vec::new(),
            searched_query: String::new(),
            searched_tab: None,
            inbox: None,
            debounce: None,
            search,
            focus: true,
            recents: Vec::new(),
            feeds: None,
            recents_dirty: false,
            offers: |_| true,
        }
    }

    /// Offers only what a portfolio can hold.
    pub fn for_holdings(mut self) -> Self {
        self.offers = holdable;
        self
    }

    /// Offers only `tabs`, for a caller that cannot use what the others find.
    pub fn with_tabs(mut self, tabs: &'static [PickerTab]) -> Self {
        self.tabs = tabs;
        self
    }

    /// Opens on a search already typed, for a caller that knows what is being looked for.
    pub fn with_query(mut self, query: &str) -> Self {
        self.query = query.to_owned();
        self.touch();
        self
    }

    /// The portfolio can search only its supported venues. A typed prefix overrides a hidden
    /// feed for this query without changing the saved preferences shared with chart search.
    fn explicit_source(&self) -> Option<(DataSource, String)> {
        let parsed = local_charts_market_core::market::venue::parse(
            &self.query,
            crate::service::keychain::api_keys::stock_source(),
        )?;
        let source = parsed.source?;
        let matches = PickerTab::searching(source) == Some(self.tab)
            || self.tab == PickerTab::Predictions
                && widgets::PREDICTION_PROVIDERS.contains(&source);
        matches.then_some((source, parsed.symbol))
    }

    fn shown(&self, source: DataSource) -> bool {
        self.feeds
            .as_ref()
            .is_none_or(|feeds| feeds.contains(source))
    }

    pub fn sources(&self) -> Vec<DataSource> {
        if let Some((source, _)) = self.explicit_source() {
            return vec![source];
        }
        let mut sources = match self.tab {
            PickerTab::Crypto => CRYPTO_SOURCES.to_vec(),
            PickerTab::Stocks => STOCK_SOURCES.to_vec(),
            PickerTab::Predictions => vec![self.provider],
        };
        sources.retain(|&source| self.shown(source));
        sources
    }

    fn match_provider(&mut self) {
        if !self.shown(self.provider)
            && let Some(other) = widgets::PREDICTION_PROVIDERS
                .into_iter()
                .find(|&source| self.shown(source))
        {
            self.provider = other;
        }
    }

    fn feeds_changed(&mut self) {
        self.match_provider();
        self.inbox = None;
        self.searched_tab = None;
        self.touch();
    }

    /// Switches the prediction-market provider and searches it again.
    pub fn select_provider(&mut self, provider: DataSource) {
        if self.provider != provider {
            self.provider = provider;
            self.selected = None;
            self.results.clear();
            self.searched_tab = None;
            self.inbox = None;
            self.touch();
        }
    }

    pub fn is_loading(&self) -> bool {
        self.inbox.is_some()
    }

    #[cfg(test)]
    pub fn results(&self) -> &[(DataSource, Result<Vec<SearchResult>, ProviderError>)] {
        &self.results
    }

    /// Call after the query or tab changed: a search starts once typing pauses.
    pub fn touch(&mut self) {
        if self.query.trim() == self.searched_query && self.searched_tab == Some(self.tab) {
            self.debounce = None;
            return;
        }
        self.selected = None;
        self.results.clear();
        if self.query.trim().is_empty() {
            self.debounce = None;
            self.inbox = None;
            self.searched_query.clear();
        } else {
            self.debounce = Some(Instant::now());
        }
    }

    /// Selects a recent market on the section that searches its source, switching to it. A source
    /// no section searches leaves the section as it is.
    fn pick_recent(&mut self, result: SearchResult) {
        if let Some(tab) = PickerTab::searching(result.source) {
            self.select_tab(tab);
        }
        self.selected = Some(result);
    }

    pub fn select_tab(&mut self, tab: PickerTab) {
        if self.tab != tab {
            self.tab = tab;
            self.selected = None;
            self.results.clear();
            self.searched_tab = None;
            self.inbox = None;
            self.touch();
        }
    }

    /// Whether a search should start now: the query or tab changed and typing has paused.
    pub fn is_due(&self, now: Instant) -> bool {
        self.inbox.is_none()
            && self
                .debounce
                .is_some_and(|since| now.duration_since(since) >= DEBOUNCE)
            && (self.query.trim() != self.searched_query || self.searched_tab != Some(self.tab))
    }

    /// Starts the search for the current query: each provider on its own workers, so the
    /// rate-limited ones keep their lanes.
    pub fn start(&mut self, ctx: &egui::Context) {
        self.debounce = None;
        let query = self.query.trim().to_owned();
        self.searched_query = query.clone();
        self.searched_tab = Some(self.tab);
        if query.is_empty() {
            self.results.clear();
            return;
        }
        let sources = self.sources();
        let query = self.explicit_source().map_or(query, |(_, symbol)| symbol);
        if sources.is_empty() || query.is_empty() {
            self.inbox = None;
            self.results.clear();
            return;
        }
        let searches = sources.into_iter().map(|source| {
            let search = Arc::clone(&self.search);
            let query = query.clone();
            work_queue::start_search(source, Some(ctx.into()), move || {
                (source, search(source, &query))
            })
        });
        self.inbox = Some(PendingAll::new(searches));
    }

    /// Takes a finished search, once every provider has ended. Results arrive in source priority
    /// order; a provider whose job ended without an answer is left out.
    pub fn receive(&mut self) {
        let Some(batch) = self.inbox.as_mut().and_then(PendingAll::poll) else {
            return;
        };
        self.inbox = None;
        let mut batch: Vec<(DataSource, Answer)> = batch.into_iter().flatten().collect();
        if self.query.trim() != self.searched_query || self.searched_tab != Some(self.tab) {
            return;
        }
        let sources = self.sources();
        let order = |source: DataSource| {
            sources
                .iter()
                .position(|candidate| *candidate == source)
                .unwrap_or(usize::MAX)
        };
        batch.sort_by_key(|(source, _)| order(*source));
        let query = self
            .explicit_source()
            .map_or_else(|| self.searched_query.clone(), |(_, symbol)| symbol);
        let offers = self.offers;
        self.results = batch
            .into_iter()
            .map(|(source, result)| {
                (
                    source,
                    result.map(|mut hits| {
                        hits.retain(offers);
                        crate::service::discovery::rank::rank_results(hits, &query)
                    }),
                )
            })
            .collect();
    }
}

/// Whether a portfolio can hold `result`.
fn holdable(result: &SearchResult) -> bool {
    crate::model::portfolio::holdable(result.source, &result.full_symbol)
}

// MARK: View

// Enough for the shared page's two columns of feed names and switches.
const FEED_WIDTH: f32 = 458.;
const SEARCH_ID: &str = "portfolio_asset_search_field";

/// A sheet with its own section switcher, search box, suggestion chips, result list and
/// footer, built from the pieces in `picker_kit` that the symbol picker shares.
pub fn show(
    ctx: &egui::Context,
    state: &mut AssetPickerState,
    store: &SharedStore,
) -> Option<AssetPickerOutcome> {
    if let Some(feeds) = &mut state.feeds {
        if feeds.changed_elsewhere(store) {
            state.feeds_changed();
        }
    } else if let Ok(inner) = store.lock() {
        state.recents = recents::load_recents(&inner);
        state.feeds = Some(Feeds::load(&inner, None));
        state.match_provider();
    }
    let managing = state.feeds.as_ref().is_some_and(|feeds| feeds.editing);
    state.receive();
    if !managing && state.feeds.is_some() && state.is_due(Instant::now()) {
        state.start(ctx);
    }
    if state.debounce.is_some() || state.is_loading() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let mut size = dialog::size(ctx, picker_kit::SHEET_SIZE);
    if managing {
        // The embedded page uses its own clip for the feed rows. On axes
        // which must scroll we give it the entire visible surface.
        let visible = ctx.content_rect().size();
        if size.x < FEED_WIDTH {
            size.x = visible.x.min(FEED_WIDTH);
        }
        if size.y < picker_kit::SHEET_SIZE.y {
            size.y = visible.y.min(picker_kit::SHEET_SIZE.y);
        }
    }
    let search_id = Id::unique(SEARCH_ID);
    let field_focused = ctx.memory(|memory| memory.has_focus(search_id));
    let mut outcome = None;

    let modal_id = crate::ui::kit::sheet::window_id(ctx, Id::unique("portfolio-asset-picker"));
    let (_, escaped) = kit::sheet::show_escapable(ctx, modal_id, size.x, |ui| {
        ui.spacing_mut().item_spacing = vec2(8., 0.);
        if managing && let Some(feeds) = &mut state.feeds {
            // The shared Feeds page scrolls only the provider list. Its preferences
            // and the two columns of names need room of their own at high zoom.
            kit::scroll::keep_bars_visible(ui);
            let changed = egui::ScrollArea::both()
                .id_salt("portfolio-feeds")
                .max_width(size.x)
                .max_height(size.y)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let full = vec2(
                        ui.available_width().max(FEED_WIDTH),
                        picker_kit::SHEET_SIZE.y,
                    );
                    let area = ui.allocate_exact_size(full, egui::Sense::hover()).0;
                    feeds.page(ui, area, store)
                })
                .inner;
            if changed {
                state.feeds_changed();
            }
            return;
        }
        let label = state.action_label.clone();
        let buttons = dialog::Buttons::new(&label);
        let banner = if state.selected.is_some() { 52. } else { 0. };
        dialog::body(ui, size.y - buttons.height(ui) - banner, |ui, height| {
            show_body(ui, height, state, search_id, &mut outcome);
        });
        if let Some(selected) = &state.selected {
            let padding = if ui.available_width() < 420. {
                picker_kit::PADDING / 2.
            } else {
                picker_kit::PADDING
            };
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(padding as i8, 0))
                .show(ui, |ui| {
                    widgets::selected_banner(ui, selected, ui.available_width().min(430.))
                });
            ui.add_space(6.);
        }
        match buttons.show(ui, state.selected.is_some(), false) {
            Some(dialog::Action::Accept) => {
                if let Some(selected) = state.selected.clone() {
                    outcome = Some(AssetPickerOutcome::Choose(Box::new(selected)));
                }
            }
            Some(dialog::Action::Cancel) => outcome = Some(AssetPickerOutcome::Cancel),
            None => {}
        }
    });
    if managing && let Some(feeds) = &mut state.feeds {
        if escaped {
            feeds.editing = false;
        }
        if !feeds.editing {
            state.focus = true;
            ctx.request_repaint();
        }
        return None;
    }
    if escaped {
        outcome = Some(AssetPickerOutcome::Cancel);
    } else if outcome.is_none()
        && !field_focused
        && ctx.input(|input| input.key_pressed(egui::Key::Enter))
        && let Some(selected) = state.selected.clone()
    {
        outcome = Some(AssetPickerOutcome::Choose(Box::new(selected)));
    }
    if let Some(AssetPickerOutcome::Choose(result)) = &outcome
        && recents::record_recent(&mut state.recents, result)
    {
        state.recents_dirty = true;
    }
    if std::mem::take(&mut state.recents_dirty)
        && let Ok(store) = store.lock()
    {
        recents::store_recents(&store, &state.recents);
    }
    outcome
}

fn show_body(
    ui: &mut Ui,
    height: f32,
    state: &mut AssetPickerState,
    search_id: Id,
    outcome: &mut Option<AssetPickerOutcome>,
) {
    let top = ui.cursor().top();
    let compact = height < 360.;
    let gap = if compact { 5. } else { 14. };
    if compact {
        ui.strong(&state.title).on_hover_text(&state.subtitle);
    } else if ui.available_width() >= 540. && height >= 435. {
        widgets::header(ui, state.tab.scene(), &state.title, &state.subtitle);
    } else {
        dialog::heading(ui, &state.title, &state.subtitle);
    }
    ui.add_space(gap);
    let items: Vec<_> = state
        .tabs
        .iter()
        .map(|&tab| kit::TabItem {
            value: tab,
            title: tab.title(),
            icon: tab.icon(),
            count: 0,
        })
        .collect();
    let mut selected = state.tab;
    dialog::tabs(
        ui,
        ui.scope_id().with("asset-picker-tabs"),
        &items,
        &mut selected,
    );
    if selected != state.tab {
        state.select_tab(selected);
        state.focus = true;
    }
    ui.add_space(gap);

    let focus = std::mem::take(&mut state.focus);
    let controls = |ui: &mut Ui, state: &mut AssetPickerState| {
        if let Some(feeds) = &mut state.feeds {
            let label = tr!("Feeds · {count}", count = feeds.visible.len());
            if kit::neutral_button(ui, &label, false, true, false, 0.).clicked() {
                feeds.editing = true;
                ui.memory_mut(|memory| memory.surrender_focus(search_id));
                ui.ctx().request_repaint();
            }
        }
        if state.tab == PickerTab::Predictions {
            if let Some((source, _)) = state.explicit_source() {
                ui.label(source.display_name());
            } else if widgets::PREDICTION_PROVIDERS
                .iter()
                .all(|&source| state.shown(source))
            {
                if let Some(provider) = widgets::provider_menu(ui, state.provider) {
                    state.select_provider(provider);
                }
            } else if state.shown(state.provider) {
                ui.label(state.provider.display_name());
            }
        }
    };
    let stacked = ui.available_width() < 380.
        || (state.tab == PickerTab::Predictions && ui.available_width() < 540.);
    if stacked {
        ui.horizontal_wrapped(|ui| controls(ui, state));
        ui.add_space(gap);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        if !stacked {
            controls(ui, state);
        }
        let searching = state.is_loading() || state.debounce.is_some();
        let event = kit::search_box::search_box(
            ui,
            Icon::Magnifier,
            &mut state.query,
            searching,
            state.tab.placeholder(),
            search_id,
            focus,
        );
        if event.changed {
            state.touch();
        }
        if event.cleared {
            state.query.clear();
            state.touch();
        }
        if event.submitted {
            // Return picks the first result; on a selection that already is the first, it adds.
            if let Some(first) = state.first_hit() {
                if state
                    .selected
                    .as_ref()
                    .is_some_and(|selected| results::same_market(selected, &first))
                {
                    *outcome = Some(AssetPickerOutcome::Choose(Box::new(first)));
                } else {
                    state.selected = Some(first);
                }
            }
        }
    });
    ui.add_space(gap);
    let height = (height - (ui.cursor().top() - top)).max(136.);
    let (content, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    let mut content_ui = ui.new_child(egui::UiBuilder::new().max_rect(content));
    content_ui.set_clip_rect(ui.clip_rect().intersect(content));
    let ui = &mut content_ui;
    if state.sources().is_empty() {
        widgets::no_results(
            ui,
            tr!("No feeds selected for this tab"),
            tr!("Open Feeds to choose which providers to search."),
        );
        return;
    }
    if state.query.trim().is_empty() {
        idle(ui, state, outcome);
        return;
    }
    let searching = state.is_loading() || state.debounce.is_some();
    let sections = state.sections();
    if !sections.is_empty() {
        if let Some(chosen) = results::source_groups(ui, &sections, &mut state.selected) {
            *outcome = Some(AssetPickerOutcome::Choose(Box::new(chosen)));
        }
    } else if !searching && state.has_answer() {
        if let Some(error) = state.first_error() {
            widgets::no_results(ui, tr!("Search Failed"), &error);
        } else {
            let query = state.query.trim().to_owned();
            widgets::no_results(
                ui,
                &tr!("No Results for “{query}”", query = query),
                tr!("Check the spelling or try a new search."),
            );
        }
    }
}

/// Suggestion chips while the box is empty; they scroll rather than push the sheet.
fn idle(ui: &mut Ui, state: &mut AssetPickerState, outcome: &mut Option<AssetPickerOutcome>) {
    let mut search = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let Some(&source) = state.sources().first() else {
                return;
            };
            match state.tab {
                PickerTab::Crypto => {
                    let items = well_known::COINS.map(|coin| Chip::Logo(coin.ticker, source));
                    if let Some(index) =
                        suggestions::suggestion_grid(ui, tr!("Suggestions"), &items)
                    {
                        search = Some(well_known::COINS[index].ticker);
                    }
                }
                PickerTab::Stocks => {
                    let items = well_known::STOCKS.map(|stock| Chip::Logo(stock.ticker, source));
                    if let Some(index) =
                        suggestions::suggestion_grid(ui, tr!("Suggestions"), &items)
                    {
                        search = Some(well_known::STOCKS[index].ticker);
                    }
                }
                PickerTab::Predictions => {
                    let items =
                        prediction_topics().map(|(title, _, icon)| Chip::Symbol(title, icon));
                    if let Some(index) =
                        suggestions::suggestion_grid(ui, tr!("Popular topics"), &items)
                    {
                        search = Some(prediction_topics()[index].1);
                    }
                }
            }
            let offers = |result: &SearchResult| {
                (state.offers)(result)
                    && state
                        .feeds
                        .as_ref()
                        .is_none_or(|feeds| feeds.contains(result.source))
            };
            let has_recent = state.recents.iter().any(|recent| offers(&recent.result()));
            if state.tab != PickerTab::Predictions && has_recent {
                ui.add_space(16.0);
                let recents =
                    widgets::recents_card(ui, &mut state.recents, state.selected.as_ref(), offers);
                if let Some(result) = recents.commit {
                    *outcome = Some(AssetPickerOutcome::Choose(Box::new(result)));
                } else if let Some(result) = recents.pick {
                    state.pick_recent(result);
                }
                state.recents_dirty |= recents.changed;
            }
        });
    if let Some(query) = search {
        state.query = query.to_owned();
        state.touch();
        state.debounce = Some(Instant::now() - DEBOUNCE);
        state.focus = true;
    }
}

impl AssetPickerState {
    /// The answered sources that have hits, as the result list draws them.
    fn sections(&self) -> Vec<(DataSource, Vec<SearchResult>)> {
        self.results
            .iter()
            .filter_map(|(source, result)| match result {
                Ok(hits) if !hits.is_empty() => {
                    Some((*source, hits.iter().take(20).cloned().collect()))
                }
                _ => None,
            })
            .collect()
    }

    fn first_hit(&self) -> Option<SearchResult> {
        self.sections()
            .into_iter()
            .flat_map(|(_, hits)| hits)
            .next()
    }

    /// Whether a search has come back for the current query and section.
    fn has_answer(&self) -> bool {
        !self.results.is_empty()
            && self.query.trim() == self.searched_query
            && self.searched_tab == Some(self.tab)
    }

    fn first_error(&self) -> Option<String> {
        self.results
            .iter()
            .find_map(|(_, result)| result.as_ref().err().map(provider_message::message))
    }
}

/// Search fixtures and the shared suggestion grid still use the regular
/// artwork cache. Seed local misses so they draw monograms without I/O.
/// The shared cache is memory-only under test.
#[cfg(test)]
pub(super) fn offline_artwork() {
    use crate::service::{cache::lookup, image::icon};
    let missing = |source: DataSource, ticker: &str| {
        let key = format!("{}:{}", source.watchlist_slug(), ticker.to_lowercase());
        lookup::shared().put(icon::NAMESPACES[0], &key, &None::<String>);
        if source.may_be_traditional(ticker) {
            lookup::shared().put(
                icon::NAMESPACES[0],
                &format!("{key}#listed"),
                &None::<String>,
            );
        }
    };
    for coin in well_known::COINS {
        missing(DataSource::Binance, &format!("{}USDT", coin.ticker));
    }
    for stock in well_known::STOCKS {
        for source in STOCK_SOURCES {
            missing(source, stock.ticker);
        }
    }
    for ticker in ["BTC", "WBTC", "ETH", "SOL", "BTCUSDT.P"] {
        missing(DataSource::Binance, &format!("{ticker}USDT"));
    }
    missing(DataSource::Binance, "BTCUSDT.P");
    missing(DataSource::DexScreener, "0xabc");
    missing(DataSource::Alpaca, "AAPL");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::work_queue::wait_until;
    use eframe::egui::{Rect, pos2};
    use local_charts_market::error::ErrorKind;
    use std::sync::Mutex;

    fn hit(source: DataSource, symbol: &str, full: &str) -> SearchResult {
        SearchResult {
            etf: false,
            future: None,
            symbol: symbol.into(),
            full_symbol: full.into(),
            source,
            price: None,
            event: None,
            base: None,
            quote: None,
            names: Default::default(),
        }
    }

    #[allow(clippy::type_complexity)]
    fn fake() -> (SearchFn, Arc<Mutex<Vec<(DataSource, String)>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let search: SearchFn = Arc::new(move |source, query| {
            recorded.lock().unwrap().push((source, query.to_owned()));
            match source {
                DataSource::Binance => Ok(vec![
                    hit(source, "BTC/USDT", "BTCUSDT"),
                    hit(source, "WBTC/USDT", "WBTCUSDT"),
                ]),
                DataSource::Coinbase
                | DataSource::Okx
                | DataSource::Kraken
                | DataSource::Bybit
                | DataSource::Bitget
                | DataSource::KuCoin
                | DataSource::BingX
                | DataSource::Gate
                | DataSource::Mexc
                | DataSource::Bitvavo
                | DataSource::Bitstamp
                | DataSource::Bitpanda
                | DataSource::Robinhood
                | DataSource::Hyperliquid => Ok(vec![]),
                DataSource::CoinGecko => Err(ProviderError::new(
                    DataSource::CoinGecko,
                    ErrorKind::RateLimited,
                )),
                _ => Ok(vec![hit(source, "BTC/WETH", "0xabc")]),
            }
        });
        (search, calls)
    }

    fn wait(state: &mut AssetPickerState) {
        wait_until("the search never ended", || {
            state.receive();
            !state.is_loading()
        });
    }

    #[test]
    fn a_covered_asset_picker_waits_for_its_own_escape() {
        let mut state =
            AssetPickerState::with_search("Add asset", "Select an asset", "Continue", fake().0);
        let store = memory_store();
        crate::ui::kit::sheet::under_another_sheet("min-asset-picker", vec2(960.0, 620.0), |ctx| {
            assert!(show(ctx, &mut state, &store).is_none());
        });
    }

    #[test]
    fn a_picker_opened_on_a_query_searches_for_it() {
        let picker = AssetPickerState::new("Match", "", "Use").with_query("BTC");
        assert!(picker.is_due(Instant::now() + DEBOUNCE));
        let empty = AssetPickerState::new("Match", "", "Use");
        assert!(!empty.is_due(Instant::now() + DEBOUNCE));
    }

    #[test]
    fn portfolio_search_follows_chart_feed_choices_and_direct_prefixes() {
        let store = memory_store();
        let (search, calls) = fake();
        let mut state = AssetPickerState::with_search("Add", "Pick", "Use Asset", search);
        draw_with(&mut state, &store);
        assert_eq!(state.sources(), [DataSource::Binance, DataSource::Coinbase]);
        state.query = "KRAKEN:BTCUSD".into();
        state.start(&egui::Context::default());
        wait(&mut state);
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(calls.lock().unwrap()[0].0, DataSource::Kraken);
        state.query = "BTC".into();
        assert!(!state.sources().contains(&DataSource::Kraken));
    }

    #[test]
    fn a_search_waits_for_typing_to_pause_and_never_repeats_itself() {
        let (search, calls) = fake();
        let mut state = AssetPickerState::with_search("Add", "Pick", "Use Asset", search);
        let ctx = egui::Context::default();
        assert!(
            !state.is_due(Instant::now() + Duration::from_secs(1)),
            "nothing typed yet"
        );
        state.query = "btc".into();
        state.touch();
        let typed = Instant::now();
        assert!(!state.is_due(typed), "still inside the debounce");
        assert!(state.is_due(typed + DEBOUNCE + Duration::from_millis(10)));
        state.start(&ctx);
        assert!(state.is_loading());
        wait(&mut state);
        assert_eq!(
            calls.lock().unwrap().len(),
            CRYPTO_SOURCES.len(),
            "one request per crypto source"
        );
        assert!(
            !state.is_due(Instant::now() + Duration::from_secs(5)),
            "the same query is not searched twice"
        );
        state.query = "btc ".into();
        state.touch();
        assert!(
            !state.is_due(Instant::now() + Duration::from_secs(5)),
            "whitespace is not a new query"
        );
        state.query = "eth".into();
        state.touch();
        assert!(state.is_due(Instant::now() + Duration::from_secs(5)));
    }

    #[test]
    fn results_keep_source_priority_and_are_ranked_within_a_source() {
        let (search, _) = fake();
        let mut state = AssetPickerState::with_search("Add", "Pick", "Use Asset", search);
        state.query = "BTC".into();
        state.start(&egui::Context::default());
        wait(&mut state);
        let sources: Vec<DataSource> = state.results().iter().map(|(source, _)| *source).collect();
        assert_eq!(sources, CRYPTO_SOURCES);
        let binance = state.results()[0].1.as_ref().unwrap();
        assert_eq!(
            binance[0].full_symbol, "BTCUSDT",
            "the exact base ranks first"
        );
        let coingecko = CRYPTO_SOURCES
            .iter()
            .position(|source| *source == DataSource::CoinGecko)
            .unwrap();
        for (_, result) in &state.results()[1..coingecko] {
            assert!(result.as_ref().is_ok_and(Vec::is_empty));
        }
        assert_eq!(
            state.results()[coingecko].1.as_ref().err(),
            Some(&ProviderError::new(
                DataSource::CoinGecko,
                ErrorKind::RateLimited
            ))
        );
    }

    #[test]
    fn switching_tabs_clears_the_choice_and_searches_the_stock_source() {
        let (search, calls) = fake();
        let mut state = AssetPickerState::with_search("Add", "Pick", "Use Asset", search);
        state.query = "aapl".into();
        state.selected = Some(hit(DataSource::Binance, "BTC/USDT", "BTCUSDT"));
        state.select_tab(PickerTab::Stocks);
        assert!(state.selected.is_none() && state.results().is_empty());
        assert!(state.is_due(Instant::now() + Duration::from_secs(1)));
        state.start(&egui::Context::default());
        wait(&mut state);
        let mut asked = calls.lock().unwrap().clone();
        asked.sort_by_key(|(source, _)| format!("{source:?}"));
        assert_eq!(
            asked,
            vec![
                (DataSource::Alpaca, "aapl".to_owned()),
                (DataSource::Vci, "aapl".to_owned()),
                (DataSource::Yahoo, "aapl".to_owned())
            ]
        );
        state.select_tab(PickerTab::Stocks);
        assert!(
            state.results().len() == 3,
            "re-selecting the same tab changes nothing"
        );
        assert_eq!(state.sources(), STOCK_SOURCES);
        state.select_tab(PickerTab::Predictions);
        assert!(state.is_due(Instant::now() + Duration::from_secs(1)));
        state.start(&egui::Context::default());
        wait(&mut state);
        assert_eq!(
            state
                .results()
                .iter()
                .map(|(source, _)| *source)
                .collect::<Vec<_>>(),
            [DataSource::Polymarket]
        );
        state.select_provider(DataSource::Kalshi);
        assert!(state.results().is_empty(), "a new provider starts clean");
        assert!(state.is_due(Instant::now() + Duration::from_secs(1)));
        assert_eq!(state.sources(), [DataSource::Kalshi]);
    }

    fn memory_store() -> SharedStore {
        offline_artwork();
        Arc::new(Mutex::new(
            crate::store::Store::open_in_memory().expect("open store"),
        ))
    }

    fn draw(state: &mut AssetPickerState) -> Option<AssetPickerOutcome> {
        draw_with(state, &memory_store())
    }

    fn draw_with(state: &mut AssetPickerState, store: &SharedStore) -> Option<AssetPickerOutcome> {
        let ctx = egui::Context::default();
        let mut outcome = None;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0))),
                    ..Default::default()
                },
                |ui| outcome = show(ui.ctx(), state, store),
            );
            output.textures_delta.clear();
        }
        outcome
    }

    #[test]
    fn the_sheet_draws_idle_searching_results_and_empty_states_in_each_section() {
        let (search, _) = fake();
        let mut state = AssetPickerState::with_search("Add Asset", "Pick", "Continue", search);
        for tab in PickerTab::ALL {
            state.select_tab(tab);
            assert!(draw(&mut state).is_none());
        }
        state.select_tab(PickerTab::Crypto);
        state.query = "BTC".into();
        state.touch();
        assert!(draw(&mut state).is_none(), "waiting out the debounce");
        state.start(&egui::Context::default());
        wait(&mut state);
        state.selected = state.first_hit();
        assert!(state.selected.is_some());
        assert!(draw(&mut state).is_none());
        state.query = "zzzz".into();
        state.results.clear();
        state.searched_query = "zzzz".into();
        assert!(draw(&mut state).is_none(), "no results for a typed query");
    }

    #[test]
    fn results_group_by_source_and_the_first_hit_is_the_best_match() {
        let (search, _) = fake();
        let mut state = AssetPickerState::with_search("Add", "Pick", "Use Asset", search);
        state.query = "BTC".into();
        state.start(&egui::Context::default());
        wait(&mut state);
        let first = state.first_hit().unwrap();
        assert_eq!(first.full_symbol, "BTCUSDT");
        let sections = state.sections();
        assert_eq!(sections.len(), 2, "empty and failed sources draw no group");
    }

    #[test]
    fn an_empty_query_clears_results_without_a_request() {
        let (search, calls) = fake();
        let mut state = AssetPickerState::with_search("Add", "Pick", "Use Asset", search);
        state.query = "  ".into();
        state.touch();
        assert!(!state.is_due(Instant::now() + Duration::from_secs(1)));
        assert!(!state.is_loading());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_pick_is_remembered_and_offered_again() {
        let store = memory_store();
        let mut state = AssetPickerState::new("Add Asset", "", "Continue");
        draw_with(&mut state, &store);
        assert!(state.recents.is_empty());
        let btc = hit(DataSource::Binance, "BTC/USDT", "BTCUSDT");
        state.recents_dirty = false;
        // What the sheet does when a row is chosen.
        assert!(recents::record_recent(&mut state.recents, &btc));
        recents::store_recents(&store.lock().unwrap(), &state.recents);

        let mut next = AssetPickerState::new("Add Asset", "", "Continue");
        draw_with(&mut next, &store);
        assert_eq!(next.recents.len(), 1);
        assert_eq!(next.recents[0].full_symbol, "BTCUSDT");
    }

    #[test]
    fn a_recent_perpetual_is_not_offered_as_an_asset_and_stays_in_the_shared_list() {
        let store = memory_store();
        let mut recents = Vec::new();
        for symbol in ["BTCUSDT", "BTCUSDT.P"] {
            let picked = hit(DataSource::Binance, symbol, symbol);
            assert!(recents::record_recent(&mut recents, &picked));
        }
        recents::store_recents(&store.lock().unwrap(), &recents);

        let mut state = AssetPickerState::new("Add Asset", "", "Continue").for_holdings();
        let mut screen = crate::ui::render_tests::Screen::new(vec2(1000.0, 800.0));
        let mut output = None;
        for _ in 0..2 {
            output = Some(screen.run(Vec::new(), |ui| {
                show(ui.ctx(), &mut state, &store);
            }));
        }
        let words = crate::ui::render_tests::Screen::words(&output.expect("a frame"));

        assert!(words.iter().any(|word| word == "BTCUSDT"), "{words:?}");
        assert!(!words.iter().any(|word| word == "BTCUSDT.P"), "{words:?}");
        assert_eq!(recents::load_recents(&store.lock().unwrap()).len(), 2);
    }

    #[test]
    fn a_picker_that_is_not_for_holdings_offers_a_recent_perpetual() {
        let store = memory_store();
        let mut recents = Vec::new();
        let picked = hit(DataSource::Binance, "BTCUSDT.P", "BTCUSDT.P");
        assert!(recents::record_recent(&mut recents, &picked));
        recents::store_recents(&store.lock().unwrap(), &recents);

        let mut state = AssetPickerState::new("Match", "", "Use Market");
        let mut screen = crate::ui::render_tests::Screen::new(vec2(1000.0, 800.0));
        let mut output = None;
        for _ in 0..2 {
            output = Some(screen.run(Vec::new(), |ui| {
                show(ui.ctx(), &mut state, &store);
            }));
        }
        let words = crate::ui::render_tests::Screen::words(&output.expect("a frame"));

        assert!(words.iter().any(|word| word == "BTCUSDT.P"), "{words:?}");
    }

    #[test]
    fn an_index_cannot_be_held() {
        assert!(holdable(&hit(DataSource::Yahoo, "AAPL", "AAPL")));
        assert!(!holdable(&hit(
            DataSource::Yahoo,
            "^GSPC — S&P 500",
            "^GSPC"
        )));
    }

    #[test]
    fn a_recent_stock_switches_to_stocks_and_selects_it() {
        let mut state = AssetPickerState::new("Add Asset", "", "Continue");
        assert_eq!(state.tab, PickerTab::Crypto);
        state.pick_recent(hit(DataSource::Alpaca, "AAPL", "AAPL"));
        assert_eq!(state.tab, PickerTab::Stocks);
        assert_eq!(
            state.selected.as_ref().map(|s| s.symbol.as_str()),
            Some("AAPL")
        );
        state.pick_recent(hit(DataSource::Binance, "BTC/USDT", "BTCUSDT"));
        assert_eq!(state.tab, PickerTab::Crypto);
        assert!(state.selected.is_some());
    }

    #[test]
    fn a_recent_from_a_source_no_section_searches_leaves_the_section_alone() {
        let mut state = AssetPickerState::new("Add Asset", "", "Continue");
        state.select_tab(PickerTab::Stocks);
        // MOEX lists stocks but is not searched here: rouble shares are not holdable.
        state.pick_recent(hit(DataSource::Moex, "SBER", "SBER"));
        assert_eq!(state.tab, PickerTab::Stocks);
        state.select_tab(PickerTab::Crypto);
        state.pick_recent(hit(DataSource::Moex, "SBER", "SBER"));
        assert_eq!(state.tab, PickerTab::Crypto);
    }

    #[test]
    fn a_recent_vietcap_share_switches_to_stocks() {
        let mut state = AssetPickerState::new("Add Asset", "", "Continue");
        state.pick_recent(hit(DataSource::Vci, "FPT", "FPT"));
        assert_eq!(state.tab, PickerTab::Stocks);
        assert_eq!(
            state.selected.as_ref().map(|s| s.symbol.as_str()),
            Some("FPT")
        );
    }

    #[test]
    fn prediction_markets_are_not_kept_as_recents() {
        let mut recents = Vec::new();
        assert!(!recents::record_recent(
            &mut recents,
            &hit(DataSource::Polymarket, "Fed", "fed")
        ));
        assert!(recents.is_empty());
    }
}
