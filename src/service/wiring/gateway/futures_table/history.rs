//! Finite daily candles for visible sparklines and expired deliveries.
//! A candle is never passed into the live tape or a calendar spread.
use super::{Error, IbContract, Reader, SecurityType};
use crate::model::futures::{Chain, DailyClose, History, HistoryKey, Trend};
use ibapi::market_data::historical::{BarTimestamp, HistoricalDataFrame};
use ibapi::subscriptions::SubscriptionItem;
use jiff::{Span, civil::date};
use local_charts_market::ports::gateway::{Bar, Stamp};

#[derive(Clone)]
pub(super) struct Query {
    pub key: HistoryKey,
    pub ticker: String,
    pub contract: IbContract,
    pub end_ms: i64,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "The 2.0 demand planner owns this entry point")
)]
impl Reader {
    /// One history grant. Identical keys share a result in the host,
    /// including an empty answer. This method never starts a live line.
    pub(crate) fn history(&self, chain: &Chain, key: HistoryKey) -> Result<History, Error> {
        self.0.check(key.generation)?;
        let now = self.0.now_ms();
        let month = chain
            .months()
            .iter()
            .find(|m| m.con_id == key.con_id)
            .filter(|m| {
                chain.current(key.generation, now)
                    && HistoryKey::for_month(m, chain.generation, now) == Some(key)
            })
            .ok_or_else(|| Error::Malformed("stale futures history grant".into()))?;
        let ticker = month
            .symbol()
            .ok_or_else(|| Error::Malformed("unknown futures contract".into()))?;
        let end_ms = if key.expired {
            month
                .hours
                .day_end(key.through)
                .ok_or_else(|| Error::Malformed("unknown trading date".into()))?
                .min(now)
        } else {
            now
        };
        let query = Query {
            key,
            ticker,
            end_ms,
            contract: IbContract {
                contract_id: month.con_id,
                security_type: Some(SecurityType::Future),
                exchange: month.root.exchange().into(),
                include_expired: key.expired,
                ..Default::default()
            },
        };
        let bars = self.0.daily(&query)?;
        self.0.check(key.generation)?;
        let received = self.0.now_ms();
        if received < now
            || !chain.current(key.generation, received)
            || HistoryKey::for_month(month, chain.generation, received) != Some(key)
        {
            return Err(Error::TimedOut);
        }
        let days = bars
            .into_iter()
            .filter_map(|bar| {
                let Stamp::Day(day) = bar.stamp else {
                    return None;
                };
                let day = date(1970, 1, 1)
                    .checked_add(Span::new().try_days(day).ok()?)
                    .ok()?;
                let volume = bar.volume.and_then(super::ticks::quantity);
                Some(DailyClose {
                    day,
                    close: bar.close,
                    volume,
                })
            })
            .collect();
        Ok(History::new(key, received, days))
    }
}

/// Finite ibapi requests produce one Bars frame followed by End. A
/// refusal, gap or disconnect between them must discard the partial page.
#[derive(Default)]
pub(super) struct DailyPage {
    bars: Option<Vec<Bar>>,
}

impl DailyPage {
    pub(super) fn accept(
        &mut self,
        wire: &dyn super::Wire,
        event: SubscriptionItem<HistoricalDataFrame>,
    ) -> Result<Option<Vec<Bar>>, Error> {
        match super::payload(wire, event)? {
            None => Ok(None),
            Some(HistoricalDataFrame::Bars(bars)) if self.bars.is_none() => {
                let mut page = Vec::with_capacity(bars.len());
                for b in bars {
                    let BarTimestamp::Date(day) = b.date else {
                        return Err(Error::Malformed(
                            "intraday bar in daily futures history".into(),
                        ));
                    };
                    page.push(Bar {
                        stamp: Stamp::Day(i64::from(day.to_julian_day()) - 2_440_588),
                        open: b.open,
                        high: b.high,
                        low: b.low,
                        close: b.close,
                        volume: b.volume,
                    });
                }
                self.bars = Some(page);
                Ok(None)
            }
            Some(HistoricalDataFrame::End { .. }) if self.bars.is_some() => Ok(self.bars.take()),
            _ => Err(Error::Malformed(
                "unexpected frame in daily futures history".into(),
            )),
        }
    }
}

/// Active contracts can use the shared chart cache. A dated request for
/// an expired FUT also needs includeExpired, which chart requests omit.
pub(super) fn load(socket: &super::Socket, query: &Query) -> Result<Vec<Bar>, Error> {
    use crate::service::work_queue::{self, Urgency};
    use local_charts_market::ports::gateway::{BarFeed, BarsRequest, Gateway};
    use local_charts_market_core::Timeframe;

    work_queue::with_urgency(Urgency::Background, || {
        if query.key.expired {
            return work_queue::while_waiting(|| expired(socket, query));
        }
        socket.0.bars(&BarsRequest {
            ticker: &query.ticker,
            length: Timeframe::DAY_1,
            feed: BarFeed::Extended,
            before_ms: Some(query.end_ms),
            // Allow for an incomplete session at the end.
            count: Trend::MAX + 1,
        })
    })
}

fn expired(socket: &super::Socket, query: &Query) -> Result<Vec<Bar>, Error> {
    use super::super::{
        pacing::{Ask, open_limit},
        wire_error,
    };
    use super::{Kind, Wire};
    use crate::service::work_queue;
    use ibapi::market_data::{
        TradingHours,
        historical::{BarSize, ToDuration, WhatToShow},
    };
    use local_charts_market_core::Timeframe;
    use std::time::{Duration, Instant};

    let gateway = &socket.0;
    let end = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(query.end_ms) * 1_000_000)
        .map_err(|e| Error::Malformed(e.to_string()))?;
    let ask = Ask {
        ticker: &query.ticker,
        length: Timeframe::DAY_1,
        end: Some(query.end_ms),
        limit: open_limit(gateway.wanted().reserved_lines()),
    };
    let pace = &gateway.meter.pace;
    let _slot = pace.wait(ask, work_queue::urgency, || {
        socket.check(query.key.generation)?;
        gateway.meter.check(Kind::History)
    })?;
    let (page, _guard) = gateway.dispatch(Kind::History, |client| {
        client
            .historical_data(&query.contract, BarSize::Day)
            .duration(60.days())
            .what_to_show(WhatToShow::Trades)
            .trading_hours(TradingHours::Extended)
            .ending(end)
            .subscribe()
    })?;
    let start = Instant::now();
    let mut received = DailyPage::default();
    loop {
        socket.check(query.key.generation)?;
        if start.elapsed() >= Duration::from_secs(45) {
            pace.unanswered(&query.ticker);
            return Err(Error::TimedOut);
        }
        match page.next_timeout(Duration::from_millis(500)) {
            Some(Ok(event)) => {
                if let Some(bars) = received.accept(socket, event)? {
                    pace.answered();
                    return Ok(bars);
                }
            }
            Some(Err(error)) => {
                return Err(gateway
                    .meter
                    .record(wire_error(error, || gateway.address())));
            }
            None if page.is_terminated() => return Err(Error::Disconnected),
            _ => {}
        }
    }
}
