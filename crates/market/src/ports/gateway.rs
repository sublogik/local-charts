//! How a venue asks a program the person runs on this computer: Interactive Brokers' Trader
//! Workstation, IB Gateway or IBKR Desktop. There is no web address to ask, and the program holds the person's
//! brokerage session, so the app signs in to nothing: it connects to the port the program listens
//! on, and everything it knows is what that program answers.
//!
//! The port speaks in what a chart needs (bars, listed shares, prices) and not in the program's
//! protocol. The app's side (`service::wiring::gateway`) owns the connection, its reconnecting, the
//! program's request limits and the live feed that keeps the newest bars current; a venue words the
//! question and reads the answer.

use local_charts_market_core::market::{
    futures::{CloseBasis, ContinuousAdjustment},
    ibkr_listing,
    session::SessionMode,
};
use local_charts_market_core::{Timeframe, VenueSymbol};

/// How TWS writes the share `id` names: a class's dot is its space (`BRK.B` is `BRK B`).
pub fn ticker(id: &str) -> String {
    if local_charts_market_core::market::ibkr_listing::parse(id).is_some() {
        return id.to_owned();
    }
    id.replace('.', " ")
}

/// When a bar opened, as the program states it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stamp {
    /// A bar of minutes: the moment it opened, in milliseconds since 1970.
    Instant(i64),
    /// A bar of a day: the trading date, in days since 1970-01-01.
    Day(i64),
}

impl Stamp {
    /// Map a daily trading date to the same session bucket as its intraday bars.
    /// A Sunday evening Globex candle belongs to Monday, even before UTC midnight.
    pub fn open_ms(self, grid: local_charts_market_core::market::bucket::Grid) -> Option<i64> {
        use local_charts_market_core::market::{bucket::Grid, session::forex};
        match self {
            Self::Instant(ms) => Some(ms),
            Self::Day(days) => {
                let date = days.checked_mul(86_400_000)?;
                match grid {
                    Grid::Zoned(zone) => Some(zone.utc_ms(date)),
                    grid if grid.is_forex_day() => Some(forex::day_open_ms(days)),
                    _ => Some(date),
                }
            }
        }
    }
}

/// One bar as the program sends it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub stamp: Stamp,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    /// The shares traded; `None` where the program sends none.
    pub volume: Option<f64>,
}

/// Distinct subscriptions. The two longer chart sessions can share SMART's extended tape.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum BarFeed {
    Regular,
    Extended,
    Overnight,
    /// US equity regular-session daily ADJUSTED_LAST, snapshot only. The gateway must
    /// leave the wire end blank and trim a requested historical boundary locally.
    AdjustedLast,
    /// Futures daily bars closed on the official exchange settlement price rather than
    /// the extended-session last trade.
    FuturesSettlement,
    /// Continuous futures series back-adjusted across contract rollovers (last-trade closes).
    ContinuousBackAdjusted,
    /// Continuous futures daily series back-adjusted across rollovers using settlement closes.
    ContinuousBackAdjustedSettlement,
}

impl BarFeed {
    /// Whether this feed requests official exchange settlement closes on futures daily bars.
    pub const fn is_settlement(self) -> bool {
        matches!(
            self,
            Self::FuturesSettlement | Self::ContinuousBackAdjustedSettlement
        )
    }

    /// Whether this feed requests a roll-gap back-adjusted continuous futures series.
    pub const fn is_back_adjusted(self) -> bool {
        matches!(
            self,
            Self::ContinuousBackAdjusted | Self::ContinuousBackAdjustedSettlement
        )
    }
}

/// The exact subscriptions behind a chart. Readers of stream activity must use
/// the same mapping as the history request, including qualified contracts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BarFeeds {
    pub hours: SessionMode,
    pub primary: BarFeed,
    pub night: Option<BarFeed>,
}

impl BarFeeds {
    pub fn for_chart(listing: Option<ibkr_listing::Listing<'_>>, session: SessionMode) -> Self {
        Self::for_futures(
            listing,
            session,
            ContinuousAdjustment::AsTraded,
            CloseBasis::LastTrade,
            Timeframe::MINUTE_1,
        )
    }

    /// Maps a `VenueSymbol` and target/base timeframe to the exact `BarFeed`s, keeping
    /// as-traded vs. back-adjusted and last-trade vs. settlement on separate subscriptions.
    pub fn for_market(symbol: &VenueSymbol, timeframe: Timeframe) -> Self {
        Self::for_futures(
            ibkr_listing::parse(symbol.as_str()),
            symbol.session(),
            symbol.continuous_adjustment(),
            symbol.close_basis(),
            timeframe,
        )
    }

