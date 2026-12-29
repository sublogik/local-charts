//! Which contract a symbol is, and the symbol search. The Web API knows a market by its number
//! (`conid`) alone. A listing outside the US carries it in its id; a US ticker and an option are
//! looked up once and kept for the connection.
//!
//! The ids made here are the ones Trader Workstation's answers make, so a chart opened through one
//! program is the same chart through the other.

use super::endpoint::Endpoint;
use super::{DesktopGateway, number, options};
use crate::service::wiring::gateway::{PAXOS_CRYPTO, normalize_search_query, parse_fx_pair};
use local_charts_market::ports::gateway::{DesktopFault, Error, Share};
use local_charts_market_core::DataSource;
use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::ibkr_listing::{self, FutureExpiry, FutureQuery, Kind};
use local_charts_market_core::market::{option, session};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The most tickers and contracts named in one question.
const BATCH: usize = 50;
/// How long a ticker IBKR did not know is not asked about again.
const UNKNOWN_FOR: Duration = Duration::from_secs(60);
/// The most listings of a search that are looked into.
const MOST_FOUND: usize = 30;
/// How many of a root's contracts are named: each takes a question of its own.
const EXPIRIES: usize = 12;
/// IBKR's number for a bond issuer, which is no contract.
const NO_CONTRACT: i64 = 2_147_483_647;

/// What history is asked by.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Contract {
    pub(super) conid: i64,
    pub(super) exchange: String,
}

#[derive(Default)]
pub(super) struct Contracts {
    shares: Mutex<HashMap<String, Result<i64, Instant>>>,
    /// The tickers someone waits for; whoever asks next asks for all of them.
    wanted: Mutex<BTreeSet<String>>,
    asking: Mutex<()>,
    /// The names of companies, by ticker.
    names: Mutex<HashMap<String, String>>,
    futures: Mutex<HashMap<String, (i64, Vec<Share>)>>,
}

impl Contracts {
    pub(super) fn clear(&self) {
        lock(&self.shares).clear();
        lock(&self.names).clear();
        lock(&self.futures).clear();
    }

    pub(super) fn name(&self, ticker: &str) -> Option<String> {
        lock(&self.names).get(ticker).cloned()
    }

    pub(super) fn remember_name(&self, ticker: &str, name: &str) {
        if !name.is_empty() {
            lock(&self.names).insert(ticker.to_owned(), name.to_owned());
        }
    }

    pub(super) fn known(&self, ticker: &str) -> Option<i64> {
        lock(&self.shares).get(ticker)?.ok()
    }
}

pub(super) fn unknown() -> Error {
    Error::Refused {
        code: 200,
        message: "No contract of this name".to_owned(),
    }
}

/// A whole number IBKR may write as text.
pub(super) fn whole(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default().trim()
}

impl DesktopGateway {
    /// The contract `ticker` names.
    pub(super) fn contract(&self, ticker: &str) -> Result<Contract, Error> {
        if let Some(listing) = ibkr_listing::parse(ticker) {
            let routed = matches!(listing.kind, Kind::Stock | Kind::Cfd);
            return Ok(Contract {
                conid: i64::from(listing.con_id),
                exchange: if routed { "SMART" } else { listing.exchange }.to_owned(),
            });
        }
        let conid = if option::parse(ticker).is_some() {
            options::conid(self, ticker)?
        } else {
            self.resolve(&[ticker])?;
            self.contracts.known(ticker).ok_or_else(unknown)?
        };
        Ok(Contract {
            conid,
            exchange: "SMART".to_owned(),
        })
    }

