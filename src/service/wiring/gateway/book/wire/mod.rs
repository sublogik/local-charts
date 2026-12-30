use super::super::{Kind, Stamp, TwsGateway, pacing};
use super::{Ask, COMPETING_SESSION, COOLDOWN, Contract, Event, Fault, Port, Reader};
use crate::model::book::{Band, Grid, Price, Product};
use crate::service::{wiring, work_queue};
use ibapi::client::blocking::Client;
use ibapi::contracts::{Contract as Instrument, ContractDetails, SecurityType};
use ibapi::market_data::{
    SmartDepth, TradingHours,
    realtime::{DepthMarketDataDescription, GenericTick},
};
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::Error;
use local_charts_market_core::{DataSource, Timeframe, lock::lock};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// One owner across windows. The last tick request outlives even that owner.
/// Do not hold this lock across IBKR calls.
#[derive(Default)]
pub(crate) struct Access {
    owner: Weak<()>,
    tick: HashMap<i32, Instant>,
    history: VecDeque<(i32, Instant)>,
}

impl Access {
    fn acquire(&mut self) -> Result<Arc<()>, Fault> {
        if self.owner.upgrade().is_some() {
            return Err(Fault::Busy);
        }
        let guard = Arc::new(());
        self.owner = Arc::downgrade(&guard);
        Ok(guard)
    }

    fn history(&mut self, id: i32, now: Instant) -> bool {
        self.history
            .retain(|(_, t)| now.saturating_duration_since(*t) < Duration::from_secs(600));
        if self.history.len() >= 59
            || self
                .history
                .iter()
                .any(|(n, t)| *n == id && now.saturating_duration_since(*t) < COOLDOWN)
        {
            return false;
        }
        self.history.push_back((id, now));
        true
    }
}

pub(super) struct Gateway {
    _owner: Arc<()>,
    tws: Arc<TwsGateway>,
    session: Option<(Arc<Client>, Stamp, u64)>,
}

fn fault(err: Error) -> Fault {
    match err {
        Error::Refused { code, .. } => Fault::Refused(code),
        Error::TimedOut => Fault::Busy,
        Error::Malformed(_) => Fault::Gap,
        // Desktop does not carry a socket depth session.
        Error::NotRunning(_) | Error::Disconnected | Error::ConnectionLost | Error::Desktop(_) => {
            Fault::Lost
        }
    }
}

fn instrument(c: &Contract) -> Instrument {
    // Do not ask the program to re-resolve a ticker. The qualified conid also
    // disambiguates expiry, option right and strike.
    Instrument {
        contract_id: c.conid,
        exchange: c.exchange.as_ref().into(),
        currency: c.currency.as_ref().into(),
        security_type: Some(match c.product {
            Product::Stock(_) => SecurityType::Stock,
            Product::Future { .. } => SecurityType::Future,
            Product::Option { .. } => SecurityType::Option,
        }),
        ..Default::default()
    }
}

impl Gateway {
    pub(super) fn acquire() -> Result<Self, Fault> {
        let tws = wiring::tws_gateway();
        let guard = lock(&tws.books).acquire()?;
        Ok(Self {
            _owner: guard,
            tws,
            session: None,
        })
    }

    fn recent(&self, c: Contract) -> Reader {
        let tws = self.tws.clone();
        let generation = tws.generation();
        let active = Arc::new(());
        let still_wanted = Arc::downgrade(&active);
        let mut pending = work_queue::start_for(DataSource::Ibkr, None, move || {
            let current = || {
                if still_wanted.strong_count() > 0 && tws.generation() == generation {
                    tws.meter.check(Kind::History)
                } else {
                    Err(Error::ConnectionLost)
                }
            };
            let _slot = tws
                .meter
                .pace
                .wait(
                    pacing::Ask {
                        ticker: &c.symbol,
                        length: Timeframe::MINUTE_1,
                        end: None,
                        limit: pacing::open_limit(tws.wanted().reserved_lines()),
                    },
                    work_queue::urgency,
                    current,
                )
                .map_err(fault)?;
            current().map_err(fault)?;
            if !lock(&tws.books).history(c.conid, Instant::now()) {
                return Err(Fault::Busy);
            }
            let end = time::OffsetDateTime::from_unix_timestamp(crate::clock::now_ms() / 1000)
                .map_err(|_| Fault::Gap)?;
            let (ticks, _) = tws
                .dispatch(Kind::History, |client| {
                    client
                        .historical_ticks(&instrument(&c))
                        .ending(end)
                        .count(1000)
                        .trading_hours(TradingHours::Extended)
                        .last()
                })
                .map_err(fault)?;
            current().map_err(fault)?;
            Ok(Event::History(ticks))
        });
        Box::new(move || {
            let _keep = &active;
            pending.poll_or(|| Err(Fault::Lost)).transpose()
        })
    }
}

