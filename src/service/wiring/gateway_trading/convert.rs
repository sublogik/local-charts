//! `ibapi`'s messages in the app's own words. What IBKR leaves out stays left out: a figure that was
//! not sent is never turned into zero.

use crate::trading::ibkr::contract::{AssetKind, Contract, ContractId};
use crate::trading::ibkr::event::{
    CostNews, Event, ExecutionNews, Occasion, OrderNews, PositionNews, Results, StatusNews,
    ValueNews,
};
use crate::trading::ibkr::snapshot::Status;
use crate::trading::ibkr::standing::AccountId;
use crate::trading::ibkr::trade::Side;
use ibapi::accounts::{AccountMultiValue, AccountSummary, PnL, PnLSingle, Position};
use ibapi::contracts::{OptionRight, SecurityType};
use ibapi::orders::{
    Action, CommissionAndFeesReport, CompletedOrder, ExecutionData, ExecutionSide, Executions,
    OptionExerciseType, Order, OrderData, OrderState, OrderStatus, OrderStatusKind, OrderUpdate,
    Orders,
};
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

pub(super) fn contract(wire: &ibapi::contracts::Contract) -> Contract {
    let kind = match wire.security_type.as_ref() {
        Some(SecurityType::Stock) => AssetKind::Stock,
        Some(SecurityType::Option) => AssetKind::Option,
        Some(SecurityType::Future | SecurityType::ContinuousFuture) => AssetKind::Future,
        Some(SecurityType::FuturesOption) => AssetKind::FutureOption,
        Some(SecurityType::Index) => AssetKind::Index,
        Some(SecurityType::ForexPair) => AssetKind::Forex,
        Some(SecurityType::Spread) => AssetKind::Combo,
        Some(SecurityType::Warrant) => AssetKind::Warrant,
        Some(SecurityType::Bond) => AssetKind::Bond,
        Some(SecurityType::MutualFund) => AssetKind::Fund,
        Some(SecurityType::Crypto) => AssetKind::Crypto,
        Some(SecurityType::CFD) => AssetKind::Cfd,
        Some(SecurityType::EventContract) => AssetKind::Event,
        _ => AssetKind::Other,
    };
    Contract {
        id: ContractId {
            conid: wire.contract_id,
            exchange: wire.exchange.0.clone(),
            currency: wire.currency.0.clone(),
            expiry: wire
                .last_trade_date_or_contract_month
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            multiplier: wire.multiplier.unwrap_or(0.0),
        },
        kind,
        symbol: wire.symbol.0.clone(),
        local_symbol: wire.local_symbol.clone(),
        listing_exchange: wire.primary_exchange.0.clone(),
        strike: wire.strike.unwrap_or(0.0),
        right: wire.right.map(|right| match right {
            OptionRight::Call => 'C',
            OptionRight::Put => 'P',
        }),
    }
}

fn status(wire: &OrderStatusKind) -> Status {
    match wire {
        OrderStatusKind::ApiPending | OrderStatusKind::PendingSubmit => Status::Sending,
        OrderStatusKind::PreSubmitted => Status::Held,
        OrderStatusKind::Submitted => Status::Working,
        OrderStatusKind::PendingCancel => Status::Cancelling,
        OrderStatusKind::ApiCancelled | OrderStatusKind::Cancelled => Status::Cancelled,
        OrderStatusKind::Filled => Status::Filled,
        OrderStatusKind::Inactive => Status::Inactive,
        _ => Status::Unknown,
    }
}

