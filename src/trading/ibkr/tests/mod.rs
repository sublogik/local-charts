mod balances;
mod book;
mod contract;
mod flex;
mod gap;

use super::contract::{AssetKind, Contract, ContractId};
use super::event::{CostNews, Event, ExecutionNews, OrderNews, PositionNews};
use super::snapshot::Status;
use super::standing::AccountId;
use super::trade::Side;

pub(super) fn account() -> AccountId {
    AccountId::new("DU0000001")
}

pub(super) fn share(symbol: &str, conid: i32) -> Contract {
    Contract {
        id: ContractId {
            conid,
            exchange: "SMART".into(),
            currency: "USD".into(),
            ..ContractId::default()
        },
        kind: AssetKind::Stock,
        symbol: symbol.into(),
        listing_exchange: "NASDAQ".into(),
        ..Contract::default()
    }
}

pub(super) fn order(perm_id: i64, status: Status) -> OrderNews {
    OrderNews {
        account: account(),
        perm_id,
        contract: share("AAPL", 265_598),
        side: Some(Side::Buy),
        quantity: 100.0,
        kind: "LMT".into(),
        status,
        ..OrderNews::default()
    }
}

pub(super) fn execution(exec_id: &str, perm_id: i64, quantity: f64) -> ExecutionNews {
    ExecutionNews {
        account: account(),
        exec_id: exec_id.into(),
        perm_id,
        contract: share("AAPL", 265_598),
        side: Some(Side::Buy),
        quantity,
        price: 200.0,
        time_ms: 1_000_000,
        ..ExecutionNews::default()
    }
}

pub(super) fn cost(exec_id: &str, commission: f64, realized: Option<f64>) -> CostNews {
    CostNews {
        exec_id: exec_id.into(),
        commission,
        currency: "USD".into(),
        realized,
    }
}

pub(super) fn held(symbol: &str, conid: i32, quantity: f64) -> Event {
    Event::Position(Box::new(PositionNews {
        account: account(),
        contract: share(symbol, conid),
        quantity,
        average_cost: 150.0,
    }))
}
