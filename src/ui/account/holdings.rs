//! Read-only positions for surfaces that have no account picker. Follow the account
//! page's standing, drop the data when it cannot be shown, and never subscribe here.

use super::{AccountId, AccountView, InstrumentId, Standing, confirmed_accounts, now_ms};
use crate::i18n::tr;
use crate::trading::ibkr::{contract::AssetKind, snapshot};
use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::{Arc, Weak};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Position {
    pub quantity: f64,
    pub cost: Option<f64>,
    multiplier: Option<f64>,
    standing: Option<Standing>,
}

impl Position {
    pub fn manual(quantity: f64, cost: Option<f64>) -> Self {
        Self {
            quantity,
            cost,
            multiplier: Some(1.),
            standing: None,
        }
    }

    pub fn label(self) -> Option<&'static str> {
        Some(match self.standing? {
            Standing::Paper => tr!("PAPER"),
            Standing::Live => tr!("LIVE"),
        })
    }

    pub fn value(self, price: f64) -> Option<f64> {
        let result = price * self.quantity * self.multiplier?;
        result.is_finite().then_some(result)
    }

    pub fn average(self) -> Option<f64> {
        let price = self.cost? / self.quantity / self.multiplier?;
        price.is_finite().then_some(price)
    }

    pub fn profit(self, price: f64, percent: bool) -> Option<f64> {
        let cost = self.cost?;
        let gain = self.value(price)? - cost;
        let result = if percent {
            gain / cost.abs() * 100.
        } else {
            gain
        };
        result.is_finite().then_some(result)
    }
}

struct Row {
    id: InstrumentId,
    conid: i32,
    position: Position,
}

#[derive(Default)]
pub(crate) struct Holdings {
    // The reader replaces this array when holdings change. Do not keep its
    // account data alive or rescan it for unrelated order and balance updates.
    source: Weak<Vec<snapshot::Position>>,
    accounts: Vec<AccountId>,
    standing: Option<Standing>,
    rows: BTreeMap<String, Option<Row>>,
}

impl Holdings {
    pub fn get(&self, key: &str) -> Option<Position> {
        Some(self.rows.get(key)?.as_ref()?.position)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&InstrumentId, Position)> {
        self.rows
            .values()
            .flatten()
            .map(|row| (&row.id, row.position))
    }

    /// Whether the sidebar needs a new sort, even if no quote or ledger entry changed.
    pub fn update(&mut self, view: Option<&AccountView>) -> bool {
        let selected = view
            .filter(|v| !v.choices.hides_amounts)
            .and_then(|v| Some((&v.snapshot.positions, confirmed_accounts(v, now_ms())?)));
        let Some((positions, (accounts, standing))) = selected else {
            let changed = !self.rows.is_empty();
            *self = Self::default();
            return changed;
        };
        let source = Arc::downgrade(positions);
        if self.source.ptr_eq(&source)
            && self.accounts == accounts
            && self.standing == Some(standing)
        {
            return false;
        }
        self.source = source;
        self.accounts = accounts;
        self.standing = Some(standing);
        self.rows.clear();
        for p in positions.iter() {
            let news = &p.news;
            if p.closed_ms.is_some()
                || !news.quantity.is_finite()
                || news.quantity == 0.
                || !self.accounts.contains(&news.account)
            {
                continue;
            }
            let contract = &news.contract;
            let Some(id) = contract.instrument() else {
                continue;
            };
            if contract.id.conid <= 0
                || id.source.price_currency(&id.symbol) != contract.id.currency
            {
                continue;
            }
            // IBKR's basis already includes the multiplier. Do not guess a
            // future's point value or price a bond quoted in percent of par.
            let multiplier = match contract.kind {
                AssetKind::Bond => None,
                AssetKind::Future => Some(contract.id.multiplier),
                _ => Some(contract.multiplier()),
            }
            .filter(|v| v.is_finite() && *v > 0.);
            let cost = p.cost_basis();
            let position = Position {
                quantity: news.quantity,
                cost: cost.is_finite().then_some(cost),
                multiplier,
                standing: Some(standing),
            };
            match self.rows.entry(id.key()) {
                Entry::Vacant(slot) => {
                    slot.insert(Some(Row {
                        id,
                        conid: contract.id.conid,
                        position,
                    }));
                }
                Entry::Occupied(mut slot) => {
                    // The same contract held in two accounts of one standing
                    // can be added. Neither ambiguous listings nor offsetting
                    // longs and shorts have a single meaningful average.
                    let Some(row) = slot.get_mut() else { continue };
                    let total = &mut row.position;
                    if row.conid != contract.id.conid
                        || total.multiplier != multiplier
                        || total.quantity.signum() != position.quantity.signum()
                        || !(total.quantity + position.quantity).is_finite()
                    {
                        slot.insert(None);
                        continue;
                    }
                    total.quantity += position.quantity;
                    total.cost = total
                        .cost
                        .zip(position.cost)
                        .map(|(a, b)| a + b)
                        .filter(|v| v.is_finite());
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_contracts_of_the_same_standing_are_combined() {
        let mut view = super::super::example_holdings();
        let mut holdings = Holdings::default();
        let key = view.snapshot.positions[0]
            .news
            .contract
            .instrument()
            .unwrap()
            .key();
        assert!(holdings.update(Some(&view)));
        assert_eq!(holdings.get(&key).unwrap().quantity, 12.5);
        view.standings
            .set(view.snapshot.accounts[1].clone(), Standing::Paper);
        assert!(holdings.update(Some(&view)));
        assert_eq!(holdings.get(&key).unwrap().quantity, 89.5);
        let book = Arc::make_mut(&mut view.snapshot);
        Arc::make_mut(&mut book.positions)[1].news.contract.id.conid += 1;
        assert!(holdings.update(Some(&view)));
        assert!(holdings.get(&key).is_none());
    }

    #[test]
    fn short_options_use_contract_units_and_the_broker_basis_once() {
        let mut view = super::super::example_holdings();
        let book = Arc::make_mut(&mut view.snapshot);
        let news = &mut Arc::make_mut(&mut book.positions)[0].news;
        news.contract.kind = AssetKind::Option;
        news.contract.local_symbol = "OMBR  270115C00100000".into();
        news.contract.id.multiplier = 100.;
        news.quantity = -2.;
        news.average_cost = 400.;
        let key = news.contract.instrument().unwrap().key();
        let mut holdings = Holdings::default();
        assert!(holdings.update(Some(&view)));
        assert!(!holdings.update(Some(&view)));
        let position = holdings.get(&key).unwrap();
        assert_eq!(position.average(), Some(4.));
        assert_eq!(position.value(3.), Some(-600.));
        assert_eq!(position.profit(3., false), Some(200.));
        assert_eq!(position.profit(3., true), Some(25.));
        let book = Arc::make_mut(&mut view.snapshot);
        Arc::make_mut(&mut book.positions)[0]
            .news
            .contract
            .id
            .currency = "CAD".into();
        assert!(holdings.update(Some(&view)));
        assert!(holdings.get(&key).is_none());
    }
}
