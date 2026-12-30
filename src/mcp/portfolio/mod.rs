//! What the portfolio tools return: portfolios, holdings valued at live prices, and the ledger.
//! Read-only. Holdings come from the app's own weighted-average accounting
//! (`model::portfolio::accounting`); this module only values them from quotes and describes them.
//!
//! The accounting is unit-naive: a holding's cost basis is in the currency its transactions were
//! priced in. The app's Portfolio tab converts between currencies with an FX service; this
//! read does not. A holding whose cost currency differs from the currency its market quotes in
//! therefore gets no unrealized profit figure (`currency_mismatch`). Realized profit on
//! closed positions is reported in the transaction currency, separately from open holdings.

pub mod tools;

use crate::mcp::chart::data::iso;
use crate::mcp::confirm::{Confirm, Gate};
use crate::model::portfolio::{
    Portfolio, PortfolioCurrency, PortfolioHolding, PortfolioTransaction, PortfolioTransactionType,
};
use crate::model::watchlist::quote::WatchlistQuote;
use local_charts_market_core::{DataSource, InstrumentId};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// What the portfolio tools hand the app thread, run in `host::mcp::portfolio`. All reads.
#[derive(Debug, Clone, PartialEq)]
pub enum PortfolioCommand {
    List,
    /// The ledger side of a holdings read: one portfolio, or every unarchived one.
    GetHoldings {
        portfolio_id: Option<u64>,
    },
    ListTransactions {
        portfolio_id: Option<u64>,
        asset: Option<String>,
        offset: usize,
        limit: usize,
    },
}

impl Confirm for PortfolioCommand {
    fn gate(&self) -> Gate {
        match self {
            Self::List | Self::GetHoldings { .. } | Self::ListTransactions { .. } => Gate::Free,
        }
    }
}

pub const MAX_TRANSACTION_PAGE: usize = 200;
pub const DEFAULT_TRANSACTION_PAGE: usize = 50;
/// Markets one holdings call prices at most.
pub const MAX_PRICED_HOLDINGS: usize = 100;

pub fn currency(currency: PortfolioCurrency) -> &'static str {
    match currency {
        PortfolioCurrency::Usd => "usd",
        PortfolioCurrency::Eur => "eur",
        PortfolioCurrency::Gbp => "gbp",
        PortfolioCurrency::Jpy => "jpy",
        PortfolioCurrency::Chf => "chf",
        PortfolioCurrency::Cad => "cad",
        PortfolioCurrency::Vnd => "vnd",
        PortfolioCurrency::Btc => "btc",
    }
}

