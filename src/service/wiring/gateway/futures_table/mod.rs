//! Worker-side IBKR reader for the futures table. The shared planner owns
//! each grant and drops its Line on rotation, hide or disconnect. No task,
//! timer, independent connection or subscription cache is started here.
mod details;
mod history;
mod ticks;

use super::{
    Kind, Link, Request, Stamp, TwsGateway,
    lookup::DELAYED_DATA_NOTICE,
    recovery::{ASK_TAKEN_AGAIN, COMPETING_SESSION},
};
use crate::model::futures::{Chain, Contract, Quote, Root, Sample};
use ibapi::client::blocking::Subscription;
use ibapi::contracts::{Contract as IbContract, ContractDetails, SecurityType};
use ibapi::market_data::{
    MarketDataType,
    realtime::{GenericTick, TickTypes},
};
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{Bar, Error};
use local_charts_market_core::lock::lock;
use std::sync::Arc;

/// The socket boundary. Tests supply the same detail rows and ordered ticks
/// that the blocking client would decode. No simulated TWS or network.
trait Wire: Send + Sync {
    fn generation(&self) -> u64;
    fn now_ms(&self) -> i64;
    fn check(&self, generation: u64) -> Result<(), Error>;
    fn refused(&self, code: i32, message: String) -> Error;
    fn details(&self, request: &IbContract) -> Result<Vec<ContractDetails>, Error>;
    fn daily(&self, query: &history::Query) -> Result<Vec<Bar>, Error>;
    fn stream(&self, request: &IbContract, interest: GenericTick)
    -> Result<Box<dyn Stream>, Error>;
}

type QuoteEvent = SubscriptionItem<TickTypes>;

trait Stream: Send {
    fn try_tick(&mut self) -> Result<Option<QuoteEvent>, Error>;
}

/// A notice isn't the end of a batch. A gap invalidates all fields built
/// from earlier items, even if the connection still looks healthy.
fn payload<T>(wire: &dyn Wire, event: SubscriptionItem<T>) -> Result<Option<T>, Error> {
    match event {
        SubscriptionItem::Data(data) => Ok(Some(data)),
        SubscriptionItem::Gap(_) => Err(Error::ConnectionLost),
        SubscriptionItem::Notice(n) if n.is_error() => Err(wire.refused(n.code, n.message)),
        SubscriptionItem::Notice(_) => Ok(None),
    }
}

#[derive(Clone)]
pub(crate) struct Reader(Arc<dyn Wire>);

#[expect(
    dead_code,
    reason = "Only the 2.0 planner constructs the socket reader"
)]
pub(crate) fn reader() -> Reader {
    Reader(Arc::new(Socket(super::super::tws_gateway())))
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "The 2.0 demand planner owns this entry point")
)]
impl Reader {
    /// A details grant costs two paced lookups and no data lines. A product
    /// without a continuous series can still show its dated contracts.
    pub(crate) fn chain(&self, root: &Root, expired: bool) -> Result<Chain, Error> {
        let generation = self.0.generation();
        let mut request = IbContract::futures(root.ib_symbol())
            .on_exchange(root.exchange())
            .in_currency(root.currency())
            .any_month()
            .build();
        request.include_expired = expired;
        let started = self.0.now_ms();
        let rows = self.0.details(&request)?;
        // The second lookup cannot renew the delivery details. Keep the
        // older of the two observations even if CONTFUT takes a long time.
        let at_ms = self.0.now_ms();
        self.0.check(generation)?;
        if at_ms < started {
            return Err(Error::TimedOut);
        }
        let months = rows
            .iter()
            .filter_map(|d| details::month(root, d))
            .collect();
        let series = IbContract::continuous_futures(root.ib_symbol())
            .on_exchange(root.exchange())
            .in_currency(root.currency())
            .build();
        let front = match self.0.details(&series) {
            Ok(rows) => details::front_id(root, &rows),
            Err(Error::Refused { code: 200, .. }) => None,
            Err(error) => return Err(error),
        };
        self.0.check(generation)?;
        let chain = Chain::new(root.clone(), generation, at_ms, expired, months, front);
        if !chain.current(generation, self.0.now_ms()) {
            return Err(Error::TimedOut);
        }
        Ok(chain)
    }

    /// One planner grant, one dated FUT. CONTFUT shares this line by id.
    pub(crate) fn open(&self, chain: &Chain, con_id: i32) -> Result<Line, Error> {
        self.0.check(chain.generation)?;
        let now = self.0.now_ms();
        let month = chain
            .months()
            .iter()
            .find(|m| m.con_id == con_id)
            .filter(|m| chain.current(self.0.generation(), now) && m.active(now))
            .ok_or_else(|| Error::Malformed("inactive or unknown futures contract".into()))?;
        let request = IbContract {
            contract_id: con_id,
            security_type: Some(SecurityType::Future),
            exchange: month.root.exchange().into(),
            ..Default::default()
        };
        let interest = match (month.root.exchange(), month.root.symbol()) {
            ("HKFE", "HSI" | "MHI") => GenericTick::OPTION_OPEN_INTEREST,
            _ => GenericTick::FUTURES_OPEN_INTEREST,
        };
        let stream = self.0.stream(&request, interest)?;
        self.0.check(chain.generation)?;
        let opened = self.0.now_ms();
        if opened < now || !chain.current(chain.generation, opened) || !month.active(opened) {
            return Err(Error::TimedOut);
        }
        Ok(Line {
            wire: self.0.clone(),
            stream: Some(stream),
            generation: chain.generation,
            month: month.clone(),
            tape: ticks::Tape::default(),
            observed_ms: opened,
            changed_ms: None,
            competing_until_ms: None,
        })
    }
}

