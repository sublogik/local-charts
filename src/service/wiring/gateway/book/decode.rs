//! Decode the pinned blocking client's data. A missing or invalid field clears
//! the old value. In particular a size tick never refreshes the price's age.
use super::{COMPETING_SESSION, Event, Fault};
use crate::model::book::*;
use ibapi::contracts::tick_types::TickType as T;
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::{DepthOperation, DepthSide, MarketDepths, TickLast, TickTypes};
use std::sync::Arc;

pub(super) fn price(n: f64) -> Option<Price> {
    // Shortest round-trip decimal, not float multiplication by 10^12.
    if !n.is_finite() || n <= 0. || n > 1e15 {
        return None;
    }
    Price::parse(&n.to_string()).filter(|p| valid_price(*p))
}

pub(super) fn last(t: TickLast, source: Source) -> Result<Trade, Fault> {
    let trade = Trade {
        at: i64::try_from(t.time.unix_timestamp_nanos() / 1_000_000).map_err(|_| Fault::Gap)?,
        price: price(t.price).ok_or(Fault::Gap)?,
        size: t.size,
        venue: t.exchange.into(),
        conditions: t.special_conditions.into(),
        past_limit: t.attributes.past_limit,
        unreported: t.attributes.unreported,
        source,
    };
    trade.valid().then_some(trade).ok_or(Fault::Gap)
}

fn depth(m: &mut Market, data: MarketDepths, at: i64) -> Result<(), Fault> {
    let (side, pos, op, p, size, name) = match data {
        MarketDepths::Reset => {
            reset(m);
            return Ok(());
        }
        MarketDepths::Reroute(_) => return Err(Fault::Gap),
        MarketDepths::MarketDepth(r) => (
            r.side,
            r.position,
            r.operation,
            r.price,
            r.size,
            String::new(),
        ),
        MarketDepths::MarketDepthL2(r) => {
            if r.is_smart_depth != (&*m.contract.exchange == "SMART") {
                return Err(Fault::Gap);
            }
            (
                r.side,
                r.position,
                r.operation,
                r.price,
                r.size,
                r.market_maker,
            )
        }
    };
    let side = match side {
        DepthSide::Bid => Side::Bid,
        DepthSide::Ask => Side::Ask,
        _ => return Err(Fault::Gap),
    };
    let change = match op {
        DepthOperation::Delete => Change::Delete,
        DepthOperation::Insert | DepthOperation::Update => {
            let l = Level {
                price: price(p).ok_or(Fault::Gap)?,
                size,
                venue: name.into(),
                at,
            };
            if op == DepthOperation::Insert {
                Change::Insert(l)
            } else {
                Change::Update(l)
            }
        }
        _ => return Err(Fault::Gap),
    };
    m.book
        .apply(side, usize::try_from(pos).map_err(|_| Fault::Gap)?, change)
        .map_err(|_| Fault::Gap)?;
    m.depth_at = Some(at);
    m.depth_feed = DepthFeed::Level2;
    Ok(())
}

fn reset(m: &mut Market) {
    m.book.reset();
    m.depth_at = None;
    m.depth_feed = DepthFeed::Resetting;
}

fn mode(q: &mut Quotes, next: Mode) {
    if q.mode != next {
        *q = Quotes {
            mode: next,
            ..Default::default()
        };
    }
}

