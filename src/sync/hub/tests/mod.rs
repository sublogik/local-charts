use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};

mod disk;
mod limits;
mod phone;
mod timing;
mod workers;

fn desk() -> (Hub, Arc<AtomicI64>) {
    let time = Arc::new(AtomicI64::new(1000));
    let clock = time.clone();
    (Hub::memory(move || clock.load(Ordering::SeqCst)), time)
}

fn computer(hub: &Hub, name: &str) -> Client {
    hub.pair(name, Device::Computer).unwrap()
}

fn value(payload: serde_json::Value) -> Value {
    Value {
        schema: 1,
        origin: "writer".into(),
        revision: 1,
        modified: 1,
        payload: payload.to_string().into_bytes(),
    }
}

fn list(id: u64, title: &str, expected: Option<Tag>) -> Change {
    Change {
        name: format!("watchlist.{id}"),
        expected,
        value: Some(value(json!({"id":id,"name":title,"entries":[]}))),
    }
}

fn delete(id: u64, tag: Tag) -> Change {
    Change {
        name: format!("watchlist.{id}"),
        expected: Some(tag),
        value: None,
    }
}

fn request(client: &Client, changes: Vec<Change>) -> Push {
    let listing = client.fetch(None).unwrap();
    client.acknowledge(listing.cursor).unwrap();
    Push::new(listing.turn, changes).unwrap()
}

fn committed(answer: &Answer) -> Tag {
    let Outcome::Committed(tag) = answer.outcome else {
        panic!("did not commit: {answer:?}")
    };
    tag
}

fn save(client: &Client, changes: Vec<Change>) -> Tag {
    let push = request(client, changes);
    committed(&client.push(&push).unwrap())
}

fn fetch(client: &Client, since: Option<Tag>) -> Listing {
    let listing = client.fetch(since).unwrap();
    client.acknowledge(listing.cursor).unwrap();
    listing
}

#[test]
fn a_lost_answer_repeats_exactly_even_after_another_writer_and_an_old_turn_cannot_run_again() {
    let (hub, _) = desk();
    let (a, b) = (computer(&hub, "PC"), computer(&hub, "laptop"));
    let push = request(&a, vec![list(1, "original", None)]);
    let reply = a.push(&push).unwrap();
    let first = committed(&reply);
    let second = save(&b, vec![list(1, "other", Some(first))]);
    assert_eq!(a.push(&push), Ok(reply));
    let mut changed = push.clone();
    changed.changes[0] = list(2, "different", None);
    assert_eq!(a.push(&changed), Err(Fault::ReusedId));
    let third = save(&a, vec![list(2, "another", None)]);
    assert_eq!(third.seq, second.seq + 1);
    assert_eq!(a.push(&push), Err(Fault::OutOfOrder));
    let all = fetch(&b, None);
    assert_eq!(all.rows.len(), 2);
    assert_eq!(all.rows[0].tag, second);
}

#[test]
fn simultaneous_writers_get_one_whole_batch_and_one_stable_conflict() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let start = save(&pc, vec![list(1, "first", None)]);
    let ready = std::sync::Barrier::new(2);
    let work = |id| {
        let client = computer(&hub, &format!("peer{id}"));
        let push = request(
            &client,
            vec![
                list(id, "new", None),
                list(1, &format!("from {id}"), Some(start)),
            ],
        );
        ready.wait();
        let answer = client.push(&push).unwrap();
        (client, push, answer)
    };
    let mut replies = std::thread::scope(|scope| {
        let a = scope.spawn(|| work(2));
        let b = scope.spawn(|| work(3));
        [a.join().unwrap(), b.join().unwrap()]
    });
    replies.sort_by_key(|r| matches!(r.2.outcome, Outcome::Conflict(_)));
    let first = committed(&replies[0].2);
    let (loser, push, answer) = &replies[1];
    let Outcome::Conflict(c) = &answer.outcome else {
        panic!("both won")
    };
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].index, 1);
    let row = c[0].current.as_ref().unwrap();
    assert_eq!(row.tag, first.offset(1));
    assert_eq!(row.value, replies[0].1.changes[1].value);
    let current = fetch(&pc, None);
    assert_eq!(current.rows.len(), 2);
    assert_eq!(current.rows[0].name, replies[0].1.changes[0].name);
    save(&pc, vec![delete(1, row.tag)]);
    assert_eq!(loser.push(push).unwrap(), *answer);
}