fn order_news(wire: &ibapi::contracts::Contract, order: &Order, state: &OrderState) -> OrderNews {
    let kind = order
        .order_type
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    let trailing = kind.starts_with("TRAIL");
    OrderNews {
        account: AccountId::new(&order.account),
        perm_id: order.perm_id,
        client_id: order.client_id,
        order_id: order.order_id,
        contract: contract(wire),
        side: Some(match order.action {
            Action::Buy => Side::Buy,
            _ => Side::Sell,
        }),
        quantity: order.total_quantity,
        filled: None,
        limit: order.limit_price.filter(|price| *price != 0.0),
        // For a trailing order the second price is the distance, and the stop has its own field.
        stop: if trailing {
            order.trail_stop_price
        } else {
            order.aux_price
        }
        .filter(|price| *price != 0.0),
        trail: order.aux_price.filter(|price| trailing && *price != 0.0),
        trail_percent: order.trailing_percent.filter(|_| trailing),
        kind,
        tif: order.tif.to_string(),
        good_till: order.good_till_date.clone(),
        outside_hours: order.outside_rth,
        parent: order
            .parent_perm_id
            .unwrap_or_else(|| i64::from(order.parent_id)),
        oca_group: order.oca_group.clone(),
        reference: order.order_ref.clone(),
        submitter: order.submitter.clone(),
        status: status(&state.status),
        average_fill: state.average_price.filter(|price| *price != 0.0),
        reason: [&state.reject_reason, &state.warning_text]
            .into_iter()
            .find(|text| !text.is_empty())
            .cloned()
            .unwrap_or_default(),
        completed_ms: None,
        legs: wire.combo_legs.len(),
    }
}

pub(super) fn open_order(data: &OrderData) -> OrderNews {
    let news = order_news(&data.contract, &data.order, &data.order_state);
    OrderNews {
        filled: Some(data.order.filled_quantity).filter(|filled| *filled > 0.0),
        ..news
    }
}

/// A finished order comes back with its quantity as what was left of it, so the whole is that and
/// what was filled.
pub(super) fn completed_order(data: &CompletedOrder) -> OrderNews {
    let news = order_news(&data.contract, &data.order, &data.order_state);
    let filled = data.order.filled_quantity;
    OrderNews {
        quantity: data.order.total_quantity + filled,
        filled: Some(filled),
        completed_ms: moment(&data.order_state.completed_time),
        reason: if news.reason.is_empty() {
            data.order_state.completed_status.clone()
        } else {
            news.reason.clone()
        },
        ..news
    }
}

pub(super) fn order_status(wire: &OrderStatus) -> StatusNews {
    StatusNews {
        perm_id: wire.perm_id,
        client_id: wire.client_id,
        order_id: wire.order_id,
        status: status(&wire.status),
        filled: wire.filled,
        average_fill: wire.average_fill_price.filter(|price| *price != 0.0),
    }
}

/// `None` for an execution whose time cannot be read: it is asked for again, never dated by guess.
pub(super) fn execution(data: &ExecutionData) -> Option<ExecutionNews> {
    let wire = &data.execution;
    Some(ExecutionNews {
        account: AccountId::new(&wire.account),
        exec_id: wire.execution_id.clone(),
        perm_id: wire.perm_id,
        client_id: wire.client_id,
        contract: contract(&data.contract),
        side: Some(match wire.side {
            ExecutionSide::Bought => Side::Buy,
            ExecutionSide::Sold => Side::Sell,
        }),
        quantity: wire.shares,
        price: wire.price,
        time_ms: moment(&wire.time)?,
        venue: wire.exchange.clone(),
        occasion: match wire.option_exercise_type {
            OptionExerciseType::Assigned => Occasion::Assigned,
            OptionExerciseType::Lapse | OptionExerciseType::Expired => Occasion::Expired,
            OptionExerciseType::Exercise
            | OptionExerciseType::AutoexerciseClearing
            | OptionExerciseType::AutoexerciseTrading => Occasion::Exercised,
            _ => Occasion::Trade,
        },
        submitter: wire.submitter.clone(),
    })
}

pub(super) fn cost(wire: &CommissionAndFeesReport) -> CostNews {
    CostNews {
        exec_id: wire.execution_id.clone(),
        commission: wire.commission_and_fees,
        currency: wire.currency.clone(),
        realized: wire.realized_pnl,
    }
}

pub(super) fn position(wire: &Position) -> PositionNews {
    PositionNews {
        account: AccountId::new(&wire.account),
        contract: contract(&wire.contract),
        quantity: wire.position,
        average_cost: wire.average_cost,
    }
}

