//! Prefer confirmed IBKR positions by exact instrument. Replay the manual ledger
//! off the frame loop, retaining it separately for other listings and disconnects.
use crate::host::account::AccountView;
use crate::model::portfolio::{PortfolioCurrency, PortfolioLedgerSnapshot, accounting};
use crate::service::notify::Notify;
use crate::service::work_queue::{self, Pending};
use crate::store::{SharedStore, Store, frame_cache::ChangeStamp};
use crate::ui::account::holdings::{Holdings, Position};
use local_charts_market_core::InstrumentId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

type Positions = HashMap<String, Position>;

fn permitted(store: &Store) -> bool {
    !store.privacy_mode()
}

fn holdings(ledger: &PortfolioLedgerSnapshot) -> Option<Positions> {
    let active: HashSet<_> = ledger
        .portfolios
        .iter()
        .filter(|p| !p.is_archived)
        .map(|p| p.id)
        .collect();
    let held =
        accounting::holdings(&ledger.transactions, &active, None, &HashMap::new(), 0).ok()?;
    let mut mismatched = HashSet::new();
    for tx in ledger
        .transactions
        .iter()
        .filter(|tx| active.contains(&tx.portfolio_id))
    {
        let quote = tx.asset.quote_currency;
        if (tx.fee != 0.0 && tx.fee_currency != quote)
            || (tx.price.is_some() && tx.price_currency != quote)
        {
            mismatched.insert(tx.asset.key.as_str());
        }
    }
    let mut positions = HashMap::new();
    for holding in held {
        let asset = &holding.asset;
        let id = InstrumentId::new(asset.source, asset.market_symbol());
        let code = id.source.price_currency(&id.symbol);
        let currency = if matches!(code.as_str(), "USDT" | "USDC") {
            Some(PortfolioCurrency::Usd)
        } else {
            PortfolioCurrency::of_code(&code)
        };
        let cost = (currency == Some(asset.quote_currency)
            && !mismatched.contains(asset.key.as_str())
            && holding.cost_basis.is_finite())
        .then_some(holding.cost_basis);
        let position = Position::manual(holding.quantity, cost);
        if !holding.quantity.is_finite() || positions.insert(id.key(), position).is_some() {
            // Two older spellings resolving to the same listing are ambiguous.
            return None;
        }
    }
    Some(positions)
}

#[derive(Default)]
pub(super) struct Ledger {
    ibkr: Holdings,
    seen: Option<ChangeStamp>,
    permitted: bool,
    pending: Option<Pending<Option<(ChangeStamp, Positions)>>>,
    ready: Option<Positions>,
    pub revision: u64,
}

impl Ledger {
    pub fn update(&mut self, store: &SharedStore, notify: Notify, view: Option<&AccountView>) {
        let stamp = {
            let Ok(db) = store.lock() else {
                self.hide();
                return;
            };
            let stamp = db.change_stamp();
            if stamp.is_none() || self.seen != stamp {
                self.permitted = permitted(&db);
            }
            stamp
        };
        let Some(stamp) = stamp.filter(|_| self.permitted) else {
            self.hide();
            return;
        };
        if self.ibkr.update(view) {
            self.revision = self.revision.wrapping_add(1);
        }
        if let Some(job) = &mut self.pending
            && let Some(result) = job.poll_or(|| None)
        {
            self.pending = None;
            if let Some((seen, positions)) = result
                && seen == stamp
            {
                self.ready = Some(positions);
                self.seen = Some(stamp);
                self.revision = self.revision.wrapping_add(1);
            }
        }
        if self.seen == Some(stamp) {
            return;
        }
        if self.ready.take().is_some() {
            self.revision = self.revision.wrapping_add(1);
        }
        if self.pending.is_some() {
            return;
        }
        let store = Arc::clone(store);
        self.seen = Some(stamp);
        self.pending = Some(work_queue::start(Some(notify), move || {
            let (stamp, ledger) = {
                let db = store.lock().ok()?;
                if !permitted(&db) {
                    return None;
                }
                (db.change_stamp()?, db.portfolio_ledger().ok()?)
            };
            Some((stamp, holdings(&ledger)?))
        }));
    }

