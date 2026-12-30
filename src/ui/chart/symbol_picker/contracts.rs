//! The picker’s boundary with the contracts and chains provided by the market crates.
//! Keep every selection on a returned identity. Terms and dates are optional facts.

use super::{DataSource, SearchResult};
use crate::i18n::datetime;
pub(super) use local_charts_market_core::market::ibkr_listing::{self, FutureExpiry, Kind};
use local_charts_market_core::{
    calendar::{civil_from_days, days_from_civil},
    market::session,
};

pub(super) struct Dates {
    pub delivery: Option<String>,
    pub expiry: Option<String>,
    pub remaining: Option<i64>,
}

pub(super) fn dates(details: &FutureExpiry, now: i64) -> Dates {
    let delivery = details
        .month
        .filter(|month| (1..=12).contains(&(month % 100)) && (1..=9999).contains(&(month / 100)))
        .map(|month| datetime::month_year(i64::from(month / 100), i64::from(month % 100)));
    let expiry = details.expiry.and_then(|date| {
        let day = i64::from(date);
        let (y, m, d) = (day / 10000, day / 100 % 100, day % 100);
        if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        let epoch = days_from_civil(y, m, d);
        (civil_from_days(epoch) == (y, m, d)).then_some((y, m, d, epoch))
    });
    Dates {
        delivery,
        expiry: expiry.map(|(y, m, d, _)| datetime::date(y, m, d)),
        remaining: expiry.map(|(_, _, _, day)| day - session::local_day(now)),
    }
}

pub(super) struct Terms {
    pub tick: f64,
    pub point: f64,
    pub currency: String,
}

pub(super) fn terms(hit: &SearchResult) -> Option<Terms> {
    let source = hit.source;
    let id = &hit.full_symbol;
    if source != DataSource::Ibkr
        || !hit.future.as_deref().is_some_and(|details| {
            ibkr_listing::parse(id).is_some_and(|listing| {
                listing.ticker == hit.ticker()
                    && ibkr_listing::future_query(listing.ticker).is_some_and(|query| {
                        query.root == details.root
                            && query.exchange == listing.exchange
                            && query.currency == listing.currency
                    })
            })
        })
    {
        return None;
    }
    let tick = source.min_tick(id)?;
    let point = source.money_point_value(id);
    if !tick.is_finite() || tick <= 0. || !point.is_finite() || point <= 0. {
        return None;
    }
    Some(Terms {
        tick,
        point,
        currency: source.money_currency(id),
    })
}

pub(super) use local_charts_market::venue::options::{OptionChain, OptionQuote};
pub(super) use local_charts_market_core::market::option::{self, OptionContract, Right};
pub(super) use local_charts_market_core::market::option_price;
pub(super) fn expiry_label(day: i64) -> String {
    let (year, month, date) = civil_from_days(day);
    datetime::date(year, month, date)
}

/// Read the contract name a chart and its search result already display. The normalized
/// OCC code is for parsing only. Only a matching quote returned by the chain is a pick.
pub(super) fn option_request(text: &str) -> Option<OptionContract> {
    if text.len() > 128 {
        return None;
    }
    if let Some(occ) = option::parse(text) {
        return Some(occ);
    }
    fn number(s: &str, len: usize) -> Option<u32> {
        if s.len() > len || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }
    fn month(name: &str) -> Option<u32> {
        let key = name.trim_end_matches('.').to_lowercase();
        [
            "january",
            "february",
            "march",
            "april",
            "may",
            "june",
            "july",
            "august",
            "september",
            "october",
            "november",
            "december",
        ]
        .iter()
        .position(|m| key == *m || key == m[..3])
        .or_else(|| {
            (0..12).find(|&i| {
                datetime::month_short((i + 1) as i64)
                    .trim_end_matches('.')
                    .to_lowercase()
                    == key
            })
        })
        .map(|i| i as u32 + 1)
    }
    let fields = text.split_whitespace().collect::<Vec<_>>();
    let (root, y, m, d, strike, right) = match fields.as_slice() {
        [root, mon, day, year, strike, right] => {
            let (m, d) = if let Some(m) = month(mon) {
                (m, number(day.trim_end_matches(','), 2)?)
            } else {
                (month(day)?, number(mon, 2)?)
            };
            (*root, number(year, 4)?, m, d, *strike, *right)
        }
        [root, date, strike, right] => {
            let mut day = date.split('-');
            let (y, m, d) = (
                number(day.next()?, 4)?,
                number(day.next()?, 2)?,
                number(day.next()?, 2)?,
            );
            if day.next().is_some() {
                return None;
            }
            (*root, y, m, d, *strike, *right)
        }
        _ => return None,
    };
    if !(2000..=2099).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let letter = if right.eq_ignore_ascii_case("call") {
        'C'
    } else if right.eq_ignore_ascii_case("put") {
        'P'
    } else {
        return None;
    };
    let (whole, fraction) = match strike.split_once('.') {
        Some((_, "")) => return None,
        Some((whole, digits)) => (
            whole,
            number(digits, 3)? * 10u32.pow(3 - digits.len() as u32),
        ),
        None => (strike, 0),
    };
    let millis = number(whole, 5)? * 1000 + fraction;
    option::parse(&format!(
        "{root}{:02}{m:02}{d:02}{letter}{millis:08}",
        y % 100
    ))
}

