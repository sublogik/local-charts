//! The Portfolio tab: its bar, section bar, pages and sheets over the app-wide `PortfolioHost`.
//! The tab keeps per-window presentation state (section, open sheets, the quote subscription);
//! every change to the ledger goes through the host.

mod bar;
mod import;
mod unpriced_memo;
mod valuation;

use crate::clock::now_ms;
use crate::host::portfolio::import_flow::{self, PortfolioImportFlow};
use crate::host::portfolio::{PortfolioHost, PortfolioHostError, local_offset};
use crate::i18n::{tr, tr_n};
use crate::model::portfolio;
use crate::model::portfolio::format::{PORTFOLIO_CURRENCIES, PortfolioValueFormatter};
use crate::model::portfolio::gaps::unpriced_assets;
use crate::model::portfolio::statistics::PortfolioHistoryRange;
use crate::model::portfolio::{
    PortfolioAsset, PortfolioCurrency, PortfolioHoldingsSort, PortfolioLedgerSnapshot,
    PortfolioSnapshot, PortfolioSource, PortfolioTransaction, PortfolioTransactionType,
};
use crate::model::watchlist::{WatchlistInstrument, new_id};
use crate::service::portfolio::asset_auto_mapper::asset_from_search_result;
use crate::service::portfolio::history::{IntradayFeed, IntradayRequest};
use crate::service::portfolio::quotes::{PortfolioQuoteFeed, PortfolioQuoteState};
use crate::ui::icons::Icon;
use crate::ui::kit::header_controls;
use crate::ui::kit::{self, Confirm, ConfirmOutcome};
use crate::ui::portfolio::asset_detail::{self, AssetDetailAction, AssetDetailInput};
use crate::ui::portfolio::asset_picker::{self, AssetPickerOutcome, AssetPickerState};
use crate::ui::portfolio::empty;
use crate::ui::portfolio::holdings::{self, HoldingsAction, HoldingsInput, HoldingsState};
use crate::ui::portfolio::overview::{
    self, OverviewAction, OverviewInput, OverviewState, PriceStatus,
};
use crate::ui::portfolio::sheets::{
    self, CreateOutcome, CreateState, ManageAction, ManageInput, ManageRow, ManageState,
};
use crate::ui::portfolio::statistics::{self, StatisticsInput};
use crate::ui::portfolio::transaction_editor::{
    self, EditorMode, TransactionEditorOutcome, TransactionEditorState,
};
use crate::ui::portfolio::transactions::{
    self, Projection, TransactionAction, TransactionsInput, TransactionsState,
};
use crate::ui::theme;
use eframe::egui;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PortfolioSection {
    #[default]
    Overview,
    Holdings,
    Transactions,
    Statistics,
}

impl PortfolioSection {
    const ALL: [Self; 4] = [
        Self::Overview,
        Self::Holdings,
        Self::Transactions,
        Self::Statistics,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => tr!("Overview"),
            Self::Holdings => tr!("Holdings"),
            Self::Transactions => tr!("Transactions"),
            Self::Statistics => tr!("Statistics"),
        }
    }

    /// The picture and words the page shows while the portfolio has no transactions.
    fn empty_scene(self) -> empty::Scene {
        match self {
            Self::Overview => empty::Scene::Overview,
            Self::Holdings => empty::Scene::Holdings,
            Self::Transactions => empty::Scene::Transactions,
            Self::Statistics => empty::Scene::Statistics,
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Overview => Icon::PieChart,
            Self::Holdings => Icon::Layers,
            Self::Transactions => Icon::Exchange,
            Self::Statistics => Icon::BarChart,
        }
    }
}

/// An export waiting for the data it needs (holdings and history are computed with the content).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PendingExport {
    Holdings,
    History,
}

