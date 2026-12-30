use super::*;
use ibapi::contracts::{Contract as Wire, ContractDetails, OptionChain, OptionRight};
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use std::collections::HashMap;

fn valid(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 96 && !text.chars().any(char::is_control)
}

fn malformed() -> Error {
    Error::Malformed("invalid option contract".into())
}

pub(super) fn validate(u: &Underlying) -> Result<(), Error> {
    if u.id <= 0
        || !valid(&u.symbol)
        || !valid(&u.currency)
        || matches!(&u.asset, Asset::Future {exchange} if !valid(exchange))
    {
        return Err(malformed());
    }
    Ok(())
}

fn day(expiry: &ibapi::contracts::Expiry) -> Option<i64> {
    let d = expiry.date()?;
    Some(days_from_civil(
        d.year().into(),
        d.month().into(),
        d.day().into(),
    ))
}

/// Parameter strikes are only hints. Never construct the Cartesian product
/// of all strikes and dates. Each displayed row needs a contract id.
pub(super) fn catalog(
    underlying: &Arc<Underlying>,
    today: i64,
    chains: Vec<OptionChain>,
) -> Catalog {
    let mut result = Vec::new();
    for chain in chains {
        let Ok(multiplier) = chain.multiplier.parse::<f64>() else {
            continue;
        };
        if chain.underlying_contract_id != underlying.id
            || !valid(&chain.exchange)
            || !valid(&chain.trading_class)
            || multiplier <= 0.
            || !multiplier.is_finite()
        {
            continue;
        }
        let series = Arc::new(Series {
            underlying: underlying.clone(),
            exchange: chain.exchange.into(),
            class: chain.trading_class.into(),
            multiplier,
        });
        result.extend(
            chain
                .expirations
                .iter()
                .filter_map(day)
                .filter(|d| *d >= today)
                .map(|day| Expiry {
                    series: series.clone(),
                    day,
                }),
        );
    }
    result.into()
}

pub(super) fn details_request(expiry: &Expiry) -> Result<Wire, Error> {
    let s = &expiry.series;
    let u = &s.underlying;
    validate(u)?;
    if !(0..=2_932_896).contains(&expiry.day)
        || !valid(&s.exchange)
        || !valid(&s.class)
        || s.multiplier <= 0.
        || !s.multiplier.is_finite()
    {
        return Err(malformed());
    }
    let (year, month, day) = civil_from_days(expiry.day);
    // A missing date here would be a slow request for every option on the listing.
    let date = format!("{year:04}{month:02}{day:02}")
        .parse()
        .map_err(|_| malformed())?;
    Ok(Wire {
        symbol: u.symbol.as_ref().into(),
        security_type: Some(if matches!(u.asset, Asset::Future { .. }) {
            SecurityType::FuturesOption
        } else {
            SecurityType::Option
        }),
        last_trade_date_or_contract_month: Some(date),
        exchange: s.exchange.as_ref().into(),
        currency: u.currency.as_ref().into(),
        trading_class: s.class.to_string(),
        multiplier: Some(s.multiplier),
        ..Wire::default()
    })
}

pub(super) fn quote_request(c: &Contract) -> Result<Wire, Error> {
    let strike = c.strike * c.magnifier;
    if c.id <= 0
        || !strike.is_finite()
        || strike <= 0.
        || c.magnifier < 1.
        || !valid(&c.local_symbol)
    {
        return Err(malformed());
    }
    Ok(Wire {
        contract_id: c.id,
        local_symbol: c.local_symbol.to_string(),
        strike: Some(strike),
        right: Some(match c.right {
            Right::Call => OptionRight::Call,
            Right::Put => OptionRight::Put,
        }),
        ..details_request(&c.expiry)?
    })
}

pub(super) fn chain(
    expiry: &Expiry,
    details: Vec<ContractDetails>,
    at_ms: i64,
) -> Result<Chain, Error> {
    let wanted = details_request(expiry)?;
    let mut by_id = HashMap::new();
    for d in details {
        let c = d.contract;
        if d.underlying_contract_id != expiry.series.underlying.id
            || c.security_type != wanted.security_type
            || c.last_trade_date_or_contract_month != wanted.last_trade_date_or_contract_month
            || c.trading_class != wanted.trading_class
            || c.multiplier != wanted.multiplier
            || c.currency != wanted.currency
            || c.symbol != wanted.symbol
            || (c.exchange != wanted.exchange
                && !d
                    .valid_exchanges
                    .iter()
                    .any(|e| e == wanted.exchange.as_str()))
        {
            continue;
        }
        let Some(strike) = c.strike.filter(|v| v.is_finite() && *v > 0.) else {
            continue;
        };
        let Some(right) = c.right else {
            continue;
        };
        if c.contract_id <= 0
            || !valid(&c.local_symbol)
            || c.primary_exchange.as_str().len() > 96
            || d.price_magnifier < 0
        {
            continue;
        }
        let contract = Contract {
            id: c.contract_id,
            expiry: expiry.clone(),
            strike,
            right: match right {
                OptionRight::Call => Right::Call,
                OptionRight::Put => Right::Put,
            },
            local_symbol: c.local_symbol.into(),
            listing: c.primary_exchange.0.into(),
            magnifier: f64::from(d.price_magnifier.max(1)),
        };
        if let Some(previous) = by_id.insert(c.contract_id, contract.clone())
            && previous != contract
        {
            return Err(malformed());
        }
    }
    let mut contracts = by_id.into_values().collect::<Vec<_>>();
    contracts.sort_unstable_by(|a, b| a.strike.total_cmp(&b.strike));
    let mut rows = Vec::<Row>::new();
    for c in contracts {
        if rows.last().is_none_or(|r| r.strike != c.strike) {
            rows.push(Row {
                strike: c.strike,
                call: None,
                put: None,
            });
        }
        let row = rows.last_mut().unwrap();
        let slot = match c.right {
            Right::Call => &mut row.call,
            Right::Put => &mut row.put,
        };
        if slot.replace(Arc::new(c)).is_some() {
            return Err(malformed());
        }
    }
    Ok(Chain {
        expiry: expiry.clone(),
        at_ms,
        rows,
    })
}