    fn hide(&mut self) {
        if self.ibkr.update(None) || self.ready.is_some() {
            self.ready = None;
            self.revision = self.revision.wrapping_add(1);
        }
        self.seen = None;
        self.pending = None;
        self.permitted = false;
    }

    pub fn get(&self, key: &str) -> Option<Position> {
        self.ibkr
            .get(key)
            .or_else(|| self.ready.as_ref()?.get(key).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::portfolio::{
        Portfolio, PortfolioAsset, PortfolioTransaction, PortfolioTransactionType,
    };
    use local_charts_market_core::DataSource;

    #[test]
    fn missing_conversions_do_not_turn_into_dollar_profits_and_archived_assets_are_excluded() {
        let mut ledger = PortfolioLedgerSnapshot::default();
        let mut archived = Portfolio::new(2, "Closed", 1);
        archived.is_archived = true;
        ledger.portfolios = vec![Portfolio::new(1, "Current", 1), archived];
        let asset = PortfolioAsset {
            key: "alpaca:AMD".into(),
            symbol: "AMD".into(),
            source: DataSource::Alpaca,
            name: "AMD".into(),
            quote_currency: PortfolioCurrency::Usd,
            metadata: Default::default(),
        };
        for id in [1, 2] {
            ledger.transactions.push(PortfolioTransaction {
                id,
                portfolio_id: id,
                asset: asset.clone(),
                kind: PortfolioTransactionType::Buy,
                quantity: 3.0,
                price: Some(40.0),
                price_currency: PortfolioCurrency::Usd,
                fee: 1.0,
                fee_currency: PortfolioCurrency::Usd,
                timestamp: 1,
                created_at: 1,
                updated_at: 1,
                notes: String::new(),
                source: Default::default(),
                external_transaction_id: None,
            });
        }
        let key = InstrumentId::new(DataSource::Alpaca, "AMD").key();
        assert_eq!(
            holdings(&ledger).unwrap()[&key],
            Position::manual(3., Some(121.))
        );
        ledger.transactions[0].price_currency = PortfolioCurrency::Eur;
        assert_eq!(holdings(&ledger).unwrap()[&key].cost, None);
    }

    #[test]
    fn confirmed_ibkr_holdings_in_watchlist_use_one_standing_and_the_exact_listing() {
        let store = Arc::new(std::sync::Mutex::new(Store::open_in_memory().unwrap()));
        let notify = crate::service::notify::counting::counter().0;
        let mut ledger = Ledger::default();
        let mut view = crate::ui::account::example_holdings();
        work_queue::wait_until("local holdings", || {
            ledger.update(&store, notify.clone(), Some(&view));
            ledger.ready.is_some()
        });
        let id = InstrumentId::new(DataSource::Ibkr, "OMBR").key();
        assert_eq!(
            ledger.get(&id).map(|p| (p.quantity, p.cost)),
            Some((12.5, Some(1250.)))
        );
        assert!(
            ledger
                .get(&InstrumentId::new(DataSource::Yahoo, "OMBR").key())
                .is_none()
        );
        let before = ledger.revision;
        view.choices.hides_amounts = true;
        ledger.update(&store, notify.clone(), Some(&view));
        assert!(ledger.get(&id).is_none());
        assert_ne!(ledger.revision, before);
        view.choices.hides_amounts = false;
        let manual = Position::manual(8., Some(900.));
        ledger.ready.as_mut().unwrap().insert(id.clone(), manual);
        ledger.update(&store, notify.clone(), Some(&view));
        assert_eq!(ledger.get(&id).unwrap().quantity, 12.5);
        ledger.update(&store, notify.clone(), None);
        assert_eq!(ledger.get(&id), Some(manual));
        store
            .lock()
            .unwrap()
            .set_setting(crate::store::portfolio::PRIVACY_KEY, &true)
            .unwrap();
        ledger.update(&store, notify, Some(&view));
        assert!(ledger.get(&id).is_none());
    }

    #[test]
    fn unreadable_privacy_settings_hide_amounts() {
        use crate::store::portfolio::PRIVACY_KEY as PRIVACY;
        let db = Store::open_in_memory().unwrap();
        assert!(permitted(&db));
        db.set_setting(PRIVACY, &true).unwrap();
        assert!(!permitted(&db));
        db.set_setting(PRIVACY, &"future").unwrap();
        assert!(!permitted(&db));
    }
}