pub(crate) struct Line {
    wire: Arc<dyn Wire>,
    stream: Option<Box<dyn Stream>>,
    generation: u64,
    month: Arc<Contract>,
    tape: ticks::Tape,
    observed_ms: i64,
    changed_ms: Option<i64>,
    competing_until_ms: Option<i64>,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "The 2.0 demand planner owns this entry point")
)]
impl Line {
    /// A bounded turn on a worker, even for an exceptionally busy month.
    /// Publish only after draining. A competing login is reported to the
    /// planner but can recover on this same grant. All other errors are terminal.
    pub(crate) fn poll(&mut self) -> Result<Option<Sample<Quote>>, Error> {
        let result = self.read();
        match &result {
            Err(Error::Refused {
                code: COMPETING_SESSION,
                ..
            }) => {
                // No fields from before the interruption may survive it.
                self.tape = ticks::Tape::default();
                self.changed_ms = None;
                self.competing_until_ms = Some(
                    self.wire
                        .now_ms()
                        .saturating_add(ASK_TAKEN_AGAIN.as_millis() as i64),
                );
            }
            Err(_) => self.stream = None,
            Ok(_) => {}
        }
        result
    }

    fn read(&mut self) -> Result<Option<Sample<Quote>>, Error> {
        let stream = self.stream.as_mut().ok_or(Error::Disconnected)?;
        self.wire.check(self.generation)?;
        let now = self.wire.now_ms();
        if now < self.observed_ms {
            return Err(Error::TimedOut);
        }
        if !self.month.active(now) {
            return Err(Error::Malformed("futures contract stopped trading".into()));
        }
        let mut drained = false;
        for _ in 0..256 {
            let Some(event) = stream.try_tick()? else {
                drained = true;
                break;
            };
            let tick = match event {
                SubscriptionItem::Notice(n) if n.code == DELAYED_DATA_NOTICE => {
                    TickTypes::MarketDataType(MarketDataType::Delayed)
                }
                event => {
                    let Some(tick) = payload(&*self.wire, event)? else {
                        continue;
                    };
                    tick
                }
            };
            if self.tape.read(&self.month, tick, now) {
                self.competing_until_ms = None;
                self.changed_ms = Some(now);
            }
        }
        self.wire.check(self.generation)?;
        let end = self.wire.now_ms();
        if end < now || !self.month.active(end) {
            return Err(Error::TimedOut);
        }
        self.observed_ms = end;
        if !drained {
            return Ok(None);
        }
        // As on a chart, give a silent line one bounded wait before
        // releasing it so that the planner can ask again.
        if self.competing_until_ms.is_some_and(|until| end >= until) {
            return Err(Error::TimedOut);
        }
        // An exactly full turn may have ended on the last pending tick.
        // Publishing it on the next poll must keep its original time.
        Ok(self
            .changed_ms
            .take()
            .map(|at_ms| Sample::new(self.tape.quote.clone(), at_ms)))
    }
}

struct Socket(Arc<TwsGateway>);

impl Wire for Socket {
    fn generation(&self) -> u64 {
        self.0.generation()
    }

    fn now_ms(&self) -> i64 {
        (self.0.patience.now_ms)()
    }

    fn check(&self, generation: u64) -> Result<(), Error> {
        // Unlike the nonblocking UI status query, wait out lock contention.
        // A restore with data loss can happen between two polls.
        let wanted = self.0.wanted();
        let link = lock(&self.0.link);
        if let Some(Link::Up {
            client,
            stamp,
            wanted: active,
            ..
        }) = &*link
            && self.generation() == generation
            && active == &wanted
            && client.is_connected()
        {
            let current = Stamp::read(client);
            if !current.lost && !current.invalidates_streams(*stamp) {
                return Ok(());
            }
        }
        Err(Error::ConnectionLost)
    }

    fn refused(&self, code: i32, message: String) -> Error {
        if code == COMPETING_SESSION {
            self.0.taken.note();
        }
        self.0.meter.refused(code, message)
    }

    fn details(&self, request: &IbContract) -> Result<Vec<ContractDetails>, Error> {
        self.0
            .call(|client| client.contract_details(request).fetch())
    }

    fn daily(&self, query: &history::Query) -> Result<Vec<Bar>, Error> {
        history::load(self, query)
    }

    fn stream(
        &self,
        request: &IbContract,
        interest: GenericTick,
    ) -> Result<Box<dyn Stream>, Error> {
        let (stream, guard) = self.0.dispatch(Kind::Quote, |client| {
            client
                .market_data(request)
                .generic_ticks([interest])
                .subscribe()
        })?;
        Ok(Box::new(Quotes {
            gateway: self.0.clone(),
            stream,
            _guard: guard,
        }))
    }
}

struct Quotes {
    gateway: Arc<TwsGateway>,
    stream: Subscription<TickTypes>,
    _guard: Request,
}

impl Stream for Quotes {
    fn try_tick(&mut self) -> Result<Option<QuoteEvent>, Error> {
        match self.stream.try_next() {
            Some(Ok(item)) => Ok(Some(item)),
            Some(Err(error)) => Err(self
                .gateway
                .meter
                .record(super::wire_error(error, || self.gateway.address()))),
            None if self.stream.is_terminated() => Err(Error::Disconnected),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
