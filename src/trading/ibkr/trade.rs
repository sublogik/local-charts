//! One trade as the app keeps it: an execution with its cost, whichever way it was learnt.

use super::contract::{AssetKind, Contract};
use super::event::{CostNews, ExecutionNews, Occasion, READER_CLIENT, TRADING_CLIENT};
use super::standing::{AccountId, Standing};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Side {
    #[default]
    Buy,
    Sell,
}

/// Which program an order or a trade came from.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Origin {
    /// A report does not say.
    #[default]
    Unknown,
    LocalCharts,
    /// Placed by hand in one of IBKR's own programs or on its site.
    Ibkr,
    /// Another program connected to the same one, by its number.
    Program(i32),
}

impl Origin {
    pub const fn of(client_id: i32) -> Self {
        match client_id {
            0 | -1 => Self::Ibkr,
            TRADING_CLIENT | READER_CLIENT => Self::LocalCharts,
            other => Self::Program(other),
        }
    }
}

/// Where a stored trade was read.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Source {
    #[default]
    Gateway,
    /// A Flex report, fetched or opened from a file.
    Flex,
}

/// An execution heard from the program, with its cost once that has come.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fill {
    pub news: ExecutionNews,
    pub cost: Option<CostNews>,
    /// The type of the order it filled, where the order lists have it.
    pub order_kind: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trade {
    pub standing: Standing,
    pub account: AccountId,
    /// The execution id without its revision. With the account and its standing it is the key: the
    /// same execution from the Gateway and from a Flex report is one trade.
    pub base: String,
    pub revision: u32,
    pub source: Source,
    pub perm_id: i64,
    pub contract: Contract,
    pub side: Side,
    pub quantity: f64,
    pub price: f64,
    pub time_ms: i64,
    pub venue: String,
    /// What it cost; a rebate is negative. `None` while IBKR has not said.
    pub commission: Option<f64>,
    pub commission_currency: String,
    pub realized: Option<f64>,
    pub occasion: Occasion,
    pub order_kind: String,
    pub origin: Origin,
}

impl Trade {
    pub fn of(fill: &Fill, standing: Standing) -> Self {
        let news = &fill.news;
        let cost = fill.cost.as_ref();
        Self {
            standing,
            account: news.account.clone(),
            base: news.base().to_owned(),
            revision: news.revision(),
            source: Source::Gateway,
            perm_id: news.perm_id,
            contract: news.contract.clone(),
            side: news.side.unwrap_or_default(),
            quantity: news.quantity,
            price: news.price,
            time_ms: news.time_ms,
            venue: news.venue.clone(),
            commission: cost.map(|cost| cost.commission),
            commission_currency: cost
                .map(|cost| cost.currency.clone())
                .filter(|currency| !currency.is_empty())
                .unwrap_or_else(|| news.contract.id.currency.clone()),
            realized: cost.and_then(|cost| cost.realized),
            occasion: news.occasion,
            order_kind: fill.order_kind.clone(),
            origin: Origin::of(news.client_id),
        }
    }

    /// The line that stands for a whole combo. Its legs carry the cost and the result, so it is
    /// never added to them.
    pub fn is_summary(&self) -> bool {
        self.contract.kind == AssetKind::Combo
    }
}