impl Port for Gateway {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn previous_ticks(&self) -> HashMap<i32, Instant> {
        lock(&self.tws.books)
            .tick
            .iter()
            .map(|(&id, &t)| (id, t + COOLDOWN))
            .collect()
    }

    fn end_session(&mut self) {
        self.session = None;
    }

    fn connected(&self) -> bool {
        let Some((client, stamp, generation)) = &self.session else {
            return false;
        };
        let current = Stamp::read(client);
        let configured = self.tws.wanted();
        client.is_connected()
            && !current.lost
            && current == *stamp
            && self.tws.generation() == *generation
            && matches!(lock(&self.tws.link).as_ref(),Some(super::super::Link::Up{client:held,wanted,..})
                if Arc::ptr_eq(client,held) && *wanted==configured)
    }

    fn open(&mut self, c: &Contract, ask: Ask) -> Result<Reader, Fault> {
        if !c.valid() {
            return Err(Fault::Gap);
        }
        let client = self.tws.connected_client().map_err(fault)?;
        if self.session.is_none() {
            self.session = Some((client.clone(), Stamp::read(&client), self.tws.generation()));
        }
        // Never adopt a new generation beneath sibling readers from an older one.
        if !self.connected() {
            return Err(Fault::Lost);
        }
        let i = instrument(c);
        let tws = self.tws.clone();
        macro_rules! stream {
            ($make:expr,$map:expr) => {{
                let (s, request) = self.tws.dispatch(Kind::Quote, $make).map_err(fault)?;
                Ok(Box::new(move || {
                    let _keep = &request;
                    let Some(item) = s.try_next() else {
                        return if s.is_terminated() {
                            Err(Fault::Lost)
                        } else {
                            Ok(None)
                        };
                    };
                    let event = match item {
                        Ok(SubscriptionItem::Data(d)) => $map(d),
                        Ok(SubscriptionItem::Notice(n))
                            if n.code == COMPETING_SESSION
                                || n.code == 316
                                || n.is_error() && !matches!(n.code, 317 | 10167 | 2152) =>
                        {
                            return Err(fault(tws.meter.refused(n.code, n.message)));
                        }
                        Ok(SubscriptionItem::Notice(n)) => Event::Notice(n.code, n.message),
                        Ok(SubscriptionItem::Gap(_)) => return Err(Fault::Gap),
                        Err(err) => {
                            return Err(fault(
                                tws.meter
                                    .record(super::super::wire_error(err, || tws.address())),
                            ));
                        }
                    };
                    Ok(Some(event))
                }) as Reader)
            }};
        }
        match ask {
            Ask::Quotes { odd, volume } => stream!(
                |client| {
                    let mut b = client.market_data(&i);
                    if odd {
                        b = b.add_generic_tick(GenericTick::ODD_LOT);
                    }
                    if volume {
                        b = b.add_generic_tick(GenericTick::RT_VOLUME);
                    }
                    b.subscribe()
                },
                Event::Quote
            ),
            Ask::Depth => stream!(
                |client| client
                    .market_depth(&i, crate::model::book::ROW_LIMIT as u16)
                    .smart_depth(if &*c.exchange == "SMART" {
                        SmartDepth::Yes
                    } else {
                        SmartDepth::No
                    })
                    .subscribe(),
                Event::Depth
            ),
            Ask::Sales => {
                {
                    let mut access = lock(&self.tws.books);
                    access.tick.retain(|_, t| t.elapsed() < COOLDOWN);
                    if access.tick.contains_key(&c.conid) {
                        return Err(Fault::Busy);
                    }
                }
                let result = (|| -> Result<Reader, Fault> {
                    stream!(|client| client.tick_by_tick(&i).all_last(), Event::Tick)
                })();
                lock(&self.tws.books).tick.insert(c.conid, Instant::now());
                result
            }
            Ask::Recent => Ok(self.recent(c.clone())),
        }
    }
}

