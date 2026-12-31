//! Read-only Interactive Brokers positions and confirmed stop/target levels for chart cards.
//!
//! Strictly read-only: reads `AccountHost::view()` snapshots and never mutates, places, modifies,
//! or cancels any order. Confirmed protective exits are matched by exact account, contract
//! `conid`, opposite side, and open/working status.

use crate::model::chart::position::{
    ChartPosition, ExitRole, PnlState, PositionExit, PositionOrigin, PositionSide, projected_pnl,
};
use crate::trading::ibkr::balances::Rates;
use crate::trading::ibkr::contract::AssetKind;
use crate::trading::ibkr::snapshot::{DOUBT_AFTER_MS, Order, Position, ResultsIn, Status};
use crate::trading::ibkr::standing::{AccountId, Standing};
use crate::trading::ibkr::trade::Side as IbkrSide;
use crate::ui::account;
use crate::workspace::ChartWorkspace;
use local_charts_market_core::InstrumentId;
use std::collections::BTreeMap;

impl ChartWorkspace {
    /// Populates each market chart's read-only IBKR positions and Privacy mode flag.
    /// Runs once per frame; costs nothing when no IBKR account host is attached.
    pub(in crate::workspace) fn configure_ibkr_positions(&mut self) {
        let store_private = self
            .store
            .try_lock()
            .map_or(true, |db| db.privacy_mode());
        let Some(host) = self.ibkr.as_ref() else {
            for chart in &mut self.charts {
                chart.chart.set_privacy_mode(store_private);
                if !chart.chart.broker_positions().is_empty() {
                    chart.chart.set_broker_positions(Vec::new());
                }
            }
            return;
        };
        let now_ms = crate::clock::now_ms();
        let view = host.view();
        let private = store_private || view.choices.hides_amounts;
        let Some((accounts, standing)) = account::confirmed_accounts(&view, now_ms) else {
            for chart in &mut self.charts {
                chart.chart.set_privacy_mode(private);
                if !chart.chart.broker_positions().is_empty() {
                    chart.chart.set_broker_positions(Vec::new());
                }
            }
            return;
        };
        let snapshot = &view.snapshot;
        let rates: BTreeMap<&AccountId, Rates> = accounts
            .iter()
            .filter_map(|acc| Some((acc, Rates::of(snapshot.figures.get(acc)?))))
            .collect();

        for chart in &mut self.charts {
            chart.chart.set_privacy_mode(private);
            if !chart.is_market() {
                if !chart.chart.broker_positions().is_empty() {
                    chart.chart.set_broker_positions(Vec::new());
                }
                continue;
            }
            let target = InstrumentId::new(chart.source, &chart.symbol);
            let positions = extract_ibkr_positions(
                snapshot,
                &accounts,
                standing,
                &rates,
                &target,
                &self.quote_book,
                now_ms,
            );
            chart.chart.set_broker_positions(positions);
        }
    }
}

