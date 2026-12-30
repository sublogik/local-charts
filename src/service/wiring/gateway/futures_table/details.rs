use crate::model::futures::{Contract, Hours, Root, Session, Terms};
use ibapi::contracts::{ContractDetails, Expiry, SecurityType, TradingSession};
use jiff::{
    civil::{Date, DateTime, Time},
    tz::TimeZone,
};
use std::sync::Arc;

fn matches(root: &Root, d: &ContractDetails, security: SecurityType) -> bool {
    let c = &d.contract;
    let venue = if c.exchange.is_empty() {
        &c.primary_exchange
    } else {
        &c.exchange
    };
    c.contract_id > 0
        && c.security_type == Some(security)
        && c.symbol.as_str().eq_ignore_ascii_case(root.ib_symbol())
        && venue.as_str().eq_ignore_ascii_case(root.exchange())
        && c.currency.as_str().eq_ignore_ascii_case(root.currency())
}

pub(super) fn front_id(root: &Root, rows: &[ContractDetails]) -> Option<i32> {
    let mut ids = rows
        .iter()
        .filter(|d| matches(root, d, SecurityType::ContinuousFuture))
        .map(|d| d.contract.contract_id);
    let first = ids.next()?;
    ids.all(|id| id == first).then_some(first)
}

pub(super) fn month(root: &Root, d: &ContractDetails) -> Option<Arc<Contract>> {
    let c = &d.contract;
    if !matches(root, d, SecurityType::Future) || c.local_symbol.trim().is_empty() {
        return None;
    }
    let delivery = d.contract_month.as_ref()?.month()?;
    let delivery = Date::new(delivery.year() as i16, delivery.month() as i8, 1).ok()?;
    let tag4 = date(c.last_trade_date_or_contract_month.as_ref());
    let tag21 = c.last_trade_date.and_then(civil);
    if matches!((tag4, tag21), (Some(a), Some(b)) if a != b) {
        return None;
    }
    let zone = TimeZone::get(&d.time_zone_id).ok();
    // ibapi's last_trade_date_time reads tag 4 only. Tag 4 can
    // contain just a month, with the actual trading date in tag 21.
    let last_trade = tag21.or(tag4);
    let stops_ms = last_trade.and_then(|day| {
        let clock = Time::strptime("%H:%M:%S", &d.last_trade_time).ok()?;
        unambiguous(zone.as_ref()?, day.to_datetime(clock))
    });
    let hours = zone
        .map(|zone| {
            let sessions = sessions(d, &zone).unwrap_or_default();
            Hours::new(zone, sessions)
        })
        .unwrap_or_default();
    let listing = if c.primary_exchange.is_empty() {
        &c.exchange
    } else {
        &c.primary_exchange
    };
    Some(Arc::new(Contract {
        root: root.clone(),
        con_id: c.contract_id,
        local_symbol: c.local_symbol.as_str().into(),
        delivery,
        last_trade,
        expiration: date(d.real_expiration_date.as_ref()),
        // No first-notice field in ibapi 6.2. Expiry and delivery cannot supply it.
        first_notice: None,
        stops_ms,
        terms: Terms::new(c.multiplier, d.min_tick, d.price_magnifier),
        hours,
        listing: (!listing.is_empty() && listing.as_str() != "SMART")
            .then(|| listing.as_str().into()),
    }))
}

fn date(expiry: Option<&Expiry>) -> Option<Date> {
    civil(expiry?.date()?.into())
}

fn civil(date: time::Date) -> Option<Date> {
    Date::new(date.year() as i16, date.month() as i8, date.day() as i8).ok()
}

fn instant(zone: &TimeZone, dt: time::PrimitiveDateTime) -> Option<i64> {
    let dt = DateTime::new(
        dt.year() as i16,
        dt.month() as i8,
        dt.day() as i8,
        dt.hour() as i8,
        dt.minute() as i8,
        dt.second() as i8,
        0,
    )
    .ok()?;
    unambiguous(zone, dt)
}

fn unambiguous(zone: &TimeZone, dt: DateTime) -> Option<i64> {
    Some(
        zone.to_ambiguous_timestamp(dt)
            .unambiguous()
            .ok()?
            .as_millisecond(),
    )
}

/// Reject the whole timetable on a gap or fold. Skipping one session
/// would invent a maintenance break.
fn sessions(d: &ContractDetails, zone: &TimeZone) -> Option<Vec<Session>> {
    let mut sessions = Vec::new();
    for row in d.trading_sessions().ok()? {
        if let TradingSession::Open { start, end } = row {
            sessions.push(Session {
                start_ms: instant(zone, start)?,
                end_ms: instant(zone, end)?,
            });
        }
    }
    Some(sessions)
}
