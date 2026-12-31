//! A fake Trader Workstation: a TCP server that speaks the part of the TWS API protocol the
//! gateway uses (`ibapi` 6.2, protobuf framing, server version 228), so the real client in
//! `service::wiring::gateway` can be tried without Interactive Brokers.
//!
//! It serves a few US shares (and some listings the gateway must leave out) with prices that are
//! a pure function of time, so every bar size agrees with the others: a 5 minute bar is exactly
//! the five 1 minute bars it holds, in shares of volume. Days are the NYSE's (09:30 to 16:00 New
//! York, weekends and the full holidays shut; half days are not modelled).
//!
//! Trading follows ibapi 6.2.0's docs/wire-facts captures. The script controls
//! timing and outcomes. This tests the client's reactions, not a live venue.
//!
//! Use `configure_trading` before connecting to select paper scenarios. Seed
//! `position`, `account_value` and `pnl` before subscribing or call them during
//! a subscription to push changes. `after_place` runs before another order
//! can arrive. `script` also works with the client disconnected. The clock
//! is the market fake's clock, without automatic matching or a margin engine.
//!
//! The server uses only `std` and `prost`, so `examples/fake_tws.rs` includes it by path to run
//! the same server as a program (for the Windows VM).
#![allow(dead_code)]

use prost::Message;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SERVER_VERSION: i32 = 228;
const PROTOBUF: i32 = 200;

// Incoming (server to client) message ids.
const TICK_PRICE: i32 = 1;
const TICK_SIZE: i32 = 2;
const ERROR: i32 = 4;
const NEXT_VALID_ID: i32 = 9;
const CONTRACT_DATA: i32 = 10;
const MANAGED_ACCOUNTS: i32 = 15;
const HISTORICAL_DATA: i32 = 17;
const TICK_STRING: i32 = 46;
const CONTRACT_DATA_END: i32 = 52;
const MARKET_DATA_TYPE: i32 = 58;
const SYMBOL_SAMPLES: i32 = 79;
const HISTORICAL_DATA_UPDATE: i32 = 90;
const HISTORICAL_DATA_END: i32 = 108;
const OPTION_PARAMETER: i32 = 75;
const OPTION_PARAMETER_END: i32 = 76;

// Outgoing (client to server) message ids.
const REQUEST_MARKET_DATA: i32 = 1;
const CANCEL_MARKET_DATA: i32 = 2;
const REQUEST_CONTRACT_DATA: i32 = 9;
const REQUEST_HISTORICAL_DATA: i32 = 20;
const CANCEL_HISTORICAL_DATA: i32 = 25;
const REQUEST_MARKET_DATA_TYPE: i32 = 59;
const START_API: i32 = 71;
const REQUEST_MATCHING_SYMBOLS: i32 = 81;
const REQUEST_OPTION_PARAMETERS: i32 = 78;

/// The program's own codes the gateway reads.
pub const NO_SECURITY_DEFINITION: i32 = 200;
pub const CLIENT_ID_IN_USE: i32 = 326;
pub const NOT_SUBSCRIBED: i32 = 354;
pub const DELAYED_INSTEAD: i32 = 10167;
const NO_LINES_LEFT: i32 = 101;
const DATA_TAKEN: i32 = 10197;
pub const PACING_VIOLATION: i32 = 162;

/// The protobuf messages, by the field numbers of IB's `.proto` files, the ones used here only.
pub mod wire {
    use std::collections::HashMap;

    // Tags from ibapi 6.2.0's protobuf schema. Keep presence for fields where zero
    // and absent differ (in particular P&L and both safety settings).
    macro_rules! message {
        ($name:ident { $($field:ident : $ty:ty = $tag:literal, $kind:ident $( $label:ident )? ;)* }) => {
            #[derive(Clone, PartialEq, prost::Message)]
            pub struct $name {
                $(#[prost($kind, $($label,)? tag = $tag)]
                  pub $field: $ty,)*
            }
        }
    }
    message!(Empty {});
    message!(Filter {
        client: i32 = "1", int32;
        account: String = "2", string;
        time: String = "3", string;
        symbol: String = "4", string;
        kind: String = "5", string;
        exchange: String = "6", string;
        side: String = "7", string;
        days: i32 = "8", int32;
        dates: Vec<i32> = "9", int32 repeated;
    });
    message!(Executions {
        req_id: i32 = "1", int32;
        filter: Option<Filter> = "2", message optional;
    });
    message!(Details {
        req_id: i32 = "1", int32;
        contract: Option<Contract> = "2", message optional;
        execution: Option<Execution> = "3", message optional;
    });
    message!(Execution {
        id: i32 = "1", int32;
        exec_id: String = "2", string;
        time: String = "3", string;
        account: String = "4", string;
        exchange: String = "5", string;
        side: String = "6", string;
        shares: String = "7", string;
        price: f64 = "8", double;
        perm: i64 = "9", int64;
        client: i32 = "10", int32;
        cumulative: String = "12", string;
        average: f64 = "13", double;
        reference: String = "14", string;
        exercise: i32 = "21", int32;
    });
    message!(Commission {
        exec_id: String = "1", string;
        fee: f64 = "2", double;
        currency: String = "3", string;
        realized: Option<f64> = "4", double optional;
    });
    message!(Leg {
        con_id: i32 = "1", int32;
        ratio: i32 = "2", int32;
        action: String = "3", string;
        exchange: String = "4", string;
        open_close: i32 = "5", int32;
        price: Option<f64> = "9", double optional;
    });
    message!(Terms {
        client: i32 = "1", int32;
        id: i32 = "2", int32;
        perm: i64 = "3", int64;
        parent: i32 = "4", int32;
        action: String = "5", string;
        quantity: String = "6", string;
        display_size: i32 = "7", int32;
        kind: String = "8", string;
        limit: Option<f64> = "9", double optional;
        aux: Option<f64> = "10", double optional;
        tif: String = "11", string;
        account: String = "12", string;
        all_or_none: bool = "16", bool;
        hidden: bool = "18", bool;
        outside: bool = "19", bool;
        percent: Option<f64> = "22", double optional;
        trail: Option<f64> = "23", double optional;
        after: String = "25", string;
        till: String = "26", string;
        group: String = "27", string;
        reference: String = "28", string;
        oca: i32 = "30", int32;
        trigger: i32 = "31", int32;
        what_if: bool = "65", bool;
        transmit: bool = "66", bool;
        offset: Option<f64> = "99", double optional;
        model: String = "103", string;
        cash: Option<f64> = "106", double optional;
        filled: String = "115", string;
        parent_perm: i64 = "121", int64;
        overnight: bool = "135", bool;
        deactivate: bool = "138", bool;
        what_if_type: i32 = "143", int32;
        early: bool = "146", bool;
    });
    message!(State {
        status: String = "1", string;
        init: Option<f64> = "2", double optional;
        maint: Option<f64> = "3", double optional;
        equity: Option<f64> = "4", double optional;
        init_change: Option<f64> = "5", double optional;
        maint_change: Option<f64> = "6", double optional;
        equity_change: Option<f64> = "7", double optional;
        init_after: Option<f64> = "8", double optional;
        maint_after: Option<f64> = "9", double optional;
        equity_after: Option<f64> = "10", double optional;
        fee: Option<f64> = "11", double optional;
        fee_currency: String = "14", string;
        margin_currency: String = "15", string;
        ext_init: Option<f64> = "16", double optional;
        ext_maint: Option<f64> = "17", double optional;
        ext_equity: Option<f64> = "18", double optional;
        ext_init_change: Option<f64> = "19", double optional;
        ext_maint_change: Option<f64> = "20", double optional;
        ext_equity_change: Option<f64> = "21", double optional;
        ext_init_after: Option<f64> = "22", double optional;
        ext_maint_after: Option<f64> = "23", double optional;
        ext_equity_after: Option<f64> = "24", double optional;
        suggested: String = "25", string;
        warning: String = "28", string;
        completed_time: String = "29", string;
        completed_status: String = "30", string;
    });
    message!(Place {
        id: i32 = "1", int32;
        contract: Option<Contract> = "2", message optional;
        order: Option<Terms> = "3", message optional;
    });
    message!(Exercise {
        id: i32 = "1", int32;
        contract: Option<Contract> = "2", message optional;
        quantity: i32 = "4", int32;
        account: String = "5", string;
    });
    message!(Open {
        id: i32 = "1", int32;
        contract: Option<Contract> = "2", message optional;
        order: Option<Terms> = "3", message optional;
        state: Option<State> = "4", message optional;
    });
    message!(Completed {
        contract: Option<Contract> = "1", message optional;
        order: Option<Terms> = "2", message optional;
        state: Option<State> = "3", message optional;
    });
    message!(Status {
        id: i32 = "1", int32;
        status: String = "2", string;
        filled: String = "3", string;
        remaining: String = "4", string;
        average: Option<f64> = "5", double optional;
        perm: i64 = "6", int64;
        parent: i32 = "7", int32;
        last: Option<f64> = "8", double optional;
        client: i32 = "9", int32;
        why: String = "10", string;
    });

