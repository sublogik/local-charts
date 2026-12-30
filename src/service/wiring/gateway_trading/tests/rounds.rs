use super::super::rounds::{Change, Key, Pace, next};
use crate::trading::ibkr::standing::AccountId;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

fn keys(conids: std::ops::RangeInclusive<i32>) -> BTreeSet<Key> {
    conids
        .map(|conid| (AccountId::new("DU0000001"), conid))
        .collect()
}

/// Makes every change that is due, one each eighth of a second, for `seconds`.
fn turn(
    visible: &BTreeSet<Key>,
    held: &BTreeSet<Key>,
    open: &mut BTreeMap<Key, Instant>,
    served: &mut BTreeMap<Key, Instant>,
    start: Instant,
    seconds: u64,
) {
    let visible: BTreeSet<&Key> = visible.iter().collect();
    for eighth in 0..seconds * 8 {
        let now = start + Duration::from_millis(eighth * 125);
        match next(&visible, held, open, served, now) {
            Some(Change::Open(key)) => {
                served.insert(key.clone(), now);
                open.insert(key, now);
            }
            Some(Change::Close(key)) => {
                open.remove(&key);
            }
            None => {}
        }
        assert!(open.len() <= 40);
    }
}

#[test]
fn rows_on_screen_are_followed_all_the_time_and_the_others_in_turns() {
    let held = keys(1..=130);
    let start = Instant::now();
    let (mut open, mut served) = (BTreeMap::new(), BTreeMap::new());
    turn(&keys(11..=20), &held, &mut open, &mut served, start, 100);
    assert_eq!(served.len(), held.len(), "everyone had a turn");
    let first = served[&(AccountId::new("DU0000001"), 11)];
    assert!(
        first < start + Duration::from_secs(2),
        "and was never closed"
    );
    // The person scrolls: what is on screen now does not wait for a turn to end.
    let later = start + Duration::from_secs(100);
    turn(&keys(91..=100), &held, &mut open, &mut served, later, 4);
    assert!(keys(91..=100).iter().all(|key| open.contains_key(key)));
    // A position that is gone gives its place back.
    turn(
        &keys(1..=3),
        &keys(1..=3),
        &mut open,
        &mut served,
        later,
        10,
    );
    assert_eq!(open.keys().cloned().collect::<BTreeSet<_>>(), keys(1..=3));
}

#[test]
fn more_rows_on_screen_than_there_is_room_for_take_turns_too() {
    let held = keys(1..=60);
    let (mut open, mut served) = (BTreeMap::new(), BTreeMap::new());
    turn(&held, &held, &mut open, &mut served, Instant::now(), 60);
    assert_eq!(served.len(), 60);
}

#[test]
fn an_idle_account_does_not_bank_an_extra_stream_change() {
    let start = Instant::now();
    for poll_ms in [100, 101, 105, 110] {
        let mut pace = Pace::default();
        pace.sent(start);
        let resumed = start + Duration::from_secs(3);
        let mut sent = Vec::new();
        for turn in 0..100 {
            let now = resumed + Duration::from_millis(poll_ms * turn);
            if pace.is_free(now) {
                pace.sent(now);
                sent.push(now);
            }
        }
        assert!(sent.len() >= 76, "the streams still make progress");
        for window in sent.windows(9) {
            assert!(
                window[8].duration_since(window[0]) >= Duration::from_secs(1),
                "nine changes in {:?} polling every {poll_ms} ms",
                window[8].duration_since(window[0])
            );
        }
    }
}

#[test]
fn messages_about_figures_keep_apart() {
    let start = Instant::now();
    let mut pace = Pace::default();
    let sent = (0..100)
        .map(|n| start + Duration::from_millis(n * 100))
        .filter(|now| {
            let is_free = pace.is_free(*now);
            if is_free {
                pace.sent(*now);
                assert!(!pace.is_free(*now), "one at a time");
            }
            is_free
        })
        .count();
    assert!((76..=82).contains(&sent), "{sent} in ten seconds");
}
