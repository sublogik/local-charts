//! The options of a share: the dates, the contracts of one, and their marks.

use super::bars::{contract, is_trading_now};
use super::{TwsGateway, wire_error};
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::realtime::{GenericTick, TickTypes};
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::{BarFeed, Error, OptionMark};
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use local_charts_market_core::market::option::{self, Right};
use std::time::{Duration, Instant};

/// How long the marks of an open-market batch may take to arrive.
const MARKS_WITHIN: Duration = Duration::from_secs(3);
/// Shorter ceiling when US options regular trading hours are closed: IBKR sends Close /
/// Last snapshots rapidly and illiquid far-OTM strikes have no live book to wait for.
const MARKS_WITHIN_CLOSED: Duration = Duration::from_millis(1_500);
/// Once bid and ask have arrived for every active contract, wait briefly for trailing
/// last/volume/open-interest ticks instead of burning the full timeout on illiquid OTM strikes.
const QUOTED_GRACE: Duration = Duration::from_millis(400);
/// Once Last or Close has arrived after hours, settle swiftly after trailing OI/volume ticks.
const CLOSED_GRACE: Duration = Duration::from_millis(250);
/// If a batch has received at least one tick and then goes completely quiet for this long
/// after market close, settle early instead of waiting out dead OTM strikes.
const QUIET_BATCH_GRACE: Duration = Duration::from_millis(500);
/// How often the streams are read while they arrive.
const READ_EVERY: Duration = Duration::from_millis(25);
/// The program's sizes of a standard contract.
const STANDARD_MULTIPLIER: &str = "100";

