//! Ticket data only. The market connection already shares its message limiter
//! across all requests. OrderState comes from the separate reader, never from a
//! second preview here. Call on the reader/market workers, not from a view.

use super::{Error, TwsGateway};
use crate::model::ticket::{
    Band, BracketProof, Contract, Impact, Issue, Kind, Listing, Margin, Market, Money, Number,
    Product, Proof, Route, Session, Text, Tif, Time, Trigger, Window, valid_bands, valid_price,
};
use ibapi::contracts::{
    Contract as IbContract, ContractDetails, MarketRule, SecurityType, TradingSession,
};
use ibapi::orders::OrderState;
use jiff::tz::TimeZone;
use std::{collections::HashMap, sync::Arc};

pub(crate) trait MarketRules {
    fn rule(&self, id: i32) -> Result<MarketRule, Error>;
}

impl MarketRules for TwsGateway {
    fn rule(&self, id: i32) -> Result<MarketRule, Error> {
        self.call(|client| client.market_rule(id))
    }
}

/// The chart lookup supplies a resolved conId, including for a continuous
/// future. The version belongs to the very connection which returned the row.
pub(crate) trait TicketReader: MarketRules {
    fn details(&self, query: &IbContract) -> Result<(i32, Vec<ContractDetails>), Error>;
}

impl TicketReader for TwsGateway {
    fn details(&self, query: &IbContract) -> Result<(i32, Vec<ContractDetails>), Error> {
        self.call(|client| {
            Ok((
                client.server_version(),
                client.contract_details(query).fetch()?,
            ))
        })
    }
}

/// The reader joins its verified listing register by conId AND venue. Never
/// derive a listing from the chart alias, SMART, quote currency or language.
pub(crate) fn contract(
    d: &ContractDetails,
    listing: impl FnOnce(i32, &str) -> Listing,
) -> Result<Contract, Error> {
    let bad = || Error::Malformed("invalid IBKR trading contract".into());
    let c = &d.contract;
    let product = match c.security_type {
        Some(SecurityType::Stock) => Product::Stock,
        Some(SecurityType::Future) => Product::Future,
        Some(SecurityType::Option | SecurityType::FuturesOption) => Product::Option,
        _ => return Err(bad()),
    };
    let venue = if c.primary_exchange.is_empty() && product != Product::Stock {
        c.exchange.to_string()
    } else {
        c.primary_exchange.to_string()
    };
    let symbol = if product != Product::Stock && !c.local_symbol.trim().is_empty() {
        c.local_symbol.trim().to_owned()
    } else if product == Product::Option {
        // A root and a month cannot distinguish two strikes or rights.
        return Err(bad());
    } else {
        c.symbol.to_string()
    };
    let month = d.contract_month.as_ref().and_then(|m| m.month());
    let last = c.last_trade_date_or_contract_month.as_ref();
    let expiry = match product {
        Product::Stock => None,
        Product::Future => month
            .or_else(|| last.and_then(|v| v.month()))
            .map(|v| v.to_string())
            .or_else(|| last.and_then(|v| v.date()).map(|v| v.to_string())),
        Product::Option => last
            .and_then(|v| v.date())
            .map(|v| v.to_string())
            .or_else(|| {
                d.real_expiration_date
                    .as_ref()
                    .and_then(|v| v.date())
                    .map(|v| v.to_string())
            }),
    };
    let multiplier = match (c.multiplier, product) {
        (None, Product::Stock) => Number::ONE,
        (Some(n), _) => decimal(n).filter(|n| valid_price(*n)).ok_or_else(bad)?,
        _ => return Err(bad()),
    };
    if c.contract_id <= 0
        || d.price_magnifier <= 0
        || symbol.trim().is_empty()
        || c.currency.0.is_empty()
        || (product != Product::Stock && expiry.is_none())
    {
        return Err(bad());
    }
    let country = listing(c.contract_id, &venue);
    let mut instrument = Contract {
        conid: c.contract_id,
        symbol: symbol.into(),
        exchange: venue.into(),
        listing: country,
        currency: c.currency.to_string().into(),
        product,
        expiry: expiry.map(Into::into),
        last_trade: last_trade(d),
        multiplier,
        magnifier: d.price_magnifier as u32,
    };
    match instrument.check_listing() {
        Err(Issue::Canadian) => instrument.listing = Listing::Canadian,
        Err(_) => instrument.listing = Listing::Unknown,
        Ok(()) => (),
    }
    Ok(instrument)
}

