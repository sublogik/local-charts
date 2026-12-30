//! The selected portfolio's positions as a sortable table.
//!
//! The sort column follows the portfolio's saved `PortfolioHoldingsSort`; clicking a header
//! that the saved sort has a case for writes it back. Double-click (or Return) opens the
//! asset's transactions. The host handles valuation, edits and persistence.

use crate::i18n::{tr, tr_n};
use crate::model::pages::PageSettings;
use crate::model::portfolio::format::PortfolioValueFormatter;
use crate::model::portfolio::{PortfolioAsset, PortfolioHolding, PortfolioHoldingsSort};
use crate::model::watchlist::WatchlistInstrument;
use crate::ui::accessibility;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD};
use crate::ui::portfolio::blocks::tone_or;
use crate::ui::portfolio::overview::{Balance, hero::text};
use std::sync::Arc;
mod preview;
use crate::ui::portfolio::charts;
use crate::ui::portfolio::empty;
use crate::ui::portfolio::grid::{
    self, Col, INSET, MENU_RESERVE, Navigation, RowContext, TableSpec,
};
use crate::ui::portfolio::table;
use crate::ui::theme;
use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, Vec2, pos2, vec2};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HoldingsColumn {
    Asset,
    Price,
    DayChange,
    Quantity,
    AverageCost,
    Value,
    Allocation,
    ProfitLoss,
    OpenProfit,
}