#[test]
fn only_applied_cursors_can_retire_a_mark_and_removal_invalidates_already_open_clients() {
    let (hub, _) = desk();
    let a = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let c = computer(&hub, "C");
    let first = save(&a, vec![list(1, "one", None)]);
    let b_start = fetch(&b, None);
    let c_start = fetch(&c, None);
    let gone = save(&a, vec![delete(1, first)]);
    fetch(&a, None);
    let lost = b.fetch(Some(b_start.cursor)).unwrap();
    assert_eq!(lost.rows[0].tag, gone);
    assert_eq!(c.acknowledge(lost.cursor), Err(Fault::Restored));
    assert_eq!(b.acknowledge(c_start.cursor), Err(Fault::Restored));
    assert!(
        b.fetch(Some(Tag {
            seq: gone.seq + 1,
            ..gone
        }))
        .is_err()
    );
    let again = fetch(&b, Some(b_start.cursor));
    assert!(again.rows[0].value.is_none());
    assert_eq!(c.fetch(Some(c_start.cursor)).unwrap().rows.len(), 1);
    hub.remove("C").unwrap();
    assert!(fetch(&a, None).rows.is_empty());
    assert!(matches!(c.fetch(None), Err(Fault::Unpaired)));
    let fresh = computer(&hub, "C");
    let new = request(&fresh, vec![list(2, "two", None)]);
    assert_eq!(c.push(&new), Err(Fault::Unpaired));
    assert_eq!(c.acknowledge(c_start.cursor), Err(Fault::Unpaired));
    assert!(fresh.push(&new).is_ok());
}

#[test]
fn deletion_expiry_forces_review_before_upload_even_if_the_pc_clock_is_set_back() {
    let (hub, time) = desk();
    let a = computer(&hub, "PC");
    let b = computer(&hub, "away");
    let tag = save(&a, vec![list(1, "one", None)]);
    let old = fetch(&b, None);
    let write = Push::new(old.turn, vec![list(1, "stale", Some(tag))]).unwrap();
    save(&a, vec![delete(1, tag), list(2, "new", None)]);
    time.fetch_add(KEEP_MS - 1, Ordering::SeqCst);
    assert_eq!(fetch(&a, None).rows.len(), 2);
    time.fetch_add(1, Ordering::SeqCst);
    let after = fetch(&a, None);
    assert_eq!(after.rows.len(), 1);
    assert_eq!(after.rows[0].name, "watchlist.2");
    time.store(0, Ordering::SeqCst);
    assert_eq!(b.push(&write), Err(Fault::Review));
    let review = b.fetch(Some(old.cursor)).unwrap();
    assert!(review.full && review.review);
    assert_eq!(review.rows.len(), 1);
    assert_eq!(b.push(&write), Err(Fault::Review));
    b.acknowledge(review.cursor).unwrap();
    assert!(!b.fetch(Some(review.cursor)).unwrap().review);
}

#[test]
fn ordering_is_by_commit_and_fetch_has_only_the_latest_version_of_each_name() {
    let (hub, time) = desk();
    let pc = computer(&hub, "PC");
    let peer = computer(&hub, "peer");
    let start = fetch(&peer, None);
    let mut future = list(1, "future", None);
    future.value.as_mut().unwrap().modified = i64::MAX;
    let one = save(&pc, vec![future]);
    time.store(0, Ordering::SeqCst);
    let mut past = list(1, "past", Some(one));
    past.value.as_mut().unwrap().modified = i64::MIN;
    let last = save(&pc, vec![list(2, "two", None), past]);
    let all = fetch(&peer, Some(start.cursor));
    assert_eq!(all.rows.len(), 2);
    assert_eq!(all.rows[0].tag, last);
    let raw = all.rows.into_iter().last().unwrap().raw().unwrap();
    assert_eq!(raw.modified_ms, i64::MIN);
    assert_eq!(raw.server_modified_ms, Some(one.seq + 2));
    assert_eq!(Tag::read(&raw.system_fields), Some(last.offset(1)));
    assert!(fetch(&peer, Some(all.cursor)).rows.is_empty());
}

#[test]
fn a_delete_cannot_take_a_recreated_item_or_treat_a_tombstone_as_never_created() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let other = computer(&hub, "peer");
    let first = save(&pc, vec![list(1, "one", None)]);
    let stale = request(&other, vec![delete(1, first)]);
    let tombstone = save(&pc, vec![delete(1, first)]);
    let absent = Push::new(stale.turn, vec![list(1, "old", None)]).unwrap();
    let conflict = other.push(&absent).unwrap();
    assert!(
        matches!(&conflict.outcome,Outcome::Conflict(c) if c[0].current.as_ref().unwrap().tag==tombstone)
    );
    let replacement = save(&pc, vec![list(1, "new", Some(tombstone))]);
    let delete = Push::new(conflict.turn, stale.changes).unwrap();
    let refused = other.push(&delete).unwrap();
    assert!(
        matches!(refused.outcome,Outcome::Conflict(c) if c[0].current.as_ref().unwrap().tag==replacement)
    );
}