    /// Finds the contracts of the US shares `tickers` that are not known yet, in as few questions as
    /// can be: everybody's go together.
    pub(super) fn resolve(&self, tickers: &[&str]) -> Result<(), Error> {
        let missing = |ticker: &str| match lock(&self.contracts.shares).get(ticker) {
            Some(Ok(_)) => false,
            Some(Err(at)) => at.elapsed() >= UNKNOWN_FOR,
            None => true,
        };
        let mine: Vec<&str> = tickers
            .iter()
            .copied()
            .filter(|ticker| missing(ticker))
            .collect();
        if mine.is_empty() {
            return Ok(());
        }
        lock(&self.contracts.wanted).extend(mine.iter().map(|ticker| (*ticker).to_owned()));
        let _asking = lock(&self.contracts.asking);
        while mine.iter().any(|ticker| missing(ticker)) {
            let batch: Vec<String> = {
                let mut wanted = lock(&self.contracts.wanted);
                let mut batch: BTreeSet<String> =
                    mine.iter().map(|ticker| (*ticker).to_owned()).collect();
                batch.append(&mut wanted);
                let mut batch: Vec<_> =
                    batch.into_iter().filter(|ticker| missing(ticker)).collect();
                wanted.extend(batch.drain(batch.len().min(BATCH)..));
                batch
            };
            if batch.is_empty() {
                break;
            }
            self.ask_shares(&batch)?;
        }
        Ok(())
    }

    fn ask_shares(&self, tickers: &[String]) -> Result<(), Error> {
        let epoch = self.queue.epoch();
        let ask = |tickers: Vec<String>| {
            let for_whom = tickers.first().cloned().unwrap_or_default();
            self.queue.ask(Endpoint::Stocks { tickers }, &for_whom)
        };
        let answer = ask(tickers.to_vec())?;
        let mut found: HashMap<&String, i64> = tickers
            .iter()
            .filter_map(|ticker| Some((ticker, us_share(&answer[ticker.as_str()])?)))
            .collect();
        // IBKR writes a share class with a space, as its other programs do; if not, with a dot.
        let classes: Vec<&String> = tickers
            .iter()
            .filter(|ticker| ticker.contains(' ') && !found.contains_key(ticker))
            .collect();
        if !classes.is_empty() {
            let dotted = |ticker: &str| ticker.replace(' ', ".");
            let answer = ask(classes.iter().map(|ticker| dotted(ticker)).collect())?;
            for ticker in classes {
                if let Some(conid) = us_share(&answer[dotted(ticker).as_str()]) {
                    found.insert(ticker, conid);
                }
            }
        }
        if self.queue.epoch() != epoch {
            return Err(Error::ConnectionLost);
        }
        let mut shares = lock(&self.contracts.shares);
        for ticker in tickers {
            let conid = found.get(ticker).copied().ok_or_else(Instant::now);
            shares.insert(ticker.clone(), conid);
        }
        Ok(())
    }

    /// What IBKR says of each of `conids`.
    pub(super) fn definitions(
        &self,
        conids: &[i64],
        ticker: &str,
    ) -> Result<HashMap<i64, Definition>, Error> {
        let mut found = HashMap::new();
        for conids in conids.chunks(BATCH) {
            let conids = conids.to_vec();
            let answer = self.queue.ask(Endpoint::Definitions { conids }, ticker)?;
            let rows = answer["secdef"]
                .as_array()
                .ok_or_else(|| Error::Malformed("secdef".to_owned()))?;
            found.extend(rows.iter().filter_map(definition));
        }
        Ok(found)
    }
}

/// The US share among the listings of a ticker.
fn us_share(listings: &Value) -> Option<i64> {
    listings
        .as_array()?
        .iter()
        .filter(|listing| listing["assetClass"] == "STK")
        .filter_map(|listing| listing["contracts"].as_array())
        .flatten()
        .find(|contract| contract["isUS"] == true)
        .and_then(|contract| whole(&contract["conid"]))
}

#[derive(Clone, Debug)]
pub(super) struct Definition {
    ticker: String,
    name: String,
    exchange: String,
    currency: String,
    pub(super) fund: bool,
}

