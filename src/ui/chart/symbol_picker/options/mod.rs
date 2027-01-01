//! The Options tab: a US stock or ETF is chosen first, then one of its contracts. The stock's row
//! says which source lists the chain. The pull-down beside the tabs then names the expiry date, the
//! chain lists one strike a row with its call at the left and its put at the right, and the box
//! narrows the strikes. The cursor is on one side at a time (← →); a click or the pointer moves it.

pub mod rows;

use super::contracts::{self, OptionChain, OptionContract, OptionQuote, Right, option};
use crate::service::work_queue::{self, Pending};
use eframe::egui;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::search::{NAME_SEPARATOR, SearchResult};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::well_known;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The source asked where none was chosen: it needs no keys.
pub const DEFAULT_SOURCE: DataSource = DataSource::Yahoo;

type Answer = Result<OptionChain, ProviderError>;
pub type Fetch = fn(DataSource, &str, Option<i64>) -> Answer;
type Key = (DataSource, String, Option<i64>);

/// The row the highlight goes to once the contracts are listed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Aim {
    /// The strike nearest the price of what the contracts are on.
    Money,
    Strike(f64),
}

/// The chain that is open.
#[derive(Clone, Debug)]
struct Open {
    source: DataSource,
    underlying: String,
    /// `None` is the soonest date, until the answer says which that is.
    expiry: Option<i64>,
    right: Right,
    aim: Option<Aim>,
    requested: Option<OptionContract>,
}

/// One contract of the open chain, as a row.
#[derive(Clone, Debug, PartialEq)]
pub struct ContractRow {
    pub result: SearchResult,
    pub quote: OptionQuote,
    /// The date it expires on, as days since 1970-01-01.
    pub expiry: i64,
}

/// Where the share's price falls among the strikes: on the line drawn above or below a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceLine {
    pub price: f64,
    /// Under the row, for a price above every strike; else the line is over the row.
    pub below: bool,
}

/// One strike of the open chain: the call and the put that have it.
#[derive(Clone, Debug, PartialEq)]
pub struct StrikeRow {
    pub strike: f64,
    pub call: Option<Arc<ContractRow>>,
    pub put: Option<Arc<ContractRow>>,
    /// The side the cursor is on.
    pub side: Right,
    pub price_line: Option<PriceLine>,
    /// The share's price, which a strike's distance and the model's figures are measured from.
    pub underlying_price: Option<f64>,
    /// The most open interest of any contract of the date: what a full bar stands for.
    pub peak_open_interest: u64,
}

impl StrikeRow {
    pub fn contract(&self, side: Right) -> Option<&ContractRow> {
        match side {
            Right::Call => self.call.as_deref(),
            Right::Put => self.put.as_deref(),
        }
    }

    /// The side the cursor is really on here: its own, or the other when this strike has no
    /// contract on it.
    pub fn active_side(&self) -> Right {
        match (self.contract(self.side), self.side) {
            (Some(_), side) => side,
            (None, Right::Call) => Right::Put,
            (None, Right::Put) => Right::Call,
        }
    }

    /// The contract the cursor is on.
    pub fn active(&self) -> Option<&ContractRow> {
        self.contract(self.active_side())
    }
}

/// Build the paired rows and all contract names on the lookup worker once.
/// Changing the strike filter then compares prefixes and shares the two legs.
pub(super) struct Prepared {
    pub(super) expiries: Vec<i64>,
    expiry: Option<i64>,
    underlying_price: Option<f64>,
    rows: Vec<(String, StrikeRow)>,
}

