use super::*;
use crate::DataSource::{Binance, Custom, Ibkr, Schwab};
use crate::calendar::days_from_civil;
use ExtendedSession::{Overnight, Post, Pre};
use Phase::{Closed, Extended, Open};

fn utc(month: i64, day: i64, h: i64, m: i64) -> i64 {
    days_from_civil(2026, month, day) * DAY_MS + (h * 60 + m) * 60_000
}

#[test]
fn the_clock_uses_session_boundaries_not_the_last_quote() {
    let hours = Hours::for_market(Ibkr, "NVDA").unwrap();
    let sunday_evening = utc(12, 28, 0, 36);
    assert_eq!(hours.phase(sunday_evening), Closed);
    assert_eq!(
        hours.timeline(sunday_evening).next,
        Some((utc(12, 28, 1, 0), Extended(Overnight)))
    );
    for (at, phase) in [
        (utc(12, 28, 1, 0), Extended(Overnight)),
        (utc(12, 28, 9, 0), Extended(Pre)),
        (utc(12, 28, 14, 30), Open),
        (utc(12, 28, 21, 0), Extended(Post)),
        (utc(12, 29, 1, 0), Extended(Overnight)),
        (utc(12, 24, 18, 0), Extended(Post)),
        (utc(12, 24, 22, 0), Closed),
    ] {
        assert_ne!(hours.phase(at - 1), phase);
        assert_eq!(hours.phase(at), phase);
        assert_eq!(hours.timeline(at - 1).next, Some((at, phase)));
    }
    let christmas = utc(12, 25, 15, 0);
    assert_eq!(hours.phase(christmas), Closed);
    assert_eq!(
        hours.timeline(christmas).next,
        Some((utc(12, 28, 1, 0), Extended(Overnight)))
    );
}

#[test]
fn local_days_survive_the_spring_and_autumn_clock_changes() {
    for (now, hours, next) in [
        (utc(3, 8, 8, 0), 23, utc(3, 9, 0, 0)),
        (utc(11, 1, 9, 0), 25, utc(11, 2, 1, 0)),
    ] {
        let timeline = Hours::UsStock.timeline(now);
        assert_eq!(
            timeline.spans.last().unwrap().end_ms - timeline.spans[0].start_ms,
            hours * 3_600_000
        );
        assert_eq!(
            Hours::UsStock
                .local_ms(timeline.noon_ms)
                .rem_euclid(super::DAY_MS),
            super::DAY_MS / 2
        );
        assert_eq!(
            timeline.noon_ms - timeline.spans[0].start_ms,
            (hours - 12) * 3_600_000
        );
        assert_eq!(timeline.next, Some((next, Extended(Overnight))));
    }
}

#[test]
fn foreign_exchanges_breaks_and_continuous_venues_follow_their_own_clock() {
    let korea = Hours::for_market(Ibkr, "000660@KRX.KRW.135790").unwrap();
    assert_eq!(korea.phase(utc(3, 18, 1, 0)), Open);
    assert_eq!(korea.phase(utc(3, 18, 15, 0)), Closed);
    assert_eq!(korea.local_ms(utc(3, 18, 1, 0)), utc(3, 18, 10, 0));
    let tokyo = Hours::for_market(Ibkr, "7203@TSEJ.JPY.1234").unwrap();
    assert_eq!(tokyo.phase(utc(3, 18, 3, 0)), Closed);
    assert_eq!(
        tokyo.timeline(utc(3, 18, 3, 0)).next,
        Some((utc(3, 18, 3, 30), Open))
    );
    let crypto = Hours::for_market(Binance, "BTCUSDT").unwrap();
    assert_eq!(crypto.phase(utc(12, 26, 1, 0)), Open);
    assert_eq!(crypto.timeline(utc(12, 26, 1, 0)).next, None);
    assert_eq!(Hours::for_market(Custom, "x"), None);
}

#[test]
fn broker_futures_share_the_open_and_maintenance_clock() {
    for (feed, symbol) in [(Ibkr, "MESH7@CME.USD.FUT.1234"), (Schwab, "/MES")] {
        let hrs = Hours::for_market(feed, symbol).unwrap();
        assert_eq!(hrs.phase(utc(12, 27, 22, 45)), Closed);
        assert_eq!(
            hrs.timeline(utc(12, 27, 22, 45)).next,
            Some((utc(12, 27, 23, 0), Open))
        );
        assert_eq!(hrs.phase(utc(12, 28, 21, 59)), Open);
        assert_eq!(hrs.phase(utc(12, 28, 22, 0)), Closed);
        assert_eq!(
            hrs.timeline(utc(12, 28, 22, 0)).next,
            Some((utc(12, 28, 23, 0), Open))
        );
    }
    let grains = Hours::Regular(Grid::Grains);
    assert_eq!(grains.phase(utc(12, 28, 14, 0)), Closed);
    assert_eq!(
        grains.timeline(utc(12, 28, 14, 0)).next,
        Some((utc(12, 28, 14, 30), Open))
    );
}