/// Reject a nearest expiry, a different underlying or an inconsistent leg. Never move
/// a price from one side to the other when a provider omits a contract.
pub(super) fn check_chain(
    chain: &mut OptionChain,
    source: DataSource,
    symbol: &str,
    requested: Option<i64>,
) {
    // The OCC identities returned here encode years 2000 through 2099.
    // Do not let a malformed date reach calendar math or the expiry menu.
    let dates = days_from_civil(2000, 1, 1)..=days_from_civil(2099, 12, 31);
    chain.expiries.retain(|day| dates.contains(day));
    chain.expiries.sort_unstable();
    chain.expiries.dedup();
    chain.expiry = chain.expiry.filter(|day| dates.contains(day));
    let same = chain.underlying.eq_ignore_ascii_case(symbol);
    if !same || chain.expiry.is_none() || requested.is_some_and(|day| chain.expiry != Some(day)) {
        if !same {
            chain.expiries.clear();
        }
        chain.calls.clear();
        chain.puts.clear();
        chain.underlying_price = None;
        chain.expiry = None;
        return;
    }
    chain.underlying_price = chain.underlying_price.filter(|p| p.is_finite() && *p > 0.);
    let root = symbol.replace(['.', '-'], "");
    for (side, quotes) in [
        (Right::Call, &mut chain.calls),
        (Right::Put, &mut chain.puts),
    ] {
        quotes.retain_mut(|quote| {
            if !source.option(&quote.symbol).is_some_and(|c| {
                c.root.eq_ignore_ascii_case(&root)
                    && Some(c.expiry_day) == chain.expiry
                    && c.right == side
                    && c.strike() == quote.strike
            }) {
                return false;
            }
            for value in [
                &mut quote.bid,
                &mut quote.ask,
                &mut quote.last,
                &mut quote.implied_volatility,
            ] {
                *value = value.filter(|v| v.is_finite() && *v >= 0.);
            }
            true
        });
        // A venue can repeat a leg. Identical copies are harmless, but there is
        // no ordering or timestamp with which to choose between conflicting marks.
        quotes.sort_by(|a, b| a.strike.total_cmp(&b.strike));
        let mut conflicts = std::collections::HashSet::new();
        quotes.dedup_by(|next, prev| {
            if prev.strike != next.strike {
                return false;
            }
            if prev != next {
                conflicts.insert(prev.strike.to_bits());
            }
            true
        });
        if !conflicts.is_empty() {
            quotes.retain(|q| !conflicts.contains(&q.strike.to_bits()));
        }
    }
}

/// Chains carry no delivery flags or trade times. Only a known feed delay
/// can qualify their prices, even when a live underlying quote is available.
pub(super) fn chain_status(
    leg: Option<&SearchResult>,
    price: Option<f64>,
) -> crate::model::watchlist::quote::Freshness {
    use crate::model::watchlist::quote::Freshness;
    if !price.is_some_and(|v| v.is_finite() && v >= 0.) {
        Freshness::Unavailable
    } else if leg.is_some_and(|m| m.source.data_delay(&m.full_symbol).is_some()) {
        Freshness::Delayed
    } else {
        Freshness::Unverified
    }
}