impl Prepared {
    fn new(
        mut chain: OptionChain,
        source: DataSource,
        symbol: &str,
        requested: Option<i64>,
    ) -> Arc<Self> {
        contracts::check_chain(&mut chain, source, symbol, requested);
        let peak = chain
            .calls
            .iter()
            .chain(&chain.puts)
            .filter_map(|q| q.open_interest)
            .max()
            .unwrap_or(0);
        let mut by_strike = BTreeMap::new();
        if let Some(expiry) = chain.expiry {
            for (side, quotes) in [(Right::Call, chain.calls), (Right::Put, chain.puts)] {
                for quote in quotes {
                    let strike = quote.strike;
                    let key = (strike * 1000.).round() as i64;
                    let row = by_strike.entry(key).or_insert_with(|| StrikeRow {
                        strike,
                        call: None,
                        put: None,
                        side,
                        price_line: None,
                        underlying_price: chain.underlying_price,
                        peak_open_interest: peak,
                    });
                    let leg = Arc::new(ContractRow {
                        result: result(source, &quote.symbol),
                        quote,
                        expiry,
                    });
                    match side {
                        Right::Call => row.call = Some(leg),
                        Right::Put => row.put = Some(leg),
                    }
                }
            }
        }
        let rows = by_strike
            .into_values()
            .map(|row| (option::strike_text(row.strike), row))
            .collect();
        Arc::new(Self {
            expiry: chain.expiry,
            expiries: chain.expiries,
            underlying_price: chain.underlying_price,
            rows,
        })
    }
}

type Reply = Result<Arc<Prepared>, ProviderError>;

/// Which chain the picker is looking at, and the answers it has had.
pub struct Options {
    fetch: Fetch,
    open: Option<Open>,
    answers: HashMap<Key, Reply>,
    dates: Vec<i64>,
    pending: Option<Flight>,
    generation: Option<u64>,
}

struct Flight {
    key: Key,
    receive: Pending<Reply>,
    _ticket: Arc<()>,
}

impl Options {
    pub fn new(fetch: Fetch) -> Self {
        Self {
            fetch,
            open: None,
            answers: HashMap::new(),
            dates: Vec::new(),
            pending: None,
            generation: None,
        }
    }