/// Per-window state for the dedicated Portfolio tab. The ledger itself stays app-wide in
/// `PortfolioHost`, so opening/focusing the tab never creates a second source of truth.
pub struct PortfolioTab {
    id: u64,
    quote_feed: PortfolioQuoteFeed,
    import: PortfolioImportFlow,
    pending_export: Option<PendingExport>,
    section: PortfolioSection,
    reporting_currency: PortfolioCurrency,
    privacy: bool,
    /// The selection `reporting_currency` was last loaded for.
    loaded_selection: Option<Option<u64>>,
    overview: OverviewState,
    intraday: valuation::Intraday,
    valuation: valuation::Cache,
    unpriced: unpriced_memo::UnpricedMemo,
    holdings: HoldingsState,
    /// Consumed by the tab window after the ledger lock is released.
    open_chart: Option<WatchlistInstrument>,
    transactions: TransactionsState,
    create: Option<CreateState>,
    manage: Option<ManageState>,
    pending_delete_transaction: Option<u64>,
    /// The open transaction editor (Edit / Duplicate; New arrives with the asset picker).
    editor: Option<TransactionEditorState>,
    /// The asset search that starts "Add Transaction".
    picker: Option<AssetPickerState>,
    /// The asset being remapped (its key) and the search for its new market.
    remap: Option<(String, AssetPickerState)>,
    /// An asset the picker chose, waiting for the next frame's quotes to open the editor on it.
    new_asset: Option<PortfolioAsset>,
    /// The asset whose detail sheet is open.
    detail_key: Option<String>,
    detail: asset_detail::AssetDetailState,
    notice: Option<String>,
}

