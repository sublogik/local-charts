//! One device cannot keep the others out.

use crate::link::door::Gate;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const PHONE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));

#[test]
fn silent_connections_make_way_for_a_newer_one() {
    let gate = Arc::<Gate>::default();
    let now = Instant::now();
    let mut silent = Vec::new();
    for last in 1..=4 {
        for _ in 0..4 {
            let from = IpAddr::V4(Ipv4Addr::new(192, 168, 1, last));
            let end = CancellationToken::new();
            silent.push((gate.enter(from, now, end.clone()).unwrap(), end));
        }
    }
    let fifth = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 4));
    assert!(gate.enter(fifth, now, CancellationToken::new()).is_none());
    assert!(gate.enter(PHONE, now, CancellationToken::new()).is_some());
    // The one that said nothing for the longest, and no other.
    let ended: Vec<bool> = silent.iter().map(|(_, end)| end.is_cancelled()).collect();
    assert_eq!(
        (ended[0], ended.iter().filter(|ended| **ended).count()),
        (true, 1)
    );
}

#[test]
fn a_table_full_of_addresses_keeps_nobody_out() {
    let gate = Arc::<Gate>::default();
    let now = Instant::now();
    let enter = |ip, now| gate.enter(ip, now, CancellationToken::new());
    drop(enter(PHONE, now));
    for index in 0..5_000u128 {
        let from = IpAddr::V6(Ipv6Addr::from_bits(0xfd00 << 112 | index));
        drop(enter(from, now));
    }
    let soon = now + Duration::from_millis(1);
    assert!(enter(PHONE, soon).is_some(), "one that is known");
    let newcomer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 51));
    assert!(enter(newcomer, soon).is_some(), "one that is new");
}