pub(super) fn update(wire: &OrderUpdate) -> Option<Event> {
    match wire {
        OrderUpdate::OrderStatus(news) => Some(Event::Status(order_status(news))),
        OrderUpdate::OpenOrder(news) => Some(Event::Order(Box::new(open_order(news)))),
        OrderUpdate::OrderBound(_) => None,
        OrderUpdate::ExecutionData(news) => {
            execution(news).map(|news| Event::Execution(Box::new(news)))
        }
        OrderUpdate::CommissionAndFeesReport(news) => Some(Event::Cost(cost(news))),
    }
}

pub(super) fn executed(wire: &Executions) -> Option<Event> {
    match wire {
        Executions::ExecutionData(news) => {
            execution(news).map(|news| Event::Execution(Box::new(news)))
        }
        Executions::CommissionAndFeesReport(news) => Some(Event::Cost(cost(news))),
    }
}

/// Adds one row of the list of open orders to `rows`. The list sends an order and then its status,
/// which alone says how much was filled.
pub(super) fn listed(wire: &Orders, rows: &mut Vec<OrderNews>) {
    match wire {
        Orders::OpenOrder(data) => rows.push(open_order(data)),
        Orders::OrderStatus(wire) => {
            let news = order_status(wire);
            if let Some(row) = rows.iter_mut().rev().find(|row| {
                (news.perm_id != 0 && row.perm_id == news.perm_id)
                    || (row.order_id == news.order_id && row.client_id == news.client_id)
            }) {
                row.status = news.status;
                row.filled = Some(news.filled);
                row.average_fill = news.average_fill.or(row.average_fill);
            }
        }
    }
}

pub(super) fn value(wire: &AccountMultiValue, ledger: bool) -> ValueNews {
    ValueNews {
        account: AccountId::new(&wire.account),
        ledger,
        key: wire.base_key().to_owned(),
        currency: wire.currency.clone(),
        value: wire.value.clone(),
    }
}

/// Names that both an account's value and a ledger's carry. In the answer with both they cannot be
/// told apart, so only the ledger's own answer counts for them.
pub(super) fn is_ledger_key(wire: &AccountMultiValue) -> bool {
    wire.has_ledger_prefix()
        || matches!(
            wire.key.as_str(),
            "AccruedCash"
                | "CashBalance"
                | "TotalCashBalance"
                | "FxCashBalance"
                | "StockMarketValue"
                | "OptionMarketValue"
                | "FutureOptionValue"
                | "FuturesPNL"
                | "NetLiquidationByCurrency"
                | "UnrealizedPnL"
                | "RealizedPnL"
                | "ExchangeRate"
        )
}

pub(super) fn summary(wire: &AccountSummary) -> ValueNews {
    ValueNews {
        account: AccountId::new(&wire.account),
        ledger: false,
        key: wire.tag.clone(),
        currency: wire.currency.clone(),
        value: wire.value.clone(),
    }
}

pub(super) fn account_results(wire: &PnL) -> Results {
    Results {
        daily: wire.daily_pnl,
        unrealized: wire.unrealized_pnl,
        realized: wire.realized_pnl,
        value: None,
        quantity: None,
    }
}

pub(super) fn position_results(wire: &PnLSingle) -> Results {
    Results {
        daily: wire.daily_pnl,
        unrealized: wire.unrealized_pnl,
        realized: wire.realized_pnl,
        value: wire.value,
        quantity: Some(wire.position),
    }
}

/// `20261203 09:21:43 US/Central`, `20261111-02:17:28` or the same with a `Z`, which are UTC; the
/// program's own settings choose. A time with no zone is this computer's.
pub(super) fn moment(text: &str) -> Option<i64> {
    let text = text.trim();
    let day = text.get(..8)?;
    let rest = text.get(8..)?;
    let utc = rest.starts_with('-');
    let rest = rest.trim_start_matches(['-', ' ']);
    let clock = rest.get(..8)?;
    let zone = rest.get(8..)?.trim();
    let at = DateTime::strptime("%Y%m%d %H:%M:%S", format!("{day} {clock}")).ok()?;
    let zone = match zone {
        "Z" | "UTC" | "GMT" => TimeZone::UTC,
        "" if utc => TimeZone::UTC,
        "" => TimeZone::system(),
        name => TimeZone::get(name).ok()?,
    };
    Some(zone.to_timestamp(at).ok()?.as_millisecond())
}