impl HoldingsColumn {
    pub const ALL: [Self; 9] = [
        Self::Asset,
        Self::Quantity,
        Self::Price,
        Self::DayChange,
        Self::AverageCost,
        Self::Value,
        Self::Allocation,
        Self::ProfitLoss,
        Self::OpenProfit,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Asset => tr!("Asset"),
            Self::Price => tr!("Price"),
            Self::DayChange => tr!("24h %"),
            Self::Quantity => tr!("Quantity"),
            Self::AverageCost => tr!("Avg Cost"),
            Self::Value => tr!("Value"),
            Self::Allocation => tr!("Allocation"),
            Self::ProfitLoss => tr!("P&L"),
            Self::OpenProfit => tr!("Open P&L"),
        }
    }

    /// The saved sort a click on this column writes, for the columns the portfolio remembers.
    pub fn saved_sort(self) -> Option<PortfolioHoldingsSort> {
        match self {
            Self::Asset => Some(PortfolioHoldingsSort::Asset),
            Self::DayChange => Some(PortfolioHoldingsSort::DayChange),
            Self::Value => Some(PortfolioHoldingsSort::CurrentValue),
            Self::Allocation => Some(PortfolioHoldingsSort::Allocation),
            Self::ProfitLoss => Some(PortfolioHoldingsSort::ProfitLoss),
            Self::Price | Self::Quantity | Self::AverageCost | Self::OpenProfit => None,
        }
    }

    /// The saved P&L sort is total profit by amount, including realised profit.
    pub fn for_saved(sort: PortfolioHoldingsSort) -> Self {
        match sort {
            PortfolioHoldingsSort::Asset => Self::Asset,
            PortfolioHoldingsSort::CurrentValue => Self::Value,
            PortfolioHoldingsSort::Allocation => Self::Allocation,
            PortfolioHoldingsSort::DayChange => Self::DayChange,
            PortfolioHoldingsSort::ProfitLoss | PortfolioHoldingsSort::ProfitLossPercent => {
                Self::ProfitLoss
            }
        }
    }

    /// A first click sorts names A to Z and numbers largest first.
    pub fn default_ascending(self) -> bool {
        self == Self::Asset
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HoldingRow {
    pub holding: PortfolioHolding,
    pub subtitle: String,
}

impl HoldingRow {
    pub fn ticker(&self) -> String {
        self.holding.asset.display_ticker()
    }

    pub fn key(&self) -> &str {
        &self.holding.asset.key
    }
}

/// Rows matching the search (ticker, symbol, name, subtitle), sorted by `column`. An
/// unpriced value sorts as the lowest: last when largest-first.
pub fn rows(
    holdings: &[PortfolioHolding],
    subtitle: &dyn Fn(&PortfolioAsset) -> String,
    search: &str,
    column: HoldingsColumn,
    ascending: bool,
) -> Vec<HoldingRow> {
    let needle = search.trim().to_lowercase();
    let mut rows: Vec<HoldingRow> = holdings
        .iter()
        .map(|holding| HoldingRow {
            subtitle: subtitle(&holding.asset),
            holding: holding.clone(),
        })
        .filter(|row| {
            needle.is_empty()
                || [
                    row.ticker(),
                    row.holding.asset.symbol.clone(),
                    row.holding.asset.name.clone(),
                    row.subtitle.clone(),
                ]
                .iter()
                .any(|field| field.to_lowercase().contains(&needle))
        })
        .collect();
    rows.sort_by(|a, b| {
        let order = compare(a, b, column);
        if ascending { order } else { order.reverse() }
    });
    rows
}

fn number(value: Option<f64>) -> f64 {
    value.unwrap_or(f64::NEG_INFINITY)
}

fn compare(a: &HoldingRow, b: &HoldingRow, column: HoldingsColumn) -> Ordering {
    let (x, y) = (&a.holding, &b.holding);
    match column {
        HoldingsColumn::Asset => a.ticker().to_lowercase().cmp(&b.ticker().to_lowercase()),
        HoldingsColumn::Price => number(x.current_price).total_cmp(&number(y.current_price)),
        HoldingsColumn::DayChange => {
            number(x.day_change_percent()).total_cmp(&number(y.day_change_percent()))
        }
        HoldingsColumn::Quantity => x.quantity.total_cmp(&y.quantity),
        HoldingsColumn::AverageCost => x.average_cost.total_cmp(&y.average_cost),
        HoldingsColumn::Value => number(x.current_value).total_cmp(&number(y.current_value)),
        HoldingsColumn::Allocation => x.allocation.total_cmp(&y.allocation),
        HoldingsColumn::OpenProfit => number(x.unrealized_pnl).total_cmp(&number(y.unrealized_pnl)),
        HoldingsColumn::ProfitLoss => number(x.total_pnl()).total_cmp(&number(y.total_pnl())),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HoldingsAction {
    /// Write the portfolio's saved sort.
    SetSort(PortfolioHoldingsSort),
    /// Open this asset's transactions (double-click, or the menu).
    Open(String),
    /// Chart only this listing, even if its display name matches a different exchange.
    OpenChart(WatchlistInstrument),
    /// Remap the asset to another market.
    Remap(String),
    /// Show the positions as one list or in pages.
    SetPages(PageSettings),
}

/// The reporting-currency projection and the sort saved with this portfolio.
pub struct HoldingsInput<'a> {
    /// The portfolio shown, `None` for all of them.
    pub portfolio: Option<u64>,
    pub pages: PageSettings,
    pub revision: u64,
    pub holdings: &'a [PortfolioHolding],
    pub saved_sort: PortfolioHoldingsSort,
    pub balance: Balance<'a>,
    pub subtitle: &'a dyn Fn(&PortfolioAsset) -> String,
}

type PagedView = (Option<u64>, PageSettings, String, HoldingsColumn, bool);

struct Listing {
    for_view: (u64, u64, String, HoldingsColumn, bool),
    rows: Vec<HoldingRow>,
    max_allocation: f64,
    colors: HashMap<String, Color32>,
    summary: Summary,
}

pub struct HoldingsState {
    pub search: String,
    pub(super) expanded: bool,
    shown: Option<Arc<Listing>>,
    preview: preview::Preview,
    column: HoldingsColumn,
    ascending: bool,
    selected: Option<String>,
    navigation: Navigation,
    page: usize,
    /// What the pages were cut from: another order, search or portfolio starts at the first one.
    paged: Option<PagedView>,
    /// The saved sort the table last adopted, so switching portfolios re-applies it.
    adopted: Option<PortfolioHoldingsSort>,
}

impl Default for HoldingsState {
    fn default() -> Self {
        Self {
            search: String::new(),
            expanded: false,
            shown: None,
            preview: Default::default(),
            column: HoldingsColumn::Value,
            ascending: false,
            selected: None,
            navigation: Navigation::default(),
            page: 0,
            paged: None,
            adopted: None,
        }
    }
}

impl HoldingsState {
    #[cfg(test)]
    pub(super) fn preview_with(
        &mut self,
        asset: &PortfolioAsset,
        fetch: crate::service::discovery::trend::Fetch,
    ) {
        self.preview.seed(asset, fetch);
    }

    #[cfg(test)]
    pub fn column(&self) -> HoldingsColumn {
        self.column
    }

    #[cfg(test)]
    pub fn is_ascending(&self) -> bool {
        self.ascending
    }

    /// Follows the page keys and what the pages are cut from. Returns how many pages `count` rows
    /// make.
    fn follow_pages(&mut self, ui: &egui::Ui, input: &HoldingsInput, count: usize) -> usize {
        let view = (
            input.portfolio,
            input.pages,
            self.search.clone(),
            self.column,
            self.ascending,
        );
        if self.paged.as_ref() != Some(&view) {
            self.paged = Some(view);
            self.turn_to(0);
        }
        if !input.pages.enabled {
            return 1;
        }
        let pages = count.div_ceil(usize::from(input.pages.size())).max(1);
        let page = self
            .page
            .saturating_add_signed(kit::pages::key_step(ui))
            .min(pages - 1);
        self.turn_to(page);
        pages
    }

    fn turn_to(&mut self, page: usize) {
        if self.page != page {
            self.page = page;
            self.navigation.first_row();
        }
    }

    /// Follows the portfolio's saved sort when it changes (another portfolio, a write).
    pub fn adopt(&mut self, saved: PortfolioHoldingsSort) {
        if self.adopted == Some(saved) {
            return;
        }
        self.adopted = Some(saved);
        self.column = HoldingsColumn::for_saved(saved);
        self.expanded |= !COMPACT.contains(&self.column);
        self.ascending = self.column.default_ascending();
    }

    /// A click on a header: flips the direction on the sorted column, otherwise sorts by it.
    /// Returns the saved sort to write when this column is one the portfolio remembers and
    /// differs from what is saved.
    pub fn click(
        &mut self,
        column: HoldingsColumn,
        saved: PortfolioHoldingsSort,
    ) -> Option<PortfolioHoldingsSort> {
        if self.column == column {
            self.ascending = !self.ascending;
        } else {
            self.column = column;
            self.ascending = column.default_ascending();
        }
        let sort = column.saved_sort()?;
        (HoldingsColumn::for_saved(saved) != column).then(|| {
            self.adopted = Some(sort);
            sort
        })
    }
}

fn listing(state: &mut HoldingsState, input: &HoldingsInput) -> Arc<Listing> {
    let view = (
        input.revision,
        crate::i18n::revision(),
        state.search.clone(),
        state.column,
        state.ascending,
    );
    if let Some(shown) = &state.shown
        && shown.for_view == view
    {
        return shown.clone();
    }
    let rows = rows(
        input.holdings,
        input.subtitle,
        &state.search,
        state.column,
        state.ascending,
    );
    let listing = Arc::new(Listing {
        for_view: view,
        max_allocation: rows
            .iter()
            .map(|row| row.holding.allocation)
            .fold(0., f64::max),
        rows,
        colors: charts::slices(input.holdings)
            .into_iter()
            .map(|slice| (slice.id, slice.color))
            .collect(),
        summary: summarise(input.holdings),
    });
    state.shown = Some(listing.clone());
    listing
}

pub fn show(
    ui: &mut egui::Ui,
    state: &mut HoldingsState,
    input: &HoldingsInput,
) -> Vec<HoldingsAction> {
    let mut actions = Vec::new();
    state.adopt(input.saved_sort);
    let view = ui.available_size();
    let beside = view.x >= 920.;
    const MIN_DETAILS: f32 = 420.;
    let scroll = !beside || view.y < input.balance.height(ui) + MIN_DETAILS;
    let mut page = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let y = ui.cursor().top();
        input.balance.show(ui);
        let remain = view.y - (ui.cursor().top() - y);
        let height = if beside {
            remain.max(MIN_DETAILS)
        } else {
            remain.clamp(254., 530.)
        };
        let width = ui.available_width();
        let show_detail = !input.balance.loading && !input.holdings.is_empty();
        let side = if beside && show_detail {
            (width * 0.32).clamp(300., 470.)
        } else {
            0.
        };
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let table = area.with_max_x(area.right() - side);
        let mut table_ui = ui.new_child(egui::UiBuilder::new().max_rect(table));
        table_ui.set_clip_rect(table.intersect(ui.clip_rect()));
        let shown = table_page(&mut table_ui, state, input, &mut actions);
        if show_detail
            && !input.balance.loading
            && let Some(item) = state
                .selected
                .as_deref()
                .and_then(|key| shown.rows.iter().find(|r| r.key() == key))
                .or_else(|| shown.rows.first())
        {
            let detail = if beside {
                area.with_min_x(table.right())
            } else {
                ui.allocate_exact_size(vec2(width, 548.), Sense::hover()).0
            };
            let mut side_ui = ui.new_child(egui::UiBuilder::new().max_rect(detail));
            side_ui.set_clip_rect(detail.intersect(ui.clip_rect()));
            inspector(
                &mut side_ui,
                item,
                &mut state.preview,
                input.balance.formatter,
                &mut actions,
            );
        }
    };
    if scroll {
        egui::ScrollArea::vertical()
            .id_salt("holdings-page")
            .auto_shrink([false, false])
            .show(ui, page);
    } else {
        page(ui);
    }
    actions
}

/// How the positions are shown and, in pages, the page to turn to.
fn page_controls(
    ui: &mut egui::Ui,
    state: &mut HoldingsState,
    input: &HoldingsInput,
    actions: &mut Vec<HoldingsAction>,
) {
    let count = listing(state, input).rows.len();
    let pages = state.follow_pages(ui, input, count);
    if input.holdings.is_empty() {
        return;
    }
    if let Some(pages) = kit::pages::picker(ui, tr!("View"), input.pages) {
        actions.push(HoldingsAction::SetPages(pages));
    }
    if input.pages.enabled {
        let page = kit::pages::pager(ui, state.page, pages);
        state.turn_to(page);
    }
}

fn table_page(
    ui: &mut egui::Ui,
    state: &mut HoldingsState,
    input: &HoldingsInput,
    actions: &mut Vec<HoldingsAction>,
) -> Arc<Listing> {
    let search_id = ui.scope_id().with("holdings-search");
    let width = ui.available_width();
    // Beside the search field where the whole row has room for them, else under it.
    let beside = width >= 246. + 160. + 110. + kit::pages::picker_width(ui) + 3. * INSET;
    ui.allocate_ui_with_layout(
        vec2(width, 42.),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(INSET);
            let toggle = if state.expanded {
                tr!("Compact")
            } else {
                tr!("All columns")
            };
            let reserved = kit::push_button_width(ui, None, toggle);
            kit::search_field(
                ui,
                search_id,
                &mut state.search,
                tr!("Search asset or name"),
                (width - 2. * INSET - reserved - 12.).clamp(94., 232.),
            );
            if beside {
                ui.add_space(INSET);
                page_controls(ui, state, input, actions);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(INSET);
                if kit::push_button(ui, None, toggle, true).clicked() {
                    state.expanded = !state.expanded;
                }
                ui.add_space(14.);
                if !input.balance.loading && ui.available_width() > 185. {
                    let summary = listing(state, input).summary;
                    let f = input.balance.formatter;
                    let label = if f.privacy {
                        tr!("Values hidden").to_owned()
                    } else if let Some(pnl) = summary.pnl {
                        let amount = f.signed_money(pnl);
                        summary.pnl_percent.map_or_else(
                            || amount.clone(),
                            |p| format!("{}  {}", amount, f.signed_percent(p, 2)),
                        )
                    } else {
                        "—".to_owned()
                    };
                    let text = format!("{}  {label}", tr!("P&L"));
                    let color = tone_or(f.tone(summary.pnl), theme::text_secondary());
                    let tip = format!("{}  {}", tr!("Total Value"), f.money(summary.total_value));
                    ui.add(
                        egui::Label::new(kit::text(text, kit::size::SUBHEADLINE, MEDIUM, color))
                            .truncate(),
                    )
                    .on_hover_text(tip);
                }
            });
        },
    );
    if !beside && !input.holdings.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(INSET);
            page_controls(ui, state, input, actions);
        });
        ui.add_space(8.);
    }
    if ui.memory(|m| m.has_focus(search_id)) {
        state.navigation.focused = false;
    }
    let listing = listing(state, input);
    let shown = &listing.rows;
    let outer = grid::allocate_table(ui);
    grid::paint_page_frame(ui, outer);
    if input.balance.loading {
        grid::loading_message(ui, grid::body_rect(outer), tr!("Loading prices…"));
    } else if shown.is_empty() {
        state.selected = None;
        let body = grid::body_rect(outer);
        if input.holdings.is_empty() {
            empty::compact(
                ui,
                body,
                empty::Scene::Holdings,
                tr!("No Holdings"),
                tr!("Positions appear once a transaction leaves you holding an asset."),
            );
        } else {
            charts::empty_message(
                ui,
                body,
                Icon::Magnifier,
                &tr!("No Results for “{search}”", search = state.search.trim()),
                tr!("Check the spelling or try a new search."),
            );
        }
    } else {
        table_view(ui, state, input, outer, &listing, actions);
    }
    let count = if shown.len() == input.holdings.len() {
        tr_n!(input.holdings.len(), "{count} asset", "{count} assets")
    } else {
        tr_n!(
            input.holdings.len(),
            "{shown} of {count} asset",
            "{shown} of {count} assets",
            shown = shown.len()
        )
    };
    grid::footer(
        ui,
        outer,
        &count,
        &tr!(
            "Values in {currency} · Double-click a row for its transactions",
            currency = input.balance.formatter.currency.code()
        ),
    );
    listing
}