impl PortfolioTab {
    pub fn new(id: u64, quote_feed: PortfolioQuoteFeed) -> Self {
        Self {
            id,
            import: PortfolioImportFlow::new(quote_feed.fx_rates()),
            pending_export: None,
            quote_feed,
            section: PortfolioSection::Overview,
            reporting_currency: PortfolioCurrency::Usd,
            privacy: false,
            loaded_selection: None,
            overview: OverviewState::default(),
            intraday: Default::default(),
            valuation: Default::default(),
            unpriced: unpriced_memo::UnpricedMemo::default(),
            holdings: HoldingsState::default(),
            open_chart: None,
            transactions: TransactionsState::default(),
            create: None,
            manage: None,
            pending_delete_transaction: None,
            editor: None,
            picker: None,
            remap: None,
            new_asset: None,
            detail_key: None,
            detail: asset_detail::AssetDetailState::default(),
            notice: None,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn take_chart(&mut self) -> Option<WatchlistInstrument> {
        self.open_chart.take()
    }

    pub fn title(&self) -> &'static str {
        tr!("Portfolio")
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, host: &mut PortfolioHost) {
        if !ui.is_visible() || ui.input(|input| input.viewport().minimized == Some(true)) {
            return;
        }
        let ctx = ui.ctx().clone();
        self.privacy = host.privacy_mode();
        self.load_selection(host);
        // With no portfolios at all the pickers, currency, privacy and import menus have nothing
        // to act on: the page is one call to action. (Everything archived keeps the header, its
        // picker is the way back to an archived portfolio.)
        let inline = shows_header(host.snapshot())
            && egui::Panel::top(egui::Id::unique(("portfolio-header", self.id)))
                .exact_size(kit::bar::HEIGHT)
                .frame(egui::Frame::new().fill(theme::chrome()))
                .show(ui, |ui| self.show_bar(ui, host))
                .inner;

        // A menu selection takes effect immediately, even when the two
        // portfolios use different currencies and share the same ledger revision.
        self.load_selection(host);
        let selected = host.snapshot().selected_portfolio_id;
        let scope = portfolio_scope(host.snapshot());
        let has_transactions = self.valuation.has_transactions(host, &scope);
        let now = now_ms();
        if has_transactions {
            host.drive_history(&ctx, &scope, now, &self.quote_feed.fx_rates());
        } else {
            self.quote_feed.release(self.id);
            self.valuation.clear();
            if self.pending_export.take().is_some() {
                self.notice = Some(tr!("No Transactions").to_owned());
            }
            self.intraday = Default::default();
        }
        // With nothing in scope there is nothing to section: the page is one call to action.
        if !scope.is_empty() && !inline {
            egui::Panel::top(egui::Id::unique(("portfolio-sections", self.id)))
                .exact_size(36.)
                .frame(egui::Frame::new().fill(theme::chrome()))
                .show(ui, |ui| {
                    let rect = ui.max_rect().shrink2(egui::vec2(6., 0.));
                    bar::sections(ui, rect, &mut self.section, self.id, false);
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::background())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                let snapshot = host.snapshot();
                if scope.is_empty() {
                    empty::page(ui, empty::Scene::Portfolios, |ui| {
                        if header_controls::prominent_button(
                            ui,
                            Icon::Plus,
                            tr!("Create Portfolio"),
                        )
                        .clicked()
                        {
                            self.create = Some(CreateState::default());
                        }
                    });
                    return;
                }
                if !has_transactions {
                    empty::page(ui, self.section.empty_scene(), |ui| {
                        if header_controls::prominent_button(ui, Icon::Plus, tr!("Add Transaction"))
                            .clicked()
                        {
                            self.picker = Some(add_transaction_picker());
                        }
                        // The same two sources as the header's Import or Export menu.
                        let ctx = ui.ctx().clone();
                        header_controls::menu_button(
                            ui,
                            egui::Id::unique(("portfolio-empty-import", self.id)),
                            Icon::Download,
                            tr!("Import Transactions"),
                            &import_sources(),
                            false,
                            |ui| {
                                if header_controls::action(
                                    ui,
                                    Icon::Download,
                                    tr!("From a CSV File…"),
                                ) {
                                    self.import.begin_import_csv(&ctx);
                                }
                                if header_controls::action(
                                    ui,
                                    Icon::Download,
                                    tr!("From CoinMarketCap…"),
                                ) {
                                    self.import
                                        .begin_import_cmc(&ctx, cmc_destination(snapshot));
                                }
                            },
                        );
                    });
                    // No holdings means no quotes yet: the editor opens without a market price.
                    if let Some(asset) = self.new_asset.take() {
                        self.open_new_editor(asset, snapshot, selected, &HashMap::new());
                    }
                    return;
                }
                self.show_content(ui, host, &scope, now);
            });

        self.show_sheets(&ctx, host);
        self.show_error(&ctx, host);
    }

    fn load_selection(&mut self, host: &PortfolioHost) {
        let selected = host.snapshot().selected_portfolio_id;
        if self.loaded_selection != Some(selected) {
            self.reporting_currency = host.reporting_currency_for(selected);
            self.loaded_selection = Some(selected);
            self.detail_key = None;
            self.transactions.filters.asset_key = None;
        }
    }

    fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        host: &mut PortfolioHost,
        portfolio_ids: &HashSet<u64>,
        now_ms: i64,
    ) {
        let value = self.valuation.read(
            ui.ctx(),
            &mut self.quote_feed,
            valuation::Request {
                id: self.id,
                host,
                ids: portfolio_ids,
                currency: self.reporting_currency,
                now: now_ms,
            },
        );
        let snapshot = host.snapshot();
        let selected = snapshot.selected_portfolio_id;
        let quote_state = &value.state;
        let projected = quote_state.projection.as_ref();
        let transactions = value.transactions();
        let empty = HashMap::new();
        let quotes = projected.map_or(&empty, |p| &p.quotes);
        if let Some(asset) = self.new_asset.take() {
            self.open_new_editor(asset, snapshot, selected, quotes);
        }
        let holding_values = value.holdings.as_slice();
        let ledger_error = value.error.as_ref().map(|e| e.message());
        let history = projected.map_or(&[][..], |p| p.history.as_slice());
        let intraday = if self.section == PortfolioSection::Overview
            && self.overview.range == PortfolioHistoryRange::OneDay
            && let Some(projection) = projected
        {
            self.intraday.points(
                ui.ctx(),
                self.valuation.version,
                || IntradayRequest {
                    portfolios: snapshot
                        .portfolios
                        .iter()
                        .filter(|p| portfolio_ids.contains(&p.id))
                        .map(|p| (p.id, p.base_currency))
                        .collect(),
                    reporting_currency: self.reporting_currency,
                    transactions: std::sync::Arc::clone(&projection.transactions),
                },
                &self.quote_feed.fx_rates(),
                now_ms,
            )
        } else {
            &[]
        };
        let overview_history = if intraday.is_empty() {
            history
        } else {
            intraday
        };
        let mut new_sort = None;
        let mut new_pages = None;
        let market_value_caption = market_value_caption(quote_state, value.stale);
        let unpriced = if projected.is_some() && ledger_error.is_none() {
            self.unpriced.assets(host.revision(), portfolio_ids, || {
                unpriced_assets(snapshot, portfolio_ids, holding_values)
            })
        } else {
            &[]
        };
        if self.pending_export.is_some()
            && (projected.is_none() || ledger_error.is_some() || quote_state.error.is_some())
        {
            self.pending_export = None;
            self.notice = Some(
                ledger_error
                    .clone()
                    .unwrap_or_else(|| market_value_caption.clone()),
            );
        }
        if let Some(export) = self.pending_export.take() {
            let (text, name) = match export {
                PendingExport::Holdings => (
                    portfolio::csv::export_holdings(
                        holding_values,
                        selected
                            .and_then(|id| {
                                snapshot
                                    .portfolios
                                    .iter()
                                    .find(|portfolio| portfolio.id == id)
                            })
                            .map_or(tr!("All Portfolios"), |portfolio| portfolio.name.as_str()),
                        now_ms,
                    ),
                    import_flow::HOLDINGS_FILENAME,
                ),
                PendingExport::History => (
                    portfolio::csv::export_history(history),
                    import_flow::HISTORY_FILENAME,
                ),
            };
            self.import.begin_export(ui.ctx(), text, name);
        }
        let selected_portfolio = selected.and_then(|id| {
            snapshot
                .portfolios
                .iter()
                .find(|portfolio| portfolio.id == id)
        });
        let formatter = PortfolioValueFormatter::new(self.reporting_currency, self.privacy);
        let subtitle = crate::ui::portfolio::transactions::asset_subtitle;
        let net_contributions = value.net;

        let balance = overview::Balance {
            stats: &value.stats,
            formatter,
            caption: &market_value_caption,
            status: price_status(quote_state, value.stale),
            loading: projected.is_none(),
        };
        let blocked = ledger_error
            .as_deref()
            .filter(|_| self.section != PortfolioSection::Transactions);
        if projected.is_none()
            && quote_state.error.is_some()
            && self.section != PortfolioSection::Transactions
        {
            crate::ui::portfolio::table::empty_state(ui, tr!("Portfolio"), &market_value_caption);
        } else if let Some(message) = blocked {
            crate::ui::portfolio::table::empty_state(
                ui,
                tr!("These Transactions Can't Be Valued"),
                &tr!(
                    "{message} Review them in the Transactions tab.",
                    message = message
                ),
            );
        } else {
            match self.section {
                PortfolioSection::Overview => {
                    let actions = overview::show_overview(
                        ui,
                        &mut self.overview,
                        &OverviewInput {
                            revision: self.valuation.publication,
                            balance,
                            holdings: holding_values,
                            history: overview_history,
                            unpriced: if intraday.is_empty() { unpriced } else { &[] },
                            net_contributions,
                            subtitle: &subtitle,
                            is_loading_history: host.is_rebuilding_history(portfolio_ids),
                            now_ms,
                            utc_offset_secs: local_offset(),
                        },
                    );
                    for action in actions {
                        match action {
                            OverviewAction::Select(key) => {
                                self.transactions.filters.asset_key = Some(key);
                                self.section = PortfolioSection::Transactions;
                            }
                            OverviewAction::ShowHoldings => {
                                self.section = PortfolioSection::Holdings
                            }
                        }
                    }
                }
                PortfolioSection::Holdings => {
                    let saved_sort = selected_portfolio
                        .map_or(PortfolioHoldingsSort::CurrentValue, |portfolio| {
                            portfolio.sort
                        });
                    let actions = holdings::show(
                        ui,
                        &mut self.holdings,
                        &HoldingsInput {
                            portfolio: selected,
                            pages: host.position_pages(),
                            holdings: holding_values,
                            revision: self.valuation.publication,
                            saved_sort,
                            balance,
                            subtitle: &subtitle,
                        },
                    );
                    for action in actions {
                        match action {
                            HoldingsAction::SetSort(sort) => {
                                if let Some(mut portfolio) = selected_portfolio.cloned() {
                                    portfolio.sort = sort;
                                    new_sort = Some(portfolio);
                                }
                            }
                            HoldingsAction::SetPages(pages) => new_pages = Some(pages),
                            HoldingsAction::Open(key) => self.detail_key = Some(key),
                            HoldingsAction::OpenChart(item) => self.open_chart = Some(item),
                            HoldingsAction::Remap(key) => {
                                let ticker = holding_values
                                    .iter()
                                    .find(|holding| holding.asset.key == key)
                                    .map_or_else(
                                        || key.clone(),
                                        |holding| holding.asset.display_ticker(),
                                    );
                                self.remap = Some((key, remap_picker(&ticker)));
                            }
                        }
                    }
                }
                PortfolioSection::Transactions => {
                    if projected.is_none() {
                        ui.weak(&market_value_caption);
                    }
                    let projection = |id: u64| value.prices.get(&id).copied();
                    let actions = transactions::show(
                        ui,
                        &mut self.transactions,
                        &TransactionsInput {
                            revision: self.valuation.version,
                            ledger: transactions,
                            projection: &projection,
                            subtitle: &subtitle,
                            formatter,
                            utc_offset_secs: local_offset(),
                        },
                    );
                    for action in actions {
                        match action {
                            TransactionAction::Delete(id) => {
                                self.pending_delete_transaction = Some(id)
                            }
                            TransactionAction::Edit(id) => {
                                self.open_editor(EditorMode::Edit, id, snapshot, quotes)
                            }
                            TransactionAction::Duplicate(id) => {
                                self.open_editor(EditorMode::Duplicate, id, snapshot, quotes)
                            }
                            TransactionAction::Add => self.picker = Some(add_transaction_picker()),
                        }
                    }
                }
                PortfolioSection::Statistics if projected.is_none() => {
                    kit::loading::message(ui, ui.max_rect(), tr!("Loading prices…"))
                }
                PortfolioSection::Statistics => statistics::show_statistics(
                    ui,
                    &StatisticsInput {
                        status: price_status(quote_state, value.stale),
                        caption: &market_value_caption,
                        stats: &value.stats,
                        bars: &value.bars,
                        unpriced,
                        formatter,
                        now_ms,
                        utc_offset_secs: local_offset(),
                    },
                ),
            }
        }

        if let Some(key) = self.detail_key.clone() {
            let rows = self
                .detail
                .asset_transactions(self.valuation.version, transactions, &key);
            let holding = holding_values
                .iter()
                .find(|holding| holding.asset.key == key);
            let asset = holding
                .map(|holding| &holding.asset)
                .or_else(|| rows.first().map(|&i| &transactions[i].asset));
            let name = asset.map(subtitle).unwrap_or_default();
            // The reporting-currency price of each transaction comes from the projected ledger.
            let price_of = |transaction: &PortfolioTransaction| {
                value.prices.get(&transaction.id).and_then(|p| p.price)
            };
            let actions = asset_detail::show(
                ui.ctx(),
                &mut self.detail,
                &AssetDetailInput {
                    holding,
                    asset,
                    subtitle: &name,
                    transactions: &rows,
                    ledger: transactions,
                    valuation_note: projected.is_none().then_some(market_value_caption.as_str()),
                    price_of: &price_of,
                    formatter,
                    utc_offset_secs: local_offset(),
                },
            );
            for action in actions {
                match action {
                    AssetDetailAction::Edit(id) => {
                        self.open_editor(EditorMode::Edit, id, snapshot, quotes)
                    }
                    AssetDetailAction::Duplicate(id) => {
                        self.open_editor(EditorMode::Duplicate, id, snapshot, quotes)
                    }
                    AssetDetailAction::Delete(id) => self.pending_delete_transaction = Some(id),
                    AssetDetailAction::Close => self.detail_key = None,
                }
            }
        }
        if let Some(pages) = new_pages {
            host.set_position_pages(pages);
        }
        if let Some(portfolio) = new_sort {
            let _ = host.update_portfolio(portfolio);
        }
    }

