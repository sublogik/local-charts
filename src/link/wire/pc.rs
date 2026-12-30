//! What this computer says. IBKR's own words are never among it: they can name an account or an address,
//! so a failure is a [`Code`] and the phone has the words.

use crate::model::link::{GatewayStatus, Route};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// `[t, open, high, low, close, volume]`.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(in crate::link) struct Candle(pub i64, pub f64, pub f64, pub f64, pub f64, pub Option<f64>);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::link) enum Code {
    UnsupportedFeed,
    UnknownSymbol,
    UnsupportedInterval,
    NotSubscribed,
    OvernightUnavailable,
    NoData,
    GatewayClosed,
    GatewaySignedOut,
    DataTaken,
    RateLimited,
    Busy,
    TooMany,
    Superseded,
    Timeout,
    BadRequest,
    UnknownType,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::link) enum FeedState {
    #[default]
    Loading,
    Live,
    Delayed,
    Quiet,
    Taken,
    Gateway,
    Error,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::link) struct Limits {
    pub subs: usize,
    pub history: usize,
    pub search: usize,
    pub message: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            subs: super::MAX_SUBS,
            history: super::PAGE,
            search: super::MAX_RESULTS,
            message: super::MAX_MESSAGE,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::link) struct Address {
    pub address: IpAddr,
    pub kind: Route,
}

/// What a market is called and where it trades, as far as this computer knows. The words are the
/// exchange's or IBKR's own, and nothing of the account. What is not known is left out.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::link) struct About {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// The places its prices are written with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
}

/// A hit of a search. `symbol` is what `subscribe` takes and is never shown.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::link) struct Item {
    pub symbol: String,
    pub ticker: String,
    pub name: String,
    pub kind: String,
    pub exchange: Option<String>,
    pub currency: Option<String>,
    pub expiry: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(in crate::link) enum ToPhone {
    Welcome {
        v: u32,
        now: i64,
        limits: Limits,
        port: u16,
        routes: Vec<Address>,
    },
    Routes {
        port: u16,
        routes: Vec<Address>,
    },
    Status {
        gateway: GatewayStatus,
        since: Option<i64>,
        now: i64,
    },
    Snapshot {
        sub: u32,
        epoch: String,
        rev: u64,
        reset: bool,
        symbol: String,
        #[serde(flatten)]
        about: About,
        interval: String,
        session: String,
        zone: String,
        older: bool,
        last: Option<i64>,
        /// When the trading day of the newest candle of the series opened. Left out where the PC does not
        /// know the exchange's day, and from a day up.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        day: Option<i64>,
        candles: Vec<Candle>,
    },
    Update {
        sub: u32,
        epoch: String,
        from: u64,
        rev: u64,
        last: Option<i64>,
        /// As in a snapshot. The day can turn while a chart is open.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        day: Option<i64>,
        candles: Vec<Candle>,
    },
    Feed {
        sub: u32,
        state: FeedState,
        last: Option<i64>,
        open: Option<bool>,
        delay_s: Option<u64>,
        code: Option<Code>,
        retry_ms: Option<u64>,
    },
    Page {
        id: u32,
        sub: u32,
        candles: Vec<Candle>,
        end: bool,
    },
    Results {
        id: u32,
        done: bool,
        items: Vec<Item>,
    },
    Pong {
        id: u32,
        now: i64,
    },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sub: Option<u32>,
        code: Code,
        retry_ms: Option<u64>,
    },
}

impl ToPhone {
    pub(in crate::link) fn error(id: u32, code: Code, retry_ms: Option<u64>) -> Self {
        Self::Error {
            id: Some(id),
            sub: None,
            code,
            retry_ms,
        }
    }

    /// The `feed` of a subscription there cannot be.
    pub(in crate::link) fn refused(sub: u32, code: Code) -> Self {
        Self::Feed {
            sub,
            state: FeedState::Error,
            last: None,
            open: None,
            delay_s: None,
            code: Some(code),
            retry_ms: None,
        }
    }

    pub(in crate::link) fn to_text(&self) -> String {
        // Only maps with keys that are not text can fail, and there are none.
        serde_json::to_string(self).unwrap_or_default()
    }
}