    message!(ApiSettings {
        read_only: Option<bool> = "1", bool optional;
        reject_above_rate: Option<bool> = "26", bool optional;
        resubmit: Option<bool> = "31", bool optional;
    });
    message!(Api {
        settings: Option<ApiSettings> = "2", message optional;
    });
    message!(Config {
        req_id: i32 = "1", int32;
        api: Option<Api> = "4", message optional;
    });
    message!(Scoped {
        req_id: i32 = "1", int32;
        account: String = "2", string;
        model: String = "3", string;
        // Ledger-only on account updates, contract id on PnLSingle.
        selector: i32 = "4", int32;
    });
    message!(Subscribe {
        subscribe: bool = "1", bool;
        account: String = "2", string;
    });
    message!(AccountValue {
        key: String = "1", string;
        value: String = "2", string;
        currency: String = "3", string;
        account: String = "4", string;
    });
    message!(AccountMulti {
        req_id: i32 = "1", int32;
        account: String = "2", string;
        model: String = "3", string;
        key: String = "4", string;
        value: String = "5", string;
        currency: String = "6", string;
    });
    message!(Summary {
        req_id: i32 = "1", int32;
        account: String = "2", string;
        tag: String = "3", string;
        value: String = "4", string;
        currency: String = "5", string;
    });
    message!(Position {
        account: String = "1", string;
        contract: Option<Contract> = "2", message optional;
        quantity: String = "3", string;
        cost: f64 = "4", double;
    });
    message!(PositionMulti {
        req_id: i32 = "1", int32;
        account: String = "2", string;
        contract: Option<Contract> = "3", message optional;
        quantity: String = "4", string;
        cost: f64 = "5", double;
        model: String = "6", string;
    });
    message!(Portfolio {
        contract: Option<Contract> = "1", message optional;
        quantity: String = "2", string;
        price: f64 = "3", double;
        value: f64 = "4", double;
        cost: f64 = "5", double;
        unrealized: f64 = "6", double;
        realized: f64 = "7", double;
        account: String = "8", string;
    });
    message!(Pnl {
        req_id: i32 = "1", int32;
        daily: Option<f64> = "2", double optional;
        unrealized: Option<f64> = "3", double optional;
        realized: Option<f64> = "4", double optional;
    });
    message!(Single {
        req_id: i32 = "1", int32;
        quantity: String = "2", string;
        daily: Option<f64> = "3", double optional;
        unrealized: Option<f64> = "4", double optional;
        realized: Option<f64> = "5", double optional;
        value: Option<f64> = "6", double optional;
    });
    message!(Text {
        value: String = "1", string;
    });

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct StartApiRequest {
        #[prost(int32, optional, tag = "1")]
        pub client_id: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct NextValidId {
        #[prost(int32, optional, tag = "1")]
        pub order_id: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ManagedAccounts {
        #[prost(string, optional, tag = "1")]
        pub accounts_list: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ErrorMessage {
        #[prost(int32, optional, tag = "1")]
        pub id: Option<i32>,
        #[prost(int64, optional, tag = "2")]
        pub error_time: Option<i64>,
        #[prost(int32, optional, tag = "3")]
        pub error_code: Option<i32>,
        #[prost(string, optional, tag = "4")]
        pub error_msg: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Contract {
        #[prost(int32, optional, tag = "1")]
        pub con_id: Option<i32>,
        #[prost(string, optional, tag = "2")]
        pub symbol: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub sec_type: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub last_trade_date: Option<String>,
        #[prost(double, optional, tag = "5")]
        pub strike: Option<f64>,
        #[prost(string, optional, tag = "6")]
        pub right: Option<String>,
        #[prost(double, optional, tag = "7")]
        pub multiplier: Option<f64>,
        #[prost(string, optional, tag = "8")]
        pub exchange: Option<String>,
        #[prost(string, optional, tag = "9")]
        pub primary_exch: Option<String>,
        #[prost(string, optional, tag = "10")]
        pub currency: Option<String>,
        #[prost(string, optional, tag = "11")]
        pub local_symbol: Option<String>,
        #[prost(string, optional, tag = "12")]
        pub trading_class: Option<String>,
        #[prost(string, optional, tag = "19")]
        pub legs_description: Option<String>,
        #[prost(message, repeated, tag = "20")]
        pub legs: Vec<Leg>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct OptionParametersRequest {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(string, optional, tag = "2")]
        pub underlying_symbol: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct OptionParameter {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(string, optional, tag = "2")]
        pub exchange: Option<String>,
        #[prost(int32, optional, tag = "3")]
        pub underlying_con_id: Option<i32>,
        #[prost(string, optional, tag = "4")]
        pub trading_class: Option<String>,
        #[prost(string, optional, tag = "5")]
        pub multiplier: Option<String>,
        #[prost(string, repeated, tag = "6")]
        pub expirations: Vec<String>,
        #[prost(double, repeated, tag = "7")]
        pub strikes: Vec<f64>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ContractDetails {
        #[prost(string, optional, tag = "1")]
        pub market_name: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub min_tick: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub valid_exchanges: Option<String>,
        #[prost(string, optional, tag = "7")]
        pub long_name: Option<String>,
        #[prost(string, optional, tag = "12")]
        pub time_zone_id: Option<String>,
        #[prost(string, optional, tag = "21")]
        pub market_rule_ids: Option<String>,
        #[prost(string, optional, tag = "23")]
        pub stock_type: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ContractData {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub contract: Option<Contract>,
        #[prost(message, optional, tag = "3")]
        pub contract_details: Option<ContractDetails>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ContractDataEnd {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ContractDataRequest {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub contract: Option<Contract>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MatchingSymbolsRequest {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(string, optional, tag = "2")]
        pub pattern: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ContractDescription {
        #[prost(message, optional, tag = "1")]
        pub contract: Option<Contract>,
        #[prost(string, repeated, tag = "2")]
        pub derivative_sec_types: Vec<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SymbolSamples {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, repeated, tag = "2")]
        pub contract_descriptions: Vec<ContractDescription>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HistoricalDataRequest {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub contract: Option<Contract>,
        #[prost(string, optional, tag = "3")]
        pub end_date_time: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub bar_size_setting: Option<String>,
        #[prost(string, optional, tag = "5")]
        pub duration: Option<String>,
        #[prost(bool, optional, tag = "6")]
        pub use_rth: Option<bool>,
        #[prost(string, optional, tag = "7")]
        pub what_to_show: Option<String>,
        #[prost(int32, optional, tag = "8")]
        pub format_date: Option<i32>,
        #[prost(bool, optional, tag = "9")]
        pub keep_up_to_date: Option<bool>,
        #[prost(map = "string, string", tag = "10")]
        pub chart_options: HashMap<String, String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HistoricalDataBar {
        #[prost(string, optional, tag = "1")]
        pub date: Option<String>,
        #[prost(double, optional, tag = "2")]
        pub open: Option<f64>,
        #[prost(double, optional, tag = "3")]
        pub high: Option<f64>,
        #[prost(double, optional, tag = "4")]
        pub low: Option<f64>,
        #[prost(double, optional, tag = "5")]
        pub close: Option<f64>,
        #[prost(string, optional, tag = "6")]
        pub volume: Option<String>,
        #[prost(string, optional, tag = "7")]
        pub wap: Option<String>,
        #[prost(int32, optional, tag = "8")]
        pub bar_count: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HistoricalData {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, repeated, tag = "2")]
        pub historical_data_bars: Vec<HistoricalDataBar>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HistoricalDataUpdate {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub historical_data_bar: Option<HistoricalDataBar>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HistoricalDataEnd {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(string, optional, tag = "2")]
        pub start_date_str: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub end_date_str: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct CancelRequest {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MarketDataRequest {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(message, optional, tag = "2")]
        pub contract: Option<Contract>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MarketDataTypeRequest {
        #[prost(int32, optional, tag = "1")]
        pub market_data_type: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MarketDataType {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(int32, optional, tag = "2")]
        pub market_data_type: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TickPrice {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(int32, optional, tag = "2")]
        pub tick_type: Option<i32>,
        #[prost(double, optional, tag = "3")]
        pub price: Option<f64>,
        #[prost(string, optional, tag = "4")]
        pub size: Option<String>,
        #[prost(int32, optional, tag = "5")]
        pub attr_mask: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TickSize {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(int32, optional, tag = "2")]
        pub tick_type: Option<i32>,
        #[prost(string, optional, tag = "3")]
        pub size: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TickString {
        #[prost(int32, optional, tag = "1")]
        pub req_id: Option<i32>,
        #[prost(int32, optional, tag = "2")]
        pub tick_type: Option<i32>,
        #[prost(string, optional, tag = "3")]
        pub value: Option<String>,
    }
}

// ---- Time: civil dates and the New York session, without a time zone database. ----

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 0 is Monday.
fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

/// The `n`th `wd` of a month; `n` of -1 is the last.
fn nth_weekday(year: i64, month: i64, wd: i64, n: i64) -> i64 {
    if n > 0 {
        let first = days_from_civil(year, month, 1);
        first + (wd - weekday(first)).rem_euclid(7) + (n - 1) * 7
    } else {
        let (ny, nm) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let last = days_from_civil(ny, nm, 1) - 1;
        last - (weekday(last) - wd).rem_euclid(7)
    }
}

/// A holiday that falls on a weekend is kept on the Friday before or the Monday after.
fn observed(year: i64, month: i64, day: i64) -> i64 {
    let days = days_from_civil(year, month, day);
    match weekday(days) {
        5 => days - 1,
        6 => days + 1,
        _ => days,
    }
}

fn easter(year: i64) -> i64 {
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = (h + l - 7 * m + 114) % 31 + 1;
    days_from_civil(year, month, day)
}

fn is_holiday(days: i64) -> bool {
    let (year, _, _) = civil_from_days(days);
    [
        observed(year, 1, 1),
        nth_weekday(year, 1, 0, 3),
        nth_weekday(year, 2, 0, 3),
        easter(year) - 2,
        nth_weekday(year, 5, 0, -1),
        observed(year, 6, 19),
        observed(year, 7, 4),
        nth_weekday(year, 9, 0, 1),
        nth_weekday(year, 11, 3, 4),
        observed(year, 12, 25),
    ]
    .contains(&days)
}

fn is_session_day(days: i64) -> bool {
    weekday(days) < 5 && !is_holiday(days)
}

/// Whether New York keeps daylight saving time on that date (the switch is at 02:00 on a Sunday,
/// before any session).
fn is_dst(days: i64) -> bool {
    let (year, _, _) = civil_from_days(days);
    days >= nth_weekday(year, 3, 6, 2) && days < nth_weekday(year, 11, 6, 1)
}

const MINUTE: i64 = 60;
const SESSION_MINUTES: i64 = 390;

/// The session's open as a Unix time.
fn open_of(days: i64) -> i64 {
    let offset = if is_dst(days) { 4 } else { 5 };
    days * 86_400 + (9 * 3600 + 30 * 60) + offset * 3600
}

fn close_of(days: i64) -> i64 {
    open_of(days) + SESSION_MINUTES * MINUTE
}

/// The hours a share's daily bar covers: its session, or without `use_rth` all the exchanges trade
/// for the date, 21:00 the evening before to 20:00 (measured on a real Gateway, 2026-12-28).
fn day_span(days: i64, extended: bool) -> (i64, i64) {
    if extended {
        (open_of(days) - 750 * MINUTE, close_of(days) + 240 * MINUTE)
    } else {
        (open_of(days), close_of(days))
    }
}

/// The date a Unix time falls on in New York.
fn local_days(secs: i64) -> i64 {
    let days = secs.div_euclid(86_400);
    let offset = if is_dst(days) { 4 } else { 5 };
    (secs - offset * 3600).div_euclid(86_400)
}

fn is_open(secs: i64) -> bool {
    let days = local_days(secs);
    is_session_day(days) && secs >= open_of(days) && secs < close_of(days)
}

/// The latest instant the market has traded up to: now while open, else the last close.
fn traded_until(now: i64) -> i64 {
    if is_open(now) {
        return now;
    }
    let mut days = local_days(now);
    if is_session_day(days) && now >= close_of(days) {
        return close_of(days);
    }
    loop {
        days -= 1;
        if is_session_day(days) {
            return close_of(days);
        }
    }
}

fn day_string(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}{m:02}{d:02}")
}

fn clock_string(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    format!(
        "{} {:02}:{:02}:{:02} UTC",
        day_string(days),
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// `20261223 14:30:00 ...` or `20261223` read as a Unix time (UTC); empty is None.
fn parse_end(text: &str) -> Option<i64> {
    let mut parts = text.split_whitespace();
    let date = parts.next()?;
    if date.len() != 8 {
        return None;
    }
    let (y, m, d) = (
        date[0..4].parse().ok()?,
        date[4..6].parse().ok()?,
        date[6..8].parse().ok()?,
    );
    let mut secs = days_from_civil(y, m, d) * 86_400;
    if let Some(time) = parts.next() {
        let mut fields = time.split(':');
        secs += fields.next()?.parse::<i64>().ok()? * 3600;
        secs += fields.next()?.parse::<i64>().ok()? * 60;
        secs += fields.next()?.parse::<i64>().ok()?;
    } else {
        secs += 86_399;
    }
    Some(secs)
}

// ---- The market ----

#[derive(Clone)]
pub struct Stock {
    pub con_id: i32,
    pub symbol: &'static str,
    pub name: &'static str,
    pub primary: &'static str,
    pub currency: &'static str,
    pub sec_type: &'static str,
    pub stock_type: &'static str,
    pub base: f64,
}

impl Stock {
    /// A US stock that exists nowhere, for tests and benchmarks that open many charts.
    const fn synthetic(con_id: i32, symbol: &'static str, base: f64) -> Self {
        Self {
            con_id,
            symbol,
            name: "SYNTHETIC",
            primary: "NASDAQ",
            currency: "USD",
            sec_type: "STK",
            stock_type: "COMMON",
            base,
        }
    }

    const fn synthetic_future(con_id: i32, symbol: &'static str, base: f64) -> Self {
        Self {
            primary: "CME",
            sec_type: "FUT",
            stock_type: "",
            ..Self::synthetic(con_id, symbol, base)
        }
    }

    /// Interactive Brokers writes a share class with a space.
    fn local(&self) -> &str {
        self.symbol
    }
}

const STOCKS: &[Stock] = &[
    Stock::synthetic(9_100_000, "QAAA", 100.0),
    Stock::synthetic(9_100_001, "QAAB", 110.0),
    Stock::synthetic(9_100_002, "QAAC", 120.0),
    Stock::synthetic(9_100_003, "QAAD", 130.0),
    Stock::synthetic(9_100_004, "QAAE", 140.0),
    Stock::synthetic(9_100_005, "QAAF", 150.0),
    Stock::synthetic(9_100_006, "QAAG", 160.0),
    Stock::synthetic(9_100_007, "QAAH", 170.0),
    Stock::synthetic(9_100_008, "QAAI", 180.0),
    Stock::synthetic(9_100_009, "QAAJ", 190.0),
    Stock::synthetic(9_100_010, "QAAK", 200.0),
    Stock::synthetic(9_100_011, "QAAL", 210.0),
    Stock::synthetic(9_100_012, "QAAM", 220.0),
    Stock::synthetic(9_100_013, "QAAN", 230.0),
    Stock::synthetic(9_100_014, "QAAO", 240.0),
    Stock::synthetic(9_100_015, "QAAP", 250.0),
    Stock::synthetic(9_100_016, "QAAQ", 260.0),
    Stock::synthetic(9_100_017, "QAAR", 270.0),
    Stock::synthetic(9_100_018, "QAAS", 280.0),
    Stock::synthetic(9_100_019, "QAAT", 290.0),
    Stock::synthetic(9_100_020, "QAAU", 300.0),
    Stock::synthetic_future(9_200_000, "ZQA", 1000.0),
    Stock::synthetic_future(9_200_001, "ZQB", 1100.0),
    Stock::synthetic_future(9_200_002, "ZQC", 1200.0),
    Stock::synthetic_future(9_200_003, "ZQD", 1300.0),
    Stock::synthetic_future(9_200_004, "ZQE", 1400.0),
    Stock::synthetic_future(9_200_005, "ZQF", 1500.0),
    Stock::synthetic_future(9_200_006, "ZQG", 1600.0),
    Stock::synthetic_future(9_200_007, "ZQH", 1700.0),
    Stock::synthetic_future(9_200_008, "ZQI", 1800.0),
    Stock::synthetic_future(9_200_009, "ZQJ", 1900.0),
    Stock::synthetic_future(9_200_010, "ZQK", 2000.0),
    Stock::synthetic_future(9_200_011, "ZQL", 2100.0),
    Stock::synthetic_future(9_200_012, "ZQM", 2200.0),
    Stock::synthetic_future(9_200_013, "ZQN", 2300.0),
    Stock::synthetic_future(9_200_014, "ZQO", 2400.0),
    Stock::synthetic_future(9_200_015, "ZQP", 2500.0),
    Stock::synthetic_future(9_200_016, "ZQQ", 2600.0),
    Stock::synthetic_future(9_200_017, "ZQR", 2700.0),
    Stock::synthetic_future(9_200_018, "ZQS", 2800.0),
    Stock::synthetic_future(9_200_019, "ZQT", 2900.0),
    Stock::synthetic_future(9_200_020, "ZQU", 3000.0),
    Stock::synthetic_future(9_200_021, "ZQV", 3100.0),
    Stock::synthetic_future(9_200_022, "ZQW", 3200.0),
    Stock::synthetic_future(9_200_023, "ZQX", 3300.0),
    Stock::synthetic_future(9_200_024, "ZQY", 3400.0),
    Stock {
        con_id: 265_598,
        symbol: "AAPL",
        name: "APPLE INC",
        primary: "NASDAQ",
        currency: "USD",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 190.0,
    },
    Stock {
        con_id: 272_093,
        symbol: "MSFT",
        name: "MICROSOFT CORP",
        primary: "NASDAQ",
        currency: "USD",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 420.0,
    },
    Stock {
        con_id: 756_733,
        symbol: "SPY",
        name: "SPDR S&P 500 ETF TRUST",
        primary: "ARCA",
        currency: "USD",
        sec_type: "STK",
        stock_type: "ETF",
        base: 560.0,
    },
    Stock {
        con_id: 72_063_691,
        symbol: "BRK B",
        name: "BERKSHIRE HATHAWAY INC-CL B",
        primary: "NYSE",
        currency: "USD",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 470.0,
    },
    Stock {
        con_id: 986_456,
        symbol: "ZQXH7",
        name: "LOCAL TEST EQUITY",
        primary: "IBIS",
        currency: "EUR",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 40.0,
    },
    // Synthetic international instruments for the loopback Gateway.
    Stock {
        con_id: 135_790,
        symbol: "000660",
        name: "SK HYNIX",
        primary: "KRX",
        currency: "KRW",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 345_000.,
    },
    Stock {
        con_id: 135_791,
        symbol: "RY",
        name: "ROYAL BANK OF CANADA",
        primary: "TSE",
        currency: "CAD",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 175.0,
    },
    // Alternate listings and security kinds.
    Stock {
        con_id: 38_709_041,
        symbol: "AAPL",
        name: "APPLE INC",
        primary: "MEXI",
        currency: "MXN",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 3_300.0,
    },
    Stock {
        con_id: 265_599,
        symbol: "AAPL",
        name: "APPLE INC WARRANT",
        primary: "EUWAX",
        currency: "EUR",
        sec_type: "WAR",
        stock_type: "",
        base: 12.0,
    },
    Stock {
        con_id: 99_000_001,
        symbol: "AAPLX",
        name: "APPLE PINK SHEET LISTING",
        primary: "PINK",
        currency: "USD",
        sec_type: "STK",
        stock_type: "COMMON",
        base: 2.0,
    },
    // Fictitious root intentionally unavailable through the stock index.
    Stock {
        con_id: 513_720_001,
        symbol: "QQS",
        name: "SAMPLE FUTURE",
        primary: "EUREX",
        currency: "EUR",
        sec_type: "FUT",
        stock_type: "",
        base: 1_000.0,
    },
    // Multi-asset contracts: future, index, forex pair, and crypto.
    Stock {
        con_id: 711_280_073,
        symbol: "MES",
        name: "MICRO E-MINI S&P 500 FUTURES",
        primary: "CME",
        currency: "USD",
        sec_type: "FUT",
        stock_type: "",
        base: 6_050.0,
    },
    Stock {
        con_id: 711_280_074,
        symbol: "MNQ",
        name: "MICRO E-MINI NASDAQ-100 FUTURES",
        primary: "CME",
        currency: "USD",
        sec_type: "FUT",
        stock_type: "",
        base: 21_000.0,
    },
    Stock {
        con_id: 711_280_075,
        symbol: "FDXM",
        name: "MINI-DAX FUTURES",
        primary: "EUREX",
        currency: "EUR",
        sec_type: "FUT",
        stock_type: "",
        base: 24_000.0,
    },
    Stock {
        con_id: 711_280_076,
        symbol: "MCL",
        name: "MICRO WTI CRUDE OIL FUTURES",
        primary: "NYMEX",
        currency: "USD",
        sec_type: "FUT",
        stock_type: "",
        base: 70.0,
    },
    Stock {
        con_id: 711_280_077,
        symbol: "MGC",
        name: "MICRO GOLD FUTURES",
        primary: "COMEX",
        currency: "USD",
        sec_type: "FUT",
        stock_type: "",
        base: 2_600.0,
    },
    Stock {
        con_id: 416_904,
        symbol: "SPX",
        name: "S&P 500 INDEX",
        primary: "CBOE",
        currency: "USD",
        sec_type: "IND",
        stock_type: "",
        base: 6_020.0,
    },
    Stock {
        con_id: 12_087_792,
        symbol: "EUR",
        name: "EUR/USD",
        primary: "IDEALPRO",
        currency: "USD",
        sec_type: "CASH",
        stock_type: "",
        base: 1.0850,
    },
    Stock {
        con_id: 479_624_278,
        symbol: "BTC",
        name: "BITCOIN",
        primary: "PAXOS",
        currency: "USD",
        sec_type: "CRYPTO",
        stock_type: "",
        base: 95_000.0,
    },
];

fn price_at(base: f64, secs: f64) -> f64 {
    let wave = 1.0
        + 0.03 * (secs / (86_400.0 * 6.3)).sin()
        + 0.004 * (secs / 5400.0).sin()
        + 0.001 * (secs / 300.0).sin();
    (base * wave * 100.0).round() / 100.0
}

/// One minute of trading: open, high, low, close, volume in shares.
#[derive(Clone, Copy)]
pub struct Candle {
    pub start: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
}

/// The minute that begins at `start`, as far as `now` has seen of it.
fn minute(stock: &Stock, start: i64, now: i64) -> Candle {
    let end = (start + MINUTE).min(now);
    let open = price_at(stock.base, start as f64);
    let close = price_at(stock.base, end as f64);
    let m = start / MINUTE;
    let reach = stock.base * 0.0004 * ((m % 7) + 1) as f64;
    let high = ((open.max(close) + reach) * 100.0).round() / 100.0;
    let low = ((open.min(close) - reach) * 100.0).round() / 100.0;
    let share = (end - start) as f64 / MINUTE as f64;
    Candle {
        start,
        open,
        high,
        low,
        close,
        volume: ((800 + (m % 37) * 20) as f64 * share).round() as i64,
    }
}

/// The bar of `size` seconds from `start`, made of the minutes it holds that have begun by `now`
/// and end by `limit`. `None` when it has begun none.
fn bar_of(stock: &Stock, start: i64, size: i64, limit: i64, now: i64) -> Option<Candle> {
    let end = (start + size).min(limit);
    let mut bar: Option<Candle> = None;
    let mut at = start;
    while at < end && at < now {
        let candle = minute(stock, at, now);
        bar = Some(match bar {
            None => candle,
            Some(held) => Candle {
                start: held.start,
                open: held.open,
                high: held.high.max(candle.high),
                low: held.low.min(candle.low),
                close: candle.close,
                volume: held.volume + candle.volume,
            },
        });
        at += MINUTE;
    }
    bar
}

#[derive(Clone, Copy)]
enum Window {
    Days(i64),
    Seconds(i64),
}

fn parse_duration(text: &str) -> Option<Window> {
    let mut parts = text.split_whitespace();
    let count: i64 = parts.next()?.parse().ok()?;
    Some(match parts.next()? {
        "S" => Window::Seconds(count),
        "D" => Window::Days(count),
        "W" => Window::Days(count * 5),
        "M" => Window::Days(count * 21),
        "Y" => Window::Days(count * 252),
        _ => return None,
    })
}

/// 0 for a day.
fn parse_bar_size(text: &str) -> Option<i64> {
    Some(match text {
        "1 min" => 60,
        "2 mins" => 120,
        "3 mins" => 180,
        "5 mins" => 300,
        "10 mins" => 600,
        "15 mins" => 900,
        "20 mins" => 1200,
        "30 mins" => 1800,
        "1 day" => 0,
        _ => return None,
    })
}

/// The bars a history request for `stock` answers, oldest first, as the program cuts them: from
/// the session's open in steps of `size`, the last only as far as `now` has seen.
fn history(
    stock: &Stock,
    size: i64,
    extended: bool,
    end: i64,
    window: Window,
    now: i64,
) -> Vec<(bool, Candle)> {
    let first_open = |day| day_span(day, size == 0 && extended).0;
    let mut days = Vec::new();
    // An evening's trades can already count for the next date.
    let mut day = local_days(end) + 1;
    let floor = day - 4000;
    while day > floor {
        if is_session_day(day) && first_open(day) < end {
            let wanted = match window {
                Window::Days(n) => (days.len() as i64) < n,
                Window::Seconds(n) => close_of(day) > end - n,
            };
            if !wanted {
                break;
            }
            days.push(day);
        }
        day -= 1;
    }
    days.reverse();
    let mut bars = Vec::new();
    for day in days {
        let (open, close) = (open_of(day), close_of(day));
        if size == 0 {
            let (open, close) = day_span(day, extended);
            // Asked up to 19:00, a day of all hours still comes whole, as on a real Gateway.
            let seen = if extended { now } else { end.min(now) };
            if let Some(candle) = bar_of(stock, open, close - open, close, seen) {
                bars.push((true, candle));
            }
            continue;
        }
        let mut start = open;
        while start < close && start < end {
            let complete = start + size <= end.min(now);
            let current = end >= now && start <= now;
            if complete || current {
                if let Window::Seconds(n) = window
                    && start < end - n
                {
                    start += size;
                    continue;
                }
                if let Some(candle) = bar_of(stock, start, size, close, end.min(now)) {
                    bars.push((false, candle));
                }
            }
            start += size;
        }
    }
    bars
}

/// [`history`] of a stock that trades around the clock: SMART from 21:00 to 20:00 the next day,
/// EARLY from 20:00 to 04:00, days of the regular session or of [`day_span`]. A bar costs two prices however long
/// it is, so decades of days are cheap to serve. Nothing is older than the day `listed`.
fn history_around_the_clock(
    stock: &Stock,
    size: i64,
    (end, now): (i64, i64),
    wanted: i64,
    (regular, early): (bool, bool),
    listed: i64,
) -> Vec<(bool, Candle)> {
    let hours = |day: i64| {
        let (open, midnight) = (open_of(day), open_of(day) - 34_200);
        if size == 0 {
            day_span(day, !regular)
        } else if regular {
            (open, close_of(day))
        } else if early {
            (midnight - 4 * 3600, midnight + 4 * 3600)
        } else {
            (midnight - 3 * 3600, midnight + 20 * 3600)
        }
    };
    let mut days: Vec<i64> = (listed.max(1)..=local_days(end) + 1)
        .rev()
        .filter(|&day| is_session_day(day) && hours(day).0 < end.min(now))
        .take(usize::try_from(wanted).unwrap_or(0))
        .collect();
    days.reverse();
    // As in [`history`]: a day of all hours comes whole even when it is asked up to 19:00.
    let end = if size == 0 && !regular {
        now
    } else {
        end.min(now)
    };
    let bar = |start: i64, length: i64| {
        let open = price_at(stock.base, start as f64);
        let close = price_at(stock.base, (start + length).min(end) as f64);
        let reach = stock.base * 0.0004 * ((start / MINUTE % 7) + 1) as f64;
        Candle {
            start,
            open,
            close,
            high: open.max(close) + reach,
            low: open.min(close) - reach,
            volume: if early { 7 } else { 100 } * length / MINUTE,
        }
    };
    days.into_iter()
        .flat_map(|day| {
            let (from, to) = hours(day);
            let length = if size == 0 { to - from } else { size };
            (from..to.min(end))
                .step_by(length as usize)
                .map(move |start| (size == 0, bar(start, length)))
        })
        .collect()
}

/// [`history`] of a future on CME's clock: 18:00 New York to 17:00 the next day, Monday to Friday.
/// `options` tell how its prices are restated, as a series is at a contract roll.
fn history_on_globex(
    stock: &Stock,
    size: i64,
    (end, now): (i64, i64),
    window: Window,
    options: &Options,
) -> Vec<(bool, Candle)> {
    use local_charts_market_core::market::bucket::Grid;
    use local_charts_market_core::market::session::forex;
    let end = end.min(now);
    let day_of = |at: i64| forex::trading_day((at - 3_600) * 1_000);
    let opens = |day: i64| forex::day_open_ms(day) / 1_000 + 3_600;
    let bar = |start: i64, length: i64, stamp: i64| {
        let times: f64 = options
            .corrected
            .iter()
            .filter(|(from, to, _)| (*from..*to).contains(&start))
            .map(|(.., times)| times)
            .product();
        let at = |secs: i64| price_at(stock.base, secs as f64) * times * options.restated;
        let (open, close) = (at(start), at((start + length).min(end)));
        let reach = stock.base * 0.0004 * ((start / MINUTE % 7) + 1) as f64;
        Candle {
            start: stamp,
            open,
            close,
            high: open.max(close) + reach,
            low: open.min(close) - reach,
            volume: 100 * ((start + length).min(end) - start) / MINUTE,
        }
    };
    let mut days = Vec::new();
    let mut day = day_of(end);
    let wanted = match window {
        Window::Days(count) => count,
        Window::Seconds(_) => 3,
    };
    while (days.len() as i64) < wanted && day > 0 {
        if forex::is_trading_day(day) && opens(day) < end {
            days.push(day);
        }
        day -= 1;
    }
    days.reverse();
    if size == 0 {
        return days
            .into_iter()
            .map(|day| (true, bar(opens(day), 23 * 3_600, open_of(day))))
            .collect();
    }
    let mut starts: Vec<i64> = days
        .into_iter()
        .flat_map(|day| (opens(day)..(opens(day) + 23 * 3_600).min(end)).step_by(size as usize))
        .filter(|start| Grid::Globex.trades_at(start * 1_000))
        .collect();
    if let (Window::Seconds(count), Some(last)) = (window, starts.last().copied()) {
        starts.retain(|start| *start > last + size - count);
    }
    starts
        .into_iter()
        .map(|start| (false, bar(start, size, start)))
        .collect()
}

fn bar_message(daily: bool, candle: Candle) -> wire::HistoricalDataBar {
    wire::HistoricalDataBar {
        date: Some(if daily {
            // A bar of all hours opens the evening before the date it is of.
            day_string(local_days(candle.start + 180 * MINUTE))
        } else {
            candle.start.to_string()
        }),
        open: Some(candle.open),
        high: Some(candle.high),
        low: Some(candle.low),
        close: Some(candle.close),
        volume: Some(candle.volume.to_string()),
        wap: Some(format!("{:.2}", (candle.high + candle.low) / 2.0)),
        bar_count: Some(1),
    }
}

// ---- The server ----

/// One synthetic daily bar for a dated futures leg in [`FakeFutureLeg`].
#[derive(Clone, Debug)]
pub struct FakeFutureDay {
    /// Days since 1970-01-01.
    pub day: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    /// Extended-session last-trade close (`use_rth = false`).
    pub last_close: f64,
    /// Official exchange settlement close (`use_rth = true`).
    pub settlement_close: f64,
    pub volume: i64,
}

/// One synthetic dated futures contract served by [`FakeTws`] when registered in
/// [`Options::futures_legs`].
#[derive(Clone, Debug)]
pub struct FakeFutureLeg {
    pub root: String,
    pub local_symbol: String,
    pub exchange: String,
    pub currency: String,
    pub con_id: i32,
    pub month: String,
    pub expiry: String,
    pub days: Vec<FakeFutureDay>,
}

fn fake_futures_history(
    contract: &wire::Contract,
    size_text: &str,
    duration_text: &str,
    end: Option<i64>,
    now: i64,
    use_rth: bool,
    options: &Options,
) -> Option<Vec<(bool, Candle)>> {
    if options.futures_legs.is_empty() || parse_bar_size(size_text) != Some(0) {
        return None;
    }
    let cutoff = end.unwrap_or(now);
    let earliest = parse_duration(duration_text).map(|window| match window {
        Window::Seconds(secs) => cutoff.saturating_sub(secs),
        Window::Days(days) => cutoff.saturating_sub(days * 86_400),
    });
    let in_window = |day: i64| {
        let open = open_of(day);
        open <= cutoff && earliest.is_none_or(|start| open >= start)
    };
    let to_candle = |day: &FakeFutureDay| {
        let close = if use_rth {
            day.settlement_close
        } else {
            day.last_close
        };
        (
            true,
            Candle {
                start: open_of(day.day),
                open: day.open,
                high: day.high.max(close),
                low: day.low.min(close),
                close,
                volume: day.volume,
            },
        )
    };
    let sec_type = contract.sec_type.as_deref().unwrap_or_default();
    if sec_type == "FUT" {
        let wanted_id = contract.con_id.unwrap_or(0);
        let wanted_local = contract.local_symbol.as_deref().unwrap_or_default();
        let leg = options.futures_legs.values().flatten().find(|leg| {
            (wanted_id > 0 && leg.con_id == wanted_id)
                || (!wanted_local.is_empty() && leg.local_symbol.eq_ignore_ascii_case(wanted_local))
        })?;
        return Some(
            leg.days
                .iter()
                .filter(|d| in_window(d.day))
                .map(to_candle)
                .collect(),
        );
    }
    if sec_type == "CONTFUT" {
        let sym = contract.symbol.as_deref().unwrap_or_default();
        let legs = options
            .futures_legs
            .iter()
            .find(|(root, _)| root.eq_ignore_ascii_case(sym))
            .map(|(_, legs)| legs)?;
        use local_charts_market_core::Kline;
        use local_charts_market_core::market::futures::{
            ContinuousAdjustment, ContractLeg, RollRule, stitch_continuous,
        };
        const DAY_MS: i64 = 86_400_000;
        let core_legs: Vec<ContractLeg> = legs
            .iter()
            .map(|leg| ContractLeg {
                symbol: leg.local_symbol.clone(),
                expiry: leg.expiry.parse().unwrap_or(0),
                bars: leg
                    .days
                    .iter()
                    .filter(|d| in_window(d.day))
                    .map(|d| {
                        let close = if use_rth {
                            d.settlement_close
                        } else {
                            d.last_close
                        };
                        Kline {
                            open_time: d.day * DAY_MS,
                            close_time: (d.day + 1) * DAY_MS - 1,
                            open: d.open,
                            high: d.high.max(close),
                            low: d.low.min(close),
                            close,
                            volume: d.volume as f64,
                        }
                    })
                    .collect(),
            })
            .collect();
        let stitched = stitch_continuous(&core_legs, RollRule::Volume, ContinuousAdjustment::AsTraded);
        return Some(
            stitched
                .bars
                .into_iter()
                .map(|k| {
                    let day = k.open_time.div_euclid(DAY_MS);
                    (
                        true,
                        Candle {
                            start: open_of(day),
                            open: k.open,
                            high: k.high,
                            low: k.low,
                            close: k.close,
                            volume: k.volume.round() as i64,
                        },
                    )
                })
                .collect(),
        );
    }
    None
}

/// What a test or the example changes about the program's behaviour.
#[derive(Clone)]
pub struct Options {
    /// The account has no real-time subscription: only delayed data answers.
    pub delayed_only: bool,
    /// Override the `MarketDataType` wire code sent on market-data subscriptions (`1`=Realtime,
    /// `2`=Frozen, `3`=Delayed, `4`=DelayedFrozen). `None` sends `3` when `delayed_only`, else `1`.
    pub market_data_type: Option<i32>,
    /// Whether to emit the `MarketDataType` frame at all (false tests delayed-tick/notice fallback).
    pub send_market_data_type: bool,
    /// Emit notice `10167` even when `delayed_only` is false (tests notice-based delayed detection).
    pub send_delayed_notice: bool,
    /// Emit `LastTimestamp` / `DelayedLastTimestamp` string ticks alongside trade ticks.
    pub send_last_timestamp: bool,
    /// Emit only `Close` / `DelayedClose` (no `Last` / `DelayedLast` trade price).
    pub close_only: bool,
    /// Contracts nobody has traded or bids for: the program's `-1` for a side with no quote,
    /// and no last price.
    pub untraded_options: bool,
    /// History is answered and kept bars never update, without a word: what the program does with
    /// no real-time permission.
    pub silent_updates: bool,
    /// Another session has the live data: lines get no price, and a new one is told so.
    pub data_taken: bool,
    /// Accept the request but leave the initial history response unanswered.
    pub silent_history: bool,
    /// No data is served at all, as for an account with no subscription and no delayed data:
    /// requests for prices and for history are refused.
    pub refuse_market_data: bool,
    /// A history request this soon after another is refused with the pacing code.
    pub pacing_gap: Option<Duration>,
    /// Hold each history response independently, allowing several requests in flight.
    pub history_latency: Duration,
    /// The same for the overnight venue, when it is slower than the rest.
    pub night_latency: Option<Duration>,
    /// US stocks trade around the clock and have decades of days, instead of regular sessions.
    pub around_the_clock: bool,
    /// Futures trade on CME's clock, instead of New York's regular session.
    pub on_globex: bool,
    /// Every price of a future is this many times what it was: its series was restated.
    pub restated: f64,
    /// The same of the bars from one second to another alone: they were corrected.
    pub corrected: Vec<(i64, i64, f64)>,
    /// Every history request is refused with this code and these words.
    pub refuse_history: Option<(i32, &'static str)>,
    /// Stocks listed this many calendar days ago. A request that reaches more than a year behind
    /// the listing is answered after the delay given, or never when there is none.
    pub listed: HashMap<&'static str, (i64, Option<Duration>)>,
    /// Refuse this many more history requests for pacing.
    pub refuse_next: usize,
    /// Every market data line of the account is taken.
    pub no_lines_left: bool,
    /// This many more price requests get a line; the later ones are told there is none.
    pub lines_left: Option<usize>,
    /// Stocks the account has no market data for, among others it has.
    pub not_subscribed: HashSet<&'static str>,
    /// How often the live bars and prices tick.
    pub update_every: Duration,
    /// Client ids another connection holds.
    pub held_ids: HashSet<i32>,
    /// The program closes the connection after this many requests.
    pub drop_after: Option<usize>,
    /// Synthetic dated futures legs keyed by root symbol (e.g. `"MES"`).
    pub futures_legs: HashMap<String, Vec<FakeFutureLeg>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            delayed_only: false,
            market_data_type: None,
            send_market_data_type: true,
            send_delayed_notice: false,
            send_last_timestamp: true,
            close_only: false,
            untraded_options: false,
            silent_updates: false,
            data_taken: false,
            silent_history: false,
            refuse_market_data: false,
            pacing_gap: None,
            history_latency: Duration::ZERO,
            night_latency: None,
            around_the_clock: false,
            on_globex: false,
            restated: 1.0,
            corrected: Vec::new(),
            refuse_history: None,
            listed: HashMap::new(),
            refuse_next: 0,
            no_lines_left: false,
            lines_left: None,
            not_subscribed: HashSet::new(),
            update_every: Duration::from_millis(300),
            held_ids: HashSet::new(),
            drop_after: None,
            futures_legs: HashMap::new(),
        }
    }
}

/// A request the program was sent, for a test to count.
#[derive(Clone, Debug)]
pub struct Request {
    pub kind: &'static str,
    pub detail: String,
    pub at: Instant,
}

struct Shared {
    options: Mutex<Options>,
    now: AtomicI64,
    stop: AtomicBool,
    log: Mutex<Vec<Request>>,
    trading: Mutex<trading::Gateway>,
    last_history: Mutex<Option<Instant>>,
    accepted: Mutex<Vec<i32>>,
}

impl Shared {
    fn now(&self) -> i64 {
        match self.now.load(Ordering::Relaxed) {
            0 => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|since| since.as_secs() as i64)
                .unwrap_or(0),
            fixed => fixed,
        }
    }

    fn note(&self, kind: &'static str, detail: String) {
        self.log.lock().unwrap().push(Request {
            kind,
            detail,
            at: Instant::now(),
        });
    }
}

pub struct FakeTws {
    address: SocketAddr,
    shared: Arc<Shared>,
}

impl FakeTws {
    /// Listens on `address` (`127.0.0.1:0` picks a port).
    pub fn start(address: &str) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            options: Mutex::new(Options::default()),
            now: AtomicI64::new(0),
            stop: AtomicBool::new(false),
            log: Mutex::new(Vec::new()),
            trading: Mutex::default(),
            last_history: Mutex::new(None),
            accepted: Mutex::new(Vec::new()),
        });
        let accepting = shared.clone();
        std::thread::Builder::new()
            .name("fake-tws".to_owned())
            .spawn(move || {
                // Polled rather than blocked on, so `stop` needs no connection of its own to wake it.
                while !accepting.stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let shared = accepting.clone();
                            let _ = std::thread::Builder::new()
                                .name("fake-tws-client".to_owned())
                                .spawn(move || {
                                    let _ = serve(stream, shared);
                                });
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
            })?;
        Ok(Self { address, shared })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn options(&self) -> MutexGuard<'_, Options> {
        self.shared.options.lock().unwrap()
    }

    /// Pins the program's clock (Unix seconds); 0 follows the system's.
    pub fn set_now(&self, secs: i64) {
        self.shared.now.store(secs, Ordering::Relaxed);
    }

    pub fn now(&self) -> i64 {
        self.shared.now()
    }

    /// Every request received so far, oldest first.
    pub fn requests(&self) -> Vec<Request> {
        self.shared.log.lock().unwrap().clone()
    }

    /// Those after the first `count`.
    pub fn requests_after(&self, count: usize) -> Vec<Request> {
        self.shared.log.lock().unwrap()[count..].to_vec()
    }

    pub fn requests_of(&self, kind: &str) -> Vec<Request> {
        self.requests()
            .into_iter()
            .filter(|request| request.kind == kind)
            .collect()
    }

    /// The requests of `kind` once `count` of them are in, or those there are after two seconds:
    /// for what the program sends without waiting for an answer.
    pub fn wait_for(&self, kind: &str, count: usize) -> Vec<Request> {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let found = self.requests_of(kind);
            if found.len() >= count || std::time::Instant::now() >= deadline {
                return found;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The client ids that connected, in order.
    pub fn client_ids(&self) -> Vec<i32> {
        self.shared.accepted.lock().unwrap().clone()
    }

    /// An IB upstream connectivity notice leaves the API socket open.
    pub fn signal(&self, code: i32) {
        self.shared.trading.lock().unwrap().signal(code, self.now());
    }
    /// Fail the upstream link before TWS notices it. Call signal(1100)
    /// later to report the loss, or restore directly for a short cut.
    pub fn lose_upstream(&self) {
        self.shared.trading.lock().unwrap().outage = true;
    }

    /// Drops sockets without changing the login or discarding held orders.
    pub fn disconnect_all(&self) {
        self.shared.trading.lock().unwrap().disconnect();
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.disconnect_all();
    }
}

impl Drop for FakeTws {
    fn drop(&mut self) {
        self.stop();
    }
}

type Writer = Arc<Mutex<TcpStream>>;

fn frame(id: i32, message: &impl Message) -> Vec<u8> {
    frame_bytes(id, &message.encode_to_vec())
}
fn frame_bytes(id: i32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&((4 + body.len()) as u32).to_be_bytes());
    out.extend_from_slice(&(id + PROTOBUF).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn send(writer: &Writer, id: i32, message: &impl Message) -> std::io::Result<()> {
    writer.lock().unwrap().write_all(&frame(id, message))
}

fn send_error(
    writer: &Writer,
    shared: &Shared,
    req_id: i32,
    code: i32,
    text: &str,
) -> std::io::Result<()> {
    send(
        writer,
        ERROR,
        &wire::ErrorMessage {
            id: Some(req_id),
            error_time: Some(shared.now() * 1000),
            error_code: Some(code),
            error_msg: Some(text.to_owned()),
        },
    )
}

fn read_exact(stream: &mut TcpStream, len: usize) -> std::io::Result<Vec<u8>> {
    let mut buffer = vec![0u8; len];
    stream.read_exact(&mut buffer)?;
    Ok(buffer)
}

fn read_frame(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let len = u32::from_be_bytes(read_exact(stream, 4)?.try_into().unwrap()) as usize;
    if len > 1 << 20 {
        return Err(std::io::Error::other("frame too long"));
    }
    read_exact(stream, len)
}

enum Sub {
    Bars {
        stock: Stock,
        size: i64,
        extended: bool,
        sent: i64,
    },
    Ticks {
        stock: Stock,
        delayed: bool,
        close_only: bool,
        send_last_timestamp: bool,
    },
}

fn find(contract: &wire::Contract) -> Vec<&'static Stock> {
    let symbol = contract
        .symbol
        .clone()
        .unwrap_or_default()
        .replace('.', " ");
    let primary = contract.primary_exch.clone().unwrap_or_default();
    let currency = contract.currency.clone().unwrap_or_default();
    let sec_type = contract.sec_type.clone().unwrap_or_default();
    let wanted = contract.con_id.unwrap_or(0);
    // Options are priced as their share is, which is enough for the wire. A contract is named by
    // its local symbol, a date's list by the share's.
    if sec_type == "OPT" {
        let local = contract.local_symbol.clone().unwrap_or_default();
        let root = match local.get(..6) {
            Some(root) => root.trim().to_owned(),
            None => symbol.replace(' ', ""),
        };
        return STOCKS
            .iter()
            .filter(|stock| stock.symbol.replace(' ', "") == root)
            .collect();
    }
    STOCKS
        .iter()
        .filter(|stock| {
            if wanted != 0 {
                return stock.con_id == wanted;
            }
            let type_match = sec_type.is_empty()
                || stock.sec_type == sec_type
                || (sec_type == "CONTFUT" && stock.sec_type == "FUT");
            let local_match = contract.local_symbol.as_deref().is_some_and(|local| {
                !local.is_empty() && local == "MESM6" && stock.symbol == "MES"
            });
            let exch_match = primary.is_empty() || stock.primary == primary;
            (stock.symbol.eq_ignore_ascii_case(&symbol)
                || stock.local().eq_ignore_ascii_case(&symbol)
                || local_match)
                && type_match
                && exch_match
                && (currency.is_empty() || stock.currency == currency)
        })
        .collect()
}

fn contract_of(stock: &Stock) -> wire::Contract {
    let exchange = if matches!(stock.sec_type, "FUT" | "IND" | "CASH" | "CRYPTO") {
        stock.primary
    } else {
        "SMART"
    };
    let local_symbol = if stock.sec_type == "FUT" && stock.symbol == "QQS" {
        "QQSH7"
    } else if stock.sec_type == "FUT" && stock.symbol == "MES" {
        "MESM6"
    } else {
        stock.symbol
    };
    wire::Contract {
        con_id: Some(stock.con_id),
        symbol: Some(stock.symbol.to_owned()),
        sec_type: Some(stock.sec_type.to_owned()),
        exchange: Some(exchange.to_owned()),
        primary_exch: Some(stock.primary.to_owned()),
        currency: Some(stock.currency.to_owned()),
        local_symbol: Some(local_symbol.to_owned()),
        trading_class: Some(stock.symbol.replace(' ', "")),
        ..Default::default()
    }
}

/// The dates every share's options expire on.
pub const EXPIRIES: [&str; 2] = ["20261218", "20270115"];

/// Calls and puts at five strikes around the share's base price.
fn options_of(stock: &Stock, expiry: &str) -> Vec<wire::Contract> {
    let middle = (stock.base / 5.0).round() * 5.0;
    let root = stock.symbol.replace(' ', "");
    (-2..=2)
        .flat_map(|step| ["C", "P"].map(|right| (middle + f64::from(step) * 5.0, right)))
        .map(|(strike, right)| wire::Contract {
            con_id: Some(stock.con_id),
            symbol: Some(stock.symbol.to_owned()),
            sec_type: Some("OPT".to_owned()),
            last_trade_date: Some(expiry.to_owned()),
            strike: Some(strike),
            right: Some(right.to_owned()),
            multiplier: Some(100.0),
            exchange: Some("SMART".to_owned()),
            currency: Some(stock.currency.to_owned()),
            local_symbol: Some(format!(
                "{root:<6}{}{right}{:08}",
                &expiry[2..],
                (strike * 1000.0) as u64
            )),
            trading_class: Some(root.clone()),
            ..Default::default()
        })
        .collect()
}

fn serve(mut stream: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));

    // The handshake: "API\0", then "v213..228" with a length.
    let prefix = read_exact(&mut stream, 4)?;
    if prefix != b"API\0" {
        return Ok(());
    }
    let _versions = read_frame(&mut stream)?;
    let ack = format!("{SERVER_VERSION}\0{}\0", clock_string(shared.now()));
    let mut packet = (ack.len() as u32).to_be_bytes().to_vec();
    packet.extend_from_slice(ack.as_bytes());
    stream.write_all(&packet)?;
    let subs: Arc<Mutex<HashMap<i32, Sub>>> = Arc::new(Mutex::new(HashMap::new()));
    let closed = Arc::new(AtomicBool::new(false));
    let mut session = trading::Session {
        shared: shared.clone(),
        writer: writer.clone(),
        closed: closed.clone(),
        client: None,
    };
    let mut market_data_type = 1;
    let mut requests = 0usize;
    let mut ticker_started = false;
    loop {
        let body = match read_frame(&mut stream) {
            Ok(body) => body,
            Err(error) => {
                closed.store(true, Ordering::Relaxed);
                return Err(error);
            }
        };
        if body.len() < 4 {
            continue;
        }
        let id = i32::from_be_bytes(body[0..4].try_into().unwrap());
        let id = if id > PROTOBUF { id - PROTOBUF } else { id };
        let payload = &body[4..];
        requests += 1;
        let drop_after = shared.options.lock().unwrap().drop_after;
        if id != START_API && drop_after.is_some_and(|limit| requests > limit) {
            closed.store(true, Ordering::Relaxed);
            let _ = stream.shutdown(Shutdown::Both);
            return Ok(());
        }
        if id != START_API {
            let Some(client) = session.client else {
                return Ok(());
            };
            if shared
                .trading
                .lock()
                .unwrap()
                .request(&shared, client, &writer, id, payload)?
            {
                continue;
            }
        }
        match id {
            START_API => {
                if session.client.is_some() {
                    return Ok(());
                }
                let request = wire::StartApiRequest::decode(payload).unwrap_or_default();
                let client_id = request.client_id.unwrap_or(0);
                shared.note("start", format!("client {client_id}"));
                if shared.options.lock().unwrap().held_ids.contains(&client_id)
                    || !shared.trading.lock().unwrap().connect(client_id, &writer)
                {
                    send_error(
                        &writer,
                        &shared,
                        -1,
                        CLIENT_ID_IN_USE,
                        "Unable to connect as the client id is already in use. Retry with a unique client id.",
                    )?;
                    closed.store(true, Ordering::Relaxed);
                    let _ = stream.shutdown(Shutdown::Both);
                    return Ok(());
                }
                shared.accepted.lock().unwrap().push(client_id);
                session.client = Some(client_id);
                if !ticker_started {
                    ticker_started = true;
                    let (writer, subs, closed, shared) =
                        (writer.clone(), subs.clone(), closed.clone(), shared.clone());
                    std::thread::Builder::new()
                        .name("fake-tws-ticker".to_owned())
                        .spawn(move || ticker(writer, subs, closed, shared))?;
                }
            }
            REQUEST_MARKET_DATA_TYPE => {
                let request = wire::MarketDataTypeRequest::decode(payload).unwrap_or_default();
                market_data_type = request.market_data_type.unwrap_or(1);
                shared.note("market-data-type", market_data_type.to_string());
            }
            REQUEST_MATCHING_SYMBOLS => {
                let request = wire::MatchingSymbolsRequest::decode(payload).unwrap_or_default();
                let pattern = request.pattern.unwrap_or_default().to_uppercase();
                shared.note("search", pattern.clone());
                let descriptions = STOCKS
                    .iter()
                    .filter(|stock| {
                        stock.symbol != "QQS"
                            && !pattern.is_empty()
                            && (stock.symbol.starts_with(&pattern) || stock.name.contains(&pattern))
                    })
                    .map(|stock| wire::ContractDescription {
                        contract: Some(contract_of(stock)),
                        derivative_sec_types: vec!["OPT".to_owned()],
                    })
                    .collect();
                send(
                    &writer,
                    SYMBOL_SAMPLES,
                    &wire::SymbolSamples {
                        req_id: request.req_id,
                        contract_descriptions: descriptions,
                    },
                )?;
            }
            REQUEST_OPTION_PARAMETERS => {
                let request = wire::OptionParametersRequest::decode(payload).unwrap_or_default();
                shared.note(
                    "option-parameters",
                    request.underlying_symbol.unwrap_or_default(),
                );
                send(
                    &writer,
                    OPTION_PARAMETER,
                    &wire::OptionParameter {
                        req_id: request.req_id,
                        exchange: Some("SMART".to_owned()),
                        underlying_con_id: None,
                        trading_class: None,
                        multiplier: Some("100".to_owned()),
                        expirations: EXPIRIES.map(str::to_owned).to_vec(),
                        strikes: Vec::new(),
                    },
                )?;
                send(
                    &writer,
                    OPTION_PARAMETER_END,
                    &wire::ContractDataEnd {
                        req_id: request.req_id,
                    },
                )?;
            }
            REQUEST_HISTORICAL_DATA => {
                let request = wire::HistoricalDataRequest::decode(payload).unwrap_or_default();
                let req_id = request.req_id.unwrap_or(0);
                let contract = request.contract.clone().unwrap_or_default();
                let size_text = request.bar_size_setting.clone().unwrap_or_default();
                let duration_text = request.duration.clone().unwrap_or_default();
                let keep = request.keep_up_to_date.unwrap_or(false);
                let what = request.what_to_show.clone().unwrap_or_default();
                shared.note(
                    "historical",
                    format!(
                        "{} {size_text} {duration_text} end={:?} keep={keep} what={what} via={} rth={}",
                        contract.symbol.clone().unwrap_or_default(),
                        request.end_date_time.clone().unwrap_or_default(),
                        contract.exchange.as_deref().unwrap_or_default(),
                        request.use_rth.unwrap_or(false),
                    ),
                );
                if shared.options.lock().unwrap().silent_history {
                    continue;
                }
                let (gap, refused) = {
                    let options = shared.options.lock().unwrap();
                    (options.pacing_gap, options.refuse_market_data)
                };
                if refused {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        PACING_VIOLATION,
                        "Historical Market Data Service error message:No market data permissions for NASDAQ STK",
                    )?;
                    continue;
                }
                let slow = {
                    let mut last = shared.last_history.lock().unwrap();
                    let slow = matches!((*last, gap), (Some(at), Some(gap)) if at.elapsed() < gap);
                    *last = Some(Instant::now());
                    let mut options = shared.options.lock().unwrap();
                    let told = options.refuse_next > 0;
                    options.refuse_next = options.refuse_next.saturating_sub(1);
                    slow || told
                };
                if slow {
                    shared.note("refused", contract.symbol.clone().unwrap_or_default());
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        PACING_VIOLATION,
                        "Historical Market Data Service error message:Historical data request pacing violation",
                    )?;
                    continue;
                }
                let refused = shared.options.lock().unwrap().refuse_history;
                if let Some((code, words)) = refused {
                    shared.note("refused", contract.symbol.clone().unwrap_or_default());
                    send_error(&writer, &shared, req_id, code, words)?;
                    continue;
                }
                let options = shared.options.lock().unwrap().clone();
                if let Some(custom_bars) = fake_futures_history(
                    &contract,
                    &size_text,
                    &duration_text,
                    request.end_date_time.as_deref().and_then(parse_end),
                    shared.now(),
                    request.use_rth.unwrap_or(false),
                    &options,
                ) {
                    shared.note("sent-bars", custom_bars.len().to_string());
                    let start = custom_bars.first().map_or(shared.now(), |(_, c)| c.start);
                    let sent = custom_bars.last().map_or(0, |(_, c)| c.start);
                    send(
                        &writer,
                        HISTORICAL_DATA,
                        &wire::HistoricalData {
                            req_id: Some(req_id),
                            historical_data_bars: custom_bars
                                .iter()
                                .map(|(daily, candle)| bar_message(*daily, *candle))
                                .collect(),
                        },
                    )?;
                    send(
                        &writer,
                        HISTORICAL_DATA_END,
                        &wire::HistoricalDataEnd {
                            req_id: Some(req_id),
                            start_date_str: Some(start.to_string()),
                            end_date_str: Some(sent.to_string()),
                        },
                    )?;
                    continue;
                }
                let found = find(&contract);
                let (Some(stock), Some(size), Some(window)) = (
                    found.first().copied(),
                    parse_bar_size(&size_text),
                    parse_duration(&duration_text),
                ) else {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        NO_SECURITY_DEFINITION,
                        "No security definition has been found for the request",
                    )?;
                    continue;
                };
                if stock.sec_type == "CASH" && what.eq_ignore_ascii_case("TRADES") {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        PACING_VIOLATION,
                        "Historical Market Data Service error message:TRADES is not supported for CASH",
                    )?;
                    continue;
                }
                let now = shared.now();
                let end = request
                    .end_date_time
                    .as_deref()
                    .and_then(parse_end)
                    .unwrap_or(now);
                let extended = stock.sec_type == "STK" && !request.use_rth.unwrap_or(false);
                let early = matches!(contract.exchange.as_deref(), Some("EARLY" | "OVERNIGHT"));
                let mut latency = if early {
                    options.night_latency.unwrap_or(options.history_latency)
                } else {
                    options.history_latency
                };
                let bars = match window {
                    _ if options.on_globex && stock.sec_type == "FUT" => {
                        history_on_globex(stock, size, (end, now), window, &options)
                    }
                    Window::Days(days) if options.around_the_clock && stock.sec_type == "STK" => {
                        let mut first = i64::MIN;
                        if let Some((age, late)) = options.listed.get(stock.symbol) {
                            first = local_days(now) - age;
                            if local_days(end) - days * 7 / 5 < first - 400 {
                                let Some(late) = late else {
                                    shared.note("unanswered", stock.symbol.to_owned());
                                    continue;
                                };
                                latency = *late;
                            }
                        }
                        history_around_the_clock(
                            stock,
                            size,
                            (end, now),
                            days,
                            (request.use_rth.unwrap_or(false), early),
                            first,
                        )
                    }
                    _ => history(stock, size, extended, end, window, now),
                };
                if stock.sec_type == "CRYPTO" && what.eq_ignore_ascii_case("TRADES") {
                    // As the program does: the bars follow all the same.
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        10_299,
                        "Expected what to show is AGGTRADES, please use that instead of TRADES.",
                    )?;
                }
                shared.note("sent-bars", bars.len().to_string());
                let start = bars.first().map_or(end, |(_, candle)| candle.start);
                let sent = bars.last().map_or(0, |(_, candle)| candle.start);
                let log = shared.clone();
                let target = writer.clone();
                let reply = move || -> std::io::Result<()> {
                    log.note("replied", String::new());
                    send(
                        &target,
                        HISTORICAL_DATA,
                        &wire::HistoricalData {
                            req_id: Some(req_id),
                            historical_data_bars: bars
                                .iter()
                                .map(|(daily, candle)| bar_message(*daily, *candle))
                                .collect(),
                        },
                    )?;
                    send(
                        &target,
                        HISTORICAL_DATA_END,
                        &wire::HistoricalDataEnd {
                            req_id: Some(req_id),
                            // Gateway 228 sends a numeric footer with epoch-format requests.
                            start_date_str: Some(start.to_string()),
                            end_date_str: Some(end.to_string()),
                        },
                    )?;
                    Ok(())
                };
                if latency.is_zero() {
                    reply()?;
                } else {
                    std::thread::spawn(move || {
                        std::thread::sleep(latency);
                        let _ = reply();
                    });
                }
                if keep {
                    subs.lock().unwrap().insert(
                        req_id,
                        Sub::Bars {
                            stock: stock.clone(),
                            size,
                            extended,
                            sent,
                        },
                    );
                }
            }
            CANCEL_HISTORICAL_DATA => {
                let request = wire::CancelRequest::decode(payload).unwrap_or_default();
                shared.note("cancel-historical", request.req_id.unwrap_or(0).to_string());
                subs.lock().unwrap().remove(&request.req_id.unwrap_or(0));
            }
            REQUEST_MARKET_DATA => {
                let request = wire::MarketDataRequest::decode(payload).unwrap_or_default();
                let req_id = request.req_id.unwrap_or(0);
                let contract = request.contract.clone().unwrap_or_default();
                shared.note("market-data", contract.symbol.clone().unwrap_or_default());
                let found = find(&contract);
                let Some(stock) = found.first().copied() else {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        NO_SECURITY_DEFINITION,
                        "No security definition has been found for the request",
                    )?;
                    continue;
                };
                let options = shared.options.lock().unwrap().clone();
                if options.data_taken {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        DATA_TAKEN,
                        "No market data during competing live session",
                    )?;
                    subs.lock().unwrap().insert(
                        req_id,
                        Sub::Ticks {
                            stock: stock.clone(),
                            delayed: false,
                            close_only: false,
                            send_last_timestamp: false,
                        },
                    );
                    continue;
                }
                let line = {
                    let left = &mut shared.options.lock().unwrap().lines_left;
                    let line = *left != Some(0);
                    *left = left.map(|n| n.saturating_sub(1));
                    line
                };
                if options.no_lines_left || !line {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        NO_LINES_LEFT,
                        "Max number of tickers has been reached",
                    )?;
                    continue;
                }
                // Real-time only when the account subscribes; the delayed types (3 and 4) take
                // what there is.
                let delayed = options.delayed_only;
                if options.refuse_market_data
                    || options.not_subscribed.contains(stock.symbol)
                    || (delayed && market_data_type == 1)
                {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        NOT_SUBSCRIBED,
                        "Requested market data is not subscribed.",
                    )?;
                    continue;
                }
                if options.send_market_data_type {
                    let wire_type = options
                        .market_data_type
                        .unwrap_or(if delayed { 3 } else { 1 });
                    send(
                        &writer,
                        MARKET_DATA_TYPE,
                        &wire::MarketDataType {
                            req_id: Some(req_id),
                            market_data_type: Some(wire_type),
                        },
                    )?;
                }
                // The program says so in words first, which refuses nothing.
                if delayed || options.send_delayed_notice {
                    send_error(
                        &writer,
                        &shared,
                        req_id,
                        DELAYED_INSTEAD,
                        "Requested market data is not subscribed. Displaying delayed market data.",
                    )?;
                }
                if contract.sec_type.as_deref() == Some("OPT") {
                    let local = contract.local_symbol.clone().unwrap_or_default();
                    if options.untraded_options {
                        send_no_quote(&writer, req_id, delayed)?;
                    } else {
                        send_ticks(
                            &writer,
                            req_id,
                            stock,
                            delayed,
                            options.close_only,
                            options.send_last_timestamp,
                            shared.now(),
                        )?;
                        send_option_ticks(&writer, req_id, stock, &local, delayed)?;
                    }
                } else {
                    send_ticks(
                        &writer,
                        req_id,
                        stock,
                        delayed,
                        options.close_only,
                        options.send_last_timestamp,
                        shared.now(),
                    )?;
                }
                // Nothing moves for a contract nobody quotes.
                if options.untraded_options && contract.sec_type.as_deref() == Some("OPT") {
                    continue;
                }
                subs.lock().unwrap().insert(
                    req_id,
                    Sub::Ticks {
                        stock: stock.clone(),
                        delayed,
                        close_only: options.close_only,
                        send_last_timestamp: options.send_last_timestamp,
                    },
                );
            }
            CANCEL_MARKET_DATA => {
                let request = wire::CancelRequest::decode(payload).unwrap_or_default();
                shared.note(
                    "cancel-market-data",
                    request.req_id.unwrap_or(0).to_string(),
                );
                subs.lock().unwrap().remove(&request.req_id.unwrap_or(0));
            }
            other => shared.note("other", other.to_string()),
        }
    }
}

