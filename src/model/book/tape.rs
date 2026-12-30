use super::volume::Volume;
use super::{Contract, Mode, Pair, Price, Quotes, Timed, valid_price, valid_size};
use std::sync::Arc;

pub const PRINT_LIMIT: usize = 5_000;
pub const HISTORY_PAGE: usize = 250;
const CHUNK: usize = 50;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TapeCode {
    Nyse,
    Nasdaq,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Condition {
    Odd,
    Sweep,
    Extended,
    Derivative,
    Average,
    Bunched,
}

impl TapeCode {
    pub fn condition(self, code: char) -> Option<Condition> {
        use Condition::*;
        match (self, code) {
            (Self::Other, _) => None,
            (_, 'I') => Some(Odd),
            (_, 'F') => Some(Sweep),
            (_, 'T') => Some(Extended),
            (_, '4') => Some(Derivative),
            (Self::Nyse, 'B') | (Self::Nasdaq, 'W') => Some(Average),
            (Self::Nasdaq, 'B') => Some(Bunched),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    AllLast,
    RtVolume,
    Historical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trade {
    pub at: i64,
    pub price: Price,
    pub size: f64,
    pub venue: Arc<str>,
    pub conditions: Arc<str>,
    pub unreported: bool,
    pub past_limit: bool,
    pub source: Source,
}

impl Trade {
    pub fn valid(&self) -> bool {
        self.at > 0
            && valid_price(self.price)
            && (valid_size(self.size) || (self.size == 0. && self.source == Source::RtVolume))
            && [&self.venue, &self.conditions]
                .iter()
                .all(|s| s.len() <= 64 && !s.contains(char::is_control))
    }

    // Keep the tick time when it is recent enough. An unchanged side can
    // also be sampled by a completed drain, but never after this trade.
    fn sampled_price(&self, price: Timed<Price>, drained_at: Option<i64>) -> Option<Timed<Price>> {
        if self.sampled(price.at) {
            return Some(price);
        }
        let at = drained_at?;
        (price.at <= at && self.sampled(at)).then_some(Timed { at, ..price })
    }

    // AllLast has only seconds. A 233 print carries milliseconds.
    fn sampled(&self, at: i64) -> bool {
        at > 0
            && self.at.saturating_sub(at) <= 5000
            && match self.source {
                Source::AllLast => at / 1000 <= self.at / 1000,
                Source::RtVolume => at <= self.at,
                Source::Historical => false,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Below,
    Bid,
    Inside,
    Ask,
    Above,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Print {
    pub id: u64,
    pub trade: Trade,
    /// The last ordinary quote available at receipt. Never recolour from a later quote.
    pub quote: Option<Pair>,
    pub day_volume: Option<Timed<f64>>,
    pub estimated: bool,
    pub direction: std::cmp::Ordering,
}

impl Print {
    /// Archive and live reads obey the same rules. An old replay must not
    /// inherit a current quote, a current volume or an invented estimate.
    pub fn valid(&self) -> bool {
        if self.id == 0 || !self.trade.valid() {
            return false;
        }
        if self.estimated && (self.trade.source != Source::AllLast || self.day_volume.is_none()) {
            return false;
        }
        if let Some(p) = self.quote
            && !(valid_price(p.bid.value)
                && valid_price(p.ask.value)
                && p.bid.value < p.ask.value
                && self.trade.sampled(p.bid.at)
                && self.trade.sampled(p.ask.at))
        {
            return false;
        }
        self.day_volume
            .is_none_or(|v| v.value.is_finite() && v.value >= 0. && self.trade.sampled(v.at))
    }

    /// A result for one exclusive cursor. Never splice two pages across a gap.
    pub fn page(rows: &[Self], before: u64) -> bool {
        // IDs begin at one. Even a short final page must reach it, or a
        // missing tail would masquerade as the end of the archive.
        before > 0
            && rows.len() as u64 == (before - 1).min(HISTORY_PAGE as u64)
            && rows
                .iter()
                .enumerate()
                .all(|(i, p)| p.id.checked_add(i as u64 + 1) == Some(before) && p.valid())
    }

    pub fn mark(&self) -> Mark {
        let Some(pair) = self.quote else {
            return Mark::Unknown;
        };
        let p = self.trade.price;
        if p > pair.ask.value {
            Mark::Above
        } else if p == pair.ask.value {
            Mark::Ask
        } else if p < pair.bid.value {
            Mark::Below
        } else if p == pair.bid.value {
            Mark::Bid
        } else {
            Mark::Inside
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Filter {
    pub minimum: u64,
    pub notional: bool,
    pub hide_odd: bool,
}

impl Filter {
    pub fn matches(self, trade: &Trade, contract: &Contract) -> bool {
        let value = if self.notional {
            contract.notional(trade.price, trade.size)
        } else {
            trade.size
        };
        value >= self.minimum as f64
            && !(self.hide_odd
                && contract.tape() != TapeCode::Other
                && trade.conditions.contains('I'))
    }
}

/// Chunks keep immutable snapshots cheap. A new print copies at most one 50-row
/// chunk while the previous frame still has a reader, never the other 4,950 rows.
#[derive(Clone, Default)]
pub struct Tape {
    chunks: Vec<Arc<Vec<Print>>>,
    traded: Volume,
    base: u64,
    newest: u64,
    len: usize,
    volume: Option<Timed<f64>>,
    delta: f64,
}

impl Tape {
    pub fn resume_after(base: u64) -> Self {
        Self {
            base,
            newest: base,
            ..Self::default()
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn newest(&self) -> u64 {
        self.newest
    }

    pub fn get(&self, id: u64) -> Option<&Print> {
        let back = usize::try_from(self.newest.checked_sub(id)?).ok()?;
        if back >= self.len {
            return None;
        }
        let at = ((id - self.base - 1) % PRINT_LIMIT as u64) as usize;
        self.chunks.get(at / CHUNK)?.get(at % CHUNK)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Print> {
        (self.newest - self.len as u64..self.newest).filter_map(|i| self.get(i + 1))
    }

    /// Volume in the retained tape, not a claim about the whole session.
    pub fn volume_between(&self, low: Price, high: Price) -> f64 {
        self.traded.between(low, high)
    }

    /// A quote-volume update replaces, rather than adds to, the running estimate.
    /// For 233 the tick itself carries the actual cumulative value. Replayed ticks
    /// must never be associated with today's quote or a current volume.
    pub fn push(&mut self, trade: Trade, quotes: &Quotes, now: i64) -> Option<&Print> {
        if !trade.valid() {
            return None;
        }
        let id = self.newest.checked_add(1)?;
        let recent = (0..=5_000).contains(&now.saturating_sub(trade.at));
        // AllLast has second resolution. Never attribute an earlier print to a later second.
        let quote = recent
            .then(|| quotes.live_pair(now))
            .flatten()
            .and_then(|p| {
                Some(Pair {
                    bid: trade.sampled_price(p.bid, quotes.drained_at)?,
                    ask: trade.sampled_price(p.ask, quotes.drained_at)?,
                })
            });
        let direction = self
            .get(self.newest)
            .map_or(std::cmp::Ordering::Equal, |p| {
                trade.price.cmp(&p.trade.price)
            });
        let anchor = quotes.volume.filter(|v| {
            quotes.mode == Mode::Live && v.fresh(now) && v.value.is_finite() && v.value >= 0.
        });
        if self.volume != anchor || trade.source != Source::AllLast {
            self.volume = anchor;
            self.delta = 0.;
        }
        if recent
            && trade.source == Source::AllLast
            && !trade.unreported
            && anchor.is_some_and(|v| trade.at > v.at)
        {
            self.delta += trade.size;
        }
        let day_volume = if recent && anchor.is_some_and(|v| trade.sampled(v.at)) {
            anchor.map(|v| Timed {
                value: v.value + self.delta,
                at: v.at,
            })
        } else {
            None
        };
        let print = Print {
            id,
            trade,
            quote,
            day_volume,
            estimated: day_volume.is_some() && self.delta > 0.,
            direction,
        };
        self.append(print)
    }

    /// A bounded, newest-first archive page. Do not replay a quote against
    /// historical rows, or give them new sequence numbers.
    pub fn restore(rows: Vec<Print>) -> Option<Self> {
        if rows.len() > PRINT_LIMIT {
            return None;
        }
        let mut tape = Self::resume_after(rows.last()?.id.checked_sub(1)?);
        for p in rows.into_iter().rev() {
            if p.id != tape.newest.checked_add(1)? || !p.valid() {
                return None;
            }
            tape.append(p)?;
        }
        Some(tape)
    }

    fn append(&mut self, print: Print) -> Option<&Print> {
        let id = print.id;
        let at = ((self.newest - self.base) % PRINT_LIMIT as u64) as usize;
        if at / CHUNK == self.chunks.len() {
            self.chunks.push(Arc::new(Vec::with_capacity(CHUNK)));
        }
        let chunk = Arc::make_mut(&mut self.chunks[at / CHUNK]);
        self.traded
            .replace(chunk.get(at % CHUNK).map(|p| &p.trade), &print.trade);
        if self.len == PRINT_LIMIT {
            chunk[at % CHUNK] = print;
        } else {
            chunk.push(print);
            self.len += 1;
        }
        self.newest = id;
        self.get(id)
    }
}
