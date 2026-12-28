//! What a venue says about one market's price, before the app turns it into a watchlist row.

use crate::market::session;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VolumeKind {
    QuoteCurrency,
    Shares,
    /// Futures or option contracts.
    Contracts,
    Base,
}

/// When outside a stock's regular session an extended-hours price was traded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExtendedSession {
    /// Before the open.
    Pre,
    /// From the close to 20:00 New York.
    Post,
    /// The night between two days: after 20:00 New York and before 04:00, Sunday evening to Friday
    /// morning.
    Overnight,
}

/// A stock's latest price outside its regular session, beside the session it moved from. Only
/// there while that session is shut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtendedQuote {
    pub session: ExtendedSession,
    pub price: f64,
    pub timestamp_ms: i64,
    /// The close of the newest regular session before `price`.
    pub regular_close: f64,
    /// The close of the session before that one: what the regular session's change is from.
    pub previous_close: Option<f64>,
    /// When that regular session closed.
    pub regular_close_ms: i64,
}

impl ExtendedQuote {
    /// Whether the price is still of the break it was traded in at `now_ms`: no regular session
    /// has opened since the close it moves from. A price kept across one is yesterday's.
    pub fn holds_at(&self, now_ms: i64) -> bool {
        now_ms < session::next_open_ms(self.regular_close_ms)
    }

    /// The move from the regular close, as a price and in percent.
    pub fn change(&self) -> (f64, f64) {
        let change = self.price - self.regular_close;
        (change, change / self.regular_close * 100.0)
    }
}

/// The newest of one of the user's series that a price was made from: what tells a value just
/// published from one imported or corrected later.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct OwnReading {
    /// The series' symbol, `CODE` or `CODE.FIELD`.
    pub series: String,
    /// When its newest value was published, or its forming candle last arrived.
    pub known_ms: i64,
    pub value: f64,
}

/// Which market-data mode the program delivered for a price stream.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MarketDataKind {
    #[default]
    Unknown,
    Realtime,
    Frozen,
    Delayed,
    DelayedFrozen,
}

impl MarketDataKind {
    pub fn is_delayed(self) -> bool {
        matches!(self, Self::Delayed | Self::DelayedFrozen)
    }
}

/// The feed and local arrival time of a broker quote. The trade time is independent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuoteDelivery {
    pub kind: MarketDataKind,
    pub received_at_ms: i64,
}

/// A provider's answer for one market, before it becomes a row value. Mirrors the
/// Swift `SourceQuote`: only what the quote endpoints really return.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceQuote {
    pub price: f64,
    pub previous_day_price: Option<f64>,
    pub volume_24h: Option<f64>,
    pub volume_kind: Option<VolumeKind>,
    pub timestamp_ms: Option<i64>,
    /// `timestamp_ms` is when the source answered, not when `price` was traded, which may be long
    /// before (Bitstamp's ticker). The price is shown, and no price alert judges it by that time.
    pub trade_time_unknown: bool,
    /// Present when the broker reports its feed mode, including an unconfirmed mode.
    pub delivery: Option<QuoteDelivery>,
    /// The price outside the regular session, from a source whose markets have one.
    pub extended: Option<ExtendedQuote>,
    /// The source says the market is shut, so the price is its last one. False where a source
    /// says nothing: its sessions are then known by [`crate::DataSource::market_grid`].
    pub market_closed: bool,
    /// The source delivered this quote from a delayed feed (for example IBKR's delayed market
    /// data when the account has no real-time subscription), so it must not be presented as live.
    pub delayed: bool,
    /// `price` is only the previous session's close (no current trade has arrived, e.g. IBKR
    /// sent only `Close` / `DelayedClose`), so it must not act as a live trade during an open
    /// session.
    pub previous_close_only: bool,
    /// For a formula made with the user's own series: the newest of each. Empty everywhere else.
    pub own: Vec<OwnReading>,
}