    /// What the open chain is on; `None` while a stock is still being chosen.
    pub fn underlying(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.underlying.as_str())
    }

    /// The side of the strikes the cursor is on.
    pub fn right(&self) -> Right {
        self.open.as_ref().map_or(Right::Call, |open| open.right)
    }

    /// Who lists the open chain.
    pub fn source(&self) -> Option<DataSource> {
        self.open.as_ref().map(|open| open.source)
    }

    /// Opens `source`'s chain on `underlying`: the soonest date's calls, at the money.
    pub fn open(&mut self, source: DataSource, underlying: &str) {
        self.pending = None;
        self.answers.clear();
        self.dates.clear();
        self.open = Some(Open {
            source,
            underlying: underlying.to_uppercase(),
            expiry: None,
            right: Right::Call,
            aim: Some(Aim::Money),
            requested: None,
        });
    }

    /// Opens the chain `symbol`'s contract is in, at that contract; false for anything that is
    /// no contract.
    pub fn open_at(&mut self, source: DataSource, symbol: &str) -> bool {
        let Some(contract) = source.option(symbol) else {
            return false;
        };
        self.open_contract(source, contract);
        true
    }

    pub(super) fn open_contract(&mut self, source: DataSource, contract: OptionContract) {
        self.open(source, &contract.root);
        if let Some(open) = &mut self.open {
            open.expiry = Some(contract.expiry_day);
            open.right = contract.right;
            open.aim = Some(Aim::Strike(contract.strike()));
            open.requested = Some(contract);
        }
    }

    pub(super) fn requested(&self) -> Option<&OptionContract> {
        self.open.as_ref()?.requested.as_ref()
    }

    pub(super) fn browse(&mut self) {
        if let Some(open) = &mut self.open {
            open.requested = None;
        }
    }

    pub(super) fn broker_generation(&mut self, generation: u64) -> bool {
        if self
            .generation
            .replace(generation)
            .is_some_and(|old| old != generation)
        {
            self.answers.clear();
            self.dates.clear();
            self.pending = None;
            if let Some(open) = &mut self.open {
                open.aim = Some(
                    open.requested
                        .as_ref()
                        .map_or(Aim::Money, |c| Aim::Strike(c.strike())),
                );
            }
            return true;
        }
        false
    }

    pub fn close(&mut self) {
        self.open = None;
        self.pending = None;
        self.answers.clear();
        self.dates.clear();
    }

    /// Moves the cursor to the call or the put of the strike it is on.
    pub fn set_right(&mut self, right: Right) {
        if let Some(open) = &mut self.open {
            open.right = right;
        }
    }

    pub fn set_expiry(&mut self, expiry: i64) {
        if self.expiry() != Some(expiry)
            && let Some(open) = &mut self.open
        {
            self.pending = None;
            open.requested = None;
            open.expiry = Some(expiry);
            open.aim = Some(Aim::Money);
        }
    }

    /// Reads finished fetches and asks for the open chain's date if it is not held.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        let Some(open) = &self.open else { return };
        let key = (open.source, open.underlying.clone(), open.expiry);
        if let Some(flight) = &mut self.pending {
            if flight.key == key {
                let Some(answer) = flight
                    .receive
                    .poll_or(|| Err(ProviderError::interrupted(key.0)))
                else {
                    return;
                };
                if let Ok(chain) = &answer
                    && !chain.expiries.is_empty()
                {
                    // Use the latest confirmed choices, including while switching
                    // dates. Iteration order of the answer cache is arbitrary.
                    self.dates.clone_from(&chain.expiries);
                }
                if key.2.is_none()
                    && let Ok(chain) = &answer
                    && let Some(day) = chain.expiry
                {
                    self.answers
                        .insert((key.0, key.1.clone(), Some(day)), answer.clone());
                }
                self.answers.insert(key.clone(), answer);
            }
            self.pending = None;
        }
        if !self.answers.contains_key(&key) {
            let (fetch, source, underlying, expiry) = (self.fetch, key.0, key.1.clone(), key.2);
            let ticket = Arc::new(());
            let wanted = Arc::downgrade(&ticket);
            let job = move || {
                if wanted.strong_count() == 0 {
                    return Err(ProviderError::interrupted(source));
                }
                let chain = fetch(source, &underlying, expiry)?;
                if wanted.strong_count() == 0 {
                    return Err(ProviderError::interrupted(source));
                }
                Ok(Prepared::new(chain, source, &underlying, expiry))
            };
            let receive = work_queue::start_search(source, Some(ctx.into()), job);
            self.pending = Some(Flight {
                key,
                receive,
                _ticket: ticket,
            });
        }
    }

    /// The answer for the open chain's date; `None` while it is on the way.
    pub(super) fn answer(&self) -> Option<&Reply> {
        let open = self.open.as_ref()?;
        let key = (open.source, open.underlying.clone(), open.expiry);
        self.answers.get(&key)
    }

    fn chain(&self) -> Option<&Prepared> {
        self.answer()?.as_deref().ok()
    }

    /// The date shown: the one chosen, else the one the answer turned out to be.
    pub fn expiry(&self) -> Option<i64> {
        self.open.as_ref()?.expiry.or_else(|| self.chain()?.expiry)
    }

    /// Every date of the open chain, from whichever answer has them: they stay in the pull-down
    /// while another date is on the way.
    pub fn expiries(&self) -> &[i64] {
        &self.dates
    }

    pub fn underlying_price(&self) -> Option<f64> {
        self.chain()?.underlying_price
    }

    /// The strikes of the open date that begin as `filter` does, lowest first, each with its call
    /// and its put.
    pub fn strikes(&self, filter: &str) -> Vec<StrikeRow> {
        let (Some(source), Some(chain)) = (self.source(), self.chain()) else {
            return Vec::new();
        };
        // An explicitly requested leg is never substituted by the nearest strike or the
        // opposite side. Once confirmed, present its neighbours for ordinary browsing.
        let filter = if let Some(expected) = self.requested() {
            if !chain.rows.iter().any(|(_, row)| {
                row.strike == expected.strike()
                    && row.contract(expected.right).is_some_and(|leg| {
                        source.option(&leg.quote.symbol).as_ref() == Some(expected)
                    })
            }) {
                return Vec::new();
            }
            ""
        } else {
            filter.trim()
        };
        let mut rows: Vec<_> = chain
            .rows
            .iter()
            .filter(|(label, _)| label.starts_with(filter))
            .map(|(_, row)| StrikeRow {
                side: self.right(),
                ..row.clone()
            })
            .collect();
        if let Some(price) = chain.underlying_price {
            let at = rows.iter().position(|row| row.strike >= price);
            match (at, rows.last_mut()) {
                (Some(at), _) => {
                    rows[at].price_line = Some(PriceLine {
                        price,
                        below: false,
                    });
                }
                (None, Some(last)) => last.price_line = Some(PriceLine { price, below: true }),
                (None, None) => {}
            }
        }
        rows
    }

    pub(super) fn aiming(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.aim.is_some())
    }

    /// Which of the listed `strikes` the highlight should move to, once, when they first show.
    pub fn take_aim(&mut self, strikes: &[f64]) -> Option<usize> {
        if strikes.is_empty() {
            return None;
        }
        let price = self.underlying_price();
        let target = match self.open.as_mut()?.aim.take()? {
            Aim::Strike(strike) => strike,
            Aim::Money => price?,
        };
        (0..strikes.len()).min_by(|&a, &b| {
            let from = |at: usize| (strikes[at] - target).abs();
            from(a).total_cmp(&from(b))
        })
    }
}

