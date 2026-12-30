//! What happened while nobody was looking. The program hands over today's executions only, so after
//! a night away the app compares what is held now with what it held last, plus every trade it has
//! learnt of since. A difference no trade explains stays marked until a Flex report explains it or
//! the person says it is right.

use super::snapshot::{Order, Position};
use super::standing::AccountId;
use super::trade::{Side, Trade};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What an account held when it was last confirmed. Kept on this computer.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct LastLook {
    pub at_ms: i64,
    /// The number of the last trade written down by then.
    #[serde(default)]
    pub last_trade: i64,
    /// Contract number, name and quantity.
    pub positions: Vec<(i32, String, f64)>,
    /// The permanent numbers of the orders that were open, with their contract's name.
    pub open_orders: Vec<(i64, String)>,
}

impl LastLook {
    pub fn of(
        account: &AccountId,
        at_ms: i64,
        last_trade: i64,
        positions: &[Position],
        orders: &[Order],
    ) -> Self {
        Self {
            at_ms,
            last_trade,
            positions: positions
                .iter()
                .filter(|position| position.news.account == *account)
                // One closed today is still shown, and is no holding.
                .filter(|position| position.news.quantity != 0.0)
                .map(|position| {
                    let contract = &position.news.contract;
                    (contract.id.conid, contract.name(), position.news.quantity)
                })
                .collect(),
            open_orders: orders
                .iter()
                .filter(|order| order.news.account == *account && order.is_open())
                .filter(|order| order.news.perm_id != 0)
                .map(|order| (order.news.perm_id, order.news.contract.name()))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum Difference {
    /// The position is not what the known trades make it.
    Position {
        name: String,
        expected: f64,
        found: f64,
    },
    /// An order that was open is in no list any more and has no trade.
    Order { name: String },
}

/// What is unexplained in `account` between `last` and now. `trades` are the ones that happened and
/// were learnt of since, from any source, corrected ones once.
pub fn unexplained(
    last: &LastLook,
    account: &AccountId,
    positions: &[Position],
    orders: &[Order],
    trades: &[Trade],
) -> Vec<Difference> {
    let mut held: BTreeMap<i32, (String, f64, f64)> = BTreeMap::new();
    for (conid, name, quantity) in &last.positions {
        held.entry(*conid)
            .or_insert_with(|| (name.clone(), 0.0, 0.0))
            .1 += quantity;
    }
    for trade in trades.iter().filter(|trade| !trade.is_summary()) {
        let signed = match trade.side {
            Side::Buy => trade.quantity,
            Side::Sell => -trade.quantity,
        };
        held.entry(trade.contract.id.conid)
            .or_insert_with(|| (trade.contract.name(), 0.0, 0.0))
            .1 += signed;
    }
    for position in positions
        .iter()
        .filter(|position| position.news.account == *account)
    {
        let contract = &position.news.contract;
        held.entry(contract.id.conid)
            .or_insert_with(|| (contract.name(), 0.0, 0.0))
            .2 += position.news.quantity;
    }
    let mut found: Vec<Difference> = held
        .into_values()
        .filter(|(_, expected, now)| (expected - now).abs() > 1e-6)
        .map(|(name, expected, found)| Difference::Position {
            name,
            expected: (expected * 1e9).round() / 1e9,
            found,
        })
        .collect();
    found.extend(
        last.open_orders
            .iter()
            .filter(|(perm_id, _)| {
                !orders.iter().any(|order| order.news.perm_id == *perm_id)
                    && !trades.iter().any(|trade| trade.perm_id == *perm_id)
            })
            .map(|(_, name)| Difference::Order { name: name.clone() }),
    );
    found
}