/// What the band above the table says about the rows beneath it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub total_value: f64,
    /// Profit across the priced holdings, `None` when nothing is priced.
    pub pnl: Option<f64>,
    /// That profit over the priced holdings' cost.
    pub pnl_percent: Option<f64>,
}

pub fn summarise(holdings: &[PortfolioHolding]) -> Summary {
    let priced: Vec<&PortfolioHolding> = holdings
        .iter()
        .filter(|holding| holding.current_value.is_some())
        .collect();
    let pnl = (!priced.is_empty()).then(|| priced.iter().filter_map(|h| h.total_pnl()).sum());
    let cost: f64 = priced
        .iter()
        .filter(|holding| holding.unrealized_pnl.is_some())
        .map(|holding| holding.cost_basis)
        .sum();
    Summary {
        total_value: priced.iter().filter_map(|h| h.current_value).sum(),
        pnl,
        pnl_percent: pnl.filter(|_| cost > 0.0).map(|pnl: f64| pnl / cost),
    }
}

const ROW_HEIGHT: f32 = 58.;
const COMPACT: [HoldingsColumn; 6] = [
    HoldingsColumn::Asset,
    HoldingsColumn::Quantity,
    HoldingsColumn::Price,
    HoldingsColumn::AverageCost,
    HoldingsColumn::Value,
    HoldingsColumn::OpenProfit,
];

