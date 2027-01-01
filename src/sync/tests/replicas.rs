//! Check the protocol independently of any merge rule. The reference keeps
//! all last deletions forever. At any completed read a device must have the
//! same live records, even if it has missed a whole round of mark collection.

use super::fuzz::Dice;
use crate::sync::hub::{Change, Client, Device, Fault, Hub, Push, Row, Tag, Value};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

const DAY: i64 = 86_400_000;

#[derive(Default)]
struct Reference {
    head: i64,
    last: BTreeMap<String, Row>,
}

struct Peer {
    client: Client,
    saved: Option<Tag>,
    live: BTreeMap<String, Row>,
    turn: [u8; 16],
    owes_ack: bool,
    delayed: Option<(Push, i64)>,
}

impl Peer {
    fn new(hub: &Hub, id: &str) -> Self {
        Self {
            client: hub.pair(id, Device::Computer).unwrap(),
            saved: None,
            live: BTreeMap::new(),
            turn: [0; 16],
            owes_ack: false,
            delayed: None,
        }
    }

    fn fetch(&mut self, truth: &Reference, cut: usize) {
        if self.owes_ack {
            match self.client.acknowledge(self.saved.unwrap()) {
                Ok(()) | Err(Fault::Review) => self.owes_ack = false,
                Err(e) => panic!("could not confirm a saved listing: {e:?}"),
            }
        }
        let listing = self.client.fetch(self.saved).unwrap();
        assert_eq!(listing.cursor.seq, truth.head);
        assert!(!listing.review || listing.full);
        if cut == 0 {
            // No bytes made it to the client.
            return;
        }
        let (mut live, mut previous) = if listing.full {
            (BTreeMap::new(), 0)
        } else {
            (self.live.clone(), self.saved.unwrap().seq)
        };
        for row in listing.rows {
            assert!(previous < row.tag.seq);
            previous = row.tag.seq;
            assert_eq!(truth.last.get(&row.name), Some(&row));
            if row.value.is_some() {
                live.insert(row.name.clone(), row);
            } else {
                live.remove(&row.name);
            }
            if cut == 1 {
                return;
            } // a prefix never becomes a checkpoint
        }
        let all = truth
            .last
            .iter()
            .filter(|(_, row)| row.value.is_some())
            .map(|(name, row)| (name.clone(), row.clone()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(live, all);
        self.saved = Some(listing.cursor);
        self.live = live;
        self.turn = listing.turn;
        self.owes_ack = cut == 2;
        if !self.owes_ack {
            self.client.acknowledge(listing.cursor).unwrap();
            if cut == 3 {
                self.client.acknowledge(listing.cursor).unwrap();
            }
        }
    }

    fn stage(&mut self, dice: &mut Dice, step: usize) {
        let Some(cursor) = self.saved else { return };
        let first = dice.roll(12);
        let mut changes = Vec::new();
        for n in 0..=dice.roll(2) {
            let id = (first + n) % 12 + 1;
            let name = format!("watchlist.{id}");
            let expected = self.live.get(&name).map(|r| r.tag);
            let remove = expected.is_some() && dice.roll(3) == 0;
            changes.push(Change {
                name,
                expected,
                value: (!remove).then(|| Value {
                    schema: 1,
                    origin: "desk".into(),
                    revision: 1,
                    modified: if step.is_multiple_of(2) {
                        i64::MAX
                    } else {
                        i64::MIN
                    },
                    payload: json!({"id":id,"name":step.to_string(),"entries":[]})
                        .to_string()
                        .into_bytes(),
                }),
            });
        }
        self.delayed = Some((Push::new(self.turn, changes).unwrap(), cursor.seq));
    }

    fn send(&mut self, truth: &mut Reference, lose: bool) {
        use crate::sync::hub::Outcome;
        let Some((push, at)) = self.delayed.take() else {
            return;
        };
        let answer = match self.client.push(&push) {
            Ok(answer) => answer,
            Err(Fault::OutOfOrder | Fault::Review) => return,
            Err(e) => panic!("unexpected refusal: {e:?}"),
        };
        if lose {
            // A lost answer is retried byte for byte; the same tags come back.
            assert_eq!(self.client.push(&push).as_ref(), Ok(&answer));
        }
        self.turn = answer.turn;
        match answer.outcome {
            Outcome::Committed(first) => {
                assert_eq!(first.seq, truth.head + 1);
                for (i, change) in push.changes.into_iter().enumerate() {
                    if let Some(prior) = truth.last.get(&change.name) {
                        // A missing expected tag can create again only after
                        // the device has observed the last deletion.
                        if let Some(expected) = change.expected {
                            assert_eq!(expected, prior.tag);
                        } else {
                            assert!(
                                prior.value.is_none() && prior.tag.seq <= at,
                                "replayed a create from {at} after {prior:?}"
                            );
                        }
                    }
                    let tag = first.offset(i);
                    truth.head = tag.seq;
                    truth.last.insert(
                        change.name.clone(),
                        Row {
                            name: change.name,
                            tag,
                            value: change.value,
                        },
                    );
                }
            }
            Outcome::Conflict(conflicts) => {
                assert!(!conflicts.is_empty());
                for conflict in conflicts {
                    let change = &push.changes[conflict.index];
                    let last = truth.last.get(&change.name);
                    if let Some(current) = conflict.current {
                        assert_eq!(Some(&current), last);
                        assert_ne!(change.expected, Some(current.tag));
                    } else {
                        assert!(last.is_none_or(|r| r.value.is_none()));
                        assert!(change.expected.is_some());
                    }
                }
            }
            Outcome::Full => panic!("twelve tiny lists filled the hub"),
        }
    }
}

#[test]
fn every_completed_read_matches_the_commits_across_drops_delays_and_clock_jumps() {
    let count = std::env::var("HUB_MODEL_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5000usize);
    let mut dice = Dice(31007);
    let now = Arc::new(AtomicI64::new(0));
    let clock = now.clone();
    let hub = Hub::memory(move || clock.load(Ordering::Relaxed));
    let ids = ["main", "B", "C"];
    let mut truth = Reference::default();
    let mut peers = ids.map(|id| Peer::new(&hub, id));
    for step in 0..count {
        let i = dice.roll(peers.len());
        let peer = &mut peers[i];
        match dice.roll(40) {
            0 => {
                now.fetch_add(181 * DAY, Ordering::Relaxed);
            }
            1 => {
                now.fetch_sub(100 * DAY, Ordering::Relaxed);
            }
            2 if i != 0 => {
                hub.remove(ids[i]).unwrap();
                assert!(matches!(peer.client.fetch(None), Err(Fault::Unpaired)));
                *peer = Peer::new(&hub, ids[i]);
            }
            3 => peer.client = hub.pair(ids[i], Device::Computer).unwrap(),
            4..=18 => peer.fetch(&truth, dice.roll(6)),
            19..=27 => peer.stage(&mut dice, step),
            _ => {
                if peer.delayed.is_none() {
                    peer.stage(&mut dice, step);
                }
                peer.send(&mut truth, dice.roll(2) == 0);
            }
        }
    }
    for peer in &mut peers {
        peer.fetch(&truth, 5);
    }
    assert!(
        truth.head > count as i64 / 30,
        "the devices made too little progress"
    );
}