/// Only publish a last-trade instant with both an actual day and a local
/// clock time. A contract month is not an expiration instant.
fn last_trade(d: &ContractDetails) -> Option<Time> {
    let day = d
        .contract
        .last_trade_date_or_contract_month
        .as_ref()?
        .date()?;
    let time = d.last_trade_time.trim();
    if time.is_empty() {
        return None;
    }
    let clock = time.parse::<jiff::civil::Time>().ok()?;
    let date = jiff::civil::Date::new(
        day.year().try_into().ok()?,
        day.month() as i8,
        day.day() as i8,
    )
    .ok()?;
    let zone = TimeZone::get(&d.time_zone_id).ok()?;
    Some(
        zone.to_ambiguous_timestamp(date.to_datetime(clock))
            .unambiguous()
            .ok()?
            .as_millisecond(),
    )
}

/// Eligibility comes from the verified product matrix in the trading reader.
/// Only selected routes are requested. A missing tick table never falls back
/// to the currency's precision or some other route's minimum increment.
pub(crate) struct Eligibility {
    pub proof: Proof,
    pub routes: Vec<RouteOffer>,
    pub proven_bracket: Option<BracketProof>,
}

pub(crate) struct RouteOffer {
    pub name: Text,
    pub choices: Vec<(Kind, Tif, Session)>,
    pub triggers: Arc<[Trigger]>,
}

pub(crate) fn read_market(
    feed: &impl TicketReader,
    query: &IbContract,
    as_of: Time,
    listing: impl FnOnce(i32, &str) -> Listing,
    permissions: impl FnOnce(&Contract) -> Eligibility,
) -> Result<Market, Error> {
    let bad = || Error::Malformed("missing or ambiguous IBKR trading contract".into());
    if query.contract_id <= 0
        || query.security_type == Some(SecurityType::ContinuousFuture)
        || as_of <= 0
    {
        return Err(bad());
    }
    let (version, details) = feed.details(query)?;
    let [d] = details.as_slice() else {
        return Err(bad());
    };
    if d.contract.contract_id != query.contract_id
        || (query.security_type.is_some() && d.contract.security_type != query.security_type)
    {
        return Err(bad());
    }
    let contract = contract(d, listing)?;
    let Eligibility {
        mut proof,
        routes: offers,
        mut proven_bracket,
    } = permissions(&contract);
    proof.early &=
        version >= 228 && contract.listing == Listing::Us && contract.product == Product::Stock;
    proof.weekend &= proof.early;
    let hours = trading_windows(d, &contract, proof)?;
    let mut routes: Vec<Route> = Vec::new();
    if contract.check_listing().is_err() {
        proof = Proof::default();
        proven_bracket = None;
    } else {
        // Several venues can quote the very same IBKR rule. Ask once, keep
        // the table shared, and never fabricate a tick from minTick.
        let mut tables = HashMap::new();
        for offer in offers {
            if routes.iter().any(|r| r.name == offer.name) {
                return Err(bad());
            }
            let choices: Vec<_> = offer
                .choices
                .into_iter()
                .filter(|(kind, _, session)| {
                    offered(d, *kind) && hours.iter().any(|(v, _)| v == session)
                })
                .collect();
            if choices.is_empty() {
                continue;
            }
            let id = rule_id(d, &offer.name)?;
            let bands = match tables.entry(id) {
                std::collections::hash_map::Entry::Occupied(o) => Arc::clone(o.get()),
                std::collections::hash_map::Entry::Vacant(v) => {
                    Arc::clone(v.insert(table(feed, id, d.price_magnifier)?))
                }
            };
            routes.push(Route {
                name: offer.name,
                choices: choices.into(),
                triggers: offer.triggers,
                bands,
            });
        }
    }
    Ok(Market {
        contract,
        hours: hours.into(),
        routes: routes.into(),
        proof,
        proven_bracket,
        as_of,
    })
}

fn offered(d: &ContractDetails, kind: Kind) -> bool {
    let name = match kind {
        Kind::Limit => "LMT",
        Kind::Market => "MKT",
        Kind::Stop => "STP",
        Kind::StopLimit => "STPLMT",
        Kind::Trail => "TRAIL",
        Kind::TrailLimit => "TRAILLIMIT",
        Kind::MarketTouched => "MIT",
        Kind::LimitTouched => "LIT",
        Kind::MarketClose => "MOC",
        Kind::LimitClose => "LOC",
        Kind::MidPrice => "MIDPRICE",
        Kind::Relative => "REL",
        Kind::Adaptive => "ADAPTIVE",
    };
    d.order_types.iter().any(|t| {
        let spelling = t.trim().replace([' ', '_'], "");
        spelling.eq_ignore_ascii_case(name)
            || (kind == Kind::TrailLimit && spelling.eq_ignore_ascii_case("TRAILLMT"))
    })
}

