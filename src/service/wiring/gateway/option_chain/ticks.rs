use super::*;
use ibapi::contracts::tick_types::TickType;
use ibapi::market_data::MarketDataType;

fn switch(q: &mut Quote, feed: Feed) {
    if feed != q.feed {
        // Neither half of a delayed book may be promoted to a live price.
        q.data = Figures::default();
        q.model_ms = None;
        q.model_spot = None;
        q.feed = feed;
    }
}

fn delayed(q: &mut Quote) {
    let feed = if matches!(q.feed, Feed::Frozen | Feed::DelayedFrozen) {
        Feed::DelayedFrozen
    } else {
        Feed::Delayed
    };
    switch(q, feed);
}

fn price(q: &mut Quote, kind: TickType, raw: f64, at: i64) {
    use TickType::*;
    if matches!(
        kind,
        DelayedBid
            | DelayedAsk
            | DelayedLast
            | DelayedClose
            | DelayedHigh
            | DelayedLow
            | DelayedOpen
    ) {
        delayed(q);
    }
    let col = match kind {
        Bid | DelayedBid => Column::Bid,
        Ask | DelayedAsk => Column::Ask,
        Last | DelayedLast => Column::Last,
        Close | DelayedClose => Column::Close,
        _ => return,
    };
    q.data[col] = Figure::received(raw, at)
        .filter(|p| p.value > 0.)
        .map(|p| Figure {
            value: p.value / q.contract.magnifier,
            ..p
        });
}

fn size(q: &mut Quote, kind: TickType, value: f64, at: i64) {
    use TickType::*;
    if matches!(
        kind,
        DelayedVolume | DelayedBidSize | DelayedAskSize | DelayedLastSize
    ) {
        delayed(q);
    }
    let col = match (kind, q.contract.right) {
        (Volume | DelayedVolume, _) => Column::Volume,
        (OptionCallOpenInterest, Right::Call) | (OptionPutOpenInterest, Right::Put) => {
            Column::OpenInterest
        }
        // The other side is normally a zero, not a correction.
        _ => return,
    };
    q.data[col] = Figure::received(value, at).filter(|n| n.value >= 0. && n.value.fract() == 0.);
}

pub(super) fn take(q: &mut Quote, tick: TickTypes, at: i64) -> Result<(), Error> {
    match tick {
        TickTypes::MarketDataType(kind) => switch(
            q,
            match kind {
                MarketDataType::Realtime => Feed::Live,
                MarketDataType::Frozen => Feed::Frozen,
                MarketDataType::Delayed => Feed::Delayed,
                MarketDataType::DelayedFrozen => Feed::DelayedFrozen,
                MarketDataType::Unknown(_) => Feed::Unknown,
            },
        ),
        TickTypes::Price(t) => price(q, t.tick_type, t.price, at),
        TickTypes::PriceSize(t) => {
            price(q, t.price_tick_type, t.price, at);
            size(q, t.size_tick_type, t.size, at);
        }
        TickTypes::Size(t) => size(q, t.tick_type, t.size, at),
        TickTypes::String(t) if t.tick_type == TickType::DelayedLastTimestamp => delayed(q),
        TickTypes::Generic(t) if t.tick_type == TickType::DelayedHalted => delayed(q),
        TickTypes::OptionComputation(t) => {
            // Use IBKR's model consistently. A bid, ask or last computation
            // belongs to a different premium and must not overwrite it.
            match t.tick_type {
                TickType::DelayedModelOption => delayed(q),
                TickType::DelayedBidOption
                | TickType::DelayedAskOption
                | TickType::DelayedLastOption => {
                    delayed(q);
                    return Ok(());
                }
                TickType::ModelOption => {}
                _ => return Ok(()),
            }
            q.model_ms = Some(at);
            q.model_spot = t.underlying_price.and_then(|v| Figure::price(v, at));
            for (col, raw) in [
                (Column::Iv, t.implied_volatility),
                (Column::Delta, t.delta),
                (Column::Gamma, t.gamma),
                (Column::Theta, t.theta),
                (Column::Vega, t.vega),
            ] {
                q.data[col] = raw
                    .and_then(|v| Figure::received(v, at))
                    .filter(|f| match col {
                        Column::Iv => f.value > 0.,
                        Column::Delta => (-1.0..=1.0).contains(&f.value),
                        Column::Theta => f.value != -2.,
                        _ => f.value >= 0.,
                    });
            }
        }
        TickTypes::Reroute(_) | TickTypes::SnapshotEnd => return Err(Error::ConnectionLost),
        _ => {}
    }
    Ok(())
}

/// Polling an empty queue is normal. A gap, termination, connection change
/// while draining or a full batch with unknown backlog invalidates the book.
pub(super) fn drain(
    quote: &mut Quote,
    at: i64,
    mut next: impl FnMut() -> Option<Result<SubscriptionItem<TickTypes>, ibapi::Error>>,
    healthy: impl Fn() -> bool,
    map_error: impl FnOnce(ibapi::Error) -> Error,
) -> Result<(), Error> {
    if !healthy() {
        return Err(Error::ConnectionLost);
    }
    for _ in 0..512 {
        match next() {
            Some(Ok(SubscriptionItem::Data(tick))) => take(quote, tick, at)?,
            Some(Ok(SubscriptionItem::Gap(_))) => return Err(Error::ConnectionLost),
            Some(Ok(SubscriptionItem::Notice(n))) if n.code == DELAYED_DATA_NOTICE => {
                delayed(quote)
            }
            Some(Ok(SubscriptionItem::Notice(n))) if matches!(n.code, 10090 | 10091) => {
                quote.partial_subscription = true
            }
            Some(Ok(SubscriptionItem::Notice(n))) if !n.is_error() => {}
            Some(Ok(SubscriptionItem::Notice(n)) | Err(ibapi::Error::Notice(n))) => {
                return Err(Error::Refused {
                    code: n.code,
                    message: n.message,
                });
            }
            Some(Err(error)) => return Err(map_error(error)),
            None if !healthy() => return Err(Error::ConnectionLost),
            None => return Ok(()),
        }
    }
    Err(Error::TimedOut)
}