    /// Opens the editor on a blank buy of `asset`, in the selected portfolio (else the first one).
    fn open_new_editor(
        &mut self,
        asset: PortfolioAsset,
        snapshot: &PortfolioLedgerSnapshot,
        selected: Option<u64>,
        quotes: &HashMap<String, crate::model::portfolio::PortfolioQuote>,
    ) {
        let Some(portfolio_id) = selected.or_else(|| {
            snapshot
                .portfolios
                .iter()
                .find(|portfolio| !portfolio.is_archived)
                .map(|portfolio| portfolio.id)
        }) else {
            return;
        };
        let now = now_ms();
        let currency = asset.quote_currency;
        let market = quotes
            .get(&asset.key)
            .filter(|_| currency == self.reporting_currency)
            .map(|quote| quote.price);
        let transaction = PortfolioTransaction {
            id: new_id(),
            portfolio_id,
            asset,
            kind: PortfolioTransactionType::Buy,
            quantity: 0.0,
            price: None,
            price_currency: currency,
            fee: 0.0,
            fee_currency: currency,
            timestamp: now,
            notes: String::new(),
            source: PortfolioSource::Manual,
            external_transaction_id: None,
            created_at: now,
            updated_at: now,
        };
        let mut editor = TransactionEditorState::new(EditorMode::New, transaction, local_offset());
        if let Some(price) = market {
            editor.set_market_price(price);
        }
        self.editor = Some(editor);
    }