/// OutsideRth begins at 21:00 New York time. Verified SMART EARLY adds
/// Monday to Thursday from 20:00 and Sunday from 18:00. Anchor that extension
/// to an actual overnight session, never to an assumed trading day. A weekend
/// is shown only when both the API test and the reported hours support it.
fn trading_windows(
    d: &ContractDetails,
    c: &Contract,
    proof: Proof,
) -> Result<Vec<(Session, Window)>, Error> {
    use jiff::civil::Weekday;
    let raw = hours(d)?;
    if c.product != Product::Stock || c.listing != Listing::Us {
        return Ok(raw);
    }
    let bad = || Error::Malformed("invalid US session boundary".into());
    let zone = TimeZone::get("America/New_York").map_err(|_| bad())?;
    let mut session = Vec::new();
    for (kind, w) in raw {
        if kind == Session::Regular {
            session.push((kind, w));
            continue;
        }
        let start = jiff::Timestamp::from_millisecond(w.start)
            .map_err(|_| bad())?
            .to_zoned_datetime(zone.clone());
        let day = start.weekday();
        let hour = start.hour();
        if day == Weekday::Saturday
            || (day == Weekday::Friday && hour >= 20)
            || (day == Weekday::Sunday && hour < 18)
        {
            if proof.weekend && proof.early {
                session.push((Session::AllWeek, w));
            }
            continue;
        }
        let at = |date: jiff::civil::Date, h| {
            zone.to_ambiguous_timestamp(date.at(h, 0, 0, 0))
                .unambiguous()
                .map(|t| t.as_millisecond())
                .map_err(|_| bad())
        };
        let early = if day == Weekday::Sunday { 18 } else { 20 };
        if hour < early {
            // A reported daytime session does not establish overnight hours.
            let end = w.end.min(at(start.date(), 20)?);
            session.push((
                Session::Extended,
                Window {
                    start: w.start,
                    end,
                },
            ));
            continue;
        }
        let outside = at(start.date(), 21)?;
        let tomorrow = start.date().tomorrow().map_err(|_| bad())?;
        let end = w.end.min(at(tomorrow, 20)?);
        if end > outside {
            session.push((
                Session::Extended,
                Window {
                    start: w.start.max(outside),
                    end,
                },
            ));
            if proof.early {
                // Only a normal 21:00 open is extended backwards. Keep
                // special opening times and early closes exactly as reported.
                let first = if w.start == outside {
                    at(start.date(), early)?
                } else {
                    w.start
                };
                let window = Window { start: first, end };
                session.push((Session::EarlyAndDay, window));
                if proof.weekend {
                    session.push((Session::AllWeek, window));
                }
            }
        }
    }
    Ok(session)
}

fn decimal(n: f64) -> Option<Number> {
    if !n.is_finite() || n.abs() == f64::MAX {
        return None;
    }
    Number::from_str_exact(&n.to_string()).ok()
}

/// The market rule is in currency units, whereas quote prices may be cents.
fn rule_id(details: &ContractDetails, route: &str) -> Result<i32, Error> {
    let bad = || Error::Malformed("missing or invalid IBKR market rule".into());
    if route.trim().is_empty()
        || route.trim() != route
        || route.eq_ignore_ascii_case("EARLY")
        || route.eq_ignore_ascii_case("OVERNIGHT")
        || details
            .valid_exchanges
            .iter()
            .filter(|v| v.as_str() == route)
            .count()
            != 1
    {
        return Err(bad());
    }
    let id = details
        .market_rule_id(route)
        .filter(|id| *id > 0)
        .ok_or_else(bad)?;
    if details.price_magnifier <= 0 {
        return Err(bad());
    }
    Ok(id)
}