fn definition(row: &Value) -> Option<(i64, Definition)> {
    let exchange = text(&row["listingExchange"]).to_uppercase();
    let definition = Definition {
        ticker: text(&row["ticker"]).to_owned(),
        name: text(&row["name"]).to_owned(),
        // `NASDAQ.NMS` and the like are tiers of the one exchange.
        exchange: if exchange.starts_with("NASDAQ.") {
            "NASDAQ".to_owned()
        } else {
            exchange
        },
        currency: text(&row["currency"]).to_uppercase(),
        fund: text(&row["type"]).eq_ignore_ascii_case("ETF"),
    };
    Some((whole(&row["conid"])?, definition))
}

/// Search. `raw` is what was typed, as Trader Workstation is asked.
pub(super) fn search(gateway: &DesktopGateway, raw: &str) -> Result<Vec<Share>, Error> {
    let (query, futures_only) = normalize_search_query(raw);
    if query.is_empty() {
        return Ok(Vec::new());
    }
    gateway.queue.check()?;
    let epoch = gateway.queue.epoch();
    let now = Instant::now();
    if let Some(rows) = lock(&gateway.directory).exact(epoch, raw, now) {
        return Ok(rows);
    }
    lock(&gateway.directory).last_sent = Some(now);
    let shares = find(gateway, raw, &query, futures_only)?;
    if gateway.queue.epoch() != epoch {
        return Err(Error::ConnectionLost);
    }
    lock(&gateway.directory).remember(epoch, raw, &shares, now);
    Ok(shares)
}

fn find(
    gateway: &DesktopGateway,
    raw: &str,
    query: &str,
    futures_only: bool,
) -> Result<Vec<Share>, Error> {
    let known = ibkr_listing::future_query(raw);
    if let Some(wanted) = known
        && (wanted.month.is_some() || futures_only)
    {
        let shares = futures(gateway, wanted)?;
        // `ES1!` asks for the continuous series, which this program does not have.
        return if shares.is_empty() && wanted.month.is_none() {
            Err(Error::Desktop(DesktopFault::ContinuousFuture))
        } else {
            Ok(shares)
        };
    }
    let possible = ibkr_listing::possible_root(raw);
    if futures_only && let Some(root) = possible {
        let wanted = ibkr_listing::future_query_for(raw, root, "", "");
        return wanted.map_or_else(|| Ok(Vec::new()), |wanted| futures(gateway, wanted));
    }
    if let Some((base, quote)) = parse_fx_pair(query)
        && let Some(pair) = currency_pair(gateway, &base, &quote)?
    {
        return Ok(vec![pair]);
    }
    let coin = query.to_uppercase();
    let coin = coin
        .strip_suffix("USD")
        .filter(|coin| !coin.is_empty())
        .unwrap_or(&coin);
    let is_coin = PAXOS_CRYPTO.contains(&coin);
    let asked = if is_coin { coin } else { query };
    let ask = |by_name| {
        let text = asked.to_owned();
        match gateway.queue.ask(Endpoint::Search { text, by_name }, query) {
            // Nothing of that name is an empty list.
            Err(Error::Refused {
                code: 162 | 200, ..
            }) => Ok(Vec::new()),
            answer => answer.map(|answer| found(&answer)),
        }
    };
    let mut rows = ask(false)?;
    if rows.is_empty() && query.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
        rows = ask(true)?;
    }
    let has_futures = known.is_some()
        || rows
            .iter()
            .any(|row| row.futures && row.symbol.eq_ignore_ascii_case(query));
    rows.retain(|row| row.kind.is_some());
    rows.truncate(MOST_FOUND);
    let mut seen = HashSet::new();
    let conids: Vec<i64> = rows
        .iter()
        .map(|row| row.conid)
        .filter(|conid| seen.insert(*conid))
        .collect();
    let definitions = if conids.is_empty() {
        HashMap::new()
    } else {
        gateway.definitions(&conids, query)?
    };
    let mut shares = Vec::new();
    if has_futures
        && let Some(wanted) = known.or_else(|| ibkr_listing::future_query_for(raw, query, "", ""))
    {
        shares.extend(futures(gateway, wanted)?);
    }
    for row in rows {
        let Some(kind) = row.kind else { continue };
        // An id without the currency would name another market.
        let Some(about) = definitions
            .get(&row.conid)
            .filter(|about| about.currency.len() == 3 && !about.exchange.is_empty())
        else {
            continue;
        };
        let Ok(con_id) = i32::try_from(row.conid) else {
            continue;
        };
        if shares.iter().any(|share: &Share| share.con_id == con_id) {
            continue;
        }
        let ticker = if row.symbol.is_empty() {
            &about.ticker
        } else {
            &row.symbol
        };
        let name = [&about.name, &row.name, ticker]
            .into_iter()
            .find(|name| !name.is_empty())
            .cloned()
            .unwrap_or_default();
        gateway.contracts.remember_name(ticker, &name);
        shares.push(Share {
            con_id,
            kind,
            ticker: ticker.clone(),
            name,
            exchange: about.exchange.clone(),
            currency: about.currency.clone(),
            fund: kind == Kind::Stock && about.fund,
            future: None,
        });
    }
    Ok(shares)
}