#[test]
fn newer_records_stay_byte_exact_and_cannot_be_downgraded_or_deleted_by_this_build() {
    let (hub, _) = desk();
    let a = computer(&hub, "PC");
    let mut future = list(1, "future", None);
    let bytes = b"  { \"different\" : true } ";
    future.value.as_mut().unwrap().schema = 2;
    future.value.as_mut().unwrap().payload = bytes.to_vec();
    let tag = save(&a, vec![future]);
    for change in [list(1, "old", Some(tag)), delete(1, tag)] {
        let request = request(&a, vec![change]);
        assert_eq!(a.push(&request), Err(Fault::Newer));
    }
    let row = fetch(&a, None).rows.pop().unwrap();
    assert_eq!(row.value.unwrap().payload, bytes);
}

#[test]
fn a_delayed_ack_or_upload_cannot_bypass_a_full_review() {
    let (hub, time) = desk();
    let a = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let c = computer(&hub, "C");
    let unseen = b.fetch(None).unwrap();
    let delayed = Push::new(unseen.turn, vec![list(2, "late", None)]).unwrap();
    assert_eq!(b.push(&delayed), Err(Fault::Review));
    let c_start = fetch(&c, None);
    let tag = save(&a, vec![list(1, "one", None)]);
    let offered = c.fetch(Some(c_start.cursor)).unwrap();
    save(&a, vec![delete(1, tag)]);
    time.fetch_add(KEEP_MS, Ordering::SeqCst);
    assert_eq!(b.acknowledge(unseen.cursor), Err(Fault::Review));
    assert_eq!(c.acknowledge(offered.cursor), Err(Fault::Review));
    let review = b.fetch(Some(unseen.cursor)).unwrap();
    assert!(review.full && review.review && review.rows.is_empty());
    assert_ne!(unseen.turn, review.turn);
    assert!(b.acknowledge(unseen.cursor).is_err());
    b.acknowledge(review.cursor).unwrap();
    assert_eq!(b.push(&delayed), Err(Fault::OutOfOrder));
    let new = Push::new(review.turn, vec![list(2, "approved", None)]).unwrap();
    assert!(b.push(&new).is_ok());
    // The mark is gone. Even though its clock was corrected and it recently
    // checked in, C must see the full listing.
    time.store(0, Ordering::SeqCst);
    let catchup = c.fetch(Some(offered.cursor)).unwrap();
    assert!(catchup.full && catchup.review);
    assert_eq!(catchup.rows.len(), 1);
}

#[test]
fn a_seen_device_still_needs_review_if_this_push_would_age_out_a_missed_mark() {
    let (hub, time) = desk();
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let tag = save(&pc, vec![list(1, "one", None)]);
    let start = fetch(&b, None);
    save(&pc, vec![delete(1, tag)]);
    time.fetch_add(KEEP_MS - 1, Ordering::SeqCst);
    let _lost_listing = b.fetch(Some(start.cursor)).unwrap();
    time.fetch_add(1, Ordering::SeqCst);
    let delayed = Push::new(start.turn, vec![list(1, "stale", None)]).unwrap();
    assert_eq!(b.push(&delayed), Err(Fault::Review));
    let review = fetch(&b, Some(start.cursor));
    assert!(review.review && review.rows.is_empty());
}

#[test]
fn even_an_unchanged_workspace_requires_review_after_180_days_away() {
    let (hub, time) = desk();
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "away");
    let tag = save(&pc, vec![list(1, "one", None)]);
    let before = fetch(&b, None);
    time.fetch_add(KEEP_MS, Ordering::SeqCst);
    let pending = Push::new(before.turn, vec![list(1, "still queued", Some(tag))]).unwrap();
    assert_eq!(b.push(&pending), Err(Fault::Review));
    let review = b.fetch(Some(before.cursor)).unwrap();
    assert!(review.review && review.full);
    assert_eq!(review.rows.len(), 1);
    assert_eq!(review.cursor.seq, before.cursor.seq);
    assert_ne!(review.cursor, before.cursor);
    b.acknowledge(before.cursor).unwrap();
    let after = Push::new(review.turn, pending.changes.clone()).unwrap();
    assert_eq!(b.push(&after), Err(Fault::Review));
    b.acknowledge(review.cursor).unwrap();
    assert_eq!(b.push(&pending), Err(Fault::OutOfOrder));
    assert_eq!(committed(&b.push(&after).unwrap()).seq, 2);
}