fn field(q: &mut Quotes, t: T) -> Option<&mut Quote> {
    if matches!(
        t,
        T::DelayedBid
            | T::DelayedAsk
            | T::DelayedLast
            | T::DelayedBidSize
            | T::DelayedAskSize
            | T::DelayedLastSize
    ) {
        mode(q, Mode::Delayed);
    }
    match t {
        T::Bid | T::DelayedBid | T::BidSize | T::DelayedBidSize | T::BidExch | T::OptionBidExch => {
            Some(&mut q.bid)
        }
        T::Ask | T::DelayedAsk | T::AskSize | T::DelayedAskSize | T::AskExch | T::OptionAskExch => {
            Some(&mut q.ask)
        }
        T::Last | T::DelayedLast | T::LastSize | T::DelayedLastSize | T::LastExch => {
            Some(&mut q.last)
        }
        T::OddLotBid | T::OddLotBidSize | T::OddLotBidExch => Some(&mut q.odd_bid),
        T::OddLotAsk | T::OddLotAskSize | T::OddLotAskExch => Some(&mut q.odd_ask),
        _ => None,
    }
}

fn set_price(q: &mut Quotes, t: T, n: f64, at: i64) {
    if let Some(field) = field(q, t) {
        let next = price(n);
        if next != field.price.map(|v| v.value) || next.is_none() {
            field.size = None;
            field.venue = None;
        }
        field.price = next.map(|value| Timed { value, at });
    }
}

fn set_size(q: &mut Quotes, t: T, value: f64, at: i64) {
    if t == T::Volume {
        q.volume = (value.is_finite() && value >= 0.).then_some(Timed { value, at });
    } else if let Some(field) = field(q, t) {
        field.size = valid_size(value).then_some(Timed { value, at });
    }
}

fn rt_volume(q: &mut Quotes, text: &str, at: i64) -> Option<Trade> {
    let mut parts = text.split(';');
    let price = Price::parse(parts.next()?)?;
    let size = parts.next()?.parse().ok()?;
    let stamp = parts.next()?.parse().ok()?;
    let volume: f64 = parts.next()?.parse().ok()?;
    let _vwap = parts.next()?;
    let _single = parts.next()?.parse::<bool>().ok()?;
    if parts.next().is_some() || !volume.is_finite() || volume < 0. {
        return None;
    }
    // 233 carries no venue. Tick 84 may refer to a different trade.
    let t = Trade {
        at: stamp,
        price,
        size,
        venue: Arc::default(),
        conditions: Arc::default(),
        source: Source::RtVolume,
        unreported: false,
        past_limit: false,
    };
    if !t.valid() || stamp > at {
        return None;
    }
    q.volume = Some(Timed {
        value: volume,
        at: stamp,
    });
    Some(t)
}

fn quote(q: &mut Quotes, tick: TickTypes, at: i64) -> Result<Option<Trade>, Fault> {
    match tick {
        TickTypes::MarketDataType(t) => mode(
            q,
            match t {
                MarketDataType::Realtime => Mode::Live,
                MarketDataType::Frozen => Mode::Frozen,
                MarketDataType::Delayed | MarketDataType::DelayedFrozen => Mode::Delayed,
                _ => Mode::Unknown,
            },
        ),
        TickTypes::Reroute(_) | TickTypes::SnapshotEnd => return Err(Fault::Gap),
        TickTypes::Price(t) => set_price(q, t.tick_type, t.price, at),
        TickTypes::Size(t) => set_size(q, t.tick_type, t.size, at),
        TickTypes::PriceSize(t) => {
            set_price(q, t.price_tick_type, t.price, at);
            set_size(q, t.size_tick_type, t.size, at);
        }
        TickTypes::String(t) if t.tick_type == T::RtVolume => {
            return Ok(rt_volume(q, &t.value, at));
        }
        TickTypes::String(t) => {
            if let Some(field) = field(q, t.tick_type) {
                field.venue =
                    (t.value.len() <= 64 && !t.value.contains(char::is_control)).then(|| Timed {
                        value: t.value.into(),
                        at,
                    });
            }
        }
        _ => {}
    }
    Ok(None)
}