impl HoldingsColumn {
    fn format(self) -> Col {
        match self {
            Self::Asset => Col::new(143., 205., false),
            Self::Price | Self::Quantity | Self::AverageCost => Col::new(82., 100., true),
            Self::DayChange | Self::Allocation => Col::new(85., 100., true),
            Self::Value => Col::new(100., 140., true),
            Self::ProfitLoss => Col::new(107., 130., true),
            Self::OpenProfit => Col::new(132., 182., true).trailing(MENU_RESERVE),
        }
    }
}

fn table_view(
    ui: &mut egui::Ui,
    state: &mut HoldingsState,
    input: &HoldingsInput,
    outer: Rect,
    listing: &Listing,
    actions: &mut Vec<HoldingsAction>,
) {
    let all = &listing.rows[..];
    let shown = if input.pages.enabled {
        let size = usize::from(input.pages.size());
        all.chunks(size).nth(state.page).unwrap_or_default()
    } else {
        all
    };
    let visible: &[_] = if state.expanded {
        &HoldingsColumn::ALL
    } else {
        &COMPACT
    };
    let headers: Vec<_> = visible.iter().map(|col| col.title().to_owned()).collect();
    let columns: Vec<_> = visible.iter().map(|col| col.format()).collect();
    let selected = state
        .selected
        .as_deref()
        .and_then(|key| shown.iter().position(|row| row.key() == key))
        .unwrap_or(0);
    let sorted = visible
        .iter()
        .position(|col| *col == state.column)
        .map(|i| (i, state.ascending));
    let output = grid::show_table(
        ui,
        outer,
        &TableSpec {
            id: "portfolio-holdings",
            columns: &columns,
            headers: &headers,
            row_height: ROW_HEIGHT,
            count: shown.len(),
            sorted,
            selected: Some(selected),
            has_footer: true,
        },
        &mut state.navigation,
        |ui, row| {
            let item = &shown[row.index];
            holding_row(
                ui,
                item,
                row,
                input.balance.formatter,
                visible,
                listing,
                actions,
            );
        },
    );
    // Showing the first result is a default, not a choice of that asset.
    // Only a click or keyboard navigation pins the inspector across reorders.
    let choice = output.row_clicked.or(output.moved_to);
    let index = choice.unwrap_or(selected);
    if choice.is_some() && state.selected.as_deref() != Some(shown[index].key()) {
        state.selected = Some(shown[index].key().to_owned());
    } else if choice.is_none() && state.selected.as_deref() != Some(shown[index].key()) {
        state.selected = None;
    }
    if output.activated {
        actions.push(HoldingsAction::Open(shown[index].key().to_owned()));
    }
    if let Some(at) = output.header_clicked
        && let Some(sort) = state.click(visible[at], input.saved_sort)
    {
        actions.push(HoldingsAction::SetSort(sort));
    }
}

