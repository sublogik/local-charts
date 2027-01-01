//! The options of a share. The Web API names the contracts of one strike at a time, where Trader
//! Workstation sends a whole date at once, so a chain here holds the strikes nearest the share's
//! price. Every date of the month comes with them and is kept.

use super::endpoint::Endpoint;
use super::lookup::{unknown, whole};
use super::quotes::{self, Figures, MARKS};
use super::{DesktopGateway, number};
use crate::service::work_queue::{self, Urgency};
use local_charts_market::ports::gateway::{DesktopFault, Error, OptionMark};
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::option::{self, OptionContract};
use local_charts_market_core::market::session;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// How many strikes of a month are named: as many as the venue marks of a chain.
const STRIKES: usize = 20;

#[derive(Clone, Debug)]
struct Underlying {
    conid: i64,
    /// `YYYYMMDD` of each date, where IBKR says them.
    dates: Option<Vec<i64>>,
}

#[derive(Default)]
pub(super) struct Chains {
    underlyings: Mutex<HashMap<String, Underlying>>,
    conids: Mutex<HashMap<String, i64>>,
    /// The months whose strikes near the price have been read.
    months: Mutex<HashSet<(String, String)>>,
    reading: Mutex<()>,
}

impl Chains {
    pub(super) fn clear(&self) {
        lock(&self.underlyings).clear();
        lock(&self.conids).clear();
        lock(&self.months).clear();
    }
}

/// `JAN27`, as IBKR writes the month of `day`.
fn month_of(day: i64) -> String {
    const MONTHS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let (year, month, _) = civil_from_days(day);
    format!("{}{:02}", MONTHS[(month - 1) as usize], year % 100)
}

fn day_of(date: i64) -> i64 {
    days_from_civil(date / 10_000, date / 100 % 100, date % 100)
}

/// The US share `ticker`, which must be searched before IBKR names any of its options. A search
/// lists every exchange's share of that symbol, and does not say whose is whose.
fn underlying(gateway: &DesktopGateway, ticker: &str) -> Result<Underlying, Error> {
    if let Some(held) = lock(&gateway.chains.underlyings).get(ticker) {
        return Ok(held.clone());
    }
    gateway.resolve(&[ticker])?;
    let share = gateway.contracts.known(ticker).ok_or_else(unknown)?;
    let ask = Endpoint::Search {
        text: ticker.to_owned(),
        by_name: false,
    };
    let answer = gateway.queue.ask(ask, ticker)?;
    let row = answer
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| whole(&row["conid"]) == Some(share) && section(row, "STK").is_some())
        .ok_or_else(unknown)?;
    let dates = row["opt"].as_str().map(|dates| {
        dates
            .split(';')
            .filter(|date| date.len() == 8)
            .filter_map(|date| date.parse().ok())
            .collect()
    });
    let found = Underlying {
        conid: share,
        // No list at all is a share without options, unless it says it has some.
        dates: dates.or_else(|| section(row, "OPT").is_none().then(Vec::new)),
    };
    lock(&gateway.chains.underlyings).insert(ticker.to_owned(), found.clone());
    Ok(found)
}

fn section<'a>(row: &'a Value, kind: &str) -> Option<&'a Value> {
    row["sections"]
        .as_array()?
        .iter()
        .find(|section| section["secType"] == kind)
}