fn qualified(c: &Contract, mut details: Vec<ContractDetails>) -> Result<ContractDetails, Fault> {
    if details.len() != 1 {
        return Err(Fault::Gap);
    }
    let detail = details.pop().unwrap();
    let target = instrument(c);
    let multiplier = match (c.product, detail.contract.multiplier) {
        (Product::Stock(_), None) => Some(Price::from_units(10_i128.pow(Price::UNIT_SCALE))),
        (_, Some(n)) => super::decode::price(n),
        _ => None,
    };
    let last = detail.contract.last_trade_date_or_contract_month.as_ref();
    let matches_expiry = match c.product {
        Product::Stock(_) => true,
        Product::Future { expiry } if expiry < 1_000_000 => detail
            .contract_month
            .as_ref()
            .or(last)
            .is_some_and(|reported| reported.to_string().starts_with(&expiry.to_string())),
        Product::Future { expiry } | Product::Option { expiry } => {
            last.is_some_and(|reported| reported.to_string() == expiry.to_string())
        }
    };
    if !matches_expiry
        || detail.price_magnifier != c.price_magnifier
        || multiplier != Some(c.multiplier)
        || detail.contract.contract_id != c.conid
        || detail.contract.security_type != target.security_type
        || detail.contract.currency != target.currency
        || !detail
            .valid_exchanges
            .iter()
            .any(|name| name == &*c.exchange)
    {
        return Err(Fault::Gap);
    }
    Ok(detail)
}

/// An exchange with depth for some stock may have no book for this stock.
/// Intersect the provider's two lists, keeping SMART as a route, never a venue.
fn routes(detail: &ContractDetails, exchanges: Vec<DepthMarketDataDescription>) -> Vec<Arc<str>> {
    let valid = |s: &str| {
        !s.trim().is_empty()
            && s.len() <= 64
            && !s.contains(char::is_control)
            && detail.valid_exchanges.iter().any(|v| v == s)
    };
    let mut names: Vec<Arc<str>> = exchanges
        .into_iter()
        .filter(|d| {
            d.security_type == detail.contract.security_type
                && valid(&d.exchange)
                && (d.listing_exchange.is_empty()
                    || d.listing_exchange == detail.contract.primary_exchange.0)
                && (d.service_data_type.eq_ignore_ascii_case("Deep2")
                    || d.service_data_type.eq_ignore_ascii_case("Deep"))
        })
        .map(|d| Arc::from(d.exchange))
        .collect();
    if valid("SMART") {
        names.push(Arc::from("SMART"));
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// Rule edges and steps are in the currency unit. Both must be converted to
/// the same units as the displayed quotes *before* counting ticks across bands.
fn route_grid(id: i32, rule: ibapi::contracts::MarketRule, magnifier: i32) -> Result<Grid, Fault> {
    if id <= 0 || rule.market_rule_id != id || magnifier <= 0 {
        return Err(Fault::Gap);
    }
    let scale = |n| super::decode::price(n).map(|p| p.times(i64::from(magnifier)));
    let bands = rule
        .price_increments
        .into_iter()
        .map(|p| {
            Some(Band {
                low: if p.low_edge == 0. {
                    Price::ZERO
                } else {
                    scale(p.low_edge)?
                },
                tick: scale(p.increment)?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Fault::Gap)?;
    Grid::new(&bands).ok_or(Fault::Gap)
}

impl super::Books {
    fn details(&self, c: &Contract) -> Result<ContractDetails, Fault> {
        if !c.valid() {
            return Err(Fault::Gap);
        }
        let details = self
            .0
            .port
            .tws
            .call(|client| client.contract_details(&instrument(c)).fetch())
            .map_err(fault)?;
        qualified(c, details)
    }
    /// Called on qualification, off the frame path. A missing rule must not
    /// be replaced by minTick: the steps can change at a price boundary.
    pub fn grid(&self, c: &Contract) -> Result<Grid, Fault> {
        let detail = self.details(c)?;
        let tws = &self.0.port.tws;
        let id = detail.market_rule_id(&c.exchange).ok_or(Fault::Gap)?;
        let rule = tws.call(|client| client.market_rule(id)).map_err(fault)?;
        route_grid(id, rule, detail.price_magnifier)
    }

    pub fn venues(&mut self, c: &Contract) -> Result<Vec<Arc<str>>, Fault> {
        let detail = self.details(c)?;
        let exchanges = self
            .0
            .port
            .tws
            .call(|client| client.market_depth_exchanges())
            .map_err(fault)?;
        let names = routes(&detail, exchanges);
        if let Some(e) = self.0.entries.get_mut(c) {
            let m = e.changed();
            m.venues = names.clone().into();
            super::decode::additional(m);
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests;