pub(super) fn apply(m: &mut Market, event: Event, at: i64) -> Result<(), Fault> {
    let last_id = m.tape.newest();
    match event {
        Event::Depth(d) => depth(m, d, at)?,
        Event::Quote(q) => {
            if let Some(t) = quote(&mut m.quotes, q, at)?
                && m.sales_feed == SalesFeed::Volume
            {
                m.tape.push(t, &m.quotes, at).ok_or(Fault::Gap)?;
            }
        }
        Event::Tick(t) => {
            m.tape
                .push(last(t, Source::AllLast)?, &m.quotes, at)
                .ok_or(Fault::Gap)?;
        }
        Event::History(ticks) => merge(m, ticks, at)?,
        Event::Notice(317, _) => reset(m),
        Event::Notice(10167, _) => mode(&mut m.quotes, Mode::Delayed),
        Event::Notice(2152, message) => {
            m.suppliers = suppliers(&message).unwrap_or_default();
            additional(m);
        }
        Event::Notice(316, _) => return Err(Fault::Refused(316)),
        Event::Notice(COMPETING_SESSION, _) => return Err(Fault::Refused(COMPETING_SESSION)),
        Event::Notice(1100 | 1101 | 1102 | 2110, _) => return Err(Fault::Lost),
        Event::Notice(_, _) => {}
    }
    if m.tape.newest() != last_id {
        m.sales_at = Some(at);
    }
    Ok(())
}

/// Only a recognised supplier list for SMART supports a "more venues" claim.
/// Unknown and incomplete reports must not be treated as an empty subscription.
fn suppliers(message: &str) -> Option<Arc<[Arc<str>]>> {
    let list = message.strip_prefix("Exchanges - Depth:")?;
    if list.len() > 4096 {
        return None;
    }
    let mut names = Vec::new();
    for name in list
        .split([';', ','])
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if name == "SMART" || name.len() > 64 || name.contains(char::is_control) {
            return None;
        }
        names.push(Arc::from(name));
    }
    Some(names.into())
}

pub(super) fn additional(m: &mut Market) {
    m.additional = Arc::default();
    if &*m.contract.exchange == "SMART"
        && !m.suppliers.is_empty()
        && m.suppliers.iter().all(|n| m.venues.contains(n))
    {
        m.additional = m
            .venues
            .iter()
            .filter(|v| v.as_ref() != "SMART" && !m.suppliers.contains(*v))
            .cloned()
            .collect();
    }
}

/// Historical pages overlap, with no trade id and only second-resolution times.
/// Subtract the *multiplicity* of each trade in the overlapping final second.
fn merge(m: &mut Market, ticks: Vec<TickLast>, at: i64) -> Result<(), Fault> {
    if ticks.len() > PRINT_LIMIT {
        return Err(Fault::Gap);
    }
    let mut rows = ticks
        .into_iter()
        .map(|t| last(t, Source::Historical))
        .collect::<Result<Vec<_>, _>>()?;
    if rows.windows(2).any(|w| w[0].at > w[1].at) {
        return Err(Fault::Gap);
    }
    if let Some(end) = m.tape.iter().next_back().map(|p| p.trade.at) {
        // The page can include thousands of prints from the last second.
        // Count once, sharing the strings until we are ready to append.
        fn key(t: &Trade) -> (Price, u64, Arc<str>, Arc<str>, bool, bool) {
            (
                t.price,
                t.size.to_bits(),
                t.venue.clone(),
                t.conditions.clone(),
                t.unreported,
                t.past_limit,
            )
        }
        let mut overlap = std::collections::HashMap::new();
        for p in m.tape.iter().rev().take_while(|p| p.trade.at == end) {
            if p.trade.source == Source::Historical {
                *overlap.entry(key(&p.trade)).or_insert(0_usize) += 1;
            }
        }
        rows.retain(|t| {
            if t.at == end
                && let Some(n) = overlap.get_mut(&key(t))
                && *n > 0
            {
                *n -= 1;
                return false;
            }
            t.at >= end
        });
    }
    for t in rows {
        m.tape.push(t, &m.quotes, at).ok_or(Fault::Gap)?;
    }
    Ok(())
}