    /// Opens the editor on a ledger transaction (the unprojected one, so nothing is converted
    /// behind the user's back). A duplicate is a new transaction with the same details.
    fn open_editor(
        &mut self,
        mode: EditorMode,
        id: u64,
        snapshot: &PortfolioLedgerSnapshot,
        quotes: &HashMap<String, crate::model::portfolio::PortfolioQuote>,
    ) {
        let Some(original) = snapshot
            .transactions
            .iter()
            .find(|transaction| transaction.id == id)
        else {
            return;
        };
        let mut transaction = original.clone();
        if mode == EditorMode::Duplicate {
            let now = now_ms();
            transaction.id = new_id();
            transaction.external_transaction_id = None;
            transaction.created_at = now;
            transaction.updated_at = now;
        }
        let mut editor = TransactionEditorState::new(mode, transaction, local_offset());
        // The Market button is offered only when the quote is in the transaction's own currency.
        if let Some(quote) = quotes.get(&original.asset.key)
            && original.price_currency == self.reporting_currency
        {
            editor.set_market_price(quote.price);
        }
        self.editor = Some(editor);
    }

    fn show_sheets(&mut self, ctx: &egui::Context, host: &mut PortfolioHost) {
        if let Some(state) = &mut self.create {
            let names: Vec<String> = host
                .snapshot()
                .portfolios
                .iter()
                .map(|portfolio| portfolio.name.clone())
                .collect();
            if let Some(outcome) = sheets::show_create(ctx, state, &names) {
                match outcome {
                    CreateOutcome::Create { name, currency } => {
                        if host.create_portfolio(&name, currency).is_ok() {
                            self.create = None;
                        }
                    }
                    CreateOutcome::Cancel => self.create = None,
                }
            }
        }

        if self.manage.is_some() {
            let snapshot = host.snapshot();
            let counts = self.valuation.counts(host);
            let rows: Vec<ManageRow<'_>> = snapshot
                .portfolios
                .iter()
                .map(|portfolio| {
                    let (transactions, assets) =
                        counts.get(&portfolio.id).copied().unwrap_or_default();
                    ManageRow {
                        portfolio,
                        transactions,
                        assets,
                    }
                })
                .collect();
            let input = ManageInput {
                rows: &rows,
                current: snapshot.selected_portfolio_id,
            };
            let actions = sheets::show_manage(
                ctx,
                self.manage.as_mut().expect("manage state exists"),
                &input,
            );
            for action in actions {
                match action {
                    ManageAction::Rename { id, name } => {
                        if let Some(mut portfolio) = host
                            .snapshot()
                            .portfolios
                            .iter()
                            .find(|portfolio| portfolio.id == id)
                            .cloned()
                        {
                            portfolio.name = name;
                            let _ = host.update_portfolio(portfolio);
                        }
                    }
                    ManageAction::Duplicate(id) => {
                        let _ = host.duplicate_portfolio(id);
                    }
                    ManageAction::Delete(id) => {
                        let _ = host.delete_portfolio(id);
                    }
                    ManageAction::Reorder { from, destination } => {
                        let _ = host.reorder(&from, destination);
                    }
                    ManageAction::New => self.create = Some(CreateState::default()),
                    ManageAction::Done => self.manage = None,
                }
            }
        }

        if let Some(picker) = &mut self.picker {
            match asset_picker::show(ctx, picker, host.store()) {
                Some(AssetPickerOutcome::Choose(result)) => {
                    self.new_asset = Some(asset_from_search_result(&result));
                    self.picker = None;
                }
                Some(AssetPickerOutcome::Cancel) => self.picker = None,
                None => {}
            }
        }

        if let Some((key, picker)) = &mut self.remap {
            match asset_picker::show(ctx, picker, host.store()) {
                Some(AssetPickerOutcome::Choose(result)) => {
                    let scope = portfolio_scope(host.snapshot());
                    let destination = asset_from_search_result(&result);
                    // A failure lands in the tab's alert; quotes and history follow the ledger.
                    let _ = host.remap_asset(key, &destination, &scope);
                    self.remap = None;
                }
                Some(AssetPickerOutcome::Cancel) => self.remap = None,
                None => {}
            }
        }

        import::show(ctx, &mut self.import, host, local_offset());

        if let Some(editor) = &mut self.editor {
            match transaction_editor::show(ctx, editor) {
                Some(TransactionEditorOutcome::Save { transaction, mode }) => {
                    let saved = if mode == EditorMode::Edit {
                        host.update_transaction(*transaction)
                    } else {
                        host.add_transaction(*transaction)
                    };
                    match saved {
                        Ok(()) => self.editor = None,
                        Err(error) => {
                            // Shown beside the form, not in the generic portfolio alert.
                            host.clear_error();
                            editor.failed(error.to_string());
                        }
                    }
                }
                Some(TransactionEditorOutcome::Cancel) => self.editor = None,
                None => {}
            }
        }

        if let Some(id) = self.pending_delete_transaction {
            let result = kit::confirm(
                ctx,
                egui::Id::unique(("portfolio-delete-transaction", self.id)),
                &Confirm {
                    icon: Icon::Trash,
                    title: tr!("Delete transaction?"),
                    message: tr!(
                        "Holdings, cost basis, P&L, allocation, and later history will be recalculated."
                    ),
                    destructive: tr!("Delete"),
                },
            );
            match result {
                Some(ConfirmOutcome::Confirmed) => {
                    if host.delete_transaction(id).is_ok() {
                        self.pending_delete_transaction = None;
                    }
                }
                Some(ConfirmOutcome::Cancelled) => self.pending_delete_transaction = None,
                None => {}
            }
        }
    }