/// One listing of a search's answer.
#[derive(Debug)]
struct Found {
    conid: i64,
    symbol: String,
    name: String,
    /// `None` for one the app does not chart.
    kind: Option<Kind>,
    /// It has futures.
    futures: bool,
}

fn found(answer: &Value) -> Vec<Found> {
    let mut all = Vec::new();
    for row in answer.as_array().into_iter().flatten() {
        let symbol = text(&row["symbol"]);
        let about = text(&row["description"]).to_uppercase();
        let sections: Vec<&Value> = row["sections"].as_array().into_iter().flatten().collect();
        let has = |kind: &str| sections.iter().any(|section| section["secType"] == kind);
        let mut add = |conid: Option<i64>, kind| {
            if let Some(conid) = conid.filter(|conid| *conid > 0 && *conid != NO_CONTRACT) {
                all.push(Found {
                    conid,
                    symbol: symbol.to_owned(),
                    name: text(&row["companyName"]).to_owned(),
                    kind,
                    futures: has("FUT"),
                });
            }
        };
        let coin = sections.iter().any(|section| {
            section["secType"] == "CRYPTO"
                && (about.contains("PAXOS")
                    || text(&section["exchange"]).to_uppercase().contains("PAXOS"))
        });
        let own = if has("STK") {
            Some(Kind::Stock)
        } else if has("IND") {
            Some(Kind::Index)
        } else if has("BOND") {
            Some(Kind::Bond)
        } else {
            coin.then_some(Kind::Crypto)
        };
        add(whole(&row["conid"]), own);
        for section in &sections {
            if section["secType"] == "CFD" {
                add(whole(&section["conid"]), Some(Kind::Cfd));
            }
        }
    }
    all
}

/// The pair as IBKR trades it: `EUR.USD` is listed, `USD.EUR` is not.
fn currency_pair(
    gateway: &DesktopGateway,
    base: &str,
    quote: &str,
) -> Result<Option<Share>, Error> {
    let ticker = format!("{base}.{quote}");
    for currency in [base, quote] {
        let ask = Endpoint::CurrencyPairs {
            currency: currency.to_owned(),
        };
        let answer = match gateway.queue.ask(ask, &ticker) {
            Err(Error::Refused { code, .. }) if code != 100 => continue,
            answer => answer?,
        };
        let conid = answer[currency]
            .as_array()
            .into_iter()
            .flatten()
            .find(|pair| pair["symbol"] == ticker.as_str())
            .and_then(|pair| whole(&pair["conid"]))
            .and_then(|conid| i32::try_from(conid).ok());
        if let Some(con_id) = conid {
            return Ok(Some(Share {
                con_id,
                kind: Kind::Forex,
                name: ticker.clone(),
                ticker,
                exchange: "IDEALPRO".to_owned(),
                currency: quote.to_owned(),
                fund: false,
                future: None,
            }));
        }
    }
    Ok(None)
}

