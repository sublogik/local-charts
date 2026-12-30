//! Price coverage follows the alert, even when its chart is closed. Ask for
//! bounded time ranges, oldest first. In particular a Gateway history request
//! with an end date does not reserve a live chart line.

use super::AlertHost;
use crate::service::work_queue::{self, Pending};
use local_charts_market_core::{Kline, Timeframe, VenueSymbol};
use std::collections::HashMap;

type Key = (VenueSymbol, Timeframe);
type Answer = Option<Vec<Kline>>;

struct Read {
    key: Key,
    until: i64,
    job: Pending<Answer>,
}

#[derive(Default)]
struct Coverage {
    from: i64,
    requested: Option<i64>,
    due: i64,
    last_turn: u64,
    failed: bool,
    busy: bool,
}

#[derive(Default)]
pub(super) struct History {
    markets: HashMap<Key, Coverage>,
    jobs: Vec<Read>,
    turn: u64,
}

const PAGE: i64 = 1_500;
const READERS: usize = 12;

#[cfg(not(test))]
fn read(key: &Key, from: i64, until: i64) -> Answer {
    use local_charts_market::venue::candles::CandleRequest;
    let request = CandleRequest::between(&key.0, key.1, from, until, PAGE as usize + 1);
    crate::service::fetch_candles(&request).ok()
}

// A runtime test cannot accidentally connect, even after it waits past a bar close.
#[cfg(test)]
fn read(_: &Key, _: i64, _: i64) -> Answer {
    None
}

impl History {
    pub(super) fn sync(&mut self, host: &AlertHost) {
        let requests = host.engine.history_requests();
        self.markets.retain(|key, _| requests.contains_key(key));
        for (key, from) in requests {
            let state = self.markets.entry(key).or_default();
            if state.requested.is_none_or(|old| from < old) {
                state.from = from;
                state.due = 0;
            }
            state.requested = Some(from);
            state.from = state.from.max(from);
        }
    }

    pub(super) fn gaps(&self) -> Vec<String> {
        self.markets
            .iter()
            .filter(|(_, state)| state.failed)
            .map(|((market, _), _)| {
                local_charts_market_core::InstrumentId::new(market.source(), market.as_str()).key()
            })
            .collect()
    }

    pub(super) fn poll(&mut self, host: &mut AlertHost, now: i64) {
        self.jobs.retain_mut(|job| {
            let Some(answer) = job.job.poll_or(|| None) else {
                return true;
            };
            let Some(state) = self.markets.get_mut(&job.key) else {
                return false;
            };
            state.busy = false;
            let (market, timeframe) = &job.key;
            let Some(mut candles) = answer else {
                state.failed = true;
                state.due = now.saturating_add(60_000);
                return false;
            };
            // Keep the latest correction in a single answer. A later page
            // restating an already judged bar cannot claim it a second time.
            candles.sort_by_key(|bar| bar.open_time);
            candles.reverse();
            candles.dedup_by_key(|bar| bar.open_time);
            candles.reverse();
            candles.retain(|bar| bar.open_time >= state.from && bar.close_time < job.until);
            state.failed = candles.is_empty();
            let events = host.engine.replay(market, *timeframe, &candles, now);
            host.pending_dispatch.extend(events);
            // Empty stretches (a halt or a weekend) cannot block the next
            // page. On restart only the durable settled candle counts.
            state.from = job.until;
            state.due = if job.until.saturating_add(timeframe.nominal_ms()) < now {
                now
            } else {
                job.until.saturating_add(timeframe.nominal_ms())
            };
            false
        });
        while self.jobs.len() < READERS {
            let next = self
                .markets
                .iter_mut()
                .filter(|(key, state)| {
                    !state.busy && state.due <= now && settled_until(key, now) > state.from
                })
                .min_by_key(|(_, state)| state.last_turn);
            let Some((key, state)) = next else { break };
            self.turn = self.turn.wrapping_add(1);
            state.last_turn = self.turn;
            state.busy = true;
            let from = state.from;
            let grid = key.0.grid();
            let end = from.saturating_add(PAGE.saturating_mul(key.1.nominal_ms()));
            let until = settled_until(key, now).min(grid.bucket_start_ms(key.1, end));
            if until <= from {
                state.busy = false;
                state.due = now.saturating_add(60_000);
                continue;
            }
            let request = key.clone();
            let job =
                work_queue::start_for(key.0.source(), None, move || read(&request, from, until));
            self.jobs.push(Read {
                key: key.clone(),
                until,
                job,
            });
        }
    }
}

fn settled_until((market, timeframe): &Key, now: i64) -> i64 {
    let source = market.source();
    let delay = source
        .bars_delay(market.as_str(), market.session())
        .map_or(0, |d| d.as_millis() as i64);
    let settle = source.settle_delay_ms().unwrap_or(timeframe.nominal_ms());
    market
        .grid()
        .bucket_start_ms(*timeframe, now.saturating_sub(delay).saturating_sub(settle))
}
