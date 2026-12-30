//! What the Trades page shows: the light list of a whole period, and the rows now in view. Both are
//! read on a worker; a frame only looks at what has come.

use super::AccountHost;
use crate::model::timezone::effective_offset_secs;
use crate::service::work_queue::{self, Pending};
use crate::store::trade::{TradeIndex, TradeQuery};
use crate::trading::ibkr::trade::Trade;
use local_charts_market_core::lock::lock;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const DAY_MS: i64 = 86_400_000;
/// Rows kept in memory: some screens of them, so that scrolling a little reads nothing.
const ROWS: usize = 600;

type Key = (TradeQuery, u64, u64);

#[derive(Default)]
pub struct TradeFeed {
    index: Option<(Key, Arc<TradeIndex>)>,
    reading: Option<(Key, Pending<Option<TradeIndex>>)>,
    rows: HashMap<i64, Arc<Trade>>,
    /// The trades revision the rows were read at.
    rows_at: u64,
    fetching: Option<(u64, Pending<HashMap<i64, Trade>>)>,
}

impl TradeFeed {
    /// The list for `query`. While a new one is read the one before stays, unless it answers
    /// another question altogether; `None` before the first.
    pub fn index(&mut self, host: &AccountHost, query: &TradeQuery) -> Option<Arc<TradeIndex>> {
        let revision = lock(&host.0.held).trades_revision;
        let key = (query.clone(), revision, crate::model::timezone::revision());
        if let Some((asked, pending)) = &mut self.reading
            && let Some(answer) = pending.poll_or(|| None)
        {
            if let Some(index) = answer {
                self.index = Some((asked.clone(), Arc::new(index)));
            }
            self.reading = None;
        }
        let is_current = self.index.as_ref().is_some_and(|(held, _)| *held == key);
        if !is_current && self.reading.is_none() {
            let store = Arc::clone(&host.0.store);
            let query = query.clone();
            let job = work_queue::ACCOUNTS.start(Some(host.0.notify.clone()), move || {
                lock(&store)
                    .trade_index(&query, |ms| {
                        (ms + effective_offset_secs(ms) * 1_000).div_euclid(DAY_MS)
                    })
                    .ok()
            });
            self.reading = Some((key.clone(), job));
        }
        self.index
            .as_ref()
            // Live trades never stand in for paper ones while those are read, nor one account's
            // for another's.
            .filter(|((held, ..), _)| {
                held.standing == query.standing && held.accounts == query.accounts
            })
            .map(|(_, index)| Arc::clone(index))
    }

    /// The rows numbered `ids` that have been read; the others are asked for.
    pub fn rows(&mut self, host: &AccountHost, ids: &[i64]) -> HashMap<i64, Arc<Trade>> {
        let revision = lock(&host.0.held).trades_revision;
        if let Some((at, pending)) = &mut self.fetching
            && let Some(answer) = pending.poll_or(HashMap::new)
        {
            if self.rows.len() + answer.len() > ROWS || self.rows_at != *at {
                let wanted: HashSet<i64> = ids.iter().copied().collect();
                self.rows.retain(|id, _| wanted.contains(id));
            }
            self.rows_at = *at;
            self.rows
                .extend(answer.into_iter().map(|(id, row)| (id, Arc::new(row))));
            self.fetching = None;
        }
        // A trade that was completed keeps its number, so newer news reads the rows again.
        let is_stale = self.rows_at != revision;
        let missing: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| is_stale || !self.rows.contains_key(id))
            .collect();
        if !missing.is_empty() && self.fetching.is_none() {
            let store = Arc::clone(&host.0.store);
            let job = work_queue::ACCOUNTS.start(Some(host.0.notify.clone()), move || {
                lock(&store).trades_by_id(&missing).unwrap_or_default()
            });
            self.fetching = Some((revision, job));
        }
        ids.iter()
            .filter_map(|id| Some((*id, Arc::clone(self.rows.get(id)?))))
            .collect()
    }

    /// Gives up what was read, for a page nobody looks at.
    pub fn sleep(&mut self) {
        *self = Self::default();
    }
}
