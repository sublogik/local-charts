//! Large lists join against a completed screener run, never live demand.
//! Results can be a filtered subset. Keep the denominator and observation
//! time beside the result rather than claiming to cover every member.
use super::super::screener;
use crate::model::{
    bottom_bar::{Block, Direction, Kind, MAX_PICKS, tray::Tray},
    watchlist::Watchlist,
};
use crate::ui::workspace::bottom_bar::{Coverage, Quote};
use local_charts_market_core::{DataSource, InstrumentId, screener::Row};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(PartialEq)]
struct Key {
    id: u64,
    edited: i64,
    entries: usize,
    source: DataSource,
    at: i64,
    kind: Kind,
    direction: Direction,
    full: bool,
}

#[derive(Default)]
pub(super) struct Cache(HashMap<u64, (Key, Coverage, Arc<[Quote]>)>);

impl Cache {
    pub(super) fn retain(&mut self, visible: &[Block], tray: Tray) {
        self.0.retain(|id, (key, _, _)| {
            (!key.full || tray.is_full())
                && visible.iter().any(|b| b.id == *id && b.shown(tray.open))
        });
    }

    /// Validate the membership side of the join while the footer already
    /// has the list store. The screener side can change on any frame.
    pub(super) fn follow_lists(&mut self, lists: &[Watchlist]) {
        self.0.retain(|_, (key, _, _)| {
            lists.iter().any(|list| {
                key.id == list.id
                    && key.edited == list.updated_at_ms
                    && key.entries == list.entries.len()
            })
        });
    }

    pub(super) fn current(
        &self,
        b: &Block,
        id: u64,
        source: DataSource,
        at: i64,
        full: bool,
    ) -> Option<(Coverage, Arc<[Quote]>)> {
        let (key, counts, movers) = self.0.get(&b.id)?;
        (key.id == id
            && key.kind == b.kind
            && key.direction == b.direction
            && key.source == source
            && key.at == at
            && key.full == full)
            .then(|| (counts.clone(), movers.clone()))
    }

    pub(super) fn read(
        &mut self,
        b: &Block,
        list: &Watchlist,
        source: DataSource,
        at: i64,
        rows: &[Row],
        full: bool,
    ) -> (Coverage, Arc<[Quote]>) {
        let key = Key {
            id: list.id,
            edited: list.updated_at_ms,
            entries: list.entries.len(),
            source,
            at,
            kind: b.kind,
            direction: b.direction,
            full,
        };
        if let Some((previous, counts, movers)) = self.0.get(&b.id)
            && previous == &key
        {
            return (counts.clone(), movers.clone());
        }
        let members = list
            .instruments()
            .filter(|i| i.card.is_none())
            .map(|i| &i.instrument)
            .filter(|i| include(b.kind, i))
            .map(InstrumentId::key)
            .collect::<HashSet<_>>();
        let mut matched = HashSet::new();
        let mut quotes = Vec::new();
        for row in rows {
            let Some(percent) = row.data.change.filter(|p| p.is_finite()) else {
                continue;
            };
            let price = row.data.price;
            if !price.is_finite() || price <= 0. {
                continue;
            }
            let instrument = screener::instrument(source, &row.stock.ticker).instrument;
            let id = instrument.key();
            if !members.contains(&id) || !matched.insert(id) {
                continue;
            }
            quotes.push(Quote {
                instrument,
                last: Some(price),
                change: None,
                percent: Some(percent),
                freshness: None,
                delayed: true,
                as_of: Some(at),
                spark: Vec::new(),
            });
        }
        let counts = coverage(&quotes, members.len(), true, Some(at));
        if b.kind == Kind::Watchlist {
            super::quotes::rank(&mut quotes, b.direction);
        }
        // Only a full tray keeps the complete ranking. The strip and popup
        // need just the same short summary as before.
        if !full {
            quotes.truncate(MAX_PICKS);
        }
        let quotes: Arc<[Quote]> = quotes.into();
        self.0.insert(b.id, (key, counts.clone(), quotes.clone()));
        (counts, quotes)
    }
}

pub(super) fn include(kind: Kind, i: &InstrumentId) -> bool {
    kind != Kind::Breadth || i.source.is_stock(&i.symbol)
}

pub(super) fn coverage(quotes: &[Quote], total: usize, scanned: bool, at: Option<i64>) -> Coverage {
    let mut result = Coverage {
        total,
        scanned,
        at,
        ..Default::default()
    };
    for percent in quotes
        .iter()
        .filter_map(|q| q.percent)
        .filter(|x| x.is_finite())
    {
        if percent > 0. {
            result.up += 1;
        } else if percent < 0. {
            result.down += 1;
        } else {
            result.unchanged += 1;
        }
    }
    result
}
