//! Searching shares and the latest prices.

use super::{TwsGateway, wire_error};
use degenview_market::ports::gateway::{Error, Price, Share};
use degenview_market_core::lock::lock;
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::realtime::TickTypes;
use ibapi::subscriptions::SubscriptionItem;
use std::time::{Duration, Instant};

/// IBKR permits one matching-symbol request per second across this connection.
/// Duplicate lookups share the answer. Never queue a separate quote for each result.
#[derive(Default)]
pub(super) struct Search {
    sent: Option<Instant>,
    last: Option<(String, Vec<Share>)>,
}
/// How long a price may take to arrive.
const PRICE_WITHIN: Duration = Duration::from_secs(3);

/// What the program says of a share besides where it trades.
#[derive(Clone)]
pub(super) struct Details {
    pub name: String,
    pub fund: bool,
}

pub(super) fn search(gateway: &TwsGateway, query: &str) -> Result<Vec<Share>, Error> {
    let mut lane = lock(&gateway.symbol_search);
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(sent) = lane.sent {
        if let Some((held, results)) = &lane.last
            && query.eq_ignore_ascii_case(held)
            && sent.elapsed() < Duration::from_secs(15)
        {
            return Ok(results.clone());
        }
        let remaining = Duration::from_secs(1).saturating_sub(sent.elapsed());
        if !remaining.is_zero() {
            std::thread::sleep(remaining);
        }
    }
    lane.last = None;
    let found = gateway.call(|client| {
        lane.sent = Some(Instant::now());
        client.matching_symbols(query)
    })?;
    let mut shares = Vec::with_capacity(found.len());
    let mut requested = 0;
    for description in found {
        let contract = description.contract;
        if contract.security_type != Some(SecurityType::Stock) {
            continue;
        }
        let ticker = contract.symbol.to_string();
        let exchange = contract.primary_exchange.to_string();
        let currency = contract.currency.to_string();
        // Newer TWS versions include names. Avoid 16 serial round-trips for one
        // keystroke. Fetch the missing type/name for exact ticker hits and a small
        // number of older-server results, without dropping the remaining symbols.
        let exact = query.eq_ignore_ascii_case(&ticker);
        let extra = if exact || (contract.description.is_empty() && requested < 3) {
            requested += 1;
            details(gateway, &ticker, &contract)
        } else {
            None
        };
        let name = extra
            .as_ref()
            .map(|details| details.name.clone())
            .filter(|name| !name.is_empty())
            .or_else(|| (!contract.description.is_empty()).then(|| contract.description.clone()))
            .unwrap_or_else(|| ticker.clone());
        shares.push(Share {
            con_id: contract.contract_id,
            fund: extra.as_ref().is_some_and(|d| d.fund)
                || name.to_uppercase().split_whitespace().any(|s| s == "ETF"),
            name,
            ticker,
            exchange,
            currency,
        });
    }
    lane.last = Some((query.to_owned(), shares.clone()));
    Ok(shares)
}

/// The name and kind of a share, asked once and kept for the session.
pub(super) fn details(gateway: &TwsGateway, ticker: &str, contract: &Contract) -> Option<Details> {
    let key = format!(
        "{ticker}:{}:{}:{}",
        contract.primary_exchange, contract.currency, contract.contract_id
    );
    if let Some(held) = lock(&gateway.details).get(&key) {
        return Some(held.clone());
    }
    let found = gateway
        .call(|client| client.contract_details(contract).fetch())
        .ok()?;
    let first = found.first()?;
    let details = Details {
        name: first.long_name.clone(),
        fund: first.stock_type.eq_ignore_ascii_case("ETF"),
    };
    lock(&gateway.details).insert(key, details.clone());
    Some(details)
}

/// The last trade and the close before it of each share, one short stream each: a streamed price
/// is the one a person without a snapshot allowance is not charged for, and the one delayed data
/// answers.
pub(super) fn prices(gateway: &TwsGateway, tickers: &[&str]) -> Result<Vec<Price>, Error> {
    let mut prices = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for ticker in tickers {
        if !seen.insert(*ticker) {
            continue;
        }
        let _slot = lock(&gateway.stock_quote);
        let contract = super::bars::contract(ticker);
        let (subscription, _request) = match gateway.dispatch(super::Kind::Quote, |client| {
            client.market_data(&contract).subscribe()
        }) {
            Ok(subscription) => subscription,
            Err(error) => {
                if prices.is_empty() {
                    return Err(error);
                }
                break;
            }
        };
        let (mut last, mut close) = (None, None);
        let asked = Instant::now();
        while asked.elapsed() < PRICE_WITHIN && !(last.is_some() && close.is_some()) {
            match subscription.next_timeout(PRICE_WITHIN.saturating_sub(asked.elapsed())) {
                Some(Ok(SubscriptionItem::Data(tick))) => {
                    use ibapi::contracts::tick_types::TickType;
                    // The program sends a last price with the size of the trade, which the
                    // client hands over as one item; the close comes alone.
                    let (kind, price) = match tick {
                        TickTypes::Price(tick) => (tick.tick_type, tick.price),
                        TickTypes::PriceSize(tick) => (tick.price_tick_type, tick.price),
                        _ => continue,
                    };
                    if price > 0.0 {
                        match kind {
                            TickType::Last | TickType::DelayedLast => last = Some(price),
                            TickType::Close | TickType::DelayedClose => close = Some(price),
                            _ => {}
                        }
                    }
                }
                Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => {
                    let error = gateway.meter.refused(notice.code, notice.message);
                    if matches!(notice.code, 100 | 101) && prices.is_empty() {
                        return Err(error);
                    }
                    break;
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    let error = gateway.meter.record(wire_error(e, || gateway.address()));
                    if matches!(
                        error,
                        Error::Refused {
                            code: 100 | 101,
                            ..
                        }
                    ) && prices.is_empty()
                    {
                        return Err(error);
                    }
                    break;
                }
                None => break,
            }
        }
        let now_ms = now_ms();
        // The close the program streams is the one of the session before; with no trade yet it is
        // the only price there is, and then it is no "close before" either.
        if let Some(price) = last.or(close) {
            prices.push(Price {
                ticker: (*ticker).to_owned(),
                last: price,
                previous_close: close.filter(|_| last.is_some()),
                at_ms: now_ms,
                closed: !degenview_market_core::market::session::is_trading(now_ms),
            });
        }
    }
    Ok(prices)
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}