    fn show_error(&mut self, ctx: &egui::Context, host: &mut PortfolioHost) {
        let message = host
            .last_error()
            .map(PortfolioHostError::to_string)
            .or_else(|| self.notice.clone());
        if let Some(message) = message
            && super::dialog::notice(
                ctx,
                egui::Id::unique(("portfolio-error", self.id)),
                tr!("Portfolio"),
                &message,
            )
        {
            host.clear_error();
            self.notice = None;
        }
    }
}

impl Drop for PortfolioTab {
    fn drop(&mut self) {
        self.quote_feed.release(self.id);
    }
}

/// The portfolios the tab is looking at: the selected one, else every unarchived one.
fn portfolio_scope(snapshot: &PortfolioLedgerSnapshot) -> HashSet<u64> {
    match snapshot.selected_portfolio_id {
        Some(id) => [id].into_iter().collect(),
        None => snapshot
            .portfolios
            .iter()
            .filter(|portfolio| !portfolio.is_archived)
            .map(|portfolio| portfolio.id)
            .collect(),
    }
}

/// Where a CoinMarketCap import lands: the selected portfolio and its currency. With "All
/// Portfolios" selected there is none, and the import flow asks the user to pick one.
fn cmc_destination(snapshot: &PortfolioLedgerSnapshot) -> Option<(u64, PortfolioCurrency)> {
    let id = snapshot.selected_portfolio_id?;
    snapshot
        .portfolios
        .iter()
        .find(|portfolio| portfolio.id == id)
        .map(|portfolio| (portfolio.id, portfolio.base_currency))
}

