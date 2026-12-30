use super::{Price, Side, valid_price, valid_size};
use std::sync::Arc;

pub const ROW_LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub price: Price,
    pub size: f64,
    pub venue: Arc<str>,
    pub at: i64,
}

#[derive(Clone, Debug)]
pub enum Change {
    Insert(Level),
    Update(Level),
    Delete,
}

#[derive(Clone, Debug, Default)]
pub struct Depth {
    bids: Arc<Vec<Level>>,
    asks: Arc<Vec<Level>>,
    gap: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap;

impl Depth {
    pub fn rows(&self, side: Side) -> &[Level] {
        match side {
            Side::Bid => &self.bids,
            Side::Ask => &self.asks,
        }
    }

    /// Tape and quote updates share both sides, so the depth view can keep
    /// its two sorted projections until one side of the book really changes.
    pub fn shares_rows(&self, previous: &Self) -> bool {
        Arc::ptr_eq(&self.bids, &previous.bids) && Arc::ptr_eq(&self.asks, &previous.asks)
    }

    pub fn reset(&mut self) {
        self.bids = Arc::default();
        self.asks = Arc::default();
        self.gap = false;
    }

    /// IBKR positions refer to the *wire order*, including ties and multiple venues.
    /// A missing row invalidates every subsequent index. Wait for a new stream or 317.
    pub fn apply(&mut self, side: Side, position: usize, change: Change) -> Result<(), Gap> {
        let rows = match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        };
        let valid = match &change {
            Change::Insert(l) | Change::Update(l) => {
                valid_price(l.price)
                    && valid_size(l.size)
                    && l.at > 0
                    && l.venue.len() <= 64
                    && !l.venue.contains(char::is_control)
            }
            Change::Delete => true,
        };
        if !self.gap && valid && position < ROW_LIMIT {
            let rows = Arc::make_mut(rows);
            match change {
                Change::Insert(row) if position <= rows.len() => {
                    rows.insert(position, row);
                    rows.truncate(ROW_LIMIT);
                    return Ok(());
                }
                Change::Update(row) if position < rows.len() => {
                    rows[position] = row;
                    return Ok(());
                }
                Change::Delete if position < rows.len() => {
                    rows.remove(position);
                    return Ok(());
                }
                _ => {}
            }
        }
        self.reset();
        self.gap = true;
        Err(Gap)
    }

    /// Sort a projection only. A direct exchange can report several market makers at a price.
    pub fn project(&self, side: Side, aggregate: bool, out: &mut Vec<Line>) {
        out.clear();
        out.extend(self.rows(side).iter().cloned().map(Line::from));
        out.sort_unstable_by(|a, b| {
            let by_price = a.level.price.cmp(&b.level.price);
            (if side == Side::Bid {
                by_price.reverse()
            } else {
                by_price
            })
            .then_with(|| a.level.venue.cmp(&b.level.venue))
        });
        out.dedup_by(|next, prev| {
            if next.level.price != prev.level.price
                || (!aggregate && next.level.venue != prev.level.venue)
            {
                return false;
            }
            if prev.level.venue != next.level.venue {
                prev.level.venue = Arc::default();
            }
            prev.level.size += next.level.size;
            prev.level.at = prev.level.at.min(next.level.at);
            true
        });
        let mut cumulative = 0.;
        let mut rank = 0;
        let mut last = None;
        for line in out {
            cumulative += line.level.size;
            if last != Some(line.level.price) {
                rank += 1;
                last = Some(line.level.price);
            }
            line.rank = rank;
            line.cumulative = cumulative;
        }
    }

    pub fn total(&self, side: Side) -> f64 {
        self.rows(side).iter().map(|row| row.size).sum()
    }

    pub fn bid_share(&self) -> Option<f64> {
        let bids = self.total(Side::Bid);
        let total = bids + self.total(Side::Ask);
        (total > 0.).then(|| bids / total)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub level: Level,
    pub rank: usize,
    pub cumulative: f64,
}

impl From<Level> for Line {
    fn from(level: Level) -> Self {
        let cumulative = level.size;
        Self {
            level,
            rank: 1,
            cumulative,
        }
    }
}