    pub fn for_futures(
        listing: Option<ibkr_listing::Listing<'_>>,
        session: SessionMode,
        adjustment: ContinuousAdjustment,
        close_basis: CloseBasis,
        timeframe: Timeframe,
    ) -> Self {
        if let Some(contract) = listing {
            let settlement = !timeframe.is_intraday() && close_basis.is_settlement();
            match contract.kind {
                ibkr_listing::Kind::ContinuousFuture => {
                    let primary = match (adjustment, settlement) {
                        (ContinuousAdjustment::AsTraded, false) => BarFeed::Extended,
                        (ContinuousAdjustment::AsTraded, true) => BarFeed::FuturesSettlement,
                        (ContinuousAdjustment::BackAdjusted, false) => {
                            BarFeed::ContinuousBackAdjusted
                        }
                        (ContinuousAdjustment::BackAdjusted, true) => {
                            BarFeed::ContinuousBackAdjustedSettlement
                        }
                    };
                    return Self {
                        hours: SessionMode::Extended,
                        primary,
                        night: None,
                    };
                }
                ibkr_listing::Kind::Future => {
                    return Self {
                        hours: SessionMode::Extended,
                        primary: if settlement {
                            BarFeed::FuturesSettlement
                        } else {
                            BarFeed::Extended
                        },
                        night: None,
                    };
                }
                _ => {}
            }
        }
        let hours = match listing {
            Some(contract) if contract.uses_extended_rth_off() => SessionMode::Extended,
            Some(_) => SessionMode::Regular,
            None => session,
        };
        Self {
            hours,
            primary: if hours.is_regular() {
                BarFeed::Regular
            } else {
                BarFeed::Extended
            },
            night: (hours == SessionMode::Hours24).then_some(BarFeed::Overnight),
        }
    }
}

/// Which bars are asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BarsRequest<'a> {
    pub feed: BarFeed,
    /// The share as the program writes it (`AAPL`, `BRK B`).
    pub ticker: &'a str,
    /// A length the program serves itself (`DataSource::natives`).
    pub length: Timeframe,
    /// Only the bars that opened before this moment (milliseconds), or the newest, which the app
    /// keeps current while a chart asks for them.
    pub before_ms: Option<i64>,
    /// Up to this many, the newest of those that qualify.
    pub count: usize,
}

/// A chartable instrument the program lists (stock, ETF, future, index, forex, commodity, crypto,
/// CFD, mutual fund or bond).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Share {
    /// Stable IB contract identifier, distinct even for listings with the same ticker.
    pub con_id: i32,
    /// Asset class of the contract.
    pub kind: local_charts_market_core::market::ibkr_listing::Kind,
    /// As the program writes it (`BRK B`, `MESM6`, `EUR.USD`).
    pub ticker: String,
    /// The company, fund, or contract description.
    pub name: String,
    /// The exchange the instrument is listed or routed on (`NASDAQ`, `CME`, `CBOE`, `IDEALPRO`).
    pub exchange: String,
    /// What it is priced in (`USD`).
    pub currency: String,
    /// An exchange-traded fund.
    pub fund: bool,
    /// Delivery and expiry information returned when searching a futures family.
    pub future: Option<local_charts_market_core::market::ibkr_listing::FutureExpiry>,
}

pub use local_charts_market_core::market::quote::MarketDataKind;

/// What the program priced in this round.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PriceBasis {
    /// A `Last` or `DelayedLast` trade price.
    #[default]
    Trade,
    /// The middle of a valid bid/ask pair on a midpoint contract.
    Midpoint,
    /// Only a `Close` or `DelayedClose` tick arrived (no trade price).
    PreviousClose,
}

/// A share's latest price.
#[derive(Clone, Debug, PartialEq)]
pub struct Price {
    pub ticker: String,
    pub last: f64,
    /// Optional sides already received during this round, independent of the price basis.
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    /// The close of the session before the one the last price is in, where the program says.
    pub previous_close: Option<f64>,
    /// When the last trade occurred (from `LastTimestamp` / `DelayedLastTimestamp`), in
    /// milliseconds since 1970; `None` when the program sent no trade time or only a close.
    pub trade_at_ms: Option<i64>,
    /// When this price was read from the program, in milliseconds since 1970.
    pub received_at_ms: i64,
    /// Whether the exchange is shut.
    pub closed: bool,
    /// Which market-data mode the program reported or implied for this quote.
    pub data_kind: MarketDataKind,
    /// Which ticks supplied `last`.
    pub basis: PriceBasis,
}

/// The answer to a round of prices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Priced {
    /// One for each market the program had a price for.
    pub prices: Vec<Price>,
    /// The markets not asked to the end because the account's market data lines were all in use.
    /// They say nothing about the market: ask again later. A market in neither list has no price
    /// (not listed, no subscription, or nothing came in time).
    pub waiting: Vec<String>,
}

/// What an option contract last traded and is offered at. A figure the program has none of is
/// `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptionMark {
    /// The contract as the app names it: `AAPL261218C00200000`.
    pub symbol: String,
    pub last: Option<f64>,
    pub close: Option<f64>,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    /// Contracts traded in the day.
    pub volume: Option<u64>,
    pub open_interest: Option<u64>,
}