fn holding_row(
    ui: &mut egui::Ui,
    item: &HoldingRow,
    row: &RowContext,
    f: PortfolioValueFormatter,
    visible: &[HoldingsColumn],
    style: &Listing,
    actions: &mut Vec<HoldingsAction>,
) {
    let holding = &item.holding;
    let cells = row.cells;
    let primary = theme::text_primary();
    let secondary = theme::text_secondary();
    // Asset: icon, ticker over name.
    let asset = cells[0];
    let icon = Rect::from_center_size(
        pos2(asset.left() + grid::CELL_PAD + 15.0, asset.center().y),
        Vec2::splat(30.0),
    );
    table::paint_asset_icon(ui, icon, &holding.asset);
    let text_left = icon.right() + 12.0;
    let text_width = (asset.right() - text_left - 6.0).max(20.0);
    let ticker = kit::galley(
        ui,
        &item.ticker(),
        kit::size::BODY,
        SEMIBOLD,
        primary,
        text_width,
    );
    let name = kit::galley(
        ui,
        &item.subtitle,
        kit::size::CAPTION,
        REGULAR,
        secondary,
        text_width,
    );
    let top = asset.center().y - (ticker.size().y + 1.0 + name.size().y) / 2.0;
    let name_y = top + ticker.size().y + 1.0;
    ui.painter()
        .galley(pos2(text_left, top), ticker, Color32::PLACEHOLDER);
    ui.painter()
        .galley(pos2(text_left, name_y), name, Color32::PLACEHOLDER);

    let dash = || "\u{2014}".to_owned();
    for (column, cell) in visible.iter().zip(cells).skip(1) {
        let (value, tint) = match column {
            HoldingsColumn::Asset => unreachable!("the first column always holds the name"),
            HoldingsColumn::Quantity => (f.quantity(holding.quantity, Default::default()), None),
            HoldingsColumn::AverageCost => (f.price(holding.average_cost), None),
            HoldingsColumn::Price => (
                holding.current_price.map_or_else(dash, |p| f.price(p)),
                None,
            ),
            HoldingsColumn::Value => (
                holding.current_value.map_or_else(dash, |v| f.money(v)),
                None,
            ),
            HoldingsColumn::DayChange => {
                let pct = holding.day_change_percent();
                (
                    pct.map_or_else(dash, |p| f.signed_percent(p, 2)),
                    f.tone(pct),
                )
            }
            HoldingsColumn::Allocation => (
                holding
                    .current_value
                    .map_or_else(|| "—".into(), |_| f.percent(holding.allocation, 2)),
                None,
            ),
            HoldingsColumn::ProfitLoss => (
                holding.total_pnl().map_or_else(dash, |p| f.signed_money(p)),
                f.tone(holding.total_pnl()),
            ),
            HoldingsColumn::OpenProfit => (
                holding
                    .unrealized_pnl
                    .map_or_else(dash, |p| f.signed_money(p)),
                f.tone(holding.unrealized_pnl),
            ),
        };
        let muted = holding.is_price_stale
            && matches!(column, HoldingsColumn::Price | HoldingsColumn::Value);
        let ink = tone_or(tint, if muted { secondary } else { primary });
        let span = grid::text_span(*cell, &column.format());
        let shift = if *column == HoldingsColumn::Allocation {
            5.
        } else {
            0.
        };
        text(
            ui,
            span.translate(vec2(0., -shift)),
            Align2::RIGHT_CENTER,
            &value,
            kit::size::CALLOUT,
            REGULAR,
            ink,
        );
        if *column == HoldingsColumn::Allocation
            && holding.current_value.is_some()
            && style.max_allocation > 0.
        {
            let rail = Rect::from_min_size(
                pos2(span.left(), span.center().y + 8.),
                vec2(span.width(), 4.),
            );
            let fraction = (holding.allocation / style.max_allocation).clamp(0., 1.) as f32;
            ui.painter().rect_filled(rail, 1., theme::ink(21));
            ui.painter().rect_filled(
                rail.with_max_x(rail.left() + rail.width() * fraction),
                1.,
                style
                    .colors
                    .get(item.key())
                    .copied()
                    .unwrap_or_else(theme::text_tertiary),
            );
        }
    }
    let ticker_text = item.ticker();
    grid::row_menu_button(
        ui,
        *cells.last().unwrap(),
        egui::Id::unique(("portfolio-holding-menu", item.key())),
        &tr!("Actions for {ticker}", ticker = ticker_text),
        |ui| row_menu(ui, &item.holding.asset, actions),
    );
    if row.response.double_clicked() {
        actions.push(HoldingsAction::Open(item.key().to_owned()));
    }
    egui::Popup::context_menu(row.response)
        .frame(kit::menu_frame())
        .show(|ui| row_menu(ui, &item.holding.asset, actions));
    let spoken = tr!(
        "{ticker}, {name}, {value}",
        ticker = ticker_text,
        name = item.subtitle,
        value = holding.current_value.map_or_else(dash, |v| f.money(v)),
    );
    accessibility::label_as(row.response.clone(), egui::Role::Button, spoken);
}

