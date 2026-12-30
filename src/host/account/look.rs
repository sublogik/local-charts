//! Writing down what the reader heard, and comparing what is held with what was held when it was
//! last looked at (`trading::ibkr::gap`). Runs on a worker.

use crate::model::timezone::system_offset_secs;
use crate::store::{SharedStore, Store};
use crate::trading::ibkr::gap::{Difference, LastLook, unexplained};
use crate::trading::ibkr::snapshot::Snapshot;
use crate::trading::ibkr::standing::{AccountId, Standing};
use crate::trading::ibkr::trade::Trade;
use local_charts_market_core::lock::lock;
use std::collections::BTreeMap;

const DAY_MS: i64 = 86_400_000;
/// Trades are written this many at a time, so that a long report never holds up a window that
/// reads the same database.
const AT_ONCE: usize = 250;
/// IBKR's clock and this computer's need not agree, and a trade carries whole seconds.
const CLOCKS_APART_MS: i64 = 120_000;
/// A look that found nothing new is written down again only this often.
const KEEP_EVERY_MS: i64 = 60_000;
/// How many old stretches are remembered.
const STRETCHES: usize = 24;

#[derive(Debug, Default)]
pub(super) struct Looked {
    pub(super) wrote: bool,
    pub(super) found: BTreeMap<AccountId, Vec<Difference>>,
    pub(super) unwatched: BTreeMap<AccountId, Vec<(i64, i64)>>,
}

/// Writes `trades` a few at a time; how many were new and how many were completed.
pub(super) fn write(store: &SharedStore, trades: &[Trade]) -> rusqlite::Result<(usize, usize)> {
    let mut written = (0, 0);
    for some in trades.chunks(AT_ONCE) {
        let these = lock(store).record_trades(some)?;
        written.0 += these.new;
        written.1 += these.completed;
    }
    Ok(written)
}

pub(super) fn write_and_look(
    store: &SharedStore,
    trades: &[Trade],
    accounts: &[(AccountId, Standing)],
    snapshot: Option<&Snapshot>,
    now_ms: i64,
) -> rusqlite::Result<Looked> {
    let mut looked = Looked {
        wrote: write(store, trades)? != (0, 0),
        ..Looked::default()
    };
    let Some(snapshot) = snapshot else {
        return Ok(looked);
    };
    for (account, standing) in accounts {
        let store = lock(store);
        let found = look(&store, account, *standing, snapshot, now_ms)?;
        looked.found.insert(account.clone(), found);
        let mut open = Vec::new();
        for (from, to) in store.unwatched(account)? {
            if !store.is_covered(account, *standing, from, to)? {
                open.push((from, to));
            }
        }
        looked.unwatched.insert(account.clone(), open);
    }
    Ok(looked)
}

/// What no trade explains since the last look. With nothing to explain, this look becomes the last.
fn look(
    store: &Store,
    account: &AccountId,
    standing: Standing,
    snapshot: &Snapshot,
    now_ms: i64,
) -> rusqlite::Result<Vec<Difference>> {
    let Some(mut last) = store.last_look(account)? else {
        keep(store, account, snapshot, now_ms)?;
        return Ok(Vec::new());
    };
    if snapshot.orders_refused {
        // The program would not say which orders there are: a missing one says nothing.
        last.open_orders.clear();
    }
    let trades = store.trades_since(
        account,
        standing,
        last.last_trade,
        last.at_ms - CLOCKS_APART_MS,
    )?;
    let found = unexplained(
        &last,
        account,
        &snapshot.positions,
        &snapshot.orders,
        &trades,
    );
    if !found.is_empty() {
        return Ok(found);
    }
    note_unwatched(store, account, last.at_ms, snapshot, now_ms)?;
    if !trades.is_empty() || now_ms - last.at_ms >= KEEP_EVERY_MS {
        keep(store, account, snapshot, now_ms)?;
    }
    Ok(found)
}

pub(super) fn keep(
    store: &Store,
    account: &AccountId,
    snapshot: &Snapshot,
    now_ms: i64,
) -> rusqlite::Result<()> {
    if let Some(last) = store.last_look(account)? {
        note_unwatched(store, account, last.at_ms, snapshot, now_ms)?;
    }
    let look = LastLook::of(
        account,
        now_ms,
        store.last_trade()?,
        &snapshot.positions,
        &snapshot.orders,
    );
    store.set_last_look(account, &look)
}

/// The program hands over trades since midnight, some programs a week. What is older and was not
/// watched may hold trades that cancel each other out and so show in no position.
fn note_unwatched(
    store: &Store,
    account: &AccountId,
    last_ms: i64,
    snapshot: &Snapshot,
    now_ms: i64,
) -> rusqlite::Result<()> {
    let offset = system_offset_secs(now_ms) * 1_000;
    let midnight = (now_ms + offset).div_euclid(DAY_MS) * DAY_MS - offset;
    let keeps_a_week = snapshot
        .fills
        .iter()
        .any(|fill| fill.news.time_ms < midnight);
    let known_from = if keeps_a_week {
        midnight - 6 * DAY_MS
    } else {
        midnight
    };
    if last_ms >= known_from {
        return Ok(());
    }
    let mut stretches = store.unwatched(account)?;
    if !stretches.iter().any(|(from, _)| *from == last_ms) {
        stretches.push((last_ms, known_from));
        if stretches.len() > STRETCHES {
            stretches.remove(0);
        }
        store.set_unwatched(account, stretches)?;
    }
    Ok(())
}
