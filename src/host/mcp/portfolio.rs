use crate::clock::now_ms;
use crate::host::mcp::confirmation;
use crate::host::portfolio::PortfolioHost;
use crate::mcp::bridge::{McpError, McpReply};
use crate::mcp::confirm::Summary;
use crate::mcp::portfolio::{
    self, HoldingBase, HoldingsBase, PortfolioCommand, PortfolioInfo, PortfoliosResult,
    TransactionsResult,
};
use crate::model::portfolio::{PortfolioCurrency, accounting};
use std::collections::HashMap;
use std::sync::Mutex;

/// Runs a portfolio read on the app thread.
pub fn run(
    command: PortfolioCommand,
    portfolio: &Mutex<PortfolioHost>,
) -> Result<McpReply, McpError> {
    let host = portfolio
        .lock()
        .map_err(|_| McpError::AppUnavailable("Portfolios are unavailable right now".into()))?;
    match command {
        PortfolioCommand::List => list_portfolios(&host).map(McpReply::Portfolios),
        PortfolioCommand::GetHoldings { portfolio_id } => {
            portfolio_holdings_base(&host, portfolio_id, now_ms())
                .map(|base| McpReply::PortfolioHoldings(Box::new(base)))
        }
        PortfolioCommand::ListTransactions {
            portfolio_id,
            asset,
            offset,
            limit,
        } => portfolio_transactions(&host, portfolio_id, asset.as_deref(), offset, limit)
            .map(|result| McpReply::PortfolioTransactions(Box::new(result))),
    }
}

/// Portfolio commands are reads and are only described if one ever asks (see [`confirmation`]).
pub fn describe(command: &PortfolioCommand) -> Result<Summary, McpError> {
    confirmation::plainly(command)
}

fn readable_ledger(
    host: &PortfolioHost,
) -> Result<&crate::model::portfolio::PortfolioLedgerSnapshot, McpError> {
    if host.load_failed() {
        return Err(McpError::AppUnavailable(
            "Portfolio data could not be read, so it is unavailable".into(),
        ));
    }
    Ok(host.snapshot())
}

/// The portfolio ids a read covers: the one asked for, or every unarchived portfolio.
fn portfolio_scope(
    ledger: &crate::model::portfolio::PortfolioLedgerSnapshot,
    portfolio_id: Option<u64>,
) -> Result<(Option<PortfolioInfo>, std::collections::HashSet<u64>), McpError> {
    match portfolio_id {
        Some(id) => {
            let portfolio = ledger
                .portfolios
                .iter()
                .find(|portfolio| portfolio.id == id)
                .ok_or_else(|| {
                    McpError::NotFound(
                        "No such portfolio: use a portfolio_id from degenview_list_portfolios"
                            .into(),
                    )
                })?;
            let count = ledger
                .transactions
                .iter()
                .filter(|transaction| transaction.portfolio_id == id)
                .count();
            Ok((
                Some(portfolio::portfolio_info(
                    portfolio,
                    count,
                    ledger.selected_portfolio_id == Some(id),
                )),
                [id].into_iter().collect(),
            ))
        }
        None => Ok((
            None,
            ledger
                .portfolios
                .iter()
                .filter(|portfolio| !portfolio.is_archived)
                .map(|portfolio| portfolio.id)
                .collect(),
        )),
    }
}

pub fn list_portfolios(host: &PortfolioHost) -> Result<PortfoliosResult, McpError> {
    let ledger = readable_ledger(host)?;
    Ok(PortfoliosResult {
        portfolios: ledger
            .portfolios
            .iter()
            .map(|portfolio| {
                portfolio::portfolio_info(
                    portfolio,
                    ledger
                        .transactions
                        .iter()
                        .filter(|transaction| transaction.portfolio_id == portfolio.id)
                        .count(),
                    ledger.selected_portfolio_id == Some(portfolio.id),
                )
            })
            .collect(),
        privacy_mode: host.privacy_mode(),
    })
}

pub fn portfolio_holdings_base(
    host: &PortfolioHost,
    portfolio_id: Option<u64>,
    now_ms: i64,
) -> Result<HoldingsBase, McpError> {
    let ledger = readable_ledger(host)?;
    let (info, ids) = portfolio_scope(ledger, portfolio_id)?;
    let selected = ledger
        .transactions
        .iter()
        .filter(|tx| ids.contains(&tx.portfolio_id));

    // Accounting combines by asset key. Resolve the unit of each ledger's
    // complete position first, so the same ticker in two portfolios can be
    // accounted for in different currencies without splitting a buy from its sale.
    let mut costs = HashMap::new();
    for tx in selected
        .clone()
        .filter(|tx| tx.price.is_some() || tx.fee != 0.0)
    {
        let cost = costs
            .entry((tx.portfolio_id, tx.asset.key.as_str()))
            .or_insert(Some(tx.price_currency));
        if *cost != Some(tx.price_currency) {
            *cost = None;
        }
    }
    let mut groups: HashMap<Option<PortfolioCurrency>, Vec<_>> = HashMap::new();
    for tx in selected {
        let cost = costs
            .get(&(tx.portfolio_id, tx.asset.key.as_str()))
            .copied()
            .flatten();
        groups.entry(cost).or_default().push(tx);
    }

    let mut base = HoldingsBase {
        portfolio: info,
        holdings: Vec::new(),
        closed_realized: HashMap::new(),
        unresolved_closed: false,
    };
    for (cost_currency, transactions) in groups {
        let positions = accounting::selected_positions(transactions).map_err(|error| {
            McpError::Conflict(format!(
                "The ledger cannot be replayed, so there are no holdings: {}",
                error.message()
            ))
        })?;
        for holding in positions.holdings(&HashMap::new(), now_ms) {
            base.holdings.push(HoldingBase {
                instrument: portfolio::instrument_of(
                    holding.asset.source,
                    &holding.asset.key,
                    &holding.asset.symbol,
                ),
                cost_currency,
                holding,
            });
        }
        if !positions.closed().is_empty() {
            if let Some(currency) = cost_currency {
                let profit = positions.closed().iter().map(|row| row.realized_pnl).sum();
                base.closed_realized.insert(currency, profit);
            } else {
                base.unresolved_closed = true;
            }
        }
    }
    // Keep the familiar asset order, including deterministic ties across ledgers.
    base.holdings.sort_by(|a, b| {
        a.holding.asset.key.cmp(&b.holding.asset.key).then_with(|| {
            a.cost_currency
                .map(portfolio::currency)
                .cmp(&b.cost_currency.map(portfolio::currency))
        })
    });
    Ok(base)
}

pub fn portfolio_transactions(
    host: &PortfolioHost,
    portfolio_id: Option<u64>,
    asset: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<TransactionsResult, McpError> {
    let ledger = readable_ledger(host)?;
    let (_, ids) = portfolio_scope(ledger, portfolio_id)?;
    let wanted = asset.map(str::to_uppercase);
    let rows: Vec<_> = ledger
        .transactions
        .iter()
        .filter(|transaction| ids.contains(&transaction.portfolio_id))
        .filter(|transaction| {
            wanted
                .as_deref()
                .is_none_or(|wanted| transaction.asset.key.to_uppercase() == wanted)
        })
        .collect();
    Ok(portfolio::transactions_result(&rows, offset, limit))
}