fn inspector(
    ui: &mut egui::Ui,
    item: &HoldingRow,
    preview: &mut preview::Preview,
    f: PortfolioValueFormatter,
    actions: &mut Vec<HoldingsAction>,
) {
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0., theme::floating());
    ui.painter().vline(
        area.left(),
        area.y_range(),
        Stroke::new(1., theme::separator()),
    );
    let inner = area.shrink2(vec2(17., 0.));
    let h = &item.holding;
    let ink = theme::text_primary();
    let secondary = theme::text_secondary();
    let head = inner.with_max_y(inner.top() + 70.);
    let icon = Rect::from_center_size(pos2(head.left() + 17., head.center().y), Vec2::splat(34.));
    table::paint_asset_icon(ui, icon, &h.asset);
    let names = head
        .with_min_x(icon.right() + 10.)
        .with_max_x(head.center().x + 22.);
    let values = head.with_min_x(names.right() + 5.);
    let first = |rect: Rect| {
        rect.with_min_y(rect.center().y - 22.)
            .with_max_y(rect.center().y)
    };
    let second = |rect: Rect| {
        rect.with_min_y(rect.center().y)
            .with_max_y(rect.center().y + 20.)
    };
    text(
        ui,
        first(names),
        Align2::LEFT_CENTER,
        &item.ticker(),
        17.,
        SEMIBOLD,
        ink,
    );
    let name = kit::galley(
        ui,
        &item.subtitle,
        kit::size::CALLOUT,
        REGULAR,
        secondary,
        names.width(),
    );
    ui.painter().galley(
        Align2::LEFT_CENTER
            .align_size_within_rect(name.size(), second(names))
            .min,
        name,
        secondary,
    );
    ui.interact(names, ui.scope_id().with("selection-name"), Sense::hover())
        .on_hover_text(&item.subtitle);
    let price = h
        .current_price
        .map_or_else(|| "—".to_owned(), |p| f.price(p));
    text(
        ui,
        first(values),
        Align2::RIGHT_CENTER,
        &price,
        18.,
        SEMIBOLD,
        if h.is_price_stale { secondary } else { ink },
    );
    if let Some(pct) = h.day_change_percent() {
        text(
            ui,
            second(values),
            Align2::RIGHT_CENTER,
            &f.signed_percent(pct, 2),
            kit::size::CALLOUT,
            MEDIUM,
            tone_or(f.tone(Some(pct)), secondary),
        );
    }
    let row_height = ((area.height() - 277.) / 5.).clamp(28., 41.);
    let row_top = area.bottom() - 68. - 5. * row_height;
    let chart = area
        .shrink2(vec2(12., 0.))
        .with_min_y(head.bottom())
        .with_max_y(row_top);
    preview.show(ui, &h.asset, f.privacy, chart);
    let dash = || "—".to_owned();
    let fields = [
        (
            tr!("Quantity"),
            f.quantity(h.quantity, Default::default()),
            None,
        ),
        (tr!("Average Cost"), f.price(h.average_cost), None),
        (
            tr!("Current Value"),
            h.current_value.map_or_else(dash, |v| f.money(v)),
            None,
        ),
        (
            tr!("Unrealized P&L"),
            h.unrealized_pnl.map_or_else(dash, |p| f.signed_money(p)),
            h.unrealized_pnl,
        ),
        (
            tr!("Return"),
            h.pnl_percent()
                .map_or_else(dash, |p| f.signed_percent(p, 2)),
            h.pnl_percent(),
        ),
    ];
    for (i, (label, amount, tone)) in fields.into_iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(inner.left(), row_top + row_height * i as f32),
            vec2(inner.width(), row_height),
        );
        ui.painter()
            .hline(rect.x_range(), rect.top(), Stroke::new(1., theme::ink(27)));
        text(
            ui,
            rect.with_max_x(rect.center().x),
            Align2::LEFT_CENTER,
            label,
            kit::size::CALLOUT,
            REGULAR,
            secondary,
        );
        text(
            ui,
            rect.with_min_x(rect.center().x + 5.),
            Align2::RIGHT_CENTER,
            &amount,
            kit::size::BODY,
            SEMIBOLD,
            tone_or(f.tone(tone), ink),
        );
    }
    let options = [tr!("Transactions"), tr!("Open Chart")];
    let required = options.map(|label| kit::neutral_button_width(ui, label, 0.));
    let two_rows = required[0] + required[1] + 8. > inner.width();
    let width = if two_rows {
        inner.width()
    } else {
        (inner.width() - 8.) / 2.
    };
    let listing = chart_symbol(&h.asset);
    for (i, label) in options.into_iter().enumerate() {
        let x = inner.left()
            + if two_rows {
                0.
            } else {
                (width + 8.) * i as f32
            };
        let y = area.bottom() - if two_rows { 66. - i as f32 * 34. } else { 50. };
        let mut button = ui.new_child(
            egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, y), vec2(width, 32.))),
        );
        let primary = i == 1;
        let clicked = kit::neutral_button(
            &mut button,
            label,
            primary,
            !primary || listing.is_some(),
            false,
            width,
        )
        .clicked();
        if clicked
            && primary
            && let Some(symbol) = listing
        {
            actions.push(HoldingsAction::OpenChart(WatchlistInstrument::from_market(
                h.asset.source,
                &h.asset.symbol,
                symbol,
            )));
        } else if clicked && !primary {
            actions.push(HoldingsAction::Open(item.key().to_owned()));
        }
    }
}

/// Imported holdings can have a display label with no corresponding market. Never
/// route that label as a provider symbol, or silently use the user's default feed.
pub(super) fn chart_symbol(asset: &PortfolioAsset) -> Option<&str> {
    let (provider, symbol) = asset.key.split_once(':')?;
    let source = asset.source;
    let matches = provider.eq_ignore_ascii_case(source.display_name())
        || provider.eq_ignore_ascii_case(source.watchlist_slug());
    (matches && !symbol.trim().is_empty() && crate::model::portfolio::holdable(source, symbol))
        .then_some(symbol)
}