/// Why the program gave no answer, as far as a venue tells the failures apart.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    /// Nothing listens where the program is expected: it is not running, or its API is off, or the
    /// port is not the one it listens on.
    #[error("nothing listens at {0}")]
    NotRunning(String),
    /// The program is running but is not connected to Interactive Brokers (signed out, or the
    /// connection to the farm is down).
    #[error("not connected to Interactive Brokers")]
    Disconnected,
    /// The program refused the request with a code of its own.
    #[error("{message} (code {code})")]
    Refused { code: i32, message: String },
    /// No answer came in time, though the connection stayed.
    #[error("no answer in time")]
    TimedOut,
    /// The connection was lost before the answer came. It says nothing about the request.
    #[error("the connection was lost before the answer")]
    ConnectionLost,
    /// An answer that is not what the protocol says.
    #[error("{0}")]
    Malformed(String),
    /// Something of IBKR Desktop's own API: what the person has to put right, or what it lacks.
    #[error("IBKR Desktop: {0:?}")]
    Desktop(DesktopFault),
}

/// What keeps IBKR Desktop's API from answering, as far as the person is told them apart. The first
/// four are put right by the person; asking again changes nothing about the others.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopFault {
    /// The access token is not the one the program holds.
    Token,
    /// The program did not present the certificate that was chosen.
    Certificate,
    /// No certificate was chosen yet.
    NoCertificate,
    /// The account's market data API agreement is not complete.
    Agreement,
    /// It has no dividend-adjusted history.
    AdjustedHistory,
    /// It has no continuous futures.
    ContinuousFuture,
    /// It did not say which dates the options expire on.
    OptionDates,
}

impl DesktopFault {
    /// Whether the person puts it right, in Settings, in IBKR Desktop or at IBKR.
    pub fn is_for_the_person(self) -> bool {
        matches!(
            self,
            Self::Token | Self::Certificate | Self::NoCertificate | Self::Agreement
        )
    }
}

impl Error {
    /// Whether a request that reaches less far back may be answered: this one was refused for its
    /// length, or not answered at all, as Interactive Brokers does for years before a listing.
    pub fn is_for_its_length(&self) -> bool {
        match self {
            Self::TimedOut => true,
            Self::Refused { message, .. } => {
                let said = message.to_lowercase();
                said.contains("time length exceed")
                    || (said.contains("duration")
                        && (said.contains("too long") || said.contains("exceed")))
            }
            _ => false,
        }
    }
}

/// Whether a refusal is for how many history requests were sent or are open, not for what this one
/// asked.
pub fn is_history_pacing(code: i32, message: &str) -> bool {
    let said = message.to_lowercase();
    (code == 162 && said.contains("pacing"))
        || (said.contains("simultaneous") && said.contains("historical"))
}

pub trait Gateway: Send + Sync {
    /// Whether the program can be reached: connects if it is not yet.
    fn check(&self) -> Result<(), Error>;

    /// Which program answers: another number once another does. Answers given under two numbers are
    /// not of one series.
    fn program(&self) -> u64 {
        0
    }

    /// The bars `request` names, oldest first. May answer more than `count`.
    fn bars(&self, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error>;

    /// The shares and funds whose ticker or name matches `pattern`, as the program lists them.
    fn search(&self, pattern: &str) -> Result<Vec<Share>, Error>;

    /// Local symbol directory, without opening a connection or waiting on a lookup.
    /// True means the whole query has a fresh answer. Partial suggestions are
    /// displayed while a search for this spelling is still needed.
    fn cached_search(&self, _pattern: &str) -> Option<(Vec<Share>, bool)> {
        None
    }

    /// The latest price of each of `tickers` (a share, or an option contract's symbol), and which
    /// of them had to wait for a line. It fails only when no market got an answer.
    fn priced(&self, tickers: &[&str]) -> Result<Priced, Error>;

    /// [`Self::priced`] for a caller that only needs the prices there are.
    fn prices(&self, tickers: &[&str]) -> Result<Vec<Price>, Error> {
        Ok(self.priced(tickers)?.prices)
    }

    /// The dates options on the share `ticker` expire on, as days since 1970-01-01, soonest
    /// first. Empty for a share with no options.
    fn option_expiries(&self, ticker: &str) -> Result<Vec<i64>, Error>;

    /// The symbols of the contracts on `ticker` that expire on `expiry_day`, calls and puts.
    fn option_contracts(&self, ticker: &str, expiry_day: i64) -> Result<Vec<String>, Error>;

    /// What each of the contracts `symbols` is marked at. One with no figures is left out.
    fn option_marks(&self, symbols: &[&str]) -> Result<Vec<OptionMark>, Error>;
}