/// A contract as a market that can be picked: `AAPL261218C00200000 — AAPL Dec 18 2026 200 Call`.
pub fn result(source: DataSource, symbol: &str) -> SearchResult {
    let label = option::parse(symbol).map_or_else(
        || symbol.to_owned(),
        |contract| format!("{symbol}{NAME_SEPARATOR}{}", contract.name()),
    );
    SearchResult::new(source, label, symbol)
}

/// The stocks and funds offered before anything is typed: the well-known ones.
pub fn popular_underlyings(source: DataSource) -> Vec<SearchResult> {
    well_known::STOCKS
        .iter()
        .map(|stock| {
            let label = format!("{}{NAME_SEPARATOR}{}", stock.ticker, stock.company);
            SearchResult::new(source, label, stock.ticker)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(symbol: &str) -> OptionQuote {
        OptionQuote {
            symbol: symbol.to_owned(),
            strike: option::parse(symbol).expect("contract").strike(),
            last: Some(1.0),
            close: None,
            bid: None,
            ask: None,
            volume: None,
            open_interest: None,
            implied_volatility: None,
            in_the_money: false,
        }
    }

    const YAHOO: DataSource = DataSource::Yahoo;

    fn unreachable_fetch(source: DataSource, _: &str, _: Option<i64>) -> Answer {
        Err(ProviderError::interrupted(source))
    }

    /// An open chain with `calls` already answered.
    fn answered(calls: &[&str], price: f64) -> Options {
        answered_with(calls, price, |_| {})
    }
    fn answered_with(calls: &[&str], price: f64, change: impl FnOnce(&mut OptionChain)) -> Options {
        let mut options = Options::new(unreachable_fetch);
        options.open(YAHOO, "aapl");
        let expiry = option::parse(calls[0]).expect("contract").expiry_day;
        let mut chain = OptionChain {
            underlying: "AAPL".into(),
            underlying_price: Some(price),
            expiries: vec![expiry, expiry + 28],
            expiry: Some(expiry),
            calls: calls.iter().map(|symbol| quote(symbol)).collect(),
            puts: Vec::new(),
        };
        change(&mut chain);
        let prepared = Prepared::new(chain, YAHOO, "AAPL", None);
        options.dates.clone_from(&prepared.expiries);
        options
            .answers
            .insert((YAHOO, "AAPL".into(), None), Ok(prepared));
        options
    }

    const CALLS: [&str; 3] = [
        "AAPL261218C00190000",
        "AAPL261218C00200000",
        "AAPL261218C00210000",
    ];

    #[test]
    fn the_highlight_goes_to_the_money_once() {
        let mut options = answered(&CALLS, 202.0);
        let rows = options.strikes("");
        assert_eq!(rows.len(), 3);
        let strikes: Vec<f64> = rows.iter().map(|row| row.strike).collect();
        assert_eq!(options.take_aim(&strikes), Some(1));
        assert_eq!(options.take_aim(&strikes), None);
    }

    #[test]
    fn the_box_narrows_the_strikes_and_a_strike_with_one_side_falls_back_to_it() {
        let mut options = answered(&CALLS, 200.0);
        let narrowed = options.strikes("21");
        assert_eq!(narrowed.len(), 1);
        assert_eq!(
            narrowed[0].active().and_then(|row| row.result.company()),
            Some("AAPL Dec 18 2026 210 Call")
        );
        // The chain has no puts: the cursor on the puts finds the call there is.
        options.set_right(Right::Put);
        let rows = options.strikes("");
        assert_eq!(rows.len(), 3);
        assert!(rows[0].put.is_none());
        assert_eq!(rows[0].active_side(), Right::Call);
        assert_eq!(options.expiries().len(), 2);
    }

    #[test]
    fn a_strike_holds_its_call_and_its_put() {
        let mut options = answered_with(&CALLS, 200., |chain| {
            chain.puts = ["AAPL261218P00200000", "AAPL261218P00220000"]
                .iter()
                .map(|symbol| quote(symbol))
                .collect()
        });
        let rows = options.strikes("");
        let strikes: Vec<f64> = rows.iter().map(|row| row.strike).collect();
        assert_eq!(strikes, [190.0, 200.0, 210.0, 220.0]);
        assert!(rows[1].call.is_some() && rows[1].put.is_some());
        assert!(rows[0].put.is_none());
        assert!(rows[3].call.is_none());
        // The side is the cursor's, where the strike has it.
        assert_eq!(rows[1].active_side(), Right::Call);
        options.set_right(Right::Put);
        let rows = options.strikes("");
        assert_eq!(rows[1].active_side(), Right::Put);
        assert_eq!(rows[0].active_side(), Right::Call);
        assert_eq!(
            rows[3].active().map(|row| row.result.full_symbol.as_str()),
            Some("AAPL261218P00220000")
        );
    }

    #[test]
    fn the_price_line_sits_above_the_first_strike_at_or_over_it() {
        let line = |price: f64| -> Vec<Option<PriceLine>> {
            answered(&CALLS, price)
                .strikes("")
                .iter()
                .map(|row| row.price_line)
                .collect()
        };
        let at = |price, below| Some(PriceLine { price, below });
        assert_eq!(line(202.0), [None, None, at(202.0, false)]);
        assert_eq!(line(200.0), [None, at(200.0, false), None]);
        assert_eq!(line(150.0), [at(150.0, false), None, None]);
        assert_eq!(line(300.0), [None, None, at(300.0, true)]);
    }

    #[test]
    fn a_full_open_interest_bar_is_the_largest_of_the_date() {
        let options = answered_with(&CALLS, 200., |chain| {
            chain.calls[1].open_interest = Some(9_000);
            chain.calls[2].open_interest = Some(400);
        });
        let rows = options.strikes("");
        assert!(rows.iter().all(|row| row.peak_open_interest == 9_000));
    }

    #[test]
    fn a_contract_chart_opens_its_own_chain_at_its_strike() {
        let mut options = Options::new(unreachable_fetch);
        assert!(!options.open_at(YAHOO, "AAPL"));
        assert!(!options.open_at(DataSource::Binance, "AAPL261218P00200000"));
        assert!(options.open_at(YAHOO, "AAPL261218P00200000"));
        assert_eq!(options.underlying(), Some("AAPL"));
        assert_eq!(options.right(), Right::Put);
        assert_eq!(
            options.expiry(),
            Some(option::parse("AAPL261218P00200000").unwrap().expiry_day)
        );
        options.close();
        assert_eq!(options.underlying(), None);
    }

    #[test]
    fn each_source_keeps_its_own_chain_of_a_stock() {
        let mut options = answered(&CALLS, 200.0);
        assert_eq!(
            options.strikes("")[0]
                .active()
                .expect("a call")
                .result
                .source,
            YAHOO
        );
        options.open(DataSource::Alpaca, "AAPL");
        assert!(options.answer().is_none(), "Yahoo's answer is not Alpaca's");
        assert!(options.expiries().is_empty());
    }
}