/// The empty page's import menu.
fn import_sources() -> [&'static str; 2] {
    [tr!("From a CSV File…"), tr!("From CoinMarketCap…")]
}

/// The header's Import or Export menu, for sizing it.
fn import_export_actions() -> [&'static str; 5] {
    [
        tr!("Import Transactions…"),
        tr!("Import from CoinMarketCap…"),
        tr!("Export Transactions…"),
        tr!("Export Current Holdings…"),
        tr!("Export Portfolio History…"),
    ]
}

/// A currency's row in the currency menu: the code, then its name.
fn currency_choice(currency: PortfolioCurrency) -> String {
    format!("{}  \u{00B7}  {}", currency.code(), currency.display_name())
}

/// The header's controls act on portfolios; with none there is nothing for them to do.
fn shows_header(snapshot: &PortfolioLedgerSnapshot) -> bool {
    !snapshot.portfolios.is_empty()
}

/// Whether the tab has a portfolio to act on. Adding, importing and exporting transactions all
/// need one: with none, `open_new_editor` has nowhere to put the transaction, a CSV row can only
/// name an existing portfolio, and there is nothing to export. The tab shows its "No Portfolios"
/// page and hides those controls in exactly this state.
fn has_portfolio_scope(snapshot: &PortfolioLedgerSnapshot) -> bool {
    !portfolio_scope(snapshot).is_empty()
}

