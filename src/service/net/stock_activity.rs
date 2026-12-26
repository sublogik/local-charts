//! What the privacy sheet can show without retaining a URL, symbol, key, IP,
//! timestamp, account name or user-supplied host. One in-memory bit per known
//! destination. These are attempts, including failures, not a packet capture.
//! There is deliberately no event history, serialization, disk or network I/O.
use std::sync::atomic::{AtomicU32, Ordering};

const HOSTS: &[&str] = &[
    "api.schwabapi.com",
    "publish.x.com",
    "pbs.twimg.com",
    "cdn.syndication.twimg.com",
    "api.massive.com",
    "data.alpaca.markets",
    "paper-api.alpaca.markets",
    "api.alpaca.markets",
    "stream.data.alpaca.markets",
    "query1.finance.yahoo.com",
    "query2.finance.yahoo.com",
    "fc.yahoo.com",
    "www.nasdaqtrader.com",
    "www.sec.gov",
    "data.sec.gov",
    "www.nasdaq.com",
    "api.nasdaq.com",
    "s3-symbol-logo.tradingview.com",
    "assets.parqet.com",
    "static.tradingview.com",
    "api.coingecko.com",
    "cdn.jsdelivr.net",
    "raw.githubusercontent.com",
    "api.github.com",
    "github.com",
    "release-assets.githubusercontent.com",
];
const GATEWAY: u32 = 1 << 31;
const OTHER: u32 = 1 << 30;
const _: () = assert!(HOSTS.len() <= 30);
static SEEN: AtomicU32 = AtomicU32::new(0);

fn flag(host: &str) -> u32 {
    HOSTS
        .iter()
        .position(|known| known.eq_ignore_ascii_case(host))
        .map_or(OTHER, |i| 1 << i)
}

pub(super) fn record_host(host: &str) {
    if crate::paths::PERSONAL {
        SEEN.fetch_or(flag(host), Ordering::Relaxed);
    }
}

pub(super) fn record_url(url: &str) {
    if crate::paths::PERSONAL
        && let Some(host) = super::current::host_of(url)
    {
        record_host(&host);
    }
}

pub(super) fn gateway() {
    if crate::paths::PERSONAL {
        SEEN.fetch_or(GATEWAY, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
pub struct Activity(u32);

impl Activity {
    pub fn hosts(self) -> impl Iterator<Item = &'static str> {
        HOSTS
            .iter()
            .copied()
            .enumerate()
            .filter_map(move |(i, name)| (self.0 & (1 << i) != 0).then_some(name))
    }

    pub fn gateway(self) -> bool {
        self.0 & GATEWAY != 0
    }
    pub fn other(self) -> bool {
        self.0 & OTHER != 0
    }
    pub fn empty(self) -> bool {
        self.0 == 0
    }
}

pub fn read() -> Activity {
    Activity(SEEN.load(Ordering::Relaxed))
}

pub fn reset() {
    SEEN.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_collapses_attempts_to_fixed_labels_and_retains_no_user_host_or_query() {
        let mut bits = 0;
        for url in [
            "https://api.massive.com/v2/aggs/ticker/SAMPLE?apiKey=fake",
            "https://api.massive.com/v2/snapshot",
            "https://API.SCHWABAPI.COM/v1/oauth/token",
            "https://private.invalid/secret",
            "https://api.massive.com.invalid/path",
        ] {
            bits |= flag(&super::super::current::host_of(url).unwrap());
        }
        let snapshot = Activity(bits | GATEWAY);
        assert_eq!(
            snapshot.hosts().collect::<Vec<_>>(),
            ["api.schwabapi.com", "api.massive.com"]
        );
        assert!(snapshot.gateway() && snapshot.other());
        assert!(Activity(0).empty());
        assert_eq!(flag("api.massive.com.invalid"), OTHER);
        assert_eq!(flag("private.invalid"), OTHER);
    }
}