fn send_ticks(
    writer: &Writer,
    req_id: i32,
    stock: &Stock,
    delayed: bool,
    close_only: bool,
    send_last_timestamp: bool,
    now: i64,
) -> std::io::Result<()> {
    let seen = traded_until(now);
    let (last, close, size, timestamp) = if delayed {
        (68, 75, 71, 88)
    } else {
        (4, 9, 5, 45)
    };
    // The close of the session before the one `seen` is in.
    let mut day = local_days(seen - 1) - 1;
    while !is_session_day(day) {
        day -= 1;
    }
    let previous = price_at(stock.base, close_of(day) as f64);
    send(
        writer,
        TICK_PRICE,
        &wire::TickPrice {
            req_id: Some(req_id),
            tick_type: Some(close),
            price: Some(previous),
            size: None,
            attr_mask: Some(0),
        },
    )?;
    if close_only {
        return Ok(());
    }
    if stock.sec_type == "CASH" {
        let mid = price_at(stock.base, seen as f64);
        let (bid_tick, ask_tick) = if delayed { (66, 67) } else { (1, 2) };
        send(
            writer,
            TICK_PRICE,
            &wire::TickPrice {
                req_id: Some(req_id),
                tick_type: Some(bid_tick),
                price: Some(mid - 0.0002),
                size: Some("100000".to_owned()),
                attr_mask: Some(0),
            },
        )?;
        send(
            writer,
            TICK_PRICE,
            &wire::TickPrice {
                req_id: Some(req_id),
                tick_type: Some(ask_tick),
                price: Some(mid + 0.0002),
                size: Some("100000".to_owned()),
                attr_mask: Some(0),
            },
        )?;
        return Ok(());
    }
    send(
        writer,
        TICK_PRICE,
        &wire::TickPrice {
            req_id: Some(req_id),
            tick_type: Some(last),
            price: Some(price_at(stock.base, seen as f64)),
            size: Some("100".to_owned()),
            attr_mask: Some(0),
        },
    )?;
    send(
        writer,
        TICK_SIZE,
        &wire::TickSize {
            req_id: Some(req_id),
            tick_type: Some(size),
            size: Some("100".to_owned()),
        },
    )?;
    if send_last_timestamp {
        let trade_secs = if delayed { seen - 900 } else { seen };
        send(
            writer,
            TICK_STRING,
            &wire::TickString {
                req_id: Some(req_id),
                tick_type: Some(timestamp),
                value: Some(trade_secs.to_string()),
            },
        )?;
    }
    Ok(())
}