fn kind(kind: PortfolioTransactionType) -> &'static str {
    match kind {
        PortfolioTransactionType::Buy => "buy",
        PortfolioTransactionType::Sell => "sell",
        PortfolioTransactionType::TransferIn => "transfer_in",
        PortfolioTransactionType::TransferOut => "transfer_out",
        PortfolioTransactionType::Reward => "reward",
        PortfolioTransactionType::StakingReward => "staking_reward",
        PortfolioTransactionType::Airdrop => "airdrop",
        PortfolioTransactionType::Mining => "mining",
        PortfolioTransactionType::Interest => "interest",
        PortfolioTransactionType::Fee => "fee",
        PortfolioTransactionType::Adjustment => "adjustment",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct PortfolioInfo {
    /// Pass it to the other portfolio tools.
    pub portfolio_id: String,
    pub name: String,
    /// The currency the portfolio reports in: `usd`, `eur`, `gbp`, `jpy`, `chf`, `cad`, `vnd` or `btc`.
    pub base_currency: String,
    pub is_archived: bool,
    pub transaction_count: usize,
    /// The portfolio the app has selected.
    pub selected: bool,
}

pub fn portfolio_info(portfolio: &Portfolio, transactions: usize, selected: bool) -> PortfolioInfo {
    PortfolioInfo {
        portfolio_id: portfolio.id.to_string(),
        name: portfolio.name.clone(),
        base_currency: currency(portfolio.base_currency).to_owned(),
        is_archived: portfolio.is_archived,
        transaction_count: transactions,
        selected,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct PortfoliosResult {
    pub portfolios: Vec<PortfolioInfo>,
    /// Whether the app is hiding amounts (privacy mode). Figures here are the real ones.
    pub privacy_mode: bool,
}

/// A holding before it is priced: what the ledger alone says.
#[derive(Debug, Clone, PartialEq)]
pub struct HoldingBase {
    pub holding: PortfolioHolding,
    /// The currency the asset's priced transactions were entered in, when they agree.
    pub cost_currency: Option<PortfolioCurrency>,
    /// The market to price it from.
    pub instrument: InstrumentId,
}

/// The ledger side of a holdings read, from the app thread.
#[derive(Debug, Clone, PartialEq)]
pub struct HoldingsBase {
    pub portfolio: Option<PortfolioInfo>,
    pub holdings: Vec<HoldingBase>,
    /// Profit on fully closed positions in each transaction currency.
    pub closed_realized: HashMap<PortfolioCurrency, f64>,
    /// One or more closed positions had no single transaction currency.
    pub unresolved_closed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct HoldingInfo {
    /// Source-qualified asset, e.g. `BINANCE:BTCUSDT`.
    pub asset: String,
    pub source: String,
    /// The provider symbol to pass to quote, chart and watchlist tools.
    pub symbol: String,
    pub name: String,
    /// `BTC`, `AAPL`.
    pub ticker: String,
    pub quantity: f64,
    /// Cost including fees in `cost_currency`, or null when that currency is unknown.
    pub cost_basis: Option<f64>,
    /// Cost per unit in `cost_currency`, or null when that currency is unknown.
    pub average_cost: Option<f64>,
    /// Profit realized so far in `cost_currency`, or null when that currency is unknown.
    pub realized_pnl: Option<f64>,
    /// The currency the market quotes in.
    pub quote_currency: String,
    /// Currency of the position's priced transactions and fees, or null if absent or mixed.
    pub cost_currency: Option<String>,
    /// True if the cost currency is unknown or differs from the quote currency.
    /// Price and value can still be shown. Unrealized profit, return and allocation are null.
    pub currency_mismatch: bool,
    pub price: Option<f64>,
    pub previous_day_price: Option<f64>,
    pub value: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    /// Unrealized profit over cost, in percent.
    pub return_percent: Option<f64>,
    pub day_change_percent: Option<f64>,
    /// Share of the priced value in the same currency, in percent.
    pub allocation_percent: Option<f64>,
    /// `live`, `stale`, `market_closed`, `unavailable` or `unsupported`.
    pub price_status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
pub struct CurrencyTotals {
    pub currency: String,
    pub holdings: usize,
    pub cost_basis: f64,
    /// Priced holdings only.
    pub value: f64,
    pub unrealized_pnl: f64,
    /// Realized profit on the comparable positions still open.
    pub realized_pnl: f64,
    /// Profit on fully closed positions in this transaction currency, separate from `realized_pnl`.
    pub closed_positions_realized_pnl: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct HoldingsResult {
    /// Null when all unarchived portfolios were read together.
    pub portfolio: Option<PortfolioInfo>,
    pub holdings: Vec<HoldingInfo>,
    /// One row per currency, including currencies with only closed positions.
    pub totals: Vec<CurrencyTotals>,
    /// Profit on fully closed positions in one currency. Zero if none closed, null if
    /// currencies differ or are unknown. See `totals` for the amounts by currency.
    pub closed_positions_realized_pnl: Option<f64>,
    /// Holdings with no current price.
    pub unpriced: usize,
    pub notes: Vec<String>,
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn price_status(quote: Option<&WatchlistQuote>) -> &'static str {
    use crate::model::watchlist::quote::Freshness;
    match quote.map(|quote| quote.freshness) {
        None | Some(Freshness::Unavailable) => "unavailable",
        Some(Freshness::Live) => "live",
        Some(Freshness::Delayed) => "delayed",
        Some(Freshness::PreviousClose) => "previous_close",
        Some(Freshness::Stale | Freshness::Frozen | Freshness::Unverified) => "stale",
        Some(Freshness::MarketClosed) => "market_closed",
        Some(Freshness::Unsupported) => "unsupported",
    }
}

/// Values the holdings from `quote_of` and totals them. A holding with no `last` is unpriced.
pub fn value_holdings(
    base: &HoldingsBase,
    quote_of: &dyn Fn(&InstrumentId) -> Option<WatchlistQuote>,
    priced: bool,
) -> HoldingsResult {
    let mut rows: Vec<(HoldingInfo, bool)> = Vec::new();
    for entry in &base.holdings {
        let holding = &entry.holding;
        let quote = priced.then(|| quote_of(&entry.instrument)).flatten();
        let price = quote.as_ref().and_then(|quote| quote.last).and_then(finite);
        let previous = price.and_then(|last| {
            quote
                .as_ref()
                .and_then(|quote| quote.change)
                .and_then(finite)
                .map(|change| last - change)
        });
        let quote_currency = holding.asset.quote_currency;
        let mismatch = entry.cost_currency != Some(quote_currency);
        // A known foreign cost stands on its own. A ledger with mixed units
        // still gives quantities, but none of its monetary results is safe.
        let ledger_amount = |amount| entry.cost_currency.map(|_| amount);
        let value = price.map(|price| price * holding.quantity);
        let unrealized = value
            .filter(|_| !mismatch)
            .map(|value| value - holding.cost_basis);
        rows.push((
            HoldingInfo {
                asset: holding.asset.key.clone(),
                source: crate::mcp::market::source_id(holding.asset.source).to_owned(),
                symbol: entry.instrument.symbol.clone(),
                name: holding
                    .asset
                    .embedded_name()
                    .map(str::to_owned)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| holding.asset.name.clone()),
                ticker: holding.asset.display_ticker(),
                quantity: holding.quantity,
                cost_basis: ledger_amount(holding.cost_basis),
                average_cost: ledger_amount(holding.average_cost),
                realized_pnl: ledger_amount(holding.realized_pnl),
                quote_currency: currency(quote_currency).to_owned(),
                cost_currency: entry.cost_currency.map(|c| currency(c).to_owned()),
                currency_mismatch: mismatch,
                price,
                previous_day_price: previous,
                value,
                unrealized_pnl: unrealized,
                return_percent: unrealized
                    .filter(|_| holding.cost_basis != 0.0)
                    .map(|pnl| pnl / holding.cost_basis * 100.0),
                day_change_percent: previous
                    .zip(price)
                    .filter(|(previous, _)| *previous != 0.0)
                    .map(|(previous, price)| (price - previous) / previous * 100.0),
                allocation_percent: None,
                price_status: price_status(quote.as_ref()).to_owned(),
            },
            !mismatch,
        ));
    }

    // A currency may have no live holdings. Closed profit does not enter
    // allocation, cost basis or the realized profit of still-open holdings.
    let mut totals: BTreeMap<String, CurrencyTotals> = BTreeMap::new();
    for (&unit, &profit) in &base.closed_realized {
        let code = currency(unit);
        totals.insert(
            code.to_owned(),
            CurrencyTotals {
                currency: code.to_owned(),
                closed_positions_realized_pnl: profit,
                ..Default::default()
            },
        );
    }
    for (row, comparable) in &rows {
        let (true, Some(cost), Some(realized)) = (*comparable, row.cost_basis, row.realized_pnl)
        else {
            continue;
        };
        let total = totals
            .entry(row.quote_currency.clone())
            .or_insert_with(|| CurrencyTotals {
                currency: row.quote_currency.clone(),
                ..Default::default()
            });
        total.holdings += 1;
        total.cost_basis += cost;
        total.realized_pnl += realized;
        if let (Some(value), Some(pnl)) = (row.value, row.unrealized_pnl) {
            total.value += value;
            total.unrealized_pnl += pnl;
        }
    }
    for (row, comparable) in &mut rows {
        if let (true, Some(value), Some(total)) =
            (*comparable, row.value, totals.get(&row.quote_currency))
            && total.value > 0.0
        {
            row.allocation_percent = Some(value / total.value * 100.0);
        }
    }

    let mut notes = Vec::new();
    if rows.iter().any(|(row, _)| row.currency_mismatch) {
        notes.push(
            "Some holdings have an unknown cost currency or a different currency from the market quote. \
             They are excluded from open totals. Unrealized profit, return and allocation need an \
             exchange rate. The Portfolio tab converts them."
                .to_owned(),
        );
    }
    if rows.iter().any(|(row, _)| row.cost_currency.is_none()) {
        notes.push(
            "Without a single transaction currency, a holding's cost basis, average cost and realized profit are null."
                .to_owned(),
        );
    }
    if base.unresolved_closed {
        notes.push("Some closed positions have no single transaction currency. Their profit is excluded from the currency totals.".to_owned());
    }
    if base.closed_realized.len() > 1 {
        notes.push("Closed positions span multiple currencies. See `totals` for realized profit by currency.".to_owned());
    }
    if !priced {
        notes.push(
            "Prices were not asked for. Holding values and unrealized profit are null.".to_owned(),
        );
    }
    HoldingsResult {
        portfolio: base.portfolio.clone(),
        unpriced: rows.iter().filter(|(row, _)| row.price.is_none()).count(),
        holdings: rows.into_iter().map(|(row, _)| row).collect(),
        totals: totals.into_values().collect(),
        closed_positions_realized_pnl: match base.closed_realized.len() {
            _ if base.unresolved_closed => None,
            0 => Some(0.0),
            1 => base.closed_realized.values().next().copied(),
            _ => None,
        },
        notes,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct TransactionInfo {
    pub transaction_id: String,
    pub portfolio_id: String,
    pub asset: String,
    pub ticker: String,
    /// `buy`, `sell`, `transfer_in`, `transfer_out`, `reward`, `staking_reward`, `airdrop`,
    /// `mining`, `interest`, `fee` or `adjustment`.
    pub kind: String,
    pub quantity: f64,
    pub price: Option<f64>,
    pub price_currency: String,
    pub fee: f64,
    pub fee_currency: String,
    pub time: String,
    pub notes: String,
    /// `manual`, `wallet`, `exchange`, `csv` or `coinmarketcap`.
    pub source: String,
}

pub fn transaction_info(transaction: &PortfolioTransaction) -> TransactionInfo {
    use crate::model::portfolio::PortfolioSource as Source;
    TransactionInfo {
        transaction_id: transaction.id.to_string(),
        portfolio_id: transaction.portfolio_id.to_string(),
        asset: transaction.asset.key.clone(),
        ticker: transaction.asset.display_ticker(),
        kind: kind(transaction.kind).to_owned(),
        quantity: transaction.quantity,
        price: transaction.price.and_then(finite),
        price_currency: currency(transaction.price_currency).to_owned(),
        fee: transaction.fee,
        fee_currency: currency(transaction.fee_currency).to_owned(),
        time: iso(transaction.timestamp),
        notes: transaction.notes.chars().take(500).collect(),
        source: match transaction.source {
            Source::Manual => "manual",
            Source::Wallet => "wallet",
            Source::Exchange => "exchange",
            Source::Csv => "csv",
            Source::CoinMarketCap => "coinmarketcap",
        }
        .to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct TransactionsResult {
    /// Newest first.
    pub transactions: Vec<TransactionInfo>,
    pub offset: usize,
    /// All that match.
    pub total: usize,
    pub truncated: bool,
}

pub fn transactions_result(
    transactions: &[&PortfolioTransaction],
    offset: usize,
    limit: usize,
) -> TransactionsResult {
    let mut ordered: Vec<&&PortfolioTransaction> = transactions.iter().collect();
    ordered.sort_by(|a, b| a.timestamp.cmp(&b.timestamp).then(a.id.cmp(&b.id)));
    let page: Vec<TransactionInfo> = ordered
        .iter()
        .rev()
        .skip(offset)
        .take(limit)
        .map(|transaction| transaction_info(transaction))
        .collect();
    TransactionsResult {
        truncated: offset + page.len() < transactions.len(),
        total: transactions.len(),
        transactions: page,
        offset,
    }
}

/// The market a portfolio asset is priced from.
pub fn instrument_of(source: DataSource, key: &str, symbol: &str) -> InstrumentId {
    let market = key
        .split_once(':')
        .map(|(_, symbol)| symbol)
        .filter(|symbol| !symbol.is_empty())
        .unwrap_or(symbol);
    InstrumentId::new(source, market)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::portfolio::PortfolioAsset;
    use crate::model::watchlist::quote::Freshness;
    use std::collections::HashMap;

    fn holding(key: &str, quantity: f64, cost: f64, quote: PortfolioCurrency) -> PortfolioHolding {
        PortfolioHolding {
            asset: PortfolioAsset {
                key: key.into(),
                symbol: "BTC/USDT".into(),
                name: "Bitcoin".into(),
                source: DataSource::Binance,
                quote_currency: quote,
                metadata: HashMap::new(),
            },
            quantity,
            cost_basis: cost,
            average_cost: cost / quantity,
            realized_pnl: 5.0,
            current_price: None,
            previous_day_price: None,
            current_value: None,
            unrealized_pnl: None,
            allocation: 0.0,
            is_price_stale: false,
        }
    }

    fn base(rows: Vec<(PortfolioHolding, Option<PortfolioCurrency>)>) -> HoldingsBase {
        HoldingsBase {
            portfolio: None,
            holdings: rows
                .into_iter()
                .map(|(holding, cost_currency)| HoldingBase {
                    instrument: instrument_of(DataSource::Binance, &holding.asset.key, ""),
                    holding,
                    cost_currency,
                })
                .collect(),
            closed_realized: HashMap::new(),
            unresolved_closed: false,
        }
    }

    fn live(last: f64, change: f64) -> WatchlistQuote {
        WatchlistQuote {
            last: Some(last),
            change: Some(change),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        }
    }

    #[test]
    fn holdings_are_valued_and_allocated_within_a_currency() {
        let mut base = base(vec![
            (
                holding("BINANCE:BTCUSDT", 2.0, 100.0, PortfolioCurrency::Usd),
                Some(PortfolioCurrency::Usd),
            ),
            (
                holding("BINANCE:ETHUSDT", 10.0, 50.0, PortfolioCurrency::Usd),
                Some(PortfolioCurrency::Usd),
            ),
        ]);
        base.closed_realized.insert(PortfolioCurrency::Usd, -2.0);
        let quotes = |id: &InstrumentId| match id.symbol.as_str() {
            "BTCUSDT" => Some(live(60.0, 10.0)),
            "ETHUSDT" => Some(live(8.0, -2.0)),
            _ => None,
        };
        let result = value_holdings(&base, &quotes, true);
        let btc = &result.holdings[0];
        assert_eq!(btc.value, Some(120.0));
        assert_eq!(btc.unrealized_pnl, Some(20.0));
        assert_eq!(btc.return_percent, Some(20.0));
        assert_eq!(btc.previous_day_price, Some(50.0));
        assert_eq!(btc.day_change_percent, Some(20.0));
        assert_eq!(btc.allocation_percent, Some(60.0));
        assert_eq!(result.holdings[1].allocation_percent, Some(40.0));
        assert_eq!(result.totals.len(), 1);
        assert_eq!(result.totals[0].value, 200.0);
        assert_eq!(result.totals[0].cost_basis, 150.0);
        assert_eq!(result.totals[0].unrealized_pnl, 50.0);
        assert_eq!(result.totals[0].realized_pnl, 10.0);
        assert_eq!(result.totals[0].closed_positions_realized_pnl, -2.0);
        assert_eq!(result.closed_positions_realized_pnl, Some(-2.0));
        assert_eq!(result.unpriced, 0);
    }

    #[test]
    fn a_holding_bought_in_another_currency_gets_no_made_up_profit() {
        let base = base(vec![
            (
                holding("BINANCE:BTCUSDT", 1.0, 100.0, PortfolioCurrency::Usd),
                Some(PortfolioCurrency::Eur),
            ),
            (
                holding("BINANCE:XYZUSDT", 1.0, 10.0, PortfolioCurrency::Usd),
                None,
            ),
        ]);
        let quotes = |_: &InstrumentId| Some(live(60.0, 0.0));
        let result = value_holdings(&base, &quotes, true);
        for row in &result.holdings {
            assert!(row.currency_mismatch, "{row:?}");
            assert_eq!(row.value, Some(60.0));
            assert_eq!(row.unrealized_pnl, None);
            assert_eq!(row.return_percent, None);
            assert_eq!(row.allocation_percent, None);
        }
        let foreign = &result.holdings[0];
        assert_eq!(foreign.cost_currency.as_deref(), Some("eur"));
        assert_eq!(foreign.cost_basis, Some(100.0));
        assert_eq!(foreign.average_cost, Some(100.0));
        assert_eq!(foreign.realized_pnl, Some(5.0));
        let mixed = &result.holdings[1];
        assert_eq!(mixed.cost_currency, None);
        assert_eq!(mixed.cost_basis, None);
        assert_eq!(mixed.average_cost, None);
        assert_eq!(mixed.realized_pnl, None);
        assert!(result.totals.is_empty());
        assert!(
            result
                .notes
                .iter()
                .any(|note| note.contains("different currency"))
        );
    }

    #[test]
    fn holding_costs_accept_null_but_currency_totals_stay_numeric() {
        let holding = serde_json::to_value(schemars::schema_for!(HoldingInfo)).unwrap();
        let totals = serde_json::to_value(schemars::schema_for!(CurrencyTotals)).unwrap();
        for field in ["cost_basis", "average_cost", "realized_pnl"] {
            let types = holding["properties"][field]["type"].as_array().unwrap();
            assert!(types.iter().any(|ty| ty == "number"), "{field}");
            assert!(types.iter().any(|ty| ty == "null"), "{field}");
        }
        for field in ["cost_basis", "realized_pnl"] {
            assert_eq!(totals["properties"][field]["type"], "number");
        }
    }

    #[test]
    fn unpriced_holdings_are_counted_and_priceless_reads_say_so() {
        let base = base(vec![(
            holding("BINANCE:BTCUSDT", 1.0, 100.0, PortfolioCurrency::Usd),
            Some(PortfolioCurrency::Usd),
        )]);
        let none = |_: &InstrumentId| None;
        let result = value_holdings(&base, &none, true);
        assert_eq!(result.unpriced, 1);
        assert_eq!(result.holdings[0].price_status, "unavailable");
        assert_eq!(result.holdings[0].value, None);
        assert_eq!(result.totals[0].value, 0.0);
        let skipped = value_holdings(&base, &|_| Some(live(60.0, 0.0)), false);
        assert_eq!(skipped.holdings[0].price, None);
        assert!(
            skipped
                .notes
                .iter()
                .any(|note| note.contains("not asked for"))
        );
    }

    #[test]
    fn transactions_are_newest_first_and_page() {
        let make = |id: u64, timestamp: i64| PortfolioTransaction {
            id,
            portfolio_id: 1,
            asset: holding("BINANCE:BTCUSDT", 1.0, 1.0, PortfolioCurrency::Usd).asset,
            kind: PortfolioTransactionType::Buy,
            quantity: 1.0,
            price: Some(10.0),
            price_currency: PortfolioCurrency::Usd,
            fee: 0.0,
            fee_currency: PortfolioCurrency::Usd,
            timestamp,
            notes: String::new(),
            source: Default::default(),
            external_transaction_id: None,
            created_at: 0,
            updated_at: 0,
        };
        let all = [make(1, 100), make(2, 300), make(3, 200)];
        let refs: Vec<&PortfolioTransaction> = all.iter().collect();
        let page = transactions_result(&refs, 0, 2);
        let ids: Vec<_> = page
            .transactions
            .iter()
            .map(|t| t.transaction_id.as_str())
            .collect();
        assert_eq!(ids, ["2", "3"]);
        assert!(page.truncated);
        assert_eq!(page.total, 3);
        let rest = transactions_result(&refs, 2, 2);
        assert_eq!(rest.transactions[0].transaction_id, "1");
        assert!(!rest.truncated);
    }
}