/// Extracts read-only `ChartPosition`s for `target` from a confirmed IBKR snapshot.
pub(crate) fn extract_ibkr_positions(
    snapshot: &crate::trading::ibkr::snapshot::Snapshot,
    accounts: &[AccountId],
    standing: Standing,
    rates: &BTreeMap<&AccountId, Rates>,
    target: &InstrumentId,
    quote_book: &crate::service::watchlist_quotes::WatchlistQuoteBook,
    now_ms: i64,
) -> Vec<ChartPosition> {
    let mut out = Vec::new();
    let in_doubt = snapshot.in_doubt(now_ms);
    let tick_size = target
        .source
        .min_tick(&target.symbol)
        .or_else(|| {
            target
                .source
                .quoted_decimals(&target.symbol)
                .map(|d| 1.0 / 10_f64.powi(i32::from(d)))
        })
        .unwrap_or(0.01);

    for pos in snapshot.positions.iter() {
        let news = &pos.news;
        if pos.closed_ms.is_some()
            || !news.quantity.is_finite()
            || news.quantity == 0.0
            || !accounts.contains(&news.account)
        {
            continue;
        }
        let contract = &news.contract;
        if contract.id.conid <= 0 {
            continue;
        }
        let Some(id) = contract.instrument() else {
            continue;
        };
        if id != *target || id.source.price_currency(&id.symbol) != contract.id.currency {
            continue;
        }
        // Skip bonds quoted in percent of par; keep exact contract multiplier for futures/options/stocks.
        let Some(multiplier) = (match contract.kind {
            AssetKind::Bond => None,
            AssetKind::Future => Some(contract.id.multiplier),
            _ => Some(contract.multiplier()),
        })
        .filter(|v| v.is_finite() && *v > 0.0) else {
            continue;
        };
        let avg_entry = news.average_cost / multiplier;
        if !avg_entry.is_finite() || avg_entry <= 0.0 {
            continue;
        }
        let side = PositionSide::from_signed(news.quantity);
        let currency = contract.id.currency.clone();

        // Determine live vs stale unrealized P&L strictly without presenting stale data as live.
        let quote = quote_book.get(target);
        let fresh_quote_price = quote
            .as_ref()
            .filter(|q| q.can_value_position(target.source, now_ms))
            .and_then(|q| q.last)
            .filter(|p| p.is_finite() && *p > 0.0);

        let ibkr_results = ibkr_live_unrealized(pos, rates.get(&news.account), now_ms);
        let (unrealized_pnl, mark_price) = if in_doubt {
            (
                PnlState::Stale(ibkr_results.map(|(v, _)| v)),
                fresh_quote_price.or_else(|| pos.price()),
            )
        } else if let Some((amount, price)) = ibkr_results {
            (PnlState::Live(amount), fresh_quote_price.or(price))
        } else if let Some(mark) = fresh_quote_price {
            let pnl = (mark - avg_entry) * news.quantity * multiplier;
            if pnl.is_finite() {
                (PnlState::Live(pnl), Some(mark))
            } else {
                (PnlState::Unavailable, Some(mark))
            }
        } else if pos.results_ended
            || pos.results.is_some()
            || quote.is_some()
        {
            (
                PnlState::Stale(pos.results_now().and_then(|r| r.unrealized)),
                pos.price(),
            )
        } else {
            (PnlState::Unavailable, None)
        };

        let exits = if snapshot.orders_refused {
            Vec::new()
        } else {
            confirmed_ibkr_exits(
                &snapshot.orders,
                pos,
                side,
                avg_entry,
                multiplier,
            )
        };

        let qty_inc = if matches!(contract.kind, AssetKind::Future | AssetKind::Option) {
            1.0
        } else if target.source.trades_whole_units(&target.symbol) {
            1.0
        } else {
            0.0001
        };

        out.push(ChartPosition {
            id: format!("ibkr:{}:{}", news.account.number(), contract.id.conid),
            origin: PositionOrigin::Ibkr {
                paper: standing == Standing::Paper,
            },
            paper_account_id: None,
            instrument_key: target.key(),
            signed_quantity: news.quantity,
            average_entry_price: avg_entry,
            multiplier,
            tick_size,
            quantity_increment: qty_inc,
            currency,
            unrealized_pnl,
            mark_price,
            realized_pnl: pos.results.and_then(|r| r.realized).filter(|v| *v != 0.0),
            exits,
        });
    }
    out
}