/// What only a contract's stream carries: its bid and ask, volume and open interest.
fn send_option_ticks(
    writer: &Writer,
    req_id: i32,
    stock: &Stock,
    local_symbol: &str,
    delayed: bool,
) -> std::io::Result<()> {
    let (bid, ask, volume) = if delayed { (66, 67, 74) } else { (1, 2, 8) };
    for (tick_type, price) in [(bid, stock.base - 0.05), (ask, stock.base + 0.05)] {
        send(
            writer,
            TICK_PRICE,
            &wire::TickPrice {
                req_id: Some(req_id),
                tick_type: Some(tick_type),
                price: Some(price),
                size: None,
                attr_mask: Some(0),
            },
        )?;
    }
    // The open interest comes on the tick for the contract's right; the other is zero.
    let call = local_symbol.as_bytes().get(12) == Some(&b'C');
    for (tick_type, size) in [
        (volume, "25"),
        (27, if call { "300" } else { "0" }),
        (28, if call { "0" } else { "200" }),
    ] {
        send(
            writer,
            TICK_SIZE,
            &wire::TickSize {
                req_id: Some(req_id),
                tick_type: Some(tick_type),
                size: Some(size.to_owned()),
            },
        )?;
    }
    Ok(())
}

/// A contract with no quote on either side: a price of `-1` with no size.
fn send_no_quote(writer: &Writer, req_id: i32, delayed: bool) -> std::io::Result<()> {
    let sides = if delayed { [66, 67] } else { [1, 2] };
    for tick_type in sides {
        send(
            writer,
            TICK_PRICE,
            &wire::TickPrice {
                req_id: Some(req_id),
                tick_type: Some(tick_type),
                price: Some(-1.0),
                size: Some("0".to_owned()),
                attr_mask: Some(0),
            },
        )?;
    }
    Ok(())
}