fn remap_picker(ticker: &str) -> AssetPickerState {
    AssetPickerState::new(
        &tr!("Remap {ticker}", ticker = ticker),
        tr!("Move this asset's transactions to a different market."),
        tr!("Use Asset"),
    )
    .for_holdings()
}

fn add_transaction_picker() -> AssetPickerState {
    AssetPickerState::new(
        tr!("Add Asset"),
        tr!("Choose the asset this transaction is for."),
        tr!("Continue"),
    )
    .for_holdings()
}

fn market_value_caption(state: &PortfolioQuoteState, stale: bool) -> String {
    if let Some(error) = &state.error {
        return tr!("Market value unavailable · {error}", error = error);
    }
    let Some(projection) = &state.projection else {
        return tr!("Loading market value…").to_owned();
    };
    let cached_rates = projection.uses_cached_exchange_rates;
    if projection.unpriced_asset_count > 0 {
        let count = projection.unpriced_asset_count;
        return if cached_rates {
            tr_n!(
                count,
                "+ {count} unpriced asset · Cached exchange rates",
                "+ {count} unpriced assets · Cached exchange rates"
            )
        } else {
            tr_n!(
                count,
                "+ {count} unpriced asset",
                "+ {count} unpriced assets"
            )
        };
    }
    let label = if stale {
        tr!("Cached market value")
    } else {
        tr!("Live market value")
    };
    if cached_rates {
        tr!("{caption} · Cached exchange rates", caption = label)
    } else {
        label.to_owned()
    }
}

/// How current the prices behind the total are, for the dot beside the caption.
fn price_status(state: &PortfolioQuoteState, stale: bool) -> PriceStatus {
    if state.error.is_some() {
        return PriceStatus::Unavailable;
    }
    let Some(projection) = &state.projection else {
        return PriceStatus::Live;
    };
    if projection.unpriced_asset_count > 0 && projection.quotes.is_empty() {
        PriceStatus::Unpriced
    } else if projection.unpriced_asset_count > 0 {
        PriceStatus::Partial
    } else if projection.uses_cached_exchange_rates || stale {
        PriceStatus::Cached
    } else {
        PriceStatus::Live
    }
}

#[cfg(test)]
mod bench;
#[cfg(test)]
mod tests;