pub(super) fn expiries(gateway: &TwsGateway, ticker: &str) -> Result<Vec<i64>, Error> {
    let share = contract(ticker);
    let found = gateway.call(|client| client.contract_details(&share).fetch())?;
    let Some(id) = found.first().map(|details| details.contract.contract_id) else {
        return Ok(Vec::new());
    };
    let chains =
        gateway.call(|client| client.option_chain(ticker, SecurityType::Stock, id).fetch())?;
    let mut days: Vec<i64> = chains
        .iter()
        .filter(|chain| chain.multiplier == STANDARD_MULTIPLIER)
        .flat_map(|chain| &chain.expirations)
        .filter_map(|expiry| expiry.date())
        .filter_map(|date| day_of(&date.to_string()))
        .collect();
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

/// The day of the program's `YYYYMMDD`.
fn day_of(date: &str) -> Option<i64> {
    let number: i64 = date.parse().ok().filter(|_| date.len() == 8)?;
    Some(days_from_civil(
        number / 10_000,
        number / 100 % 100,
        number % 100,
    ))
}

pub(super) fn contracts(
    gateway: &TwsGateway,
    ticker: &str,
    expiry_day: i64,
) -> Result<Vec<String>, Error> {
    let (year, month, day) = civil_from_days(expiry_day);
    let wanted = Contract {
        symbol: ticker.into(),
        security_type: Some(SecurityType::Option),
        last_trade_date_or_contract_month: format!("{year}{month:02}{day:02}").parse().ok(),
        exchange: "SMART".into(),
        currency: "USD".into(),
        ..Contract::default()
    };
    let found = gateway.call(|client| client.contract_details(&wanted).fetch())?;
    // A contract adjusted for a split or a merger has a root of its own (`AAPL1`) and is not on a
    // hundred shares of this one.
    let root = ticker.replace(' ', "");
    let mut symbols: Vec<String> = found
        .iter()
        .map(|details| details.contract.local_symbol.to_string().replace(' ', ""))
        .filter(|symbol| option::parse(symbol).is_some_and(|contract| contract.root == root))
        .collect();
    symbols.sort_unstable();
    symbols.dedup();
    Ok(symbols)
}

/// Maximum concurrent quote streams per batch; bounded by `line_limit(reserved)` so
/// 40-contract chains finish in 2 batches instead of 5 while never exceeding the IBKR line cap.
/// Probe just one valid contract first: an explicit permission or capacity
/// refusal stops the batch without opening the other quote streams.
const MAX_QUOTE_BATCH: usize = 20;

pub(super) fn marks(gateway: &TwsGateway, symbols: &[&str]) -> Result<Vec<OptionMark>, Error> {
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let _slot = local_charts_market_core::lock::lock(&gateway.option_batch);
    let mut seen = std::collections::HashSet::new();
    let contracts = symbols
        .iter()
        .copied()
        .filter_map(|symbol| {
            let right = option::parse(symbol)?.right;
            seen.insert(symbol).then_some((symbol, right))
        })
        .collect::<Vec<_>>();
    let closed_market = !is_trading_now("AAPL", BarFeed::Regular, (gateway.patience.now_ms)());
    let batch_size = super::pacing::line_limit(gateway.wanted().reserved_lines())
        .min(MAX_QUOTE_BATCH)
        .max(1);
    let (probe, rest) = contracts.split_at(contracts.len().min(1));
    let mut output = Vec::with_capacity(contracts.len());
    for (index, batch) in std::iter::once(probe)
        .chain(rest.chunks(batch_size))
        .enumerate()
    {
        if let Some(error) = read_batch(gateway, batch, closed_market, &mut output)? {
            if index == 0 {
                return Err(error);
            }
            break;
        }
    }
    Ok(output)
}

fn read_batch(
    gateway: &TwsGateway,
    batch: &[(&str, Right)],
    closed_market: bool,
    output: &mut Vec<OptionMark>,
) -> Result<Option<Error>, Error> {
    let mut streams = Vec::with_capacity(batch.len());
    for &(symbol, right) in batch {
        let (subscription, request) = gateway.dispatch(super::Kind::Quote, |client| {
            client
                .market_data(&contract(symbol))
                .generic_ticks([GenericTick::OPTION_OPEN_INTEREST])
                .subscribe()
        })?;
        let mark = OptionMark {
            symbol: symbol.to_owned(),
            ..OptionMark::default()
        };
        streams.push((subscription, request, right, mark, None::<Instant>, false));
    }
    let asked = Instant::now();
    let max_wait = if closed_market {
        MARKS_WITHIN_CLOSED
    } else {
        MARKS_WITHIN
    };
    let mut last_batch_tick: Option<Instant> = None;
    let mut refused: Option<Error> = None;
    while refused.is_none()
        && asked.elapsed() < max_wait
        && !(closed_market
            && last_batch_tick.is_some_and(|at| at.elapsed() >= QUIET_BATCH_GRACE))
        && streams
            .iter()
            .any(|(.., mark, settled_at, done)| !batch_settled(*done, mark, *settled_at, closed_market))
    {
        std::thread::sleep(READ_EVERY);
        for (subscription, _, right, mark, settled_at, done) in &mut streams {
            while let Some(item) = subscription.try_next() {
                match item {
                    Ok(SubscriptionItem::Data(TickTypes::SnapshotEnd)) => {
                        *done = true;
                        break;
                    }
                    Ok(SubscriptionItem::Data(tick)) => {
                        last_batch_tick = Some(Instant::now());
                        take(mark, *right, tick);
                        let has_prices = if closed_market {
                            mark.last.is_some()
                                || mark.close.is_some()
                                || (mark.bid.is_some() && mark.ask.is_some())
                        } else {
                            mark.bid.is_some() && mark.ask.is_some()
                        };
                        if has_prices {
                            settled_at.get_or_insert_with(Instant::now);
                        }
                    }
                    Ok(SubscriptionItem::Notice(notice)) if !notice.is_error() => {}
                    Ok(SubscriptionItem::Notice(notice)) | Err(ibapi::Error::Notice(notice)) => {
                        let error = gateway.meter.refused(notice.code, notice.message);
                        if matches!(notice.code, 100 | 101 | 354 | 10089 | 10168) {
                            refused.get_or_insert(error);
                        }
                        *done = true;
                        break;
                    }
                    Err(error) => {
                        return Err(gateway
                            .meter
                            .record(wire_error(error, || gateway.address())));
                    }
                    Ok(SubscriptionItem::Gap(_)) => {
                        *done = true;
                        break;
                    }
                }
            }
        }
    }
    output.extend(streams.into_iter().map(|(_, _, _, mark, _, _)| mark));
    Ok(refused)
}

fn batch_settled(
    done: bool,
    mark: &OptionMark,
    settled_at: Option<Instant>,
    closed_market: bool,
) -> bool {
    let grace = if closed_market {
        CLOSED_GRACE
    } else {
        QUOTED_GRACE
    };
    done || whole(mark, closed_market) || settled_at.is_some_and(|at| at.elapsed() >= grace)
}

fn whole(mark: &OptionMark, closed_market: bool) -> bool {
    if closed_market {
        (mark.last.is_some() || mark.close.is_some())
            && mark.volume.is_some()
            && mark.open_interest.is_some()
    } else {
        mark.bid.is_some()
            && mark.ask.is_some()
            && mark.last.is_some()
            && mark.volume.is_some()
            && mark.open_interest.is_some()
    }
}

fn take(mark: &mut OptionMark, right: Right, tick: TickTypes) {
    let price = |mark: &mut OptionMark, kind: TickType, price: f64| {
        if price.is_finite() && price > 0.0 {
            match kind {
                TickType::Bid | TickType::DelayedBid => mark.bid = Some(price),
                TickType::Ask | TickType::DelayedAsk => mark.ask = Some(price),
                TickType::Last | TickType::DelayedLast => mark.last = Some(price),
                TickType::Close | TickType::DelayedClose => mark.close = Some(price),
                _ => {}
            }
        }
    };
    match tick {
        TickTypes::Price(tick) => price(mark, tick.tick_type, tick.price),
        TickTypes::PriceSize(tick) => price(mark, tick.price_tick_type, tick.price),
        TickTypes::Size(tick) if tick.size >= 0.0 && tick.size.is_finite() => {
            let size = Some(tick.size as u64);
            match (tick.tick_type, right) {
                (TickType::Volume | TickType::DelayedVolume, _) => mark.volume = size,
                (TickType::OptionCallOpenInterest, Right::Call)
                | (TickType::OptionPutOpenInterest, Right::Put) => mark.open_interest = size,
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibapi::market_data::realtime::{TickPrice, TickSize};

    #[test]
    fn non_finite_prices_and_sizes_are_ignored() {
        let mut mark = OptionMark::default();
        for bad in [0.0, -2.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            take(
                &mut mark,
                Right::Call,
                TickTypes::Price(TickPrice {
                    tick_type: TickType::Bid,
                    price: bad,
                    ..TickPrice::default()
                }),
            );
        }
        for bad in [-2.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            take(
                &mut mark,
                Right::Call,
                TickTypes::Size(TickSize {
                    tick_type: TickType::Volume,
                    size: bad,
                }),
            );
        }
        assert_eq!((mark.bid, mark.volume), (None, None));
        take(
            &mut mark,
            Right::Call,
            TickTypes::Size(TickSize {
                tick_type: TickType::Volume,
                size: 0.0,
            }),
        );
        assert_eq!(mark.volume, Some(0));
    }

    #[test]
    fn close_and_delayed_close_ticks_populate_option_mark_close() {
        let mut mark = OptionMark::default();
        take(
            &mut mark,
            Right::Call,
            TickTypes::Price(TickPrice {
                tick_type: TickType::Close,
                price: 3.45,
                ..TickPrice::default()
            }),
        );
        assert_eq!(mark.close, Some(3.45));
        take(
            &mut mark,
            Right::Put,
            TickTypes::Price(TickPrice {
                tick_type: TickType::DelayedClose,
                price: 2.15,
                ..TickPrice::default()
            }),
        );
        assert_eq!(mark.close, Some(2.15));
    }

    #[test]
    fn batch_settles_after_bid_ask_grace_period() {
        let quoted = OptionMark {
            bid: Some(1.0),
            ask: Some(1.2),
            ..OptionMark::default()
        };
        assert!(!batch_settled(false, &quoted, None, false));
        assert!(!batch_settled(false, &quoted, Some(Instant::now()), false));
        assert!(batch_settled(
            false,
            &quoted,
            Some(Instant::now() - QUOTED_GRACE),
            false,
        ));
        let closed = OptionMark {
            close: Some(2.5),
            ..OptionMark::default()
        };
        assert!(!batch_settled(false, &closed, Some(Instant::now()), true));
        assert!(batch_settled(
            false,
            &closed,
            Some(Instant::now() - CLOSED_GRACE),
            true,
        ));
    }
}