fn table(feed: &impl MarketRules, id: i32, magnifier: i32) -> Result<Arc<[Band]>, Error> {
    let bad = || Error::Malformed("missing or invalid IBKR market rule".into());
    let rule = feed.rule(id)?;
    if rule.market_rule_id != id {
        return Err(bad());
    }
    let scale = |n| decimal(n)?.checked_mul(Number::from(magnifier));
    let bands = rule
        .price_increments
        .iter()
        .map(|p| {
            Some(Band {
                low: scale(p.low_edge)?,
                tick: scale(p.increment)?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)?;
    valid_bands(&bands).then(|| bands.into()).ok_or_else(bad)
}

fn timestamp(zone: &TimeZone, at: time::PrimitiveDateTime) -> Option<Time> {
    let date = jiff::civil::DateTime::new(
        at.year().try_into().ok()?,
        at.month() as i8,
        at.day() as i8,
        at.hour() as i8,
        at.minute() as i8,
        at.second() as i8,
        0,
    )
    .ok()?;
    Some(
        zone.to_ambiguous_timestamp(date)
            .unambiguous()
            .ok()?
            .as_millisecond(),
    )
}

/// Keep breaks, closed dates, overnight sessions and early closes as reported.
/// EARLY and weekend eligibility require separate evidence from the host.
pub(crate) fn hours(details: &ContractDetails) -> Result<Vec<(Session, Window)>, Error> {
    let bad = || Error::Malformed("invalid IBKR trading hours".into());
    let zone = TimeZone::get(&details.time_zone_id).map_err(|_| bad())?;
    let mut hours = Vec::new();
    for (session, values) in [
        (Session::Regular, details.liquid_sessions()),
        (Session::Extended, details.trading_sessions()),
    ] {
        for row in values.map_err(|_| bad())? {
            if let TradingSession::Open { start, end } = row {
                let start = timestamp(&zone, start).ok_or_else(bad)?;
                let end = timestamp(&zone, end).ok_or_else(bad)?;
                if start >= end {
                    return Err(bad());
                }
                hours.push((session, Window { start, end }));
            }
        }
    }
    Ok(hours)
}

/// Preserve missing cells. An initial frame with zero commission does not by
/// itself establish acceptance. The reader supplies the final decision and time.
pub(crate) fn impacts(s: &OrderState) -> (Impact, Option<Impact>, Option<Money>) {
    let row = |now: Option<f64>, change: Option<f64>, after: Option<f64>| Margin {
        now: now.and_then(decimal),
        change: change.and_then(decimal),
        after: after.and_then(decimal),
    };
    let regular = Impact {
        initial: row(
            s.initial_margin_before,
            s.initial_margin_change,
            s.initial_margin_after,
        ),
        maintenance: row(
            s.maintenance_margin_before,
            s.maintenance_margin_change,
            s.maintenance_margin_after,
        ),
        equity: row(
            s.equity_with_loan_before,
            s.equity_with_loan_change,
            s.equity_with_loan_after,
        ),
    };
    let extended = Impact {
        initial: row(
            s.initial_margin_before_outside_rth,
            s.initial_margin_change_outside_rth,
            s.initial_margin_after_outside_rth,
        ),
        maintenance: row(
            s.maintenance_margin_before_outside_rth,
            s.maintenance_margin_change_outside_rth,
            s.maintenance_margin_after_outside_rth,
        ),
        equity: row(
            s.equity_with_loan_before_outside_rth,
            s.equity_with_loan_change_outside_rth,
            s.equity_with_loan_after_outside_rth,
        ),
    };
    let commission = s.commission_and_fees.and_then(decimal).map(|amount| Money {
        amount,
        currency: s.commission_and_fees_currency.as_str().into(),
    });
    (
        regular,
        (extended != Impact::default()).then_some(extended),
        commission,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibapi::contracts::PriceIncrement;

    #[derive(Clone)]
    struct Lookup {
        rows: Vec<ContractDetails>,
        version: i32,
    }
    impl MarketRules for Lookup {
        fn rule(&self, id: i32) -> Result<MarketRule, Error> {
            Recorded(32).rule(id)
        }
    }
    impl TicketReader for Lookup {
        fn details(&self, q: &IbContract) -> Result<(i32, Vec<ContractDetails>), Error> {
            assert!(q.contract_id > 0);
            assert_ne!(q.security_type, Some(SecurityType::ContinuousFuture));
            Ok((self.version, self.rows.clone()))
        }
    }
    fn details() -> ContractDetails {
        ContractDetails {
            contract: IbContract {
                contract_id: 1234,
                symbol: "SAMP".into(),
                security_type: Some(SecurityType::Stock),
                currency: "USD".into(),
                primary_exchange: "NASDAQ".into(),
                exchange: "SMART".into(),
                ..Default::default()
            },
            price_magnifier: 1,
            valid_exchanges: vec!["SMART".into()],
            market_rule_ids: vec![32],
            order_types: vec!["LMT".into(), "STP LMT".into()],
            time_zone_id: "US/Eastern".into(),
            trading_hours: vec![
                "20260308:2100-20260309:2000".into(),
                "20260309:2000-20260310:2000".into(),
                "20260313:2000-20260316:2000".into(),
            ],
            liquid_hours: vec!["20260309:0930-20260309:1600".into()],
            ..Default::default()
        }
    }
    fn ms(s: &str) -> Time {
        s.parse::<jiff::Timestamp>().unwrap().as_millisecond()
    }
    fn read(feed: &Lookup, q: &IbContract, weekend: bool) -> Result<Market, Error> {
        let route = RouteOffer {
            name: "SMART".into(),
            triggers: Default::default(),
            choices: vec![
                (Kind::Limit, Tif::Day, Session::Extended),
                (Kind::Market, Tif::Day, Session::Regular),
                (Kind::Limit, Tif::Day, Session::EarlyAndDay),
                (Kind::Limit, Tif::Day, Session::AllWeek),
                (Kind::StopLimit, Tif::Gtc, Session::Regular),
            ],
        };
        read_market(
            feed,
            q,
            ms("2026-03-08T15:00:00Z"),
            |id, venue| {
                assert_eq!(id, 1234);
                assert_ne!(venue, "SMART");
                Listing::Us
            },
            |_| Eligibility {
                routes: vec![route],
                proof: Proof {
                    early: true,
                    weekend,
                    ..Default::default()
                },
                proven_bracket: None,
            },
        )
    }

    #[test]
    fn the_reader_needs_one_matching_real_contract_and_published_choices() {
        let d = details();
        let query = d.contract.clone();
        let mut feed = Lookup {
            version: 228,
            rows: vec![d.clone()],
        };
        let m = read(&feed, &query, false).unwrap();
        assert_eq!(m.contract.symbol.as_ref(), "SAMP");
        assert_eq!(m.contract.multiplier, Number::ONE);
        assert_eq!(m.routes[0].bands[0].tick, Number::new(25, 4));
        assert_eq!(m.routes[0].choices.len(), 3);
        assert!(m.routes[0].choices.iter().any(|v| v.0 == Kind::StopLimit));
        assert!(
            m.routes[0]
                .choices
                .iter()
                .all(|v| v.0 != Kind::Market && v.2 != Session::AllWeek)
        );
        for case in 0..6 {
            let mut q = query.clone();
            feed.rows = vec![d.clone()];
            match case {
                0 => q.contract_id = 0,
                1 => feed.rows[0].contract.contract_id += 1,
                2 => feed.rows.clear(),
                3 => feed.rows.push(d.clone()),
                4 => q.security_type = Some(SecurityType::Future),
                _ => q.security_type = Some(SecurityType::ContinuousFuture),
            }
            assert!(read(&feed, &q, false).is_err(), "case {case}");
        }
        feed.rows[0].contract.primary_exchange = "TSX".into();
        let m = read(&feed, &query, true).unwrap();
        assert_eq!(m.contract.listing, Listing::Canadian);
        assert!(m.routes.is_empty() && !m.proof.early && !m.proof.weekend);
        let mut d = details();
        d.contract.primary_exchange = "".into();
        assert_eq!(
            contract(&d, |_, _| Listing::Us).unwrap().listing,
            Listing::Unknown
        );
    }

    #[test]
    fn early_hours_follow_new_york_and_weekends_need_independent_evidence() {
        let query = details().contract;
        let mut feed = Lookup {
            version: 227,
            rows: vec![details()],
        };
        let at = ms("2026-03-08T15:00:00Z");
        let m = read(&feed, &query, true).unwrap();
        assert!(!m.proof.early && !m.proof.weekend);
        assert!(m.window(Session::EarlyAndDay, at).is_err());
        assert_eq!(
            m.window(Session::Regular, at).unwrap().start,
            ms("2026-03-09T13:30:00Z")
        );
        assert_eq!(
            m.window(Session::Extended, at).unwrap().start,
            ms("2026-03-09T01:00:00Z")
        );
        feed.version = 228;
        let m = read(&feed, &query, false).unwrap();
        assert_eq!(
            m.window(Session::EarlyAndDay, at).unwrap().start,
            ms("2026-03-08T22:00:00Z")
        );
        let monday = ms("2026-03-10T00:30:00Z");
        assert_eq!(
            m.window(Session::EarlyAndDay, monday).unwrap().start,
            ms("2026-03-10T00:00:00Z")
        );
        assert_eq!(
            m.window(Session::Extended, monday).unwrap().start,
            ms("2026-03-10T01:00:00Z")
        );
        let saturday = ms("2026-03-14T13:00:00Z");
        for mode in [Session::EarlyAndDay, Session::Extended, Session::AllWeek] {
            assert!(m.window(mode, saturday).is_err());
        }
        let m = read(&feed, &query, true).unwrap();
        let weekend = m.window(Session::AllWeek, saturday).unwrap();
        assert_eq!(weekend.start, ms("2026-03-14T00:00:00Z"));
        assert_eq!(weekend.end, ms("2026-03-17T00:00:00Z"));
        feed.rows[0].trading_hours.pop();
        assert!(
            read(&feed, &query, true)
                .unwrap()
                .window(Session::AllWeek, saturday)
                .is_err()
        );
    }

    #[test]
    fn a_root_needs_a_real_month_and_an_option_needs_a_distinct_contract() {
        let mut d = details();
        let parse = |d: &ContractDetails| contract(d, |_, _| Listing::Us);
        d.contract.security_type = Some(SecurityType::ContinuousFuture);
        assert!(parse(&d).is_err());
        d.contract.security_type = Some(SecurityType::Future);
        d.contract.exchange = "CME".into();
        d.contract.primary_exchange = "".into();
        d.contract.local_symbol = "SAMPH7".into();
        d.contract.multiplier = Some(5.);
        assert!(parse(&d).is_err());
        d.contract.last_trade_date_or_contract_month = "20270319".parse().ok();
        d.contract_month = "202703".parse().ok();
        d.last_trade_time = "16:00:00".into();
        let c = parse(&d).unwrap();
        assert_eq!(c.symbol.as_ref(), "SAMPH7");
        assert_eq!(c.exchange.as_ref(), "CME");
        assert_eq!(c.multiplier, Number::from(5));
        assert_eq!(c.expiry.as_deref(), Some("202703"));
        assert_eq!(c.last_trade, Some(ms("2027-03-19T20:00:00Z")));
        let mut ambiguous = d.clone();
        ambiguous.contract.last_trade_date_or_contract_month = "20261101".parse().ok();
        ambiguous.last_trade_time = "01:30:00".into();
        assert_eq!(parse(&ambiguous).unwrap().last_trade, None);
        d.last_trade_time.clear();
        assert!(parse(&d).unwrap().last_trade.is_none());
        d.contract.security_type = Some(SecurityType::Option);
        d.contract.local_symbol = "".into();
        assert!(parse(&d).is_err());
        d.contract.local_symbol = "SAMP  270319C00055000".into();
        let c = parse(&d).unwrap();
        assert_eq!(c.product, Product::Option);
        assert_eq!(c.symbol.as_ref(), "SAMP  270319C00055000");
        assert_eq!(c.expiry.as_deref(), Some("20270319"));
        for value in [None, Some(0.), Some(f64::INFINITY)] {
            d.contract.multiplier = value;
            assert!(parse(&d).is_err());
        }
    }

    #[test]
    fn a_shared_rule_is_read_once_and_only_for_usable_venues() {
        use std::cell::Cell;
        struct Count(Cell<u32>);
        impl MarketRules for Count {
            fn rule(&self, id: i32) -> Result<MarketRule, Error> {
                self.0.set(self.0.get() + 1);
                Recorded(32).rule(id)
            }
        }
        impl TicketReader for Count {
            fn details(&self, _: &IbContract) -> Result<(i32, Vec<ContractDetails>), Error> {
                let mut d = details();
                d.valid_exchanges.push("VENUE".into());
                d.market_rule_ids.push(32);
                Ok((228, vec![d]))
            }
        }
        let feed = Count(Cell::new(0));
        let lookup = |names: &[&str]| {
            read_market(
                &feed,
                &details().contract,
                ms("2026-03-08T15:00:00Z"),
                |_, _| Listing::Us,
                |_| Eligibility {
                    routes: names
                        .iter()
                        .map(|&name| RouteOffer {
                            name: name.into(),
                            triggers: Arc::default(),
                            choices: vec![(
                                if name == "OTHER" {
                                    Kind::Market
                                } else {
                                    Kind::Limit
                                },
                                Tif::Day,
                                Session::Regular,
                            )],
                        })
                        .collect(),
                    proof: Proof::default(),
                    proven_bracket: None,
                },
            )
        };
        let m = lookup(&["SMART", "VENUE", "OTHER"]).unwrap();
        assert_eq!(feed.0.get(), 1);
        assert_eq!(m.routes.len(), 2);
        assert!(Arc::ptr_eq(&m.routes[0].bands, &m.routes[1].bands));
        assert!(lookup(&["SMART", "SMART"]).is_err());
        let mut d = details();
        for name in ["EARLY", "overnight", "", " ", " SMART", "SMART"] {
            d.valid_exchanges.push(name.into());
            d.market_rule_ids.push(32);
            assert!(rule_id(&d, name).is_err());
        }
        let mut d = details();
        d.market_rule_ids[0] = 0;
        assert!(rule_id(&d, "SMART").is_err());
        d = details();
        d.price_magnifier = 0;
        assert!(rule_id(&d, "SMART").is_err());
        assert!(contract(&d, |_, _| Listing::Us).is_err());
        for spelling in ["TRAIL LIMIT", "TRAIL LMT", "traillimit"] {
            d.order_types = vec![spelling.into()];
            assert!(offered(&d, Kind::TrailLimit));
            assert!(!offered(&d, Kind::Trail));
        }
    }

    #[test]
    fn late_opens_and_early_closes_are_not_replaced_by_normal_hours() {
        let mut d = details();
        d.trading_hours = vec![
            "20260309:2030-20260310:1300".into(),
            "20260310:2145-20260311:0415".into(),
            "20260312:0400-20260312:2000".into(),
        ];
        let q = d.contract.clone();
        let feed = Lookup {
            rows: vec![d],
            version: 228,
        };
        let m = read(&feed, &q, false).unwrap();
        let at = ms("2026-03-09T20:30:00Z");
        let early = m.window(Session::EarlyAndDay, at).unwrap();
        assert_eq!(
            early,
            Window {
                start: ms("2026-03-10T00:30:00Z"),
                end: ms("2026-03-10T17:00:00Z")
            }
        );
        let late = m.window(Session::Extended, at).unwrap();
        assert_eq!(late.start, ms("2026-03-10T01:00:00Z"));
        assert_eq!(late.end, early.end);
        let at = ms("2026-03-10T20:30:00Z");
        for kind in [Session::EarlyAndDay, Session::Extended] {
            let period = m.window(kind, at).unwrap();
            assert_eq!(period.start, ms("2026-03-11T01:45:00Z"));
            assert_eq!(period.end, ms("2026-03-11T08:15:00Z"));
        }
        let at = ms("2026-03-11T21:00:00Z");
        assert!(m.window(Session::EarlyAndDay, at).is_err());
        assert_eq!(
            m.window(Session::Extended, at).unwrap().start,
            ms("2026-03-12T08:00:00Z")
        );
    }

    #[test]
    fn invalid_identity_is_blocked_even_before_a_lookup() {
        let mut d = details();
        let q = d.contract.clone();
        let feed = Lookup {
            version: 228,
            rows: vec![d.clone()],
        };
        let bad = read_market(
            &feed,
            &q,
            0,
            |_, _| panic!("invalid timestamp reached the reader"),
            |_| unreachable!(),
        );
        assert!(bad.is_err());
        let parse = |d: &ContractDetails| contract(d, |_, _| Listing::Us);
        for case in 0..3 {
            d = details();
            match case {
                0 => d.contract.contract_id = 0,
                1 => d.contract.currency = "".into(),
                _ => d.contract.symbol = " ".into(),
            }
            assert!(parse(&d).is_err(), "case {case}");
        }
    }
    #[test]
    fn early_session_permission_never_crosses_country_or_product() {
        let mut d = details();
        for country in [Listing::OtherVerified(*b"GB"), Listing::Us] {
            if country == Listing::Us {
                d.contract.security_type = Some(SecurityType::Future);
                d.contract.multiplier = Some(5.);
                d.contract_month = "202703".parse().ok();
            }
            let feed = Lookup {
                version: 228,
                rows: vec![d.clone()],
            };
            let m = read_market(
                &feed,
                &d.contract,
                ms("2026-03-08T15:00:00Z"),
                |_, _| country,
                |_| Eligibility {
                    proof: Proof {
                        early: true,
                        weekend: true,
                        ..Default::default()
                    },
                    routes: vec![],
                    proven_bracket: None,
                },
            )
            .unwrap();
            assert!(!m.proof.early && !m.proof.weekend);
        }
    }
    #[test]
    fn ordinary_us_sessions_end_at_twenty_even_when_another_market_is_still_open() {
        let mut d = details();
        d.trading_hours = vec![
            "20260309:0400-20260309:2359".into(),
            "20260310:2100-20260311:2100".into(),
            "20260314:0400-20260314:2359".into(),
            "20260315:0400-20260315:1530".into(),
        ];
        let feed = Lookup {
            version: 228,
            rows: vec![d.clone()],
        };
        let m = read(&feed, &d.contract, false).unwrap();
        let extended = m
            .hours
            .iter()
            .filter_map(|(k, w)| (*k == Session::Extended).then_some(w.end))
            .collect::<Vec<_>>();
        assert_eq!(
            extended,
            vec![ms("2026-03-10T00:00:00Z"), ms("2026-03-12T00:00:00Z")]
        );
        assert!(m.hours.iter().all(|(k, _)| *k != Session::AllWeek));
    }
    #[test]
    fn invalid_tick_tables_are_unavailable() {
        struct Broken(f64);
        impl MarketRules for Broken {
            fn rule(&self, id: i32) -> Result<MarketRule, Error> {
                let mut t = Recorded(32).rule(id)?;
                t.price_increments[1].increment = self.0;
                Ok(t)
            }
        }
        for tick in [0., -1., f64::NAN, f64::MAX, 0.003] {
            assert!(bands(&Broken(tick), &details(), "SMART").is_err());
        }
    }

    struct Recorded(i32);
    impl MarketRules for Recorded {
        fn rule(&self, id: i32) -> Result<MarketRule, Error> {
            assert_eq!(id, 32);
            Ok(MarketRule {
                market_rule_id: self.0,
                price_increments: vec![
                    PriceIncrement {
                        low_edge: 0.,
                        increment: 0.0025,
                    },
                    PriceIncrement {
                        low_edge: 10.,
                        increment: 0.005,
                    },
                ],
            })
        }
    }

    fn bands(
        feed: &impl MarketRules,
        d: &ContractDetails,
        route: &str,
    ) -> Result<Arc<[Band]>, Error> {
        table(feed, rule_id(d, route)?, d.price_magnifier)
    }

    #[test]
    fn exchange_specific_ticks_are_scaled_and_another_reply_is_never_used() {
        let mut d = ContractDetails {
            valid_exchanges: vec!["SMART".into(), "CBOT".into()],
            market_rule_ids: vec![1, 32],
            price_magnifier: 100,
            ..Default::default()
        };
        let rule = bands(&Recorded(32), &d, "CBOT").unwrap();
        assert_eq!(rule[0].tick, Number::new(25, 2));
        assert_eq!(rule[1].low, Number::from(1000));
        assert!(bands(&Recorded(1), &d, "CBOT").is_err());
        d.market_rule_ids.pop();
        assert!(bands(&Recorded(32), &d, "SMART").is_err());
    }

    #[test]
    fn sessions_cross_midnight_and_dst_without_assuming_a_fixed_offset() {
        let mut d = ContractDetails {
            time_zone_id: "America/New_York".into(),
            liquid_hours: vec![
                "20260306:0930-20260306:1600".into(),
                "20260307:CLOSED".into(),
                "20260309:0930-20260309:1300".into(),
            ],
            trading_hours: vec!["20260308:2100-20260309:2000".into()],
            ..Default::default()
        };
        let h = hours(&d).unwrap();
        assert_eq!(h.len(), 3);
        assert_eq!(h[1].1.start - h[0].1.start, 71 * 3_600_000);
        assert_eq!(h[1].1.end - h[1].1.start, 210 * 60_000);
        assert_eq!(h[2].1.end - h[2].1.start, 23 * 3_600_000);
        for row in [
            "20261101:0130-20261101:0200",
            "20260306:1145-20260306:1145",
            "20260306:1545-20260306:1400",
        ] {
            d.trading_hours = vec![row.into()];
            assert!(hours(&d).is_err());
        }
    }

    #[test]
    fn no_sentinel_or_missing_figure_becomes_zero() {
        let s = OrderState {
            initial_margin_before: Some(f64::MAX),
            initial_margin_change: Some(42.5),
            equity_with_loan_change: Some(0.0),
            maintenance_margin_after_outside_rth: Some(32.5),
            commission_and_fees: Some(f64::NAN),
            ..Default::default()
        };
        let (r, e, c) = impacts(&s);
        assert_eq!(r.initial.now, None);
        assert_eq!(r.initial.change, Some(Number::new(425, 1)));
        assert_eq!(r.equity.change, Some(Number::ZERO));
        assert_eq!(e.unwrap().maintenance.after, Some(Number::new(325, 1)));
        assert!(c.is_none());
    }
}