/// Pushes what changes: the bar being formed of each live history request, the last price of each
/// price stream.
fn ticker(
    writer: Writer,
    subs: Arc<Mutex<HashMap<i32, Sub>>>,
    closed: Arc<AtomicBool>,
    shared: Arc<Shared>,
) {
    let mut was_taken = false;
    while !closed.load(Ordering::Relaxed) && !shared.stop.load(Ordering::Relaxed) {
        let every = shared.options.lock().unwrap().update_every;
        std::thread::sleep(every);
        let now = shared.now();
        let silent = shared.options.lock().unwrap().silent_updates;
        let taken = shared.options.lock().unwrap().data_taken;
        let newly = taken && !std::mem::replace(&mut was_taken, taken);
        was_taken = taken;
        let mut subs = subs.lock().unwrap();
        for (req_id, sub) in subs.iter_mut() {
            let result = match sub {
                Sub::Ticks { .. } if taken => {
                    if newly {
                        send_error(
                            &writer,
                            &shared,
                            *req_id,
                            DATA_TAKEN,
                            "No market data during competing live session",
                        )
                    } else {
                        Ok(())
                    }
                }
                Sub::Bars { .. } if taken => Ok(()),
                Sub::Bars {
                    stock,
                    size,
                    extended,
                    sent,
                } => {
                    let whole_day = *size == 0 && *extended;
                    let days = local_days(now + if whole_day { 180 * MINUTE } else { 0 });
                    let clock_round = shared.options.lock().unwrap().around_the_clock;
                    let (open, close) = if clock_round && *size != 0 {
                        (open_of(days) - 34_200, open_of(days) + 52_200)
                    } else {
                        day_span(days, whole_day)
                    };
                    let is_trading = clock_round || is_session_day(days);
                    if silent || !is_trading || !(open..close).contains(&now) {
                        continue;
                    }
                    let (daily, size) = if *size == 0 {
                        (true, close - open)
                    } else {
                        (false, *size)
                    };
                    let start = open + (now - open).div_euclid(size) * size;
                    let mut result = Ok(());
                    // A bar that has just ended is sent whole before the next begins.
                    if *sent != 0
                        && *sent < start
                        && let Some(done) = bar_of(stock, *sent, size, close, now)
                    {
                        result = send(
                            &writer,
                            HISTORICAL_DATA_UPDATE,
                            &wire::HistoricalDataUpdate {
                                req_id: Some(*req_id),
                                historical_data_bar: Some(bar_message(daily, done)),
                            },
                        );
                    }
                    *sent = start;
                    if let Some(current) = bar_of(stock, start, size, close, now) {
                        result = result.and_then(|()| {
                            send(
                                &writer,
                                HISTORICAL_DATA_UPDATE,
                                &wire::HistoricalDataUpdate {
                                    req_id: Some(*req_id),
                                    historical_data_bar: Some(bar_message(daily, current)),
                                },
                            )
                        });
                    }
                    result
                }
                Sub::Ticks {
                    stock,
                    delayed,
                    close_only,
                    send_last_timestamp,
                } => send_ticks(
                    &writer,
                    *req_id,
                    stock,
                    *delayed,
                    *close_only,
                    *send_last_timestamp,
                    now,
                ),
            };
            if result.is_err() {
                closed.store(true, Ordering::Relaxed);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_five_minute_bar_is_the_five_one_minute_bars_it_holds() {
        let stock = &STOCKS[0];
        let day = days_from_civil(2026, 12, 16);
        let end = close_of(day);
        let ones = history(stock, 60, false, end, Window::Days(1), end + 3600);
        let fives = history(stock, 300, false, end, Window::Days(1), end + 3600);
        assert_eq!(ones.len() as i64, SESSION_MINUTES);
        assert_eq!(fives.len() as i64, SESSION_MINUTES / 5);
        for (index, (_, five)) in fives.iter().enumerate() {
            let held = &ones[index * 5..index * 5 + 5];
            assert_eq!(five.open, held[0].1.open);
            assert_eq!(five.close, held[4].1.close);
            assert_eq!(
                five.volume,
                held.iter().map(|(_, one)| one.volume).sum::<i64>()
            );
            assert_eq!(
                five.high,
                held.iter()
                    .map(|(_, one)| one.high)
                    .fold(f64::MIN, f64::max)
            );
        }
    }

    #[test]
    fn the_session_follows_new_yorks_clock_and_holidays() {
        // Winter: 09:30 EST is 14:30 UTC. Summer: 09:30 EDT is 13:30 UTC.
        assert_eq!(
            open_of(days_from_civil(2026, 12, 16)) % 86_400,
            14 * 3600 + 1800
        );
        assert_eq!(
            open_of(days_from_civil(2026, 7, 15)) % 86_400,
            13 * 3600 + 1800
        );
        // Thanksgiving, Christmas (a Friday in 2026), Good Friday 2026 (April 3), a Saturday.
        for (y, m, d) in [(2026, 11, 26), (2026, 12, 25), (2026, 4, 3), (2026, 12, 19)] {
            assert!(!is_session_day(days_from_civil(y, m, d)), "{y}-{m}-{d}");
        }
        assert!(is_session_day(days_from_civil(2026, 12, 16)));
    }
}

// A connection owns subscriptions. The Gateway owns everything that must
// survive replacing that connection, including the order id floor.
pub mod trading {
    /// Where `examples/fake_tws.rs` listens by itself. It answers orders, so it
    /// must never stand where a program looks for the real TWS or IB Gateway.
    pub const EXAMPLE_PORT: u16 = 17497;

    use super::*;
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::mpsc;

    #[derive(Clone)]
    pub struct Settings {
        accounts: Vec<String>,
        pub read_only: Option<bool>,
        pub resubmit: Option<bool>,
        pub first_id: i32,
        pub behavior: Behavior,
        pub ledger_prefix: bool,
        pub zero_pnl_first: bool,
        pub retain_flat_on_restart: bool,
        pub switch_account: bool,
        /// Rolling one-second budget across all sockets, including market requests.
        pub max_rate: Option<usize>,
    }
    impl Default for Settings {
        fn default() -> Self {
            Self {
                accounts: vec!["DU0000000".into()],
                read_only: Some(false),
                resubmit: Some(false),
                first_id: 1,
                behavior: Behavior::default(),
                ledger_prefix: false,
                zero_pnl_first: false,
                retain_flat_on_restart: false,
                switch_account: false,
                max_rate: None,
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Gateway {
        settings: Settings,
        peers: BTreeMap<i32, Peer>,
        next: BTreeMap<i32, i32>,
        requests: VecDeque<Instant>,
        accounts: Accounts,
        orders: BTreeMap<Key, Ticket>,
        perm: i64,
        scripts: BTreeMap<Key, Vec<Step>>,
        // A holding as the script last stated it, and the trades it already includes.
        opening: BTreeMap<(String, i32), (Holding, usize)>,
        trades: Vec<Trade>,
        legs: BTreeMap<i32, (wire::Contract, f64)>,
        refuse: BTreeMap<Key, (i32, bool)>,
        ignore: HashSet<Key>,
        /// Received on a healthy link and never answered.
        unacknowledged: BTreeMap<Key, Ticket>,
        pub(super) outage: bool,
        announced: bool,
        pending: BTreeMap<Key, Sent>,
        held_cancels: Vec<Key>,
    }

    /// An order or change sent into an outage.
    struct Sent {
        request: wire::Place,
        exercise: bool,
        resend: bool,
    }

    enum Delivery {
        Frame(Vec<u8>),
        Hold,
        Release,
        Cut,
    }

    struct Peer {
        writer: Writer,
        sender: mpsc::Sender<Delivery>,
        replies: Option<ReplySwitch>,
        streams: BTreeMap<(i32, i32), wire::Scoped>,
        breaches: u8,
        session_floor: i32,
        held_contracts: Vec<wire::ContractDataRequest>,
        held_list: Option<bool>,
        held_executions: Vec<wire::Executions>,
        awaiting: HashSet<(i32, i32)>,
        placed: HashSet<i32>,
    }

    impl Peer {
        fn contract(&self, request: wire::ContractDataRequest, options: &Options) {
            let req_id = request.req_id.unwrap_or_default();
            let asked = request.contract.clone().unwrap_or_default();
            if matches!(asked.sec_type.as_deref(), Some("FUT" | "CONTFUT"))
                && let Some(sym) = asked.symbol.as_deref()
                && let Some(legs) = options
                    .futures_legs
                    .iter()
                    .find(|(root, _)| root.eq_ignore_ascii_case(sym))
                    .map(|(_, legs)| legs)
            {
                let send_leg = |leg: &FakeFutureLeg, continuous: bool| {
                    self.send(
                        CONTRACT_DATA,
                        &wire::ContractData {
                            req_id: Some(req_id),
                            contract: Some(wire::Contract {
                                con_id: Some(leg.con_id),
                                symbol: Some(leg.root.clone()),
                                sec_type: Some(if continuous { "CONTFUT" } else { "FUT" }.into()),
                                last_trade_date: Some(leg.expiry.clone()),
                                exchange: Some(leg.exchange.clone()),
                                primary_exch: Some(leg.exchange.clone()),
                                currency: Some(leg.currency.clone()),
                                local_symbol: Some(leg.local_symbol.clone()),
                                ..Default::default()
                            }),
                            contract_details: Some(wire::ContractDetails {
                                market_name: Some(leg.root.clone()),
                                min_tick: Some("0.25".to_owned()),
                                valid_exchanges: Some(leg.exchange.clone()),
                                long_name: Some(format!("{} Future", leg.root)),
                                time_zone_id: Some("US/Central".to_owned()),
                                market_rule_ids: Some("26".to_owned()),
                                stock_type: Some("FUT".to_owned()),
                            }),
                        },
                    );
                };
                if asked.sec_type.as_deref() == Some("CONTFUT") {
                    if let Some(front) = legs.last() {
                        send_leg(front, true);
                    }
                } else {
                    for leg in legs {
                        send_leg(leg, false);
                    }
                }
                self.send(
                    CONTRACT_DATA_END,
                    &wire::ContractDataEnd {
                        req_id: Some(req_id),
                    },
                );
                return;
            }
            let found = request.contract.as_ref().map(find).unwrap_or_default();
            if found.is_empty() {
                self.error(
                    req_id,
                    NO_SECURITY_DEFINITION,
                    "No security definition has been found for the request",
                );
                return;
            }
            let asked = request.contract.clone().unwrap_or_default();
            if asked.sec_type.as_deref() == Some("OPT") {
                let expiry = asked.last_trade_date.unwrap_or_default();
                for contract in options_of(found[0], &expiry) {
                    self.send(
                        CONTRACT_DATA,
                        &wire::ContractData {
                            req_id: Some(req_id),
                            contract: Some(contract),
                            contract_details: Some(wire::ContractDetails::default()),
                        },
                    );
                }
                self.send(
                    CONTRACT_DATA_END,
                    &wire::ContractDataEnd {
                        req_id: Some(req_id),
                    },
                );
                return;
            }
            for stock in found {
                let mut out_contract = contract_of(stock);
                if asked.sec_type.as_deref() == Some("CONTFUT") {
                    out_contract.sec_type = Some("CONTFUT".to_owned());
                }
                self.send(
                    CONTRACT_DATA,
                    &wire::ContractData {
                        req_id: Some(req_id),
                        contract: Some(out_contract),
                        contract_details: Some(wire::ContractDetails {
                            market_name: Some(stock.symbol.replace(' ', "")),
                            min_tick: Some("0.01".to_owned()),
                            valid_exchanges: Some(
                                "SMART,NYSE,NASDAQ,ARCA,CME,CBOE,IDEALPRO,PAXOS".to_owned(),
                            ),
                            long_name: Some(stock.name.to_owned()),
                            time_zone_id: Some("US/Eastern".to_owned()),
                            market_rule_ids: Some("26".to_owned()),
                            stock_type: Some(stock.stock_type.to_owned()),
                        }),
                    },
                );
            }
            self.send(
                CONTRACT_DATA_END,
                &wire::ContractDataEnd {
                    req_id: Some(req_id),
                },
            );
        }
        // No socket I/O under the Gateway lock. A stalled reader must not
        // prevent a second client from cancelling an order.
        fn send(&self, id: i32, msg: &impl Message) {
            if let Some(change) = self.replies {
                for (id, body) in change(id, msg.encode_to_vec()) {
                    let _ = self.sender.send(Delivery::Frame(frame_bytes(id, &body)));
                }
            } else {
                let _ = self.sender.send(Delivery::Frame(frame(id, msg)));
            }
        }
        fn error(&self, id: i32, code: i32, text: &str) {
            self.send(
                ERROR,
                &wire::ErrorMessage {
                    id: Some(id),
                    error_code: Some(code),
                    error_msg: Some(text.into()),
                    error_time: None,
                },
            );
        }
        fn close(self) {
            // Drain replies queued before the scripted cut, then send FIN.
            let _ = self.sender.send(Delivery::Cut);
        }
    }

    pub(super) struct Session {
        pub(super) shared: Arc<Shared>,
        pub(super) writer: Writer,
        pub(super) closed: Arc<AtomicBool>,
        pub(super) client: Option<i32>,
    }
    impl Drop for Session {
        fn drop(&mut self) {
            self.closed.store(true, Ordering::Relaxed);
            let mut gateway = self.shared.trading.lock().unwrap();
            if let Some(client) = self.client
                && gateway.owns(client, &self.writer)
            {
                gateway.leave(client);
            }
        }
    }

    impl Gateway {
        fn owns(&self, client: i32, writer: &Writer) -> bool {
            self.peers
                .get(&client)
                .is_some_and(|peer| Arc::ptr_eq(&peer.writer, writer))
        }
        // protocol.md, Duplicate client id (326). Only an accepted StartApi
        // reserves the id. An old socket's cleanup must not free its replacement.
        pub(super) fn connect(&mut self, client: i32, writer: &Writer) -> bool {
            if self.peers.contains_key(&client) {
                return false;
            }
            let (sender, receiver) = mpsc::channel();
            let target = writer.clone();
            std::thread::spawn(move || {
                let mut held = false;
                let mut backlog = Vec::new();
                for delivery in receiver {
                    let bytes = match delivery {
                        Delivery::Hold => {
                            held = true;
                            continue;
                        }
                        Delivery::Frame(bytes) if held => {
                            backlog.extend(bytes);
                            continue;
                        }
                        Delivery::Release => {
                            held = false;
                            std::mem::take(&mut backlog)
                        }
                        Delivery::Frame(bytes) => bytes,
                        Delivery::Cut => break,
                    };
                    if target.lock().unwrap().write_all(&bytes).is_err() {
                        break;
                    }
                }
                let _ = target.lock().unwrap().shutdown(Shutdown::Both);
            });
            let peer = Peer {
                writer: writer.clone(),
                sender,
                replies: self.settings.behavior.replies,
                streams: BTreeMap::new(),
                breaches: 0,
                session_floor: 0,
                held_contracts: vec![],
                held_list: None,
                held_executions: vec![],
                awaiting: HashSet::new(),
                placed: HashSet::new(),
            };
            // protocol.md, A session that connects during an internet outage.
            if self.announced {
                peer.error(-1, 2110,
                    "Connectivity between Trader Workstation and server is broken. It will be restored automatically.",
                );
            }
            peer.send(
                NEXT_VALID_ID,
                &wire::NextValidId {
                    order_id: Some(self.floor(client)),
                },
            );
            peer.send(MANAGED_ACCOUNTS, &self.managed());
            let excluded = self
                .orders
                .values()
                .filter(|o| o.exercise && o.working())
                .count();
            if excluded > 0 {
                peer.error(-1, 2133,
                    &format!("Warning: {excluded} order(s) were excluded because they represent option exercise instructions"),
                );
            }
            self.peers.insert(client, peer);
            true
        }
        fn managed(&self) -> wire::ManagedAccounts {
            wire::ManagedAccounts {
                accounts_list: Some(self.settings.accounts.join(",")),
            }
        }
        fn floor(&self, c: i32) -> i32 {
            self.next
                .get(&c)
                .copied()
                .unwrap_or(self.settings.first_id)
                .max(self.peers.get(&c).map_or(0, |p| p.session_floor))
        }
        // Orders, and cancels waiting for the link, belong to the Gateway and
        // stay when their connection goes.
        fn leave(&mut self, c: i32) -> Option<Peer> {
            if self.settings.behavior.lose_cancel_with_client {
                self.held_cancels.retain(|key| key.0 != c)
            }
            self.peers.remove(&c)
        }
        fn cut(&mut self, c: i32) {
            if let Some(peer) = self.leave(c) {
                peer.close()
            }
        }
        pub(super) fn disconnect(&mut self) {
            for c in self.peers.keys().copied().collect::<Vec<_>>() {
                self.cut(c)
            }
        }

        // orders.md, Orders TWS names in 1104. A cut can precede its notice.
        // In that window only ApiPending escapes. The notice is request-less.
        fn pending_ids(&self, c: i32) {
            let ids = self
                .pending
                .keys()
                .filter(|k| k.0 == c || self.settings.behavior.shared_pending_notice)
                .map(|k| k.1.to_string())
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                self.peers[&c].error(
                    -1,
                    1104,
                    &format!("Pending to create {} orders: {}", ids.len(), ids.join(", ")),
                );
            }
        }
        fn during_cut(&mut self, c: i32, request: wire::Place, exercise: bool) {
            let id = request.id;
            let quantity = request
                .order
                .as_ref()
                .map(|t| t.quantity.clone())
                .unwrap_or_default();
            let peer = &self.peers[&c];
            peer.send(
                3,
                &wire::Status {
                    client: c,
                    id,
                    status: "ApiPending".into(),
                    filled: "0".into(),
                    remaining: quantity,
                    ..Default::default()
                },
            );
            let resend = self.announced
                && self
                    .settings
                    .behavior
                    .create_after_notice
                    .unwrap_or(self.settings.resubmit == Some(true));
            self.pending.insert(
                (c, id),
                Sent {
                    request,
                    exercise,
                    resend,
                },
            );
            if self.announced {
                self.pending_ids(c);
                if !resend && !self.settings.behavior.silent_loss {
                    peer.error(
                        id,
                        200,
                        "No security definition has been found for the request",
                    );
                }
            }
        }
        pub(super) fn signal(&mut self, code: i32, now: i64) {
            if matches!(code, 1100 | 2110) {
                self.outage = true;
                self.announced = true;
            } else if matches!(code, 1101 | 1102) {
                self.outage = false;
                self.announced = false;
                self.restore(now, code == 1101);
            }
            let message = match code {
                1100 => "Connectivity between IBKR and Trader Workstation has been lost.",
                1101 => {
                    "Connectivity between IBKR and Trader Workstation has been restored - data lost."
                }
                1102 => {
                    "Connectivity between IBKR and Trader Workstation has been restored - data maintained."
                }
                2110 => {
                    "Connectivity between Trader Workstation and server is broken. It will be restored automatically."
                }
                _ => "Connectivity changed",
            };
            for (&c, peer) in &self.peers {
                peer.error(-1, code, message);
                if code == 1100 {
                    self.pending_ids(c)
                }
            }
            if matches!(code, 1101 | 1102) {
                let empty = Options::default();
                for peer in self.peers.values_mut() {
                    for req in std::mem::take(&mut peer.held_contracts) {
                        if !self.settings.behavior.drop_held_replies {
                            peer.contract(req, &empty)
                        }
                    }
                }
            }
        }
        // orders.md, Order and execution lists during an internet cut.
        // Several open lists share one end marker. Completed lists returned
        // immediately with no rows. A dead socket takes its held replies with it.
        fn restore(&mut self, now: i64, lost: bool) {
            for ((c, _), sent) in std::mem::take(&mut self.pending) {
                if sent.resend {
                    self.place(c, sent.request, sent.exercise, now)
                }
            }
            for key in std::mem::take(&mut self.held_cancels) {
                self.cancel(key, now)
            }
            let clients = self.peers.keys().copied().collect::<Vec<_>>();
            for c in clients {
                let p = self.peers.get_mut(&c).unwrap();
                let list = p.held_list.take();
                let executions = std::mem::take(&mut p.held_executions);
                if !self.settings.behavior.drop_held_replies {
                    if let Some(all) = list {
                        self.list(c, all)
                    }
                    for req in executions {
                        self.executions(c, req, now)
                    }
                }
                let p = self.peers.get_mut(&c).unwrap();
                if lost && !self.settings.behavior.resume_after_loss {
                    p.streams.clear();
                    p.awaiting.clear();
                }
                let awaiting = std::mem::take(&mut p.awaiting);
                let p = &self.peers[&c];
                for (&key, sub) in &p.streams {
                    self.snapshot(p, key.0, sub, awaiting.contains(&key))
                }
                if self.settings.behavior.replay_open {
                    for o in self
                        .orders
                        .values()
                        .filter(|o| o.terms.client == c && o.working() && !o.exercise)
                    {
                        o.echo(p)
                    }
                }
            }
        }
        fn limited(&mut self, c: i32) -> bool {
            let Some(limit) = self.settings.max_rate else {
                return false;
            };
            let now = Instant::now();
            while self
                .requests
                .front()
                .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1))
            {
                self.requests.pop_front();
            }
            if self.requests.len() < limit {
                self.requests.push_back(now);
                return false;
            }
            let peer = self.peers.get_mut(&c).unwrap();
            peer.error(
                -1,
                100,
                "Max rate of messages per second has been exceeded.",
            );
            peer.breaches += 1;
            if peer.breaches == 3 {
                self.cut(c)
            }
            true
        }
        pub(super) fn request(
            &mut self,
            shared: &Shared,
            c: i32,
            writer: &Writer,
            id: i32,
            body: &[u8],
        ) -> std::io::Result<bool> {
            if !self.owns(c, writer) || self.limited(c) {
                return Ok(true);
            }
            let peer = &self.peers[&c];
            match id {
                3 | 4 | 21 | 58 if self.settings.read_only == Some(true) => {
                    let id = wire::CancelRequest::decode(body)?
                        .req_id
                        .unwrap_or_default();
                    peer.error(id, 321, "The API interface is currently in Read-Only mode.");
                    shared.note("read-only", format!("{c}:{id}"));
                }
                3 | 21 => {
                    let request = if id == 21 {
                        let e = wire::Exercise::decode(body)?;
                        wire::Place {
                            id: e.id,
                            contract: e.contract,
                            order: Some(wire::Terms {
                                quantity: e.quantity.to_string(),
                                action: "BUY".into(),
                                kind: "LMT".into(),
                                limit: Some(0.),
                                account: e.account,
                                transmit: true,
                                ..Default::default()
                            }),
                        }
                    } else {
                        wire::Place::decode(body)?
                    };
                    let key = (c, request.id);
                    let preview = request.order.as_ref().is_some_and(|t| t.what_if);
                    if self.outage {
                        self.during_cut(c, request, id == 21);
                    } else {
                        self.place(c, request, id == 21, shared.now());
                    }
                    if let Some(steps) = self.scripts.remove(&key) {
                        self.run(c, steps, shared.now())
                    }
                    shared.note(
                        if preview { "preview" } else { "place" },
                        format!("{c}:{}", key.1),
                    );
                }
                4 => {
                    let order = wire::CancelRequest::decode(body)?
                        .req_id
                        .unwrap_or_default();
                    let key = (c, order);
                    let api_cancelled = |peer: &Peer, remaining: String| {
                        peer.send(
                            3,
                            &wire::Status {
                                id: order,
                                client: c,
                                status: "ApiCancelled".into(),
                                filled: "0".into(),
                                remaining,
                                ..Default::default()
                            },
                        )
                    };
                    // A change of an existing order gives way to its cancel.
                    // Only an order that does not exist yet is cancelled here.
                    let waiting = self
                        .pending
                        .remove(&key)
                        .filter(|_| !self.orders.contains_key(&key));
                    if let Some(sent) = waiting {
                        let terms = sent.request.order.unwrap_or_default();
                        if !terms.transmit {
                            peer.error(order, 10147, "Order to cancel was not found");
                            return Ok(true);
                        }
                        api_cancelled(peer, terms.quantity);
                    } else if peer.placed.contains(&order)
                        && let Some(ticket) = self.unacknowledged.remove(&key)
                    {
                        api_cancelled(peer, ticket.remaining().to_string());
                    } else if self.outage && self.orders.get(&key).is_none_or(|o| o.terms.transmit)
                    {
                        self.held_cancels.push(key);
                    } else {
                        self.cancel(key, shared.now())
                    }
                    shared.note("cancel", format!("{c}:{order}"));
                }
                7 => {
                    let req = wire::Executions::decode(body)?;
                    if self.outage {
                        self.peers.get_mut(&c).unwrap().held_executions.push(req)
                    } else {
                        self.executions(c, req, shared.now())
                    }
                    shared.note("executions", c.to_string());
                }
                5 | 16 => {
                    if self.outage {
                        self.peers.get_mut(&c).unwrap().held_list = Some(id == 16)
                    } else {
                        self.list(c, id == 16)
                    }
                    shared.note("open", format!("{c}:{id}"));
                }
                REQUEST_CONTRACT_DATA => {
                    let request = wire::ContractDataRequest::decode(body)?;
                    shared.note(
                        "contract",
                        request
                            .contract
                            .as_ref()
                            .and_then(|contract| contract.symbol.clone())
                            .unwrap_or_default(),
                    );

                    if self.outage {
                        self.peers.get_mut(&c).unwrap().held_contracts.push(request)
                    } else {
                        let options = shared.options.lock().unwrap().clone();
                        peer.contract(request, &options)
                    }
                }
                15 => {} // orders.md, auto_open_orders draws no reply.
                99 => {
                    let api_only = wire::Subscribe::decode(body)?.subscribe;
                    self.completed(c, api_only, shared.now());
                    shared.note("completed", c.to_string());
                }

                8 => peer.send(
                    NEXT_VALID_ID,
                    &wire::NextValidId {
                        order_id: Some(self.floor(c)),
                    },
                ),
                17 => peer.send(MANAGED_ACCOUNTS, &self.managed()),
                108 => {
                    let req_id = wire::CancelRequest::decode(body)?
                        .req_id
                        .unwrap_or_default();
                    let settings = wire::ApiSettings {
                        read_only: self.settings.read_only,
                        resubmit: self.settings.resubmit,
                        reject_above_rate: Some(self.settings.max_rate.is_some()),
                    };
                    peer.send(
                        110,
                        &wire::Config {
                            req_id,
                            api: Some(wire::Api {
                                settings: Some(settings),
                            }),
                        },
                    );
                }
                6 | 61..=64 | 74..=77 | 92..=95 => {
                    self.account_request(c, id, body)?;
                    shared.note("account-request", format!("{c}:{id}"));
                }
                _ => return Ok(false),
            }
            Ok(true)
        }
    }

    impl FakeTws {
        /// Refuse an order, or the next change of a working one. A 201 comes
        /// with the frames TWS sends around it, for a held leg once its batch is
        /// released (see `Behavior::accept_before_refusal`). Any other code
        /// answers at once and alone.
        pub fn refuse_next(&self, client: i32, id: i32, code: i32, under_zero: bool) {
            self.shared
                .trading
                .lock()
                .unwrap()
                .refuse
                .insert((client, id), (code, under_zero));
        }
        /// orders.md, Orders TWS never acknowledges. The new order draws no
        /// frame. Only the connection that sent it lists it, as `ApiPending`,
        /// until `Step::Acknowledge` or a cancel.
        pub fn ignore_next(&self, client: i32, id: i32) {
            self.shared
                .trading
                .lock()
                .unwrap()
                .ignore
                .insert((client, id));
        }
        pub fn configure_trading(&self, change: impl FnOnce(&mut Settings)) {
            change(&mut self.shared.trading.lock().unwrap().settings)
        }
        /// Same listening endpoint, fresh login. A different account list must
        /// never expose the previous login's data.
        pub fn restart(&self, accounts: &[&str]) {
            let mut g = self.shared.trading.lock().unwrap();
            g.disconnect();
            g.outage = false;
            g.announced = false;
            g.pending.clear();
            g.held_cancels.clear();
            g.unacknowledged.clear();
            g.requests.clear();
            // orders.md, Orders across a TWS restart.
            let b = g.settings.behavior.clone();
            g.orders
                .retain(|_, o| o.terms.transmit || b.keep_held_on_restart);
            if b.forget_spent_ids_on_restart {
                g.next.clear();
                for (c, id) in g.orders.keys().copied().collect::<Vec<_>>() {
                    g.raise(c, id)
                }
            }
            if accounts != g.settings.accounts {
                g.orders.clear();
                g.trades.clear();
                g.opening.clear();
                g.scripts.clear();
                g.refuse.clear();
                g.ignore.clear();
                g.settings.accounts = accounts.iter().map(|s| s.to_string()).collect();
                g.accounts = Accounts::default();
                g.next.clear();
            } else if !g.settings.retain_flat_on_restart {
                g.accounts.positions.retain(|_, p| p.quantity != 0.);
            }
        }
    }

    // accounts.md, Flat position sends "0", Unset PnL figures are omitted,
    // and Exchange on positions, executions and order echoes.
    #[derive(Default, Clone)]
    pub struct Holding {
        pub contract: wire::Contract,
        pub quantity: f64,
        pub cost: f64,
        pub price: f64,
        pub realized: Option<f64>,
        pub daily: Option<f64>,
    }
    impl Holding {
        fn unrealized(&self) -> Option<f64> {
            (self.quantity != 0.).then_some(
                self.quantity * (self.price * self.contract.multiplier.unwrap_or(1.) - self.cost),
            )
        }
        fn value(&self) -> f64 {
            self.quantity * self.price * self.contract.multiplier.unwrap_or(1.)
        }
    }

    type ValueKey = (String, String, String, bool);
    #[derive(Default)]
    struct Accounts {
        positions: BTreeMap<(String, i32), Holding>,
        values: BTreeMap<ValueKey, String>,
        pnl: BTreeMap<String, wire::Pnl>,
    }

    impl FakeTws {
        /// State what is held now, whatever the fills so far add up to: shares
        /// sold or bought elsewhere. Later fills count from here.
        pub fn position(&self, account: &str, holding: Holding) {
            let mut g = self.shared.trading.lock().unwrap();
            let key = (
                account.into(),
                holding.contract.con_id.expect("position needs conid"),
            );
            let counted = g.trades.len();
            g.opening.insert(key.clone(), (holding.clone(), counted));
            g.accounts.positions.insert(key.clone(), holding);
            g.publish_position(&key);
        }
        pub fn account_value(
            &self,
            account: &str,
            key: &str,
            currency: &str,
            value: &str,
            ledger: bool,
        ) {
            let mut g = self.shared.trading.lock().unwrap();
            let row = (account.into(), key.into(), currency.into(), ledger);
            g.accounts.values.insert(row.clone(), value.into());
            if !g.outage {
                for peer in g.peers.values() {
                    for (&(kind, _), sub) in &peer.streams {
                        g.send_value(peer, kind, sub, &row, value);
                    }
                }
            }
        }
        pub fn pnl(
            &self,
            account: &str,
            daily: Option<f64>,
            unrealized: Option<f64>,
            realized: Option<f64>,
        ) {
            let mut g = self.shared.trading.lock().unwrap();
            g.accounts.pnl.insert(
                account.into(),
                wire::Pnl {
                    req_id: 0,
                    daily,
                    unrealized,
                    realized,
                },
            );
            if !g.outage {
                for peer in g.peers.values() {
                    for (&(kind, _), sub) in &peer.streams {
                        if kind == 92 && sub.account == account {
                            g.send_pnl(peer, sub, false)
                        }
                    }
                }
            }
        }
    }

    impl Gateway {
        fn account_request(&mut self, c: i32, kind: i32, body: &[u8]) -> std::io::Result<()> {
            let peer = self.peers.get_mut(&c).unwrap();
            let sub = match kind {
                6 => {
                    let req = wire::Subscribe::decode(body)?;
                    if !req.subscribe {
                        if peer.streams.remove(&(6, 0)).is_some() {
                            peer.error(
                                -1,
                                2100,
                                "API client has been unsubscribed from account data.",
                            )
                        }
                        return Ok(());
                    }
                    // accounts.md, A second reqAccountUpdates ... draws no reply.
                    if let Some(old) = peer.streams.get(&(6, 0))
                        && (!self.settings.switch_account || old.account == req.account)
                    {
                        return Ok(());
                    }
                    wire::Scoped {
                        account: req.account,
                        ..Default::default()
                    }
                }
                63 | 64 | 75 | 77 | 93 | 95 => {
                    let id = wire::CancelRequest::decode(body)?
                        .req_id
                        .unwrap_or_default();
                    peer.streams
                        .remove(&(if kind == 64 { 61 } else { kind - 1 }, id));
                    return Ok(());
                }
                74 if self.outage && self.settings.behavior.refuse_multi_during_cut => {
                    peer.error(
                        wire::Scoped::decode(body)?.req_id,
                        2151,
                        "Positions info is not available yet.",
                    );
                    return Ok(());
                }
                61 if self.outage => {
                    peer.error(-1, 2151, "Positions info is not available yet.");
                    return Ok(());
                }
                _ => wire::Scoped::decode(body)?,
            };
            if self.outage {
                peer.awaiting.insert((kind, sub.req_id));
            }
            peer.streams.insert((kind, sub.req_id), sub.clone());
            if !self.outage {
                self.snapshot(&self.peers[&c], kind, &sub, true)
            }
            Ok(())
        }
        // protocol.md, End markers come after the initial dump only.
        fn snapshot(&self, peer: &Peer, kind: i32, sub: &wire::Scoped, initial: bool) {
            if matches!(kind, 6 | 62 | 76) {
                for (row, value) in &self.accounts.values {
                    self.send_value(peer, kind, sub, row, value)
                }
            }
            if matches!(kind, 6 | 61 | 74 | 94) {
                for (key, p) in &self.accounts.positions {
                    self.send_position(peer, kind, sub, key, p, initial)
                }
            }
            if kind == 92 {
                self.send_pnl(peer, sub, true)
            }
            if !initial {
                return;
            }
            let end = wire::CancelRequest {
                req_id: Some(sub.req_id),
            };
            match kind {
                6 => {
                    peer.send(
                        8,
                        &wire::Text {
                            value: "12:00".into(),
                        },
                    );
                    peer.send(
                        54,
                        &wire::Text {
                            value: sub.account.clone(),
                        },
                    );
                }
                61 => peer.send(62, &wire::Empty {}),
                62 => peer.send(64, &end),
                74 => peer.send(72, &end),
                76 => peer.send(74, &end),
                _ => {}
            }
        }
        fn send_pnl(&self, peer: &Peer, sub: &wire::Scoped, initial: bool) {
            let req_id = sub.req_id;
            if initial && self.settings.zero_pnl_first {
                peer.send(
                    94,
                    &wire::Pnl {
                        req_id,
                        daily: Some(0.),
                        unrealized: Some(0.),
                        realized: Some(0.),
                    },
                );
            }
            if let Some(p) = self.accounts.pnl.get(&sub.account) {
                peer.send(
                    94,
                    &wire::Pnl {
                        req_id,
                        ..p.clone()
                    },
                )
            }
        }
        fn publish_position(&self, key: &(String, i32)) {
            if self.outage {
                return;
            }
            for peer in self.peers.values() {
                for (&(kind, _), sub) in &peer.streams {
                    self.send_position(peer, kind, sub, key, &self.accounts.positions[key], false);
                }
            }
        }
        fn send_position(
            &self,
            peer: &Peer,
            kind: i32,
            sub: &wire::Scoped,
            (account, conid): &(String, i32),
            p: &Holding,
            initial: bool,
        ) {
            if !sub.account.is_empty() && &sub.account != account {
                return;
            }
            let contract = Some(p.contract.clone());
            let quantity = p.quantity.to_string();
            let cost = if p.quantity == 0. { 0. } else { p.cost };
            let account = account.clone();
            let req_id = sub.req_id;
            match kind {
                61 => peer.send(
                    61,
                    &wire::Position {
                        account,
                        contract,
                        quantity,
                        cost,
                    },
                ),
                74 => peer.send(
                    71,
                    &wire::PositionMulti {
                        req_id,
                        account,
                        contract,
                        quantity,
                        cost,
                        model: sub.model.clone(),
                    },
                ),
                6 => peer.send(
                    7,
                    &wire::Portfolio {
                        contract,
                        account,
                        quantity,
                        cost,
                        price: p.price,
                        value: p.value(),
                        unrealized: p.unrealized().unwrap_or_default(),
                        realized: p.realized.unwrap_or_default(),
                    },
                ),
                94 if sub.selector == *conid => {
                    if initial {
                        peer.error(-1, 2150, "Position information is available.")
                    }
                    peer.send(
                        95,
                        &wire::Single {
                            req_id,
                            quantity,
                            daily: p.daily,
                            unrealized: p.unrealized(),
                            realized: p.realized,
                            value: Some(p.value()),
                        },
                    )
                }
                _ => {}
            }
        }
        // accounts.md, ledgerAndNLV and Account summary tag names are exact.
        fn send_value(
            &self,
            peer: &Peer,
            kind: i32,
            sub: &wire::Scoped,
            row: &ValueKey,
            value: &str,
        ) {
            let account = &row.0;
            if kind != 62 && !sub.account.is_empty() && &sub.account != account {
                return;
            }
            let (account, key, currency, ledger) = row.clone();
            let req_id = sub.req_id;
            let value = value.into();
            match kind {
                6 if !ledger
                    || !self.accounts.values.contains_key(&(
                        account.clone(),
                        key.clone(),
                        currency.clone(),
                        false,
                    )) =>
                {
                    peer.send(
                        6,
                        &wire::AccountValue {
                            account,
                            key,
                            currency,
                            value,
                        },
                    )
                }
                62 if (sub.account == "All" || sub.account == account)
                    && sub.model.split(',').any(|tag| {
                        if ledger {
                            tag == "$LEDGER:ALL" || tag == format!("$LEDGER:{currency}")
                        } else {
                            tag == key
                        }
                    }) =>
                {
                    peer.send(
                        63,
                        &wire::Summary {
                            req_id,
                            account,
                            tag: key,
                            currency,
                            value,
                        },
                    )
                }
                76 if sub.selector == 0 || ledger => {
                    let key = if ledger && self.settings.ledger_prefix {
                        format!("$LEDGER-{key}")
                    } else {
                        key
                    };
                    peer.send(
                        73,
                        &wire::AccountMulti {
                            req_id,
                            account,
                            model: sub.model.clone(),
                            key,
                            value,
                            currency,
                        },
                    );
                }
                _ => {}
            }
        }
    }

    type Key = (i32, i32);

    #[derive(Clone, Copy, Default, PartialEq)]
    pub enum Preview {
        #[default]
        WarningThenMargins,
        MarginsOnly,
        WarningOnly,
        Reject,
        Silent,
    }
    #[derive(Clone, Copy, Default, PartialEq)]
    pub enum PartialEntry {
        #[default]
        Scale,
        Wait,
        FullSize,
    }
    #[derive(Clone, Copy, Default, PartialEq)]
    pub enum OcaFill {
        #[default]
        Reduce,
        Cancel,
        LeaveWorking,
    }
    /// A new order that joins a group after another member began to fill.
    #[derive(Clone, Copy, Default, PartialEq)]
    pub enum LateJoin {
        #[default]
        FullSize,
        /// Cut by the share of the group that is already done.
        Reduce,
        Refuse,
    }
    pub type ReplySwitch = fn(i32, Vec<u8>) -> Vec<(i32, Vec<u8>)>;

    /// Alternatives for cases the paper captures did not settle. These are test
    /// inputs, not claims about what will happen on a live account.
    #[derive(Clone)]
    pub struct Behavior {
        pub preview: Preview,
        pub named_fractional_modify: bool,
        pub repeat_exercise_id: bool,
        /// Further unprobed wire variants (e.g. tags on later builds,
        /// missing replies, a late end marker). Installed at connect.
        /// Returns zero or more (message id, protobuf body) pairs.
        pub replies: Option<ReplySwitch>,
        pub keep_held_on_restart: bool,
        pub forget_spent_ids_on_restart: bool,
        pub history_raises_session_id: bool,
        pub send_id_after_list: bool,
        pub preserve_child_groups: bool,
        pub enlarge_small_children: bool,
        pub partial_entry: PartialEntry,
        pub type_two: OcaFill,
        pub type_three: OcaFill,
        pub zero_completed_ids: bool,
        pub omit_completed: bool,
        pub pending_cancel: bool,
        pub reject_unknown_account: bool,
        pub keep_unknown_account: bool,
        pub strip_reference: bool,
        pub allow_orphan: bool,
        pub drop_held_replies: bool,
        pub resume_after_loss: bool,
        pub replay_open: bool,
        pub shared_pending_notice: bool,
        pub silent_loss: bool,
        pub refuse_multi_during_cut: bool,
        pub delay_commissions: bool,
        pub week_of_trades: bool,
        pub legs_first: bool,
        pub deny_trailing_pair: bool,
        pub reject_reconnected_modify: bool,
        /// orders.md, Order rejected with 201. Both were captured: `Inactive`
        /// at once, or `PreSubmitted` first as if the order had been accepted.
        pub accept_before_refusal: bool,
        /// orders.md, Refused modifies: a size equal to the filled quantity
        /// drew 434 under the order id (MSFT) or 355 under id 0 (F).
        pub equal_size_unnamed: bool,
        /// orders.md, Orders TWS names in 1104: an order sent after the 1100
        /// was created at the restore once and refused once, for unknown
        /// reasons. Unset follows the resubmit setting.
        pub create_after_notice: Option<bool>,
        /// Whether a cancel sent into an outage takes effect after its
        /// connection went was not probed. By default it does.
        pub lose_cancel_with_client: bool,
        /// Cancelling an unfilled entry cancels its children (captured). For a
        /// partly filled one it was not probed. True leaves the exits of the
        /// filled shares working.
        pub keep_exits_of_partial_entry: bool,
        pub late_join: LateJoin,
        /// Working orders per account, contract and side, all clients together.
        /// IBKR documents 15. How it words the refusal was not captured.
        pub order_limit: Option<usize>,
    }
    impl Default for Behavior {
        fn default() -> Self {
            Self {
                preview: Preview::default(),
                named_fractional_modify: false,
                repeat_exercise_id: false,
                replies: None,
                keep_held_on_restart: false,
                forget_spent_ids_on_restart: false,
                history_raises_session_id: false,
                send_id_after_list: false,
                preserve_child_groups: false,
                enlarge_small_children: false,
                partial_entry: PartialEntry::default(),
                type_two: OcaFill::default(),
                type_three: OcaFill::default(),
                zero_completed_ids: false,
                omit_completed: false,
                pending_cancel: false,
                reject_unknown_account: false,
                keep_unknown_account: false,
                strip_reference: false,
                allow_orphan: false,
                drop_held_replies: false,
                resume_after_loss: false,
                replay_open: false,
                shared_pending_notice: false,
                silent_loss: false,
                refuse_multi_during_cut: false,
                delay_commissions: false,
                week_of_trades: false,
                legs_first: false,
                deny_trailing_pair: false,
                reject_reconnected_modify: false,
                accept_before_refusal: false,
                equal_size_unnamed: false,
                create_after_notice: None,
                lose_cancel_with_client: false,
                keep_exits_of_partial_entry: false,
                late_join: LateJoin::default(),
                order_limit: Some(15),
            }
        }
    }

    /// A notice that refuses a request, and the id it comes under.
    struct Refusal {
        under: i32,
        code: i32,
        text: String,
    }

    #[derive(Clone)]
    struct Ticket {
        contract: wire::Contract,
        terms: wire::Terms,
        /// What the order may trade in all, as the Gateway echoes it.
        total: f64,
        /// The quantity its sender asked for, before the entry scaled it
        /// and its group reduced it.
        requested: f64,
        /// Shares its OCA group took off.
        reduced: f64,
        filled: f64,
        average: Option<f64>,
        last: Option<f64>,
        fees: Option<f64>,
        status: &'static str,
        why: &'static str,
        finished: Option<i64>,
        exercise: bool,
        by_trader: bool,
    }
    impl Ticket {
        fn working(&self) -> bool {
            self.finished.is_none() && self.terms.transmit
        }
        /// A cancel is in flight. Fills may still beat it, nothing else ends it.
        fn cancelling(&self) -> bool {
            self.status == "PendingCancel"
        }
        // orders.md, Bracket child quantity follows the parent. How children
        // follow a partial fill was not probed (`PartialEntry`). The size always
        // comes from the whole request, so changes and later fills agree.
        fn resize(&mut self, b: &Behavior, parent: Option<&Ticket>) {
            let base = parent.map_or(self.requested, |p| {
                let whole = if b.enlarge_small_children {
                    p.total
                } else {
                    self.requested.min(p.total)
                };
                let full = match b.partial_entry {
                    PartialEntry::Scale => p.filled == 0.,
                    PartialEntry::Wait => p.filled == 0. || p.fills_on(),
                    PartialEntry::FullSize => true,
                };
                if full {
                    whole
                } else {
                    (whole * p.filled / p.total).floor()
                }
            });
            self.total = (base - self.reduced).max(self.filled);
        }
        fn fills_on(&self) -> bool {
            self.finished.is_none() && self.remaining() > 0.
        }
        /// A child waits until its entry has filled, or has nothing to exit yet.
        fn waits(&self, b: &Behavior, parent: Option<&Ticket>) -> bool {
            self.terms.parent != 0
                && (self.remaining() <= 0.
                    || parent.is_none_or(|p| {
                        p.filled == 0. || (b.partial_entry == PartialEntry::Wait && p.fills_on())
                    }))
        }
        fn remaining(&self) -> f64 {
            self.total - self.filled
        }
        fn open(&self, mut state: wire::State) -> wire::Open {
            state.status = self.status.into();
            let mut order = self.terms.clone();
            order.quantity = self.total.to_string();
            order.filled = self.filled.to_string();
            wire::Open {
                id: order.id,
                contract: Some(self.contract.clone()),
                order: Some(order),
                state: Some(state),
            }
        }
        fn state(&self) -> wire::State {
            wire::State {
                fee: self.fees,
                fee_currency: if self.fees.is_some() {
                    "USD".into()
                } else {
                    String::new()
                },
                ..Default::default()
            }
        }
        fn status(&self) -> wire::Status {
            let t = &self.terms;
            wire::Status {
                id: t.id,
                status: self.status.into(),
                filled: self.filled.to_string(),
                remaining: self.remaining().to_string(),
                average: self.average,
                perm: t.perm,
                parent: t.parent,
                last: self.last,
                client: t.client,
                why: self.why.into(),
            }
        }
        fn echo(&self, p: &Peer) {
            p.send(5, &self.open(self.state()));
            p.send(3, &self.status());
        }
        fn activate(&mut self, waiting: bool) {
            let trigger = matches!(
                self.terms.kind.as_str(),
                "STP" | "STP LMT" | "TRAIL" | "TRAIL LIMIT"
            );
            self.terms.transmit = true;
            if self.cancelling() {
                return;
            }
            self.why = match (waiting, trigger) {
                (true, true) => "child,trigger",
                (true, false) => "child",
                (false, true) => "trigger",
                _ => "",
            };
            self.status = if waiting || trigger || self.terms.deactivate || self.exercise {
                "PreSubmitted"
            } else {
                "Submitted"
            };
        }
        // orders.md, What-if answer frames. No status or end marker, even
        // for a refusal. The first commission of zero isn't an estimate.
        fn preview(&self, p: &Peer, mode: Preview) {
            if mode == Preview::Silent {
                return;
            }
            if mode != Preview::MarginsOnly
                && (self.terms.kind == "LMT" || mode == Preview::WarningOnly)
            {
                let warning = wire::State {
                    warning: "If your order is not immediately executable, the limit price may be capped.".into(),
                    fee: Some(0.),
                    ..Default::default()
                };
                p.send(5, &self.open(warning));
            }
            if mode == Preview::WarningOnly {
                return;
            }
            let mut state = wire::State {
                init: Some(1000.),
                maint: Some(800.),
                equity: Some(10000.),
                init_change: Some(100.),
                maint_change: Some(80.),
                equity_change: Some(-1.),
                init_after: Some(1100.),
                maint_after: Some(880.),
                equity_after: Some(9999.),
                ext_init: Some(1200.),
                ext_maint: Some(900.),
                ext_equity: Some(10000.),
                ext_init_change: Some(120.),
                ext_maint_change: Some(90.),
                ext_equity_change: Some(-1.),
                ext_init_after: Some(1320.),
                ext_maint_after: Some(990.),
                ext_equity_after: Some(9999.),
                margin_currency: "CAD".into(),
                ..Default::default()
            };
            if mode == Preview::Reject {
                state.suggested = "1".into()
            } else {
                state.fee = Some(1.00003);
                state.fee_currency = "USD".into()
            }
            p.send(5, &self.open(state));
            if mode == Preview::Reject {
                p.error(
                    self.terms.id,
                    201,
                    "Order rejected - reason:Insufficient margin",
                )
            }
        }
    }

    impl Gateway {
        fn raise(&mut self, c: i32, id: i32) {
            let floor = self.floor(c).max(id.saturating_add(1));
            self.next.insert(c, floor);
        }
        // orders.md, Order ids are per client id, What-if order ids, and
        // Refused modifies leave the order working. Validate before replacing.
        fn place(&mut self, c: i32, request: wire::Place, exercise: bool, now: i64) {
            let id = request.id;
            let key = (c, id);
            let known = self.orders.contains_key(&key);
            if self.settings.behavior.repeat_exercise_id
                && (self.orders.get(&key)).is_some_and(|o| o.exercise && o.working())
            {
                return;
            }
            let modify = self.orders.get(&key).is_some_and(Ticket::working);
            let ticket = match self.prepare(c, request, exercise) {
                Ok(ticket) => ticket,
                Err(refusal) => {
                    // A Gateway with resubmission enabled can create an order
                    // even after the placing application's socket has closed.
                    if let Some(peer) = self.peers.get(&c) {
                        let order = self.orders.get(&key);
                        // orders.md, Refused modifies leave the order working: a
                        // 201 comes between echoes of the old terms, others alone.
                        let echo = |times| {
                            if modify && refusal.code == 201 {
                                (0..times).for_each(|_| order.unwrap().echo(peer))
                            }
                        };
                        echo(1);
                        peer.error(refusal.under, refusal.code, &refusal.text);
                        echo(2);
                    }
                    // orders.md, Order rejections outside the 200-399 band: an
                    // id sent again after its refusal draws 103.
                    if !known && id > 0 {
                        self.raise(c, id)
                    }
                    return;
                }
            };
            if !exercise || !self.settings.behavior.repeat_exercise_id {
                self.raise(c, id)
            }
            let peer = self.peers.get_mut(&c);
            if ticket.terms.what_if {
                if let Some(peer) = peer {
                    ticket.preview(peer, self.settings.behavior.preview)
                }
                return;
            }
            if let Some(peer) = peer {
                peer.placed.insert(id);
            }
            if !known && self.ignore.remove(&key) {
                self.unacknowledged.insert(key, ticket);
                return;
            }
            let release = ticket.terms.transmit;
            self.orders.insert(key, ticket);
            if modify {
                let parent = self.parent_of(&self.orders[&key]).cloned();
                let order = self.orders.get_mut(&key).unwrap();
                order.activate(order.waits(&self.settings.behavior, parent.as_ref()));
                if let Some(peer) = self.peers.get(&c) {
                    (0..3).for_each(|_| order.echo(peer))
                }
            } else if release {
                self.release(key, now)
            }
        }
        fn parent_of(&self, o: &Ticket) -> Option<&Ticket> {
            self.orders
                .get(&(o.terms.client, o.terms.parent))
                .filter(|_| o.terms.parent != 0)
        }
        /// The order as it would stand, or the notice that refuses it. Rules
        /// that TWS answers with 201 wait for the release (`objection`).
        fn prepare(
            &mut self,
            c: i32,
            request: wire::Place,
            exercise: bool,
        ) -> Result<Ticket, Refusal> {
            let id = request.id;
            let key = (c, id);
            let mut t = request.order.unwrap_or_default();
            let mut contract = request.contract.unwrap_or_default();
            let old = self.orders.get(&key);
            let b = &self.settings.behavior;
            let refuse = |under, code, text: &str| {
                Err(Refusal {
                    under,
                    code,
                    text: text.into(),
                })
            };
            if id == 0 {
                return refuse(id, 10149, "Invalid order id: 0");
            }
            if (old.is_none() || t.what_if) && id < self.floor(c) {
                return refuse(id, 103, &format!("Duplicate order id: {id}"));
            }
            // orders.md, Refused modifies (Valid modify after a cancel): 104
            // also while the cancel is still in flight.
            if old.is_some_and(|o| o.finished.is_some() || o.cancelling()) {
                return refuse(id, 104, "Cannot modify a filled order.");
            }
            if let Some(&(code, zero)) = self.refuse.get(&key)
                && (code != 201 || t.what_if || old.is_some_and(Ticket::working))
            {
                self.refuse.remove(&key);
                return refuse(if zero { 0 } else { id }, code, "Order refused");
            }
            if !self.settings.accounts.contains(&t.account) {
                if b.reject_unknown_account {
                    return refuse(id, 321, "Unknown account");
                }
                if !b.keep_unknown_account {
                    t.account = self.settings.accounts.first().cloned().unwrap_or_default()
                }
            }
            t.client = c;
            t.id = id;
            if b.strip_reference {
                t.reference.clear()
            }
            if t.oca == 0 {
                t.oca = 3
            }
            if contract.sec_type.as_deref() == Some("BAG") {
                combo_echo(&mut contract);
            } else if contract.con_id.unwrap_or_default() == 0
                && let Some(stock) = find(&contract).first()
            {
                contract.con_id = Some(stock.con_id);
            }
            let qty = t.quantity.parse::<f64>().unwrap_or_default();
            if !qty.is_finite() || qty <= 0. {
                return refuse(id, 321, "Invalid quantity");
            }
            // orders.md, Refused modifies leave the order working. A
            // fractional change can be refused under 0, unlike a new order.
            if qty.fract() != 0. && contract.sec_type.as_deref() == Some("FUT") {
                return refuse(
                    if old.is_some() { 0 } else { id },
                    10318,
                    "This order doesn't support fractional quantity trading",
                );
            }
            if contract.sec_type.as_deref() == Some("STK") {
                if qty.fract() != 0. && old.is_some() {
                    return refuse(
                        if b.named_fractional_modify { id } else { 0 },
                        10242,
                        "Fractional-sized order cannot be modified via API.",
                    );
                }
                if t.cash.is_some() {
                    return refuse(id, 10244, "Cash quantity cannot be used");
                }
                if qty.fract() != 0. {
                    return refuse(id, 10243, "Fractional order cannot be placed via API");
                }
            }
            if t.kind == "TRAIL LIMIT" && t.limit.is_some() && t.offset.is_some() {
                return refuse(
                    id,
                    321,
                    "You must specify one value: limit price or limit price offset value",
                );
            }
            if let Some(o) = old {
                if o.terms.action != t.action
                    || o.contract != contract
                    || t.account != o.terms.account
                    || (b.reject_reconnected_modify
                        && !self.peers.get(&c).is_some_and(|p| p.placed.contains(&id)))
                {
                    return refuse(
                        id,
                        105,
                        "Order being modified does not match original order.",
                    );
                }
                // orders.md, Refused modifies: BAC, F and MSFT, partly filled.
                if qty < o.filled || (qty == o.filled && b.equal_size_unnamed) {
                    return refuse(0, 355, "Order size does not conform to market rule.");
                }
                if qty == o.filled {
                    return refuse(id, 434, "The order size cannot be zero.");
                }
                if t.kind.starts_with("TRAIL")
                    && t.trail != o.terms.trail
                    && t.aux == o.terms.aux
                    && t.percent == o.terms.percent
                {
                    return refuse(
                        id,
                        10067,
                        "Stop price must be changed together with the trailing amount for a trailing order",
                    );
                }
            }
            // orders.md, Bracket children get an OCA group.
            let parent = self.orders.get(&(c, t.parent)).filter(|_| t.parent != 0);
            if let Some(parent) = parent {
                t.parent_perm = parent.terms.perm;
                if !b.preserve_child_groups || t.group.is_empty() {
                    t.group = t.parent_perm.to_string();
                    t.oca = 3
                }
            } else if t.parent != 0 && !b.allow_orphan {
                return refuse(id, 135, "Can't find order with id");
            }
            if !t.group.is_empty() && b.deny_trailing_pair && t.kind.starts_with("TRAIL") {
                return refuse(id, 321, "Trailing order in OCA group");
            }
            if old.is_some_and(|o| {
                o.working()
                    && !t.group.is_empty()
                    && o.terms.group == t.group
                    && o.terms.oca != t.oca
            }) {
                return refuse(id, 10327, "OCA group type revision is not allowed.");
            }
            let mut ticket = if let Some(o) = old {
                t.perm = o.terms.perm;
                if o.working() {
                    t.transmit = true
                }
                Ticket {
                    terms: t,
                    ..o.clone()
                }
            } else {
                self.perm += 1;
                t.perm = self.perm;
                Ticket {
                    terms: t,
                    contract,
                    total: 0.,
                    requested: 0.,
                    reduced: 0.,
                    filled: 0.,
                    average: None,
                    last: None,
                    fees: None,
                    status: "PreSubmitted",
                    why: "",
                    finished: None,
                    exercise,
                    by_trader: false,
                }
            };
            // A change that repeats the echoed quantity leaves the size alone.
            // Any other one is a new plan, and forgets what the group took off.
            if qty != ticket.total {
                ticket.requested = qty;
                ticket.reduced = 0.;
            }
            ticket.resize(b, parent);
            Ok(ticket)
        }
        // Linked orders, a repeated id, and order id 0. An unrelated transmit
        // must never expose or release a held order. The entry goes first, since
        // its legs depend on what became of it.
        fn release(&mut self, key: Key, now: i64) {
            let (c, id) = key;
            let parent = self.orders[&key].terms.parent;
            let root = if parent == 0 { id } else { parent };
            let mut legs = self
                .orders
                .range((c, i32::MIN)..=(c, i32::MAX))
                .filter(|(k, o)| {
                    k.1 == id
                        || (o.finished.is_none()
                            && !o.terms.transmit
                            && (k.1 == root || o.terms.parent == root))
                })
                .map(|(k, _)| k.1)
                .collect::<Vec<_>>();
            legs.sort_by_key(|&n| (n != root, n));
            for n in legs {
                self.open((c, n), now)
            }
        }
        /// Put one order at work, or refuse it with 201.
        fn open(&mut self, key: Key, now: i64) {
            let b = &self.settings.behavior;
            let first = b.accept_before_refusal;
            if let Some((code, zero)) = self.refuse.remove(&key) {
                return self.reject(key, code, zero, "Order refused", now, first);
            }
            let order = &self.orders[&key];
            if let Some(reason) = self.objection(key, order) {
                return self.reject(key, 201, false, reason, now, first);
            }
            let parent = self.parent_of(order).cloned();
            let left = self.group_left(key, order);
            let order = self.orders.get_mut(&key).unwrap();
            order.resize(b, parent.as_ref());
            if b.late_join == LateJoin::Reduce {
                order.reduced = order.total - (order.total * left).floor();
                order.resize(b, parent.as_ref());
            }
            order.activate(order.waits(b, parent.as_ref()));
            let Some(peer) = self.peers.get(&key.0) else {
                return;
            };
            if order.exercise {
                peer.error(
                    key.1,
                    10349,
                    "Order time in force was set to DAY according to order preset.",
                )
            }
            if order.status == "Submitted" {
                order.status = "PreSubmitted";
                order.echo(peer);
                order.status = "Submitted";
            }
            order.echo(peer);
        }
        /// The other transmitted orders of the same OCA group.
        fn partners<'a>(&'a self, key: Key, o: &'a Ticket) -> impl Iterator<Item = &'a Ticket> {
            self.orders.iter().filter_map(move |(&k, other)| {
                (k != key
                    && other.terms.transmit
                    && !o.terms.group.is_empty()
                    && other.terms.group == o.terms.group
                    && other.terms.account == o.terms.account)
                    .then_some(other)
            })
        }
        /// How much of the group is still open, 1 before any member filled.
        fn group_left(&self, key: Key, o: &Ticket) -> f64 {
            self.partners(key, o)
                .filter(|p| p.working() && p.filled > 0.)
                .map(|p| p.remaining() / (p.total + p.reduced))
                .fold(1., f64::min)
        }
        /// Why TWS refuses a released order with 201, if it does.
        fn objection(&self, key: Key, o: &Ticket) -> Option<&'static str> {
            if o.exercise {
                return None;
            }
            // orders.md, Order rejected with 201: Child orders.
            if let Some(end) = self.parent_of(o).filter(|p| p.finished.is_some()) {
                return Some(if end.status == "Filled" {
                    "Parent order is being cancelled."
                } else {
                    "Unable to find parent order."
                });
            }
            let b = &self.settings.behavior;
            if self.partners(key, o).any(|p| p.status == "Filled")
                || (b.late_join == LateJoin::Refuse && self.group_left(key, o) < 1.)
            {
                return Some("OCA group is already filled");
            }
            if self
                .partners(key, o)
                .any(|p| p.working() && p.terms.oca != o.terms.oca)
            {
                return Some("OCA handling method mismatch.");
            }
            let same = |p: &Ticket| {
                p.working()
                    && !p.exercise
                    && p.terms.account == o.terms.account
                    && p.terms.action == o.terms.action
                    && p.contract.con_id == o.contract.con_id
                    && p.contract.legs_description == o.contract.legs_description
            };
            let count = self
                .orders
                .iter()
                .filter(|&(&k, p)| k != key && same(p))
                .count();
            b.order_limit
                .is_some_and(|limit| count >= limit)
                .then_some("Too many working orders on this side of the contract")
        }
        // orders.md, Order rejected with 201: the 201 always comes between
        // frames, and the completed list then reads `Cancelled`.
        fn reject(
            &mut self,
            key: Key,
            code: i32,
            unnamed: bool,
            reason: &str,
            now: i64,
            accepted_first: bool,
        ) {
            let peer = self.peers.get(&key.0).filter(|_| !self.outage);
            let o = self.orders.get_mut(&key).unwrap();
            o.terms.transmit = true;
            o.why = "";
            if accepted_first {
                o.status = "PreSubmitted";
                o.echo_if(peer);
            }
            o.status = "Inactive";
            o.echo_if(peer);
            if let Some(peer) = peer {
                peer.error(
                    if unnamed { 0 } else { key.1 },
                    code,
                    &format!("Order rejected - reason:{reason}"),
                )
            }
            o.echo_if(peer);
            o.status = "Cancelled";
            o.finished = Some(now);
        }

        // orders.md, Open-order list replies and reqAllOpenOrders raises
        // the caller's next valid order id. A listing isn't a subscription.
        fn list(&mut self, c: i32, all: bool) {
            let peer = &self.peers[&c];
            let mut highest = None;
            for (&(client, id), o) in self.orders.iter().rev() {
                if o.working() && !o.exercise && (all || client == c) {
                    o.echo(peer);
                    highest = Some(highest.unwrap_or(0).max(id));
                }
            }
            // orders.md, Orders TWS never acknowledges: a status alone, directly
            // before the end marker, on the sending connection only.
            for (&(client, id), o) in &self.unacknowledged {
                if client == c && peer.placed.contains(&id) {
                    peer.send(
                        3,
                        &wire::Status {
                            id,
                            client,
                            status: "ApiPending".into(),
                            filled: "0".into(),
                            remaining: o.remaining().to_string(),
                            ..Default::default()
                        },
                    )
                }
            }
            peer.send(53, &wire::Empty {});
            if let Some(id) = highest {
                self.raise(c, id);
                if self.settings.behavior.send_id_after_list {
                    self.peers[&c].send(
                        NEXT_VALID_ID,
                        &wire::NextValidId {
                            order_id: Some(self.floor(c)),
                        },
                    )
                }
            }
        }
        // orders.md, Completed order ids can be 0 and totalQuantity is
        // the unfilled quantity. A discarded held leg never appears.
        fn completed(&mut self, c: i32, api_only: bool, now: i64) {
            let peer = self.peers.get_mut(&c).unwrap();
            let b = &self.settings.behavior;
            if !self.outage && !b.omit_completed {
                for o in self.orders.values() {
                    let Some(end) = o.finished else { continue };
                    if local_days(end) != local_days(now)
                        || !o.terms.transmit
                        || o.exercise
                        || (api_only && o.terms.client == 0)
                    {
                        continue;
                    }
                    let mut t = o.terms.clone();
                    t.quantity = o.remaining().to_string();
                    t.filled = o.filled.to_string();
                    if b.zero_completed_ids {
                        t.id = 0;
                        t.client = 0
                    }
                    if b.history_raises_session_id {
                        peer.session_floor = peer.session_floor.max(t.id.saturating_add(1));
                    }
                    let state = wire::State {
                        status: o.status.into(),
                        completed_time: clock_string(end),
                        completed_status: if o.status == "Cancelled" && o.by_trader {
                            "Cancelled by Trader"
                        } else {
                            o.status
                        }
                        .into(),
                        ..o.state()
                    };
                    peer.send(
                        101,
                        &wire::Completed {
                            contract: Some(o.contract.clone()),
                            order: Some(t),
                            state: Some(state),
                        },
                    );
                }
            }
            peer.send(102, &wire::Empty {});
        }

        // orders.md, Cancel refusals, Held orders: listings, cancel sequence, and
        // 161 after a discard, and a cancel while one is in flight. The sender
        // may be gone when a cancel held through an outage is carried out.
        fn cancel(&mut self, key: Key, now: i64) {
            let id = key.1;
            let peer = self.peers.get(&key.0);
            let tell = |code, text: &str| {
                if let Some(peer) = peer {
                    peer.error(id, code, text)
                }
            };
            let Some(o) = self.orders.get_mut(&key) else {
                return tell(
                    10147,
                    &format!("OrderId {id} that needs to be cancelled is not found."),
                );
            };
            if o.finished.is_some() || o.cancelling() {
                return tell(
                    10148,
                    &format!(
                        "OrderId {id} that needs to be cancelled cannot be cancelled, state: {}.",
                        o.status
                    ),
                );
            }
            if !o.terms.transmit {
                o.status = "Cancelled";
                o.finished = Some(now);
                if let Some(peer) = peer {
                    peer.send(3, &o.status());
                }
                tell(202, "Order Canceled - reason:Order was discarded.");
                tell(
                    161,
                    "Cancel attempted when order is not in a cancellable state.",
                );
                return;
            }
            self.end(key, now, self.settings.behavior.pending_cancel, true)
        }
        /// End a working order with its children and its OCA group.
        fn end(&mut self, key: Key, now: i64, pending: bool, by_trader: bool) {
            let ending = &self.orders[&key];
            assert!(ending.working(), "order {} is not working", key.1);
            let group = ending.terms.group.clone();
            let account = ending.terms.account.clone();
            for (&k, order) in &mut self.orders {
                if order.working()
                    && (k == key
                        || (!group.is_empty()
                            && order.terms.account == account
                            && order.terms.group == group))
                {
                    let peer = self.peers.get(&k.0).filter(|_| !self.outage);
                    order.cancel(peer, now, pending, by_trader)
                }
            }
            let kept = self.settings.behavior.keep_exits_of_partial_entry;
            if kept && self.orders[&key].filled > 0. {
                self.refresh_children(key)
            } else {
                self.cancel_children(key, now, pending, by_trader)
            }
        }
        fn cancel_children(&mut self, key: Key, now: i64, pending: bool, by_trader: bool) {
            let peer = self.peers.get(&key.0).filter(|_| !self.outage);
            for (k, order) in &mut self.orders {
                if k.0 == key.0 && order.terms.parent == key.1 && order.working() {
                    order.cancel(peer, now, pending, by_trader)
                }
            }
        }
        /// Fit the exits to an entry that has stopped buying.
        fn refresh_children(&mut self, key: Key) {
            let parent = self.orders[&key].clone();
            let b = &self.settings.behavior;
            let peer = self.peers.get(&key.0).filter(|_| !self.outage);
            for (k, order) in &mut self.orders {
                if k.0 == key.0 && order.terms.parent == key.1 && order.working() {
                    order.resize(b, Some(&parent));
                    order.activate(order.waits(b, Some(&parent)));
                    order.echo_if(peer);
                }
            }
        }
    }

    impl Ticket {
        fn cancel(&mut self, peer: Option<&Peer>, now: i64, pending: bool, by_trader: bool) {
            if pending && self.cancelling() {
                return;
            }
            self.by_trader = by_trader;
            self.status = "PendingCancel";
            self.echo_if(peer);
            if !pending {
                self.finish_cancel(peer, now)
            }
        }
        fn finish_cancel(&mut self, peer: Option<&Peer>, now: i64) {
            self.status = "Cancelled";
            self.finished = Some(now);
            self.why = "";
            if let Some(p) = peer {
                p.send(3, &self.status());
                p.error(self.terms.id, 202, "Order Canceled - reason:");
            }
        }
    }

    // orders.md, Combo (BAG) identity and echo.
    fn combo_echo(contract: &mut wire::Contract) {
        let exchange = contract.exchange.as_deref().unwrap_or("SMART");
        contract.con_id = Some(match exchange {
            "CME" => 16472979,
            "CBOE" => 14442663,
            "NYMEX" => 40348702,
            _ => 28812380,
        });
        contract.local_symbol = contract.symbol.clone();
        contract.trading_class = Some("COMB".into());
        contract.legs.sort_by_key(|leg| leg.con_id);
        let mut parts = Vec::new();
        for leg in &mut contract.legs {
            if leg.exchange.is_empty() {
                leg.exchange = exchange.into()
            }
            let sign = if leg.action == "BUY" { 1 } else { -1 };
            let mut part = format!("{}|{}", leg.con_id, sign * leg.ratio);
            if exchange == "SMART" && leg.exchange == "CME" {
                part.push_str("|CME")
            }
            parts.push(part);
        }
        contract.legs_description = Some(parts.join(","));
    }

    /// Actions run in order, either now or immediately after the Gateway reads
    /// a particular leg. For example, after_place(4320, 2, [Fill{ id:2,
    /// quantity:40., price:10. }, Cut]) cannot race the third leg.
    #[derive(Clone, Debug)]
    pub enum Step {
        /// Pause socket delivery without stopping request handling. A cut
        /// discards paused frames. Release sends them in their original order.
        HoldReplies,
        ReleaseReplies,
        Fill {
            id: i32,
            quantity: f64,
            price: f64,
        },
        Correct {
            execution: String,
            price: f64,
            fee: f64,
        },
        Commissions,
        /// Complete a cancel in flight. Says nothing if a fill was faster.
        FinishCancel(i32),
        /// orders.md, TWS-side cancels: IOC and GTD expiry. An expiry or a
        /// cancel by IBKR, with the frames of both.
        Expire(i32),
        /// Refuse an order after it was acknowledged. Its children go with it,
        /// the other members of its group stay.
        Reject(i32),
        /// Answer an order that `ignore_next` left unanswered. Whether TWS ever
        /// does so was not probed.
        Acknowledge(i32),
        Notice {
            id: i32,
            code: i32,
            text: String,
        },
        Trigger(i32),
        Repeat(i32),
        StaleCancel(i32),
        Cut,
    }

    impl FakeTws {
        pub fn after_place(&self, c: i32, id: i32, steps: impl IntoIterator<Item = Step>) {
            self.shared
                .trading
                .lock()
                .unwrap()
                .scripts
                .insert((c, id), steps.into_iter().collect());
        }
        pub fn script(&self, c: i32, steps: impl IntoIterator<Item = Step>) {
            let now = self.now();
            let mut g = self.shared.trading.lock().unwrap();
            g.run(c, steps, now);
        }
        /// Supply the actual contract and price for a leg whose order names only a conid.
        pub fn leg(&self, contract: wire::Contract, price: f64) {
            self.shared
                .trading
                .lock()
                .unwrap()
                .legs
                .insert(contract.con_id.unwrap(), (contract, price));
        }
    }

    struct Trade {
        when: i64,
        contract: wire::Contract,
        exec: wire::Execution,
        report: Option<wire::Commission>,
        pending: bool,
    }

    impl Trade {
        fn send(&self, p: &Peer, req_id: i32) {
            p.send(
                11,
                &wire::Details {
                    req_id,
                    contract: Some(self.contract.clone()),
                    execution: Some(self.exec.clone()),
                },
            )
        }
        fn matches(&self, f: &wire::Filter, now: i64, week: bool) -> bool {
            let e = &self.exec;
            let age = local_days(now) - local_days(self.when);
            let date = day_string(local_days(self.when)).parse().unwrap();
            let today = if f.dates.is_empty() {
                age < f.days.max(1) as i64
            } else {
                f.dates.contains(&date)
            };
            (0..if week { 7 } else { 1 }).contains(&age)
                && f.days <= 7
                && today
                && (f.time.is_empty() || e.time.as_str() >= f.time.as_str())
                && (f.account.is_empty() || f.account == e.account)
                && (f.client == 0 || f.client == e.client)
                && (f.symbol.is_empty() || Some(&f.symbol) == self.contract.symbol.as_ref())
                && (f.kind.is_empty() || Some(&f.kind) == self.contract.sec_type.as_ref())
                && (f.exchange.is_empty() || f.exchange == e.exchange)
                && (f.side.is_empty()
                    || f.side == e.side
                    || f.side == if e.side == "BOT" { "BUY" } else { "SELL" })
        }
    }
    impl Gateway {
        fn run(&mut self, c: i32, steps: impl IntoIterator<Item = Step>, now: i64) {
            for step in steps {
                match step {
                    Step::HoldReplies => {
                        let _ = self.peers[&c].sender.send(Delivery::Hold);
                    }
                    Step::ReleaseReplies => {
                        let _ = self.peers[&c].sender.send(Delivery::Release);
                    }
                    Step::Cut => self.cut(c),
                    Step::Fill {
                        id,
                        quantity,
                        price,
                    } => self.fill((c, id), quantity, price, now),
                    Step::Correct {
                        execution,
                        price,
                        fee,
                    } => self.correct(&execution, price, fee),
                    Step::Commissions => self.commissions(c),
                    Step::Notice { id, code, text } => self.peers[&c].error(id, code, &text),
                    Step::FinishCancel(id) => {
                        let peer = self.peers.get(&c).filter(|_| !self.outage);
                        let o = self.orders.get_mut(&(c, id)).unwrap();
                        if o.finished.is_none() {
                            assert!(o.cancelling(), "order {id} has no cancel in flight");
                            o.finish_cancel(peer, now);
                            if self.settings.behavior.keep_exits_of_partial_entry {
                                self.refresh_children((c, id));
                            }
                        }
                    }
                    Step::Expire(id) => self.end((c, id), now, false, false),
                    Step::Reject(id) => {
                        assert!(self.orders[&(c, id)].working());
                        self.reject((c, id), 201, false, "Order refused", now, false);
                        self.cancel_children((c, id), now, false, false);
                    }
                    Step::Acknowledge(id) => {
                        let ticket = self.unacknowledged.remove(&(c, id)).unwrap();
                        let release = ticket.terms.transmit;
                        self.orders.insert((c, id), ticket);
                        if release {
                            self.release((c, id), now)
                        }
                    }
                    Step::Trigger(id) => {
                        let o = self.orders.get_mut(&(c, id)).unwrap();
                        o.why = "";
                        if !o.cancelling() {
                            o.status = "Submitted";
                        }
                        o.echo_if(self.peers.get(&c).filter(|_| !self.outage));
                    }
                    Step::Repeat(id) => self.orders[&(c, id)].echo_if(self.peers.get(&c)),
                    // orders.md, A fill overtakes a cancel. Only the frame is stale.
                    Step::StaleCancel(id) => {
                        let mut status = self.orders[&(c, id)].status();
                        status.status = "Cancelled".into();
                        status.filled = "0".into();
                        self.peers[&c].send(3, &status);
                    }
                }
            }
        }
        fn fill(&mut self, key: Key, qty: f64, price: f64, now: i64) {
            let mut o = self.orders[&key].clone();
            assert!(o.working() && !o.terms.deactivate && !o.why.contains("child"));
            assert!(qty > 0. && qty <= o.remaining() && price.is_finite());
            let before = o.remaining();
            o.average =
                Some((o.average.unwrap_or_default() * o.filled + price * qty) / (o.filled + qty));
            o.last = Some(price);
            o.filled += qty;
            o.why = "";
            o.status = if o.remaining() == 0. {
                o.finished = Some(now);
                "Filled"
            } else if o.cancelling() {
                o.status
            } else {
                "Submitted"
            };
            let start = self.trades.len();
            let pieces = self.pieces(&o, price);
            let peer = self.peers.get(&key.0).filter(|_| !self.outage);
            for (index, (mut contract, ratio, unit)) in pieces.into_iter().enumerate() {
                let summary = contract.sec_type.as_deref() == Some("BAG");
                let buy = (o.terms.action == "BUY") == (ratio > 0);
                let shares = qty * f64::from(ratio.abs());
                let cumulative = o.filled * f64::from(ratio.abs());
                let old =
                    self.trades.iter().rev().find(|t| {
                        t.exec.perm == o.terms.perm && t.contract.con_id == contract.con_id
                    });
                let average = (old.map_or(0., |t| t.exec.average) * (cumulative - shares)
                    + unit * shares)
                    / cumulative;
                let exchange = match contract.exchange.as_deref() {
                    Some("SMART") | None if !summary => "IEX",
                    other => other.unwrap_or("SMART"),
                }
                .to_owned();
                contract.exchange = Some(exchange.clone());
                contract.primary_exch = None;
                let exec_id = format!("00000001.{start:08x}.{:02}.01", index + 1);
                let exec = wire::Execution {
                    id: key.1,
                    client: key.0,
                    perm: o.terms.perm,
                    account: o.terms.account.clone(),
                    exec_id: exec_id.clone(),
                    time: clock_string(now).replace(" UTC", "Z").replace(' ', "-"),
                    exchange,
                    side: if buy { "BOT" } else { "SLD" }.into(),
                    shares: shares.to_string(),
                    price: unit,
                    cumulative: cumulative.to_string(),
                    average,
                    reference: o.terms.reference.clone(),
                    exercise: -1,
                };
                let report = (!summary).then(|| wire::Commission {
                    exec_id,
                    fee: shares * 0.01,
                    currency: contract.currency.clone().unwrap_or_else(|| "USD".into()),
                    realized: None,
                });
                let trade = Trade {
                    when: now,
                    contract,
                    exec,
                    report,
                    pending: !summary,
                };
                if let Some(p) = peer {
                    trade.send(p, -1);
                    o.echo(p)
                }
                self.trades.push(trade);
            }
            self.orders.insert(key, o);
            for index in start..self.trades.len() {
                if self.trades[index].report.is_some() {
                    let e = &self.trades[index];
                    let pos = (
                        e.exec.account.clone(),
                        e.contract.con_id.unwrap_or_default(),
                    );
                    self.revalue(pos);
                }
            }
            if !self.settings.behavior.delay_commissions {
                self.commissions(key.0)
            }
            self.links(key, before, now);
        }

        // orders.md, Combo (BAG) executions and commissions. The summary has
        // no legs on the wire and no fee. A sell leg reverses the outer side.
        fn pieces(&self, o: &Ticket, price: f64) -> Vec<(wire::Contract, i32, f64)> {
            let mut contract = o.contract.clone();
            let legs = std::mem::take(&mut contract.legs);
            contract.legs_description = None;
            let mut parts = vec![(contract, 1, price)];
            for leg in legs.into_iter().rev() {
                let (contract, unit) = self.legs.get(&leg.con_id).cloned().unwrap_or_else(|| {
                    let mut contract = STOCKS
                        .iter()
                        .find(|s| s.con_id == leg.con_id)
                        .map(contract_of)
                        .unwrap_or_else(|| wire::Contract {
                            con_id: Some(leg.con_id),
                            symbol: o.contract.symbol.clone(),
                            currency: o.contract.currency.clone(),
                            sec_type: Some(
                                if leg.exchange == "CME" { "FUT" } else { "OPT" }.into(),
                            ),
                            ..Default::default()
                        });
                    contract.exchange = Some(leg.exchange.clone());
                    (contract, leg.price.unwrap_or(price))
                });
                parts.push((
                    contract,
                    if leg.action == "BUY" {
                        leg.ratio
                    } else {
                        -leg.ratio
                    },
                    unit,
                ));
            }
            if self.settings.behavior.legs_first {
                parts.rotate_left(1)
            }
            parts
        }

        // Rebuild only the affected position from the balance last scripted.
        // A corrected execution replaces its predecessor; it is never a new fill.
        fn revalue(&mut self, key: (String, i32)) {
            let (base, counted) = self.opening.entry(key.clone()).or_default();
            let mut p = base.clone();
            for t in &mut self.trades[*counted..] {
                if t.exec.account != key.0 || t.contract.con_id.unwrap_or_default() != key.1 {
                    continue;
                }
                let Some(report) = &mut t.report else {
                    continue;
                };
                if p.contract.con_id.is_none() {
                    p.contract = t.contract.clone();
                    p.contract.exchange = STOCKS
                        .iter()
                        .find(|s| s.con_id == key.1)
                        .map(|s| s.primary.into())
                        .or_else(|| t.contract.exchange.clone());
                }
                let qty = t.exec.shares.parse::<f64>().unwrap()
                    * if t.exec.side == "BOT" { 1. } else { -1. };
                let unit = t.exec.price * p.contract.multiplier.unwrap_or(1.);
                let next = p.quantity + qty;
                if p.quantity * qty < 0. {
                    let gain =
                        (unit - p.cost) * p.quantity.signum() * qty.abs().min(p.quantity.abs());
                    p.realized = Some(p.realized.unwrap_or_default() + gain);
                    if p.contract.sec_type.as_deref() != Some("CASH") {
                        report.realized = Some(gain)
                    }
                    if next == 0. {
                        p.cost = 0.
                    } else if next * p.quantity < 0. {
                        p.cost = unit
                    }
                } else {
                    p.cost = (p.cost * p.quantity + qty * unit) / next;
                }
                p.quantity = next;
                p.price = t.exec.price;
            }
            self.accounts.positions.insert(key.clone(), p);
            self.publish_position(&key)
        }

        // orders.md, Commission report timing and values.
        fn commissions(&mut self, c: i32) {
            for t in &mut self.trades {
                if t.exec.client != c || !t.pending {
                    continue;
                }
                t.pending = false;
                let report = t.report.as_ref().unwrap();
                let order = self.orders.get_mut(&(c, t.exec.id)).unwrap();
                *order.fees.get_or_insert(0.) += report.fee;
                if let Some(p) = self.peers.get(&c).filter(|_| !self.outage) {
                    order.echo(p);
                    p.send(59, report);
                }
            }
        }
        fn correct(&mut self, id: &str, price: f64, fee: f64) {
            let i = self
                .trades
                .iter()
                .position(|t| t.exec.exec_id == id)
                .expect("unknown execution");
            let (prefix, suffix) = id.rsplit_once('.').unwrap();
            let t = &mut self.trades[i];
            let e = &mut t.exec;
            let key = (e.client, e.id);
            let perm = e.perm;
            let con = t.contract.con_id;
            let position = (e.account.clone(), con.unwrap_or_default());
            let delta = (price - e.price) * e.shares.parse::<f64>().unwrap();
            e.price = price;
            e.exec_id = format!("{prefix}.{:02}", suffix.parse::<u32>().unwrap() + 1);
            let order = self.orders.get_mut(&key).unwrap();
            if let Some(r) = &mut t.report {
                if !t.pending {
                    *order.fees.get_or_insert(0.) += fee - r.fee
                }
                r.exec_id = e.exec_id.clone();
                r.fee = fee;
            }
            for trade in &mut self.trades[i..] {
                if trade.exec.perm == perm && trade.contract.con_id == con {
                    trade.exec.average += delta / trade.exec.cumulative.parse::<f64>().unwrap();
                    if order.contract.con_id == con {
                        order.average = Some(trade.exec.average);
                        order.last = Some(trade.exec.price)
                    }
                }
            }
            if self.trades[i].report.is_some() {
                self.revalue(position);
            }
            let t = &self.trades[i];
            if let Some(peer) = self.peers.get(&key.0).filter(|_| !self.outage) {
                t.send(peer, -1);
                if !t.pending
                    && let Some(r) = &t.report
                {
                    peer.send(59, r)
                }
            }
        }
        // orders.md, Executions: request id on replies and live fills.
        fn executions(&mut self, c: i32, req: wire::Executions, now: i64) {
            let filter = req.filter.unwrap_or_default();
            let peer = self.peers.get_mut(&c).unwrap();
            let mut reports = Vec::new();
            for t in &self.trades {
                if !t.matches(&filter, now, self.settings.behavior.week_of_trades) {
                    continue;
                }
                t.send(peer, req.req_id);
                if !t.pending
                    && let Some(r) = &t.report
                {
                    reports.push(r)
                }
                if self.settings.behavior.history_raises_session_id {
                    peer.session_floor = peer.session_floor.max(t.exec.id.saturating_add(1))
                }
            }
            for r in reports {
                peer.send(59, r)
            }
            peer.send(
                55,
                &wire::CancelRequest {
                    req_id: Some(req.req_id),
                },
            );
        }

        // orders.md, OCA groups. Reduction is proportional to the remaining
        // quantity before this fill, including after an earlier partial.
        fn links(&mut self, key: Key, before: f64, now: i64) {
            let order = self.orders[&key].clone();
            let t = &order.terms;
            let b = &self.settings.behavior;
            let policy = match t.oca {
                1 => OcaFill::Cancel,
                2 => b.type_two,
                _ => b.type_three,
            };
            for (&k, other) in &mut self.orders {
                if k == key || !other.working() {
                    continue;
                }
                let peer = self.peers.get(&k.0).filter(|_| !self.outage);
                if k.0 == key.0 && other.terms.parent == key.1 {
                    if order.remaining() > 0. && b.partial_entry == PartialEntry::Wait {
                        continue;
                    }
                    other.resize(b, Some(&order));
                    other.activate(other.waits(b, Some(&order)));
                    other.echo_if(peer);
                } else if !t.group.is_empty()
                    && t.account == other.terms.account
                    && t.group == other.terms.group
                {
                    if policy == OcaFill::LeaveWorking {
                        continue;
                    }
                    if policy == OcaFill::Cancel || order.remaining() == 0. {
                        other.cancel(peer, now, b.pending_cancel, true)
                    } else {
                        let left = (other.remaining() * order.remaining() / before).floor();
                        other.reduced += other.remaining() - left;
                        other.total = other.filled + left;
                        if left == 0. {
                            other.cancel(peer, now, b.pending_cancel, true)
                        } else {
                            other.echo_if(peer)
                        }
                    }
                }
            }
        }
    }
    impl Ticket {
        fn echo_if(&self, peer: Option<&Peer>) {
            if let Some(peer) = peer {
                self.echo(peer)
            }
        }
    }
}

#[cfg(test)]
#[path = "trading_tests.rs"]
mod trading_tests;