pub(super) fn expiries(gateway: &DesktopGateway, ticker: &str) -> Result<Vec<i64>, Error> {
    // An empty list says that there are no options, which is not known here.
    let dates = underlying(gateway, ticker)?
        .dates
        .ok_or(Error::Desktop(DesktopFault::OptionDates))?;
    let today = session::local_day(gateway.now_ms());
    let mut days: Vec<i64> = dates.into_iter().map(day_of).collect();
    days.retain(|day| *day >= today);
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

pub(super) fn contracts(
    gateway: &DesktopGateway,
    ticker: &str,
    expiry: i64,
) -> Result<Vec<String>, Error> {
    let month = month_of(expiry);
    let root = ticker.replace(' ', "");
    // Two chains of a month want the same answers.
    let _reading = lock(&gateway.chains.reading);
    let read = (ticker.to_owned(), month.clone());
    if !lock(&gateway.chains.months).contains(&read) {
        let share = underlying(gateway, ticker)?;
        let ask = Endpoint::Strikes {
            conid: share.conid,
            month: month.clone(),
        };
        let answer = gateway.queue.ask(ask, ticker)?;
        let mut strikes: Vec<f64> = ["call", "put"]
            .iter()
            .filter_map(|side| answer[*side].as_array())
            .flatten()
            .filter_map(number)
            .filter(|strike| strike.is_finite() && *strike > 0.0)
            .collect();
        strikes.sort_by(f64::total_cmp);
        strikes.dedup();
        let price = quotes::prices(gateway, &[ticker])
            .ok()
            .and_then(|prices| prices.first().map(|price| price.last))
            .or_else(|| strikes.get(strikes.len() / 2).copied())
            .unwrap_or_default();
        strikes.sort_by(|a, b| (a - price).abs().total_cmp(&(b - price).abs()));
        strikes.truncate(STRIKES);
        let epoch = gateway.queue.epoch();
        // The rest of the app goes before so many questions.
        work_queue::with_urgency(Urgency::Older, || {
            strikes
                .iter()
                .try_for_each(|strike| at_strike(gateway, &share, &root, &month, *strike))
        })?;
        if gateway.queue.epoch() != epoch {
            return Err(Error::ConnectionLost);
        }
        lock(&gateway.chains.months).insert(read);
    }
    let mut symbols: Vec<String> = lock(&gateway.chains.conids)
        .keys()
        .filter(|symbol| {
            option::parse(symbol)
                .is_some_and(|contract| contract.root == root && contract.expiry_day == expiry)
        })
        .cloned()
        .collect();
    symbols.sort_unstable();
    Ok(symbols)
}

/// Learns every contract of `month` at `strike`: both sides and all its dates.
fn at_strike(
    gateway: &DesktopGateway,
    share: &Underlying,
    root: &str,
    month: &str,
    strike: f64,
) -> Result<(), Error> {
    let ask = Endpoint::OptionInfo {
        conid: share.conid,
        month: month.to_owned(),
        strike: option::strike_text(strike),
    };
    let answer = match gateway.queue.ask(ask, root) {
        // A strike of another date of the month.
        Err(Error::Refused {
            code: 162 | 200, ..
        }) => return Ok(()),
        answer => answer?,
    };
    let mut conids = lock(&gateway.chains.conids);
    for row in answer.as_array().into_iter().flatten() {
        if let (Some(symbol), Some(conid)) = (symbol_of(row, root), whole(&row["conid"])) {
            conids.insert(symbol, conid);
        }
    }
    Ok(())
}

/// The OCC symbol of a contract. One adjusted for a split has a root of its own or another size and
/// is not on a hundred shares of this one. Such a symbol names a contract in dollars.
fn symbol_of(row: &Value, root: &str) -> Option<String> {
    let class = row["tradingClass"].as_str().unwrap_or(root);
    if class != root || number(&row["multiplier"]) != Some(100.0) {
        return None;
    }
    if row["currency"].as_str().is_some_and(|code| code != "USD") {
        return None;
    }
    let right = match row["right"].as_str()? {
        "C" => 'C',
        "P" => 'P',
        _ => return None,
    };
    let date =
        whole(&row["maturityDate"]).filter(|date| (10_000_101..=99_991_231).contains(date))?;
    let strike = (number(&row["strike"])? * 1_000.0).round() as i64;
    let symbol = format!("{root}{:06}{right}{strike:08}", date % 1_000_000);
    option::parse(&symbol).map(|_| symbol)
}

/// The contract an option's symbol names, for one that no chain has brought.
pub(super) fn conid(gateway: &DesktopGateway, symbol: &str) -> Result<i64, Error> {
    let held = || lock(&gateway.chains.conids).get(symbol).copied();
    if let Some(conid) = held() {
        return Ok(conid);
    }
    let contract: OptionContract = option::parse(symbol).ok_or_else(unknown)?;
    let share = match underlying(gateway, &contract.root) {
        // `BRKB` is the share IBKR writes as `BRK B`.
        Err(Error::Refused { code: 200, .. }) if contract.root.len() > 1 => {
            let (head, class) = contract.root.split_at(contract.root.len() - 1);
            underlying(gateway, &format!("{head} {class}"))?
        }
        share => share?,
    };
    let month = month_of(contract.expiry_day);
    at_strike(gateway, &share, &contract.root, &month, contract.strike())?;
    held().ok_or_else(unknown)
}

pub(super) fn marks(gateway: &DesktopGateway, symbols: &[&str]) -> Result<Vec<OptionMark>, Error> {
    let mut seen = HashSet::new();
    let mut known = Vec::new();
    for symbol in symbols {
        if !seen.insert(*symbol) || option::parse(symbol).is_none() {
            continue;
        }
        match conid(gateway, symbol) {
            Ok(conid) => known.push((*symbol, conid)),
            Err(Error::Refused { code: 200, .. }) => {}
            Err(error) => return Err(error),
        }
    }
    if known.is_empty() {
        return Ok(Vec::new());
    }
    let conids: Vec<i64> = known.iter().map(|(_, conid)| *conid).collect();
    let quoted = |figures: &Figures| {
        figures.refusal().is_some() || (figures.price(84).is_some() && figures.price(86).is_some())
    };
    gateway.await_figures(&conids, MARKS, quoted)?;
    let mut refused = None;
    let marks: Vec<OptionMark> = known
        .into_iter()
        .filter_map(|(symbol, conid)| {
            let figures = gateway.book.get(conid)?;
            if let Some(why) = figures.refusal() {
                refused = Some(why);
                return None;
            }
            Some(OptionMark {
                symbol: symbol.to_owned(),
                last: figures.trade(),
                close: figures.price(7741),
                bid: figures.price(84),
                ask: figures.price(86),
                volume: figures.count(7762).or_else(|| figures.count(87)),
                open_interest: figures.count(7638),
            })
        })
        .collect();
    match refused {
        Some(why) if marks.is_empty() => Err(why),
        _ => Ok(marks),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// IBKR's own example of a contract.
    #[test]
    fn a_contract_gets_the_symbol_trader_workstation_gives_it() {
        let row = json!({"conid":676_895_848,"symbol":"AAPL","secType":"OPT","right":"P",
            "strike":195.0,"currency":"USD","maturityDate":"20240105","multiplier":"100",
            "tradingClass":"AAPL"});
        let symbol = symbol_of(&row, "AAPL").unwrap();
        assert_eq!(symbol, "AAPL240105P00195000");
        let contract = option::parse(&symbol).unwrap();
        assert_eq!(contract.right, option::Right::Put);
        assert_eq!(month_of(contract.expiry_day), "JAN24");
        for (field, other) in [
            ("tradingClass", json!("AAPL1")),
            ("multiplier", json!("150")),
            ("right", json!("?")),
            ("currency", json!("CAD")),
            ("maturityDate", json!("2024")),
        ] {
            let mut row = row.clone();
            row[field] = other;
            assert_eq!(symbol_of(&row, "AAPL"), None, "{field}");
        }
    }
}