/// The dated contracts of a root, soonest first, or the one delivery asked for. There is no
/// continuous series, and the front month is never put in its place.
fn futures(gateway: &DesktopGateway, wanted: FutureQuery<'_>) -> Result<Vec<Share>, Error> {
    let root = wanted.root.to_uppercase();
    let today = {
        let (year, month, day) = civil_from_days(session::local_day(gateway.now_ms()));
        year * 10_000 + month * 100 + day
    };
    let key = match (wanted.month, wanted.year) {
        (Some(month), Some(year)) => format!("{root}/{month}/{year}"),
        _ => root.clone(),
    };
    if let Some((day, held)) = lock(&gateway.contracts.futures).get(&key)
        && *day == today
    {
        return Ok(held.clone());
    }
    let answer = match gateway
        .queue
        .ask(Endpoint::Futures { root: root.clone() }, &root)
    {
        Err(Error::Refused {
            code: 162 | 200, ..
        }) => return Ok(Vec::new()),
        answer => answer?,
    };
    let mut dated: Vec<(i64, i64)> = answer[root.as_str()]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((whole(&row["expirationDate"])?, whole(&row["conid"])?)))
        .filter(|(expiry, _)| *expiry >= today)
        // Oil is delivered the month after it stops trading.
        .filter(|(expiry, _)| {
            wanted.month.is_none()
                || (0..=2).any(|later| wanted.matches_delivery(month_after(expiry / 100, later)))
        })
        .collect();
    dated.sort_unstable();
    dated.truncate(EXPIRIES);
    let conids: Vec<i64> = dated.iter().map(|(_, conid)| *conid).collect();
    if conids.is_empty() {
        return Ok(Vec::new());
    }
    let definitions = gateway.definitions(&conids, &root)?;
    let mut shares = Vec::new();
    for (expiry, conid) in dated {
        let Some(about) = definitions.get(&conid) else {
            continue;
        };
        let elsewhere = !wanted.exchange.is_empty() && about.exchange != wanted.exchange;
        if elsewhere || about.currency.len() != 3 || about.exchange.is_empty() {
            continue;
        }
        let info = gateway.queue.ask(Endpoint::ContractInfo { conid }, &root)?;
        let local = text(&info["local_symbol"]);
        let month = number(&info["contract_month"]).map(|month| month as u32);
        let (Ok(con_id), false) = (i32::try_from(conid), local.is_empty()) else {
            continue;
        };
        let future = FutureExpiry {
            root: root.clone(),
            month,
            expiry: u32::try_from(expiry).ok(),
            continuous: false,
        };
        if !wanted.matches_listing(local, &future) {
            continue;
        }
        shares.push(Share {
            con_id,
            kind: Kind::Future,
            ticker: local.to_owned(),
            name: if about.name.is_empty() {
                root.clone()
            } else {
                about.name.clone()
            },
            exchange: about.exchange.clone(),
            currency: about.currency.clone(),
            fund: false,
            future: Some(future),
        });
    }
    lock(&gateway.contracts.futures).insert(key, (today, shares.clone()));
    Ok(shares)
}

/// The month `later` months after `month` (`YYYYMM`).
fn month_after(month: i64, later: i64) -> u32 {
    let months = month / 100 * 12 + month % 100 - 1 + later;
    (months / 12 * 100 + months % 12 + 1) as u32
}

/// The name of the company behind `symbol`, asked for once.
pub(super) fn name(gateway: &DesktopGateway, symbol: &str) -> Option<String> {
    let ticker = symbol.replace('.', " ");
    if let Some(name) = gateway.contracts.name(&ticker) {
        return Some(name);
    }
    gateway.resolve(&[&ticker]).ok()?;
    let conid = gateway.contracts.known(&ticker)?;
    let about = gateway.definitions(&[conid], &ticker).ok()?;
    let name = about.get(&conid)?.name.clone();
    gateway.contracts.remember_name(&ticker, &name);
    Some(name)
}

/// The app's spelling of the share IBKR writes as `ticker`.
pub(super) fn display(ticker: &str) -> String {
    DataSource::Ibkr.display_symbol(ticker)
}