pub(super) fn row_menu(
    ui: &mut egui::Ui,
    asset: &PortfolioAsset,
    actions: &mut Vec<HoldingsAction>,
) {
    let key = asset.key.as_str();
    let symbol = chart_symbol(asset);
    grid::fit_menu(
        ui,
        &[
            tr!("View Transactions"),
            tr!("Open Chart"),
            tr!("Remap Asset\u{2026}"),
        ],
    );
    ui.spacing_mut().item_spacing.y = 0.0;
    if kit::menu_item(ui, Icon::List, tr!("View Transactions"), true, false) {
        actions.push(HoldingsAction::Open(key.to_owned()));
        ui.close();
    }
    if kit::menu_item(
        ui,
        Icon::ChartLine,
        tr!("Open Chart"),
        symbol.is_some(),
        false,
    ) && let Some(symbol) = symbol
    {
        let item = WatchlistInstrument::from_market(asset.source, &asset.symbol, symbol);
        actions.push(HoldingsAction::OpenChart(item));
        ui.close();
    }
    if kit::menu_item(
        ui,
        Icon::ArrowLeftRight,
        tr!("Remap Asset\u{2026}"),
        true,
        false,
    ) {
        actions.push(HoldingsAction::Remap(key.to_owned()));
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::portfolio::PortfolioCurrency;
    use local_charts_market_core::DataSource;
    use std::collections::HashMap;

    fn holding(
        ticker: &str,
        name: &str,
        value: Option<f64>,
        cost: f64,
        qty: f64,
    ) -> PortfolioHolding {
        PortfolioHolding {
            asset: PortfolioAsset {
                key: format!("binance:{ticker}USDT"),
                symbol: format!("{ticker}/USDT"),
                name: name.to_owned(),
                source: DataSource::Binance,
                quote_currency: PortfolioCurrency::Usd,
                metadata: HashMap::new(),
            },
            quantity: qty,
            cost_basis: cost,
            average_cost: if qty == 0.0 { 0.0 } else { cost / qty },
            realized_pnl: 0.0,
            current_price: value.map(|v| v / qty),
            previous_day_price: value.map(|v| v / qty / 1.1),
            current_value: value,
            unrealized_pnl: value.map(|v| v - cost),
            allocation: value.unwrap_or(0.0) / 1_000.0,
            is_price_stale: false,
        }
    }

    fn fixtures() -> Vec<PortfolioHolding> {
        vec![
            holding("BTC", "Bitcoin", Some(600.0), 500.0, 0.01),
            holding("ETH", "Ethereum", Some(300.0), 350.0, 0.1),
            holding("DOGE", "Dogecoin", None, 50.0, 400.0),
            holding("ADA", "Cardano", Some(100.0), 60.0, 200.0),
        ]
    }

    fn tickers(rows: &[HoldingRow]) -> Vec<String> {
        rows.iter().map(HoldingRow::ticker).collect()
    }

    fn subtitle(asset: &PortfolioAsset) -> String {
        asset.name.clone()
    }

    #[test]
    fn opening_a_holding_requires_its_own_qualified_listing() {
        let mut asset = holding("ETH", "Ethereum", None, 0., 1.).asset;
        assert_eq!(chart_symbol(&asset), Some("ETHUSDT"));
        asset.source = DataSource::Yahoo;
        assert_eq!(chart_symbol(&asset), None, "mismatched source");
        asset.symbol = "Apple Inc.".into();
        asset.key = format!("{}:AAPL", asset.source.display_name());
        assert_eq!(chart_symbol(&asset), Some("AAPL"));
        asset.key = "Apple Inc.".into();
        assert_eq!(chart_symbol(&asset), None);
        asset.key = "Yahoo:".into();
        assert_eq!(chart_symbol(&asset), None);
        asset.source = DataSource::Binance;
        asset.key = "binance:BTCUSDT.P".into();
        assert_eq!(chart_symbol(&asset), None, "not a spot holding");
    }

    #[test]
    fn value_sorts_largest_first_with_unpriced_assets_last() {
        let found = rows(&fixtures(), &subtitle, "", HoldingsColumn::Value, false);
        assert_eq!(tickers(&found), ["BTC", "ETH", "ADA", "DOGE"]);
        let reversed = rows(&fixtures(), &subtitle, "", HoldingsColumn::Value, true);
        assert_eq!(tickers(&reversed), ["DOGE", "ADA", "ETH", "BTC"]);
    }

    #[test]
    fn assets_sort_a_to_z_ignoring_case() {
        let found = rows(&fixtures(), &subtitle, "", HoldingsColumn::Asset, true);
        assert_eq!(tickers(&found), ["ADA", "BTC", "DOGE", "ETH"]);
    }

    #[test]
    fn profit_and_loss_sorts_by_amount_with_unknown_last() {
        let found = rows(
            &fixtures(),
            &subtitle,
            "",
            HoldingsColumn::ProfitLoss,
            false,
        );
        assert_eq!(tickers(&found), ["BTC", "ADA", "ETH", "DOGE"]);
    }

    #[test]
    fn quantity_and_allocation_sort_numerically() {
        let by_quantity = rows(&fixtures(), &subtitle, "", HoldingsColumn::Quantity, false);
        assert_eq!(tickers(&by_quantity), ["DOGE", "ADA", "ETH", "BTC"]);
        let by_allocation = rows(
            &fixtures(),
            &subtitle,
            "",
            HoldingsColumn::Allocation,
            false,
        );
        assert_eq!(by_allocation[0].ticker(), "BTC");
    }

    #[test]
    fn search_matches_ticker_pair_name_and_subtitle() {
        let all = fixtures();
        for (needle, expected) in [
            ("btc", vec!["BTC"]),
            ("COIN", vec!["BTC", "DOGE"]),
            ("usdt", vec!["BTC", "ETH", "DOGE", "ADA"]),
            ("  card ", vec!["ADA"]),
            ("zzz", vec![]),
        ] {
            let mut found = tickers(&rows(&all, &subtitle, needle, HoldingsColumn::Value, false));
            found.sort();
            let mut want: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
            want.sort();
            assert_eq!(found, want, "{needle:?}");
        }
    }

    #[test]
    fn the_summary_totals_the_priced_holdings_only() {
        let summary = summarise(&fixtures());
        assert_eq!(summary.total_value, 1_000.0);
        // BTC +100, ETH -50, ADA +40; DOGE has no price and stays out of both sums.
        assert_eq!(summary.pnl, Some(90.0));
        assert!((summary.pnl_percent.unwrap() - 90.0 / 910.0).abs() < 1e-12);
        let unpriced = summarise(&[holding("DOGE", "Dogecoin", None, 50.0, 400.0)]);
        assert_eq!(
            (unpriced.total_value, unpriced.pnl, unpriced.pnl_percent),
            (0.0, None, None)
        );
    }

    #[test]
    fn saved_sorts_map_onto_columns_and_back() {
        use PortfolioHoldingsSort::*;
        for (sort, column) in [
            (Asset, HoldingsColumn::Asset),
            (CurrentValue, HoldingsColumn::Value),
            (Allocation, HoldingsColumn::Allocation),
            (DayChange, HoldingsColumn::DayChange),
            (ProfitLoss, HoldingsColumn::ProfitLoss),
            (ProfitLossPercent, HoldingsColumn::ProfitLoss),
        ] {
            assert_eq!(HoldingsColumn::for_saved(sort), column);
        }
        assert_eq!(HoldingsColumn::Price.saved_sort(), None);
        assert_eq!(HoldingsColumn::Quantity.saved_sort(), None);
        assert_eq!(HoldingsColumn::AverageCost.saved_sort(), None);
        assert_eq!(HoldingsColumn::Value.saved_sort(), Some(CurrentValue));
    }

    #[test]
    fn a_header_click_flips_or_switches_and_writes_back_only_remembered_columns() {
        let mut state = HoldingsState::default();
        state.adopt(PortfolioHoldingsSort::CurrentValue);
        assert_eq!(
            (state.column(), state.is_ascending()),
            (HoldingsColumn::Value, false)
        );

        // Clicking the sorted column flips direction; the saved sort already names it.
        assert_eq!(
            state.click(HoldingsColumn::Value, PortfolioHoldingsSort::CurrentValue),
            None
        );
        assert!(state.is_ascending());

        // A new remembered column is written back, names A to Z, numbers largest first.
        assert_eq!(
            state.click(HoldingsColumn::Asset, PortfolioHoldingsSort::CurrentValue),
            Some(PortfolioHoldingsSort::Asset)
        );
        assert!(state.is_ascending());
        assert_eq!(
            state.click(HoldingsColumn::Allocation, PortfolioHoldingsSort::Asset),
            Some(PortfolioHoldingsSort::Allocation)
        );
        assert!(!state.is_ascending());

        // A transient column sorts the view but writes nothing.
        assert_eq!(
            state.click(HoldingsColumn::Price, PortfolioHoldingsSort::Allocation),
            None
        );
        assert_eq!(state.column(), HoldingsColumn::Price);
    }

    /// The pages are cut from the whole list, sorted and searched, and only what is drawn takes
    /// Enter.
    #[test]
    fn positions_in_pages_sort_and_search_the_whole_portfolio() {
        use crate::ui::render_tests::Clicker;
        use egui::Key;
        let holdings = fixtures();
        for size in [vec2(1100.0, 460.0), vec2(440.0, 460.0)] {
            let stats =
                crate::model::portfolio::statistics::PortfolioStatistics::new(&holdings, &[], &[]);
            let mut state = HoldingsState::default();
            let mut pages = PageSettings::default();
            let mut opened = Vec::new();
            let mut portfolio = Some(1);
            let mut screen = Clicker::new(size);
            let mut draw = |ui: &mut egui::Ui, state: &mut HoldingsState, portfolio| {
                for action in show(
                    ui,
                    state,
                    &HoldingsInput {
                        portfolio,
                        pages,
                        holdings: &holdings,
                        saved_sort: PortfolioHoldingsSort::CurrentValue,
                        revision: 0,
                        balance: Balance {
                            stats: &stats,
                            formatter: PortfolioValueFormatter::new(PortfolioCurrency::Usd, false),
                            caption: "Live market value",
                            status: super::super::overview::PriceStatus::Live,
                            loading: false,
                        },
                        subtitle: &subtitle,
                    },
                ) {
                    match action {
                        HoldingsAction::SetPages(choice) => pages = choice,
                        HoldingsAction::Open(key) => opened.push(key),
                        _ => {}
                    }
                }
            };
            let listed = |screen: &Clicker| {
                screen
                    .words()
                    .into_iter()
                    .filter(|word| ["BTC", "ETH", "DOGE", "ADA"].contains(&word.as_str()))
                    .collect::<Vec<_>>()
            };
            let says = |screen: &Clicker, words: &str| screen.words().iter().any(|w| w == words);
            macro_rules! body {
                () => {
                    &mut |ui: &mut egui::Ui| draw(ui, &mut state, portfolio)
                };
            }
            for _ in 0..3 {
                screen.frame(vec![], body!());
            }
            screen.click("View: Scrolling list", body!());
            screen.click_text("Pages", body!());
            // The size is typed, and kept by a click beside the menu.
            screen.click("View: 10 rows per page", body!());
            screen.click_top_text("10", body!());
            screen.frame(vec![egui::Event::Text("2".into())], body!());
            screen.click_at(pos2(4.0, size.y - 8.0), body!());
            screen.frame(vec![], body!());
            assert!(says(&screen, "Page 1 of 2"), "{:?}", screen.words());
            assert!(says(&screen, "2 rows per page"));
            // The rows come last but for the selected one's details.
            let page = |screen: &Clicker| {
                let all = listed(screen);
                all[all.len() - 3..all.len() - 1].to_vec()
            };
            assert_eq!(page(&screen), ["BTC", "ETH"]);
            screen.save(&format!("portfolio-holdings-pages-{}", size.x), body!());
            screen.click_text("ETH", body!());
            screen.press_key(Key::PageDown, body!());
            assert!(says(&screen, "Page 2 of 2"));
            assert_eq!(page(&screen), ["ADA", "DOGE"]);
            screen.press_key(Key::Enter, body!());
            screen.press_key(Key::ArrowDown, body!());
            screen.press_key(Key::Enter, body!());
            // Another portfolio starts at its first page.
            portfolio = Some(2);
            screen.frame(vec![], body!());
            screen.frame(vec![], body!());
            assert!(says(&screen, "Page 1 of 2"));
            assert_eq!(opened, ["binance:ADAUSDT", "binance:DOGEUSDT"]);
        }
    }

    #[test]
    fn switching_portfolios_adopts_the_other_ones_saved_sort_once() {
        let mut state = HoldingsState::default();
        state.adopt(PortfolioHoldingsSort::Asset);
        assert_eq!(
            (state.column(), state.is_ascending()),
            (HoldingsColumn::Asset, true)
        );
        state.click(HoldingsColumn::Price, PortfolioHoldingsSort::Asset);
        // The same saved sort again must not undo the user's transient choice...
        state.adopt(PortfolioHoldingsSort::Asset);
        assert_eq!(state.column(), HoldingsColumn::Price);
        // ...but a different one (another portfolio) is followed.
        state.adopt(PortfolioHoldingsSort::DayChange);
        assert_eq!(state.column(), HoldingsColumn::DayChange);
        assert!(!state.is_ascending());
    }
}