/// Returns fresh IBKR unrealized P&L (in the contract's own currency) when the position's results
/// stream is active and recent.
fn ibkr_live_unrealized(
    pos: &Position,
    rates: Option<&Rates>,
    now_ms: i64,
) -> Option<(f64, Option<f64>)> {
    if pos.results_ended {
        return None;
    }
    let observed = pos.results_ms?;
    if !(0..=DOUBT_AFTER_MS).contains(&now_ms.saturating_sub(observed)) {
        return None;
    }
    let results = pos.results_now()?;
    let open = results.unrealized.filter(|v| v.is_finite())?;
    let own = pos.news.contract.id.currency.as_str();
    let base = rates.and_then(|r| r.base.as_deref());
    let rate = rates.and_then(|r| r.rate(own));
    match pos.results_in(base, rate) {
        Some(ResultsIn::Own) => Some((open, pos.price())),
        Some(ResultsIn::Base) => {
            let rate = rate.filter(|r| *r > 0.0)?;
            let in_own = open / rate;
            in_own
                .is_finite()
                .then(|| (in_own, pos.price().map(|p| p / rate)))
        }
        None if base.is_none() || base == Some(own) => Some((open, pos.price())),
        None => None,
    }
}

/// Extracts confirmed open protective stop and target orders for `pos` (strictly read-only).
fn confirmed_ibkr_exits(
    orders: &[Order],
    pos: &Position,
    side: PositionSide,
    avg_entry: f64,
    multiplier: f64,
) -> Vec<PositionExit> {
    let closing_side = match side {
        PositionSide::Long => IbkrSide::Sell,
        PositionSide::Short => IbkrSide::Buy,
    };
    let mut exits = Vec::new();
    for order in orders {
        let news = &order.news;
        if news.account != pos.news.account
            || !news.contract.id.is_same(&pos.news.contract.id)
            || order.in_doubt
            || !matches!(news.status, Status::Working | Status::Held)
            || news.side != Some(closing_side)
        {
            continue;
        }
        let remaining = (news.quantity - order.filled).max(0.0);
        if !remaining.is_finite() || remaining <= 0.0 {
            continue;
        }
        let kind = news.kind.to_ascii_uppercase();
        let (role, price) = if matches!(
            kind.as_str(),
            "STP" | "STP LMT" | "TRAIL" | "TRAIL LIMIT"
        ) {
            let Some(stop) = news.stop.filter(|p| p.is_finite() && *p > 0.0) else {
                continue;
            };
            (ExitRole::Stop, stop)
        } else if matches!(kind.as_str(), "LMT" | "MIT") {
            let Some(limit) = news.limit.filter(|p| p.is_finite() && *p > 0.0) else {
                continue;
            };
            let is_favorable = match side {
                PositionSide::Long => limit > avg_entry,
                PositionSide::Short => limit < avg_entry,
            };
            let is_linked = news.parent != 0 || !news.oca_group.is_empty();
            if !is_favorable && !is_linked {
                continue;
            }
            (ExitRole::Target, limit)
        } else {
            continue;
        };
        exits.push(PositionExit {
            id: format!("ibkr-order:{}:{}:{}", news.perm_id, news.client_id, news.order_id),
            paper_order_id: None,
            role,
            price,
            quantity: remaining,
            projected_pnl: projected_pnl(side, avg_entry, price, remaining, multiplier),
            editable: false,
            linked: false,
        });
    }
    exits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::watchlist_quotes::WatchlistQuoteBook;
    use crate::trading::ibkr::contract::{Contract, ContractId};
    use crate::trading::ibkr::event::{OrderNews, PositionNews, Results};
    use crate::trading::ibkr::snapshot::{Order, Position, Snapshot, Status};
    use std::sync::Arc;

    fn aapl_contract() -> Contract {
        Contract {
            id: ContractId {
                conid: 265_598,
                currency: "USD".into(),
                multiplier: 1.0,
                ..Default::default()
            },
            kind: AssetKind::Stock,
            symbol: "AAPL".into(),
            listing_exchange: "NASDAQ".into(),
            ..Default::default()
        }
    }

    #[test]
    fn ibkr_positions_and_confirmed_exits_are_strictly_read_only() {
        let account = AccountId::new("U123456");
        let now = 10_000_i64;
        let mut pos = Position::new(PositionNews {
            account: account.clone(),
            contract: aapl_contract(),
            quantity: -2.0,
            average_cost: 200.0,
        });
        pos.results = Some(Results {
            unrealized: Some(25.0),
            value: Some(-375.0),
            quantity: Some(-2.0),
            ..Default::default()
        });
        pos.results_ms = Some(now - 500);

        let tp = Order {
            news: OrderNews {
                account: account.clone(),
                perm_id: 1,
                contract: aapl_contract(),
                side: Some(IbkrSide::Buy),
                quantity: 2.0,
                kind: "LMT".into(),
                limit: Some(185.0),
                status: Status::Working,
                ..Default::default()
            },
            filled: 0.0,
            in_doubt: false,
            heard_ms: now,
            origin: Default::default(),
        };
        let sl = Order {
            news: OrderNews {
                account: account.clone(),
                perm_id: 2,
                contract: aapl_contract(),
                side: Some(IbkrSide::Buy),
                quantity: 2.0,
                kind: "STP".into(),
                stop: Some(206.0),
                status: Status::Working,
                ..Default::default()
            },
            filled: 1.0, // partial fill on stop -> remaining 1
            in_doubt: false,
            heard_ms: now,
            origin: Default::default(),
        };

        let snapshot = Snapshot {
            accounts: vec![account.clone()],
            positions: Arc::new(vec![pos]),
            orders: Arc::new(vec![tp, sl]),
            ..Default::default()
        };
        let target = InstrumentId::new(local_charts_market_core::DataSource::Ibkr, "AAPL");
        let extracted = extract_ibkr_positions(
            &snapshot,
            &[account],
            Standing::Live,
            &BTreeMap::new(),
            &target,
            &WatchlistQuoteBook::default(),
            now,
        );
        assert_eq!(extracted.len(), 1);
        let p = &extracted[0];
        assert!(!p.allows_editing(), "IBKR position must be strictly read-only");
        assert_eq!(p.signed_quantity, -2.0);
        assert_eq!(p.average_entry_price, 200.0);
        assert_eq!(p.unrealized_pnl, PnlState::Live(25.0));
        assert_eq!(p.exits.len(), 2);
        assert!(p.exits.iter().all(|e| !e.editable && e.paper_order_id.is_none()));
        let tp_exit = p.exits.iter().find(|e| e.role == ExitRole::Target).unwrap();
        assert_eq!(tp_exit.projected_pnl, Some(30.0));
        let sl_exit = p.exits.iter().find(|e| e.role == ExitRole::Stop).unwrap();
        assert_eq!(sl_exit.quantity, 1.0);
        assert_eq!(sl_exit.projected_pnl, Some(-6.0));
    }

    #[test]
    fn ibkr_ended_or_stale_results_never_read_as_live_and_orders_refused_hides_exits() {
        let account = AccountId::new("U123456");
        let now = 20_000_i64;
        let mut pos = Position::new(PositionNews {
            account: account.clone(),
            contract: aapl_contract(),
            quantity: 5.0,
            average_cost: 100.0,
        });
        pos.results = Some(Results {
            unrealized: Some(50.0),
            value: Some(550.0),
            quantity: Some(5.0),
            ..Default::default()
        });
        pos.results_ms = Some(now - 100);
        pos.results_ended = true;

        let snapshot = Snapshot {
            accounts: vec![account.clone()],
            positions: Arc::new(vec![pos]),
            orders_refused: true,
            ..Default::default()
        };
        let target = InstrumentId::new(local_charts_market_core::DataSource::Ibkr, "AAPL");
        let extracted = extract_ibkr_positions(
            &snapshot,
            &[account],
            Standing::Paper,
            &BTreeMap::new(),
            &target,
            &WatchlistQuoteBook::default(),
            now,
        );
        assert_eq!(extracted.len(), 1);
        assert!(extracted[0].unrealized_pnl.is_stale());
        assert!(extracted[0].exits.is_empty());
    }
}