#[test]
fn a_batch_with_a_stale_delete_cannot_remove_anything_else() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let tag = save(&pc, vec![list(1, "one", None), list(2, "two", None)]);
    let stale = request(&b, vec![delete(1, tag), delete(2, tag.offset(1))]);
    let new = save(&pc, vec![list(2, "edited", Some(tag.offset(1)))]);
    let answer = b.push(&stale).unwrap();
    assert!(matches!(answer.outcome,Outcome::Conflict(ref refused)
        if refused.len()==1 && refused[0].index==1 && refused[0].current.as_ref().unwrap().tag==new));
    let snapshot = fetch(&pc, None);
    assert_eq!(snapshot.rows[0].tag, tag);
    assert!(snapshot.rows[0].value.is_some());
    assert_eq!(snapshot.rows[1].tag, new);
    assert_eq!(snapshot.cursor.seq, new.seq);
}

#[test]
fn a_delayed_create_cannot_run_after_the_device_acknowledged_and_retired_a_deletion() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let delayed = request(&b, vec![list(1, "old", None)]);
    let first = save(&pc, vec![list(1, "one", None)]);
    save(&pc, vec![delete(1, first)]);
    fetch(&pc, None);
    let seen = fetch(&b, None);
    assert_eq!(seen.rows.len(), 1);
    assert!(seen.rows[0].value.is_none());
    assert!(fetch(&pc, None).rows.is_empty());
    assert_eq!(b.push(&delayed), Err(Fault::OutOfOrder));
    // A fresh edit based on that listing can deliberately bring it back.
    let fresh = Push::new(seen.turn, vec![list(1, "new", None)]).unwrap();
    assert_eq!(committed(&b.push(&fresh).unwrap()).seq, 3);
}

#[test]
fn a_lost_full_review_can_be_requested_again_from_an_older_saved_offer() {
    let (hub, time) = desk();
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "away");
    fetch(&b, None);
    save(&pc, vec![list(1, "one", None)]);
    let saved = b.fetch(None).unwrap();
    // Crashed just after applying, before the acknowledgement. More changes
    // follow. Then the first response to a request for review is lost as well.
    save(&pc, vec![list(2, "two", None)]);
    time.fetch_add(KEEP_MS, Ordering::SeqCst);
    assert_eq!(b.acknowledge(saved.cursor), Err(Fault::Review));
    let lost = b.fetch(Some(saved.cursor)).unwrap();
    let again = b.fetch(Some(saved.cursor)).unwrap();
    assert!(again.review && again.full);
    assert_eq!(lost.rows, again.rows);
    assert_eq!(lost.cursor, again.cursor);
    assert_eq!(lost.turn, again.turn);
    assert!(b.acknowledge(saved.cursor).is_err());
    b.acknowledge(again.cursor).unwrap();
    assert!(!fetch(&b, Some(again.cursor)).review);
}

#[test]
fn no_elapsed_time_cannot_expire_a_mark_even_at_the_start_of_the_clock() {
    let (hub, time) = desk();
    time.store(i64::MIN, Ordering::SeqCst);
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let tag = save(&pc, vec![list(1, "one", None)]);
    let start = fetch(&b, None);
    save(&pc, vec![delete(1, tag)]);
    let delta = fetch(&b, Some(start.cursor));
    assert!(!delta.review);
    assert_eq!(delta.rows.len(), 1);
    assert!(delta.rows[0].value.is_none());
}

#[test]
fn a_peer_restored_to_an_older_checkpoint_gets_a_full_review_and_no_implicit_ack() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let b = computer(&hub, "B");
    let first = save(&pc, vec![list(1, "old", None)]);
    let old = fetch(&b, None);
    save(&pc, vec![delete(1, first), list(2, "new", None)]);
    fetch(&pc, None);
    let saved = fetch(&b, Some(old.cursor));
    assert_eq!(b.acknowledge(old.cursor), Err(Fault::Restored));
    let restored = b.fetch(Some(old.cursor)).unwrap();
    assert!(restored.full && restored.review);
    assert_eq!(restored.rows.len(), 1);
    assert_eq!(restored.rows[0].name, "watchlist.2");
    assert_ne!(restored.cursor, saved.cursor);
    let pending = Push::new(restored.turn, vec![list(1, "old", None)]).unwrap();
    assert_eq!(b.push(&pending), Err(Fault::Review));
    b.acknowledge(restored.cursor).unwrap();
    let changes = fetch(&b, Some(restored.cursor));
    assert!(!changes.review && changes.rows.is_empty());
    for seq in [-1, saved.cursor.seq + 1] {
        assert!(matches!(
            b.fetch(Some(Tag { seq, ..old.cursor })),
            Err(Fault::Restored)
        ));
    }
}
