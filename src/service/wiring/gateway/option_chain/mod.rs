//! Read-only option data on the charts' existing IBKR connection.
//! Call only on a worker. One pool consumes the host's merged, prioritized
//! panel demand and grant. Dropping a line drops both its stream and meter.

#![expect(
    dead_code,
    reason = "The panel host owns the IBKR worker. Tests use a recorded source."
)]

mod contracts;
mod pool;
#[cfg(test)]
mod tests;
mod ticks;

use super::lookup::DELAYED_DATA_NOTICE;
use super::{Kind, Request, Stamp, TwsGateway, wire_error};
use crate::model::panel::options::*;
use ibapi::client::blocking::{Client, Subscription};
use ibapi::contracts::SecurityType;
use ibapi::market_data::realtime::{GenericTick, TickTypes};
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::Error;
#[cfg_attr(
    not(test),
    expect(unused_imports, reason = "Exported for the trading panel host")
)]
pub use pool::Pool;
use std::sync::Arc;

pub trait Source {
    type Stream;
    /// Changes when the connection or its endpoint is replaced.
    fn connection(&self) -> u64;
    fn current(&self, stream: &Self::Stream) -> bool;
    fn catalog(&self, underlying: &Arc<Underlying>, today: i64) -> Result<Catalog, Error>;
    fn contracts(&self, expiry: &Expiry) -> Result<Chain, Error>;
    /// Maximum total size for this pool, after the reserve and other readers.
    fn limit(&self, own: usize) -> usize;
    fn open(&self, contract: &Arc<Contract>) -> Result<Self::Stream, Error>;
    fn read(&self, stream: &mut Self::Stream, quote: &mut Quote, now_ms: i64) -> Result<(), Error>;
}

/// A successful response can still belong to the previous connection.
/// Treat a brief loss and restore during a lookup like a disconnected socket.
fn checked<T, S: Eq>(started: S, completed: Option<S>, value: T) -> Result<T, Error> {
    if completed == Some(started) {
        Ok(value)
    } else {
        Err(Error::ConnectionLost)
    }
}

pub struct Ibkr(Arc<TwsGateway>);

impl Ibkr {
    pub fn shared() -> Self {
        Self(super::super::tws_gateway())
    }

    fn observed(&self, client: &Client) -> Option<(u64, Stamp)> {
        let stamp = Stamp::read(client);
        (client.is_connected() && !stamp.lost).then(|| (self.connection(), stamp))
    }

    fn lookup<T>(
        &self,
        fetch: impl FnOnce(&Client) -> Result<T, ibapi::Error>,
    ) -> Result<T, Error> {
        let connection = self.connection();
        let (stamp, client, value) = self.0.call(|client| {
            let stamp = Stamp::read(client);
            fetch(client).map(|value| (stamp, client.clone(), value))
        })?;
        checked((connection, stamp), self.observed(&client), value)
    }
}

pub struct Stream {
    ticks: Subscription<TickTypes>,
    _request: Request,
    client: Arc<Client>,
    stamp: Stamp,
    generation: u64,
}

impl Source for Ibkr {
    type Stream = Stream;

    fn connection(&self) -> u64 {
        self.0.generation()
    }

    fn current(&self, stream: &Stream) -> bool {
        !stream.ticks.is_terminated()
            && self.observed(&stream.client) == Some((stream.generation, stream.stamp))
    }

    fn catalog(&self, u: &Arc<Underlying>, today: i64) -> Result<Catalog, Error> {
        contracts::validate(u)?;
        let chains = self.lookup(|client| {
            let symbol = u.symbol.as_ref();
            match &u.asset {
                Asset::Stock => client.option_chain(symbol, SecurityType::Stock, u.id),
                Asset::Index => client.option_chain(symbol, SecurityType::Index, u.id),
                Asset::Future { exchange } => {
                    client.futures_option_chain(symbol, u.id, exchange.as_ref())
                }
            }
            .fetch()
        })?;
        Ok(contracts::catalog(u, today, chains))
    }

    fn contracts(&self, expiry: &Expiry) -> Result<Chain, Error> {
        let request = contracts::details_request(expiry)?;
        let details = self.lookup(|client| client.contract_details(&request).fetch())?;
        contracts::chain(expiry, details, crate::clock::now_ms())
    }

    fn limit(&self, own: usize) -> usize {
        let reserved = self.0.wanted().reserved_lines();
        let usage = self.0.meter.snapshot();
        let active = usage.active_quotes.saturating_add(usage.active_live) as usize;
        super::pacing::line_limit(reserved).min(pool::free_lines(reserved, active, own))
    }

    fn open(&self, contract: &Arc<Contract>) -> Result<Stream, Error> {
        let request = contracts::quote_request(contract)?;
        let generation = self.connection();
        let ((ticks, client, stamp), meter) = self.0.dispatch(Kind::Quote, |client| {
            let stamp = Stamp::read(client);
            let ticks = client
                .market_data(&request)
                .generic_ticks([GenericTick::OPTION_OPEN_INTEREST])
                .subscribe()?;
            Ok((ticks, client.clone(), stamp))
        })?;
        Ok(Stream {
            ticks,
            _request: meter,
            client,
            stamp,
            generation,
        })
    }

    fn read(&self, stream: &mut Stream, quote: &mut Quote, now_ms: i64) -> Result<(), Error> {
        ticks::drain(
            quote,
            now_ms,
            || stream.ticks.try_next(),
            || self.current(stream),
            |e| wire_error(e, || self.0.address()),
        )
        .map_err(|error| self.0.meter.record(error))
    }
}
