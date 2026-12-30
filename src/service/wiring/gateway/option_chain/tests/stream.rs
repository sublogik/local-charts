use super::*;
use ibapi::market_data::realtime::{TickGeneric, TickString};
use ibapi::notices::Notice;
use ibapi::subscriptions::Gap;

type Item = Result<SubscriptionItem<TickTypes>, ibapi::Error>;
fn notice(code: i32) -> Notice {
    Notice {
        request_id: Some(7),
        code,
        message: format!("recorded {code}"),
        error_time: None,
        advanced_order_reject_json: None,
    }
}

fn drain(q: &mut Quote, items: impl IntoIterator<Item = Item>) -> Result<(), Error> {
    let mut items = items.into_iter();
    ticks::drain(q, NOW, || items.next(), || true, |_| Error::TimedOut)
}

#[test]
fn delayed_direction_is_known_even_before_a_price_tick() {
    use TickType::*;
    for item in [
        SubscriptionItem::Notice(notice(10167)),
        SubscriptionItem::Data(size(DelayedAskSize, 1.)),
        SubscriptionItem::Data(size(DelayedVolume, 8.)),
        SubscriptionItem::Data(price(DelayedHigh, 3.)),
        SubscriptionItem::Data(TickTypes::Generic(TickGeneric {
            tick_type: DelayedHalted,
            value: 0.,
        })),
        SubscriptionItem::Data(TickTypes::String(TickString {
            tick_type: DelayedLastTimestamp,
            value: "1800000000".into(),
        })),
        SubscriptionItem::Data(TickTypes::OptionComputation(OptionComputation {
            tick_type: DelayedAskOption,
            ..Default::default()
        })),
    ] {
        for (was, expected) in [
            (Feed::Live, Feed::Delayed),
            (Feed::Frozen, Feed::DelayedFrozen),
            (Feed::DelayedFrozen, Feed::DelayedFrozen),
        ] {
            let mut q = sample(1).quotes.remove(&1).unwrap();
            q.feed = was;
            q.model_spot = Figure::price(77., NOW - 1);
            drain(&mut q, [Ok(item.clone())]).unwrap();
            assert_eq!(q.feed, expected);
            if was != expected {
                assert!(q.model_spot.is_none());
                assert!(q.mid().is_none());
                assert!(q.data[Column::Iv].is_none());
            } else {
                assert!(q.mid().is_some());
            }
        }
    }
}

#[test]
fn only_a_complete_drain_on_the_same_connection_can_publish_a_book() {
    let mut q = sample(1).quotes.remove(&1).unwrap();
    for code in [10090, 10091] {
        q.partial_subscription = false;
        drain(
            &mut q,
            [
                Ok(SubscriptionItem::Notice(notice(code))),
                Ok(SubscriptionItem::Data(price(TickType::Ask, 3.))),
            ],
        )
        .unwrap();
        assert!(q.partial_subscription);
        assert_eq!(q.data[Column::Ask], Figure::received(3., NOW));
    }
    drain(&mut q, [Ok(SubscriptionItem::Notice(notice(2104)))]).unwrap();
    for item in [
        Err(ibapi::Error::Notice(notice(101))),
        Ok(SubscriptionItem::Notice(notice(101))),
    ] {
        assert!(matches!(
            drain(&mut q, [item]),
            Err(Error::Refused { code: 101, .. })
        ));
    }
    assert!(matches!(
        drain(&mut q, [Err(ibapi::Error::Timeout)]),
        Err(Error::TimedOut)
    ));
    for item in [
        SubscriptionItem::Gap(Gap::Lagged { skipped: 2 }),
        SubscriptionItem::Gap(Gap::Reconnected),
        SubscriptionItem::Data(TickTypes::SnapshotEnd),
    ] {
        assert!(matches!(
            drain(&mut q, [Ok(item)]),
            Err(Error::ConnectionLost)
        ));
    }
    // A stale queue must not monopolize the worker. The last 513th
    // item need not be read to know that this book can't be trusted.
    let mut read = 0;
    let backlog = (0..513).map(|_| {
        read += 1;
        Ok(SubscriptionItem::Data(price(TickType::Bid, 1.)))
    });
    assert!(matches!(drain(&mut q, backlog), Err(Error::TimedOut)));
    assert!(read < 513);
    for lost in [0, 1] {
        let checks = std::cell::Cell::new(0);
        let mut calls = 0;
        let result = ticks::drain(
            &mut q,
            NOW,
            || {
                calls += 1;
                None
            },
            || {
                let n = checks.get();
                checks.set(n + 1);
                n < lost
            },
            |_| unreachable!(),
        );
        assert!(matches!(result, Err(Error::ConnectionLost)));
        assert_eq!(calls, lost);
    }
}

#[test]
fn model_spot_uses_currency_units_and_is_cleared_by_a_withdrawal() {
    let s = sample(1);
    let mut q = s.quotes[&1].clone();
    Arc::make_mut(&mut q.contract).magnifier = 100.;
    for raw in [Some(4.5), Some(-1.), Some(f64::MAX), Some(1.25), None] {
        let tick = OptionComputation {
            tick_type: TickType::ModelOption,
            underlying_price: raw,
            ..Default::default()
        };
        ticks::take(&mut q, TickTypes::OptionComputation(tick), NOW).unwrap();
        assert_eq!(
            q.model_spot,
            match raw {
                Some(x) if x == 4.5 || x == 1.25 => Figure::received(x, NOW),
                _ => None,
            }
        );
    }
    let mut pool = Pool::new(Recorded {
        model_spot: Some(4.5),
        ..Recorded::default()
    });
    let lines = [s.quotes[&1].contract.clone()];
    pool.refresh(&lines, 0, 1, 1, NOW).unwrap();
    assert_eq!(
        pool.model_spot(&s.underlying),
        Some((Figure::received(4.5, NOW).unwrap(), Feed::Live))
    );
    let mut other = s.underlying.as_ref().clone();
    other.id += 1;
    assert_eq!(pool.model_spot(&other), None);
    pool.refresh(&lines, 0, 0, 1, NOW + 100).unwrap();
    assert!(pool.model_spot(&s.underlying).is_none());
}

#[test]
fn finite_replies_must_finish_on_the_connection_that_started_them() {
    let source = Recorded::default();
    let s = sample(1);
    let start = (7, 12);
    for end in [Some(start), Some((7, 13)), Some((8, 12)), None] {
        let dates = source.catalog(&s.underlying, s.today).unwrap();
        let chain = source.contracts(&dates[0]).unwrap();
        assert_eq!(checked(start, end, dates).is_ok(), end == Some(start));
        assert_eq!(checked(start, end, chain).is_ok(), end == Some(start));
    }
}
