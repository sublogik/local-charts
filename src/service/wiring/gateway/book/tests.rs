use super::*;
use ibapi::contracts::tick_types::TickType as T;
use ibapi::market_data::{MarketDataType, realtime::*};
use local_charts_market_core::lock::lock;
use std::collections::VecDeque;
use std::sync::Mutex;

fn contract(id: i32) -> Contract {
    Contract {
        conid: id,
        symbol: format!("TEST{id}").into(),
        exchange: "SMART".into(),
        currency: "USD".into(),
        product: Product::Stock(TapeCode::Nasdaq),
        price_magnifier: 1,
        multiplier: Price::parse("1").unwrap(),
    }
}

fn all() -> Wants {
    Wants {
        quote: true,
        depth: true,
        odd_lots: true,
        sales: true,
    }
}

type Items = Arc<Mutex<VecDeque<Result<Event, Fault>>>>;
struct Recorded {
    opened: Vec<(i32, Ask, Items)>,
    now: Instant,
    connected: bool,
    refuse: Option<(Ask, Fault)>,
}

impl Port for Recorded {
    fn open(&mut self, c: &Contract, a: Ask) -> Result<Reader, Fault> {
        if let Some((ask, f)) = self.refuse
            && a == ask
        {
            self.refuse = None;
            return Err(f);
        }
        let q: Items = Arc::default();
        self.opened.push((c.conid, a, q.clone()));
        Ok(Box::new(move || lock(&q).pop_front().transpose()))
    }
    fn connected(&self) -> bool {
        self.connected
    }
    fn now(&self) -> Instant {
        self.now
    }
}

impl Recorded {
    fn push(&self, ask: Ask, item: Result<Event, Fault>) {
        let feed = self
            .opened
            .iter()
            .rev()
            .find(|(_, a, _)| *a == ask)
            .unwrap();
        lock(&feed.2).push_back(item);
    }
}

fn desk() -> Desk<Recorded> {
    Desk::new(
        Recorded {
            opened: vec![],
            now: Instant::now(),
            connected: true,
            refuse: None,
        },
        History::memory().unwrap(),
    )
}

fn update(d: &mut Desk<Recorded>, w: &[(Contract, Wants)]) {
    d.reconcile(w, 100, 10_000).unwrap();
    d.poll(10_000).unwrap();
}

#[test]
fn combined_wishes_allocate_once_release_on_hide_and_obey_both_caps() {
    let mut d = desk();
    let mut w: Vec<_> = (1..=6).map(|n| (contract(n), all())).collect();
    w.push(w[0].clone());
    update(&mut d, &w);
    update(&mut d, &w);
    assert_eq!(d.port.opened.len(), 6 + 3 + 5);
    assert_eq!(d.entries[&contract(4)].market.depth_feed, DepthFeed::Full);
    assert_eq!(d.entries[&contract(6)].market.sales_feed, SalesFeed::Volume);
    assert!(d.port.opened.iter().any(|(k, a, _)| *k == 6
        && *a
            == Ask::Quotes {
                odd: true,
                volume: true
            }));
    w.pop();
    w.rotate_right(1);
    update(&mut d, &w);
    assert!(d.entries[&contract(3)].depth.is_none());
    assert!(d.entries[&contract(6)].depth.is_some());
    assert_eq!(
        d.port
            .opened
            .iter()
            .filter(|(_, a, q)| *a == Ask::Depth && Arc::strong_count(q) > 1)
            .count(),
        3
    );
    assert_eq!(
        d.port
            .opened
            .iter()
            .filter(|(_, a, q)| *a == Ask::Sales && Arc::strong_count(q) > 1)
            .count(),
        5
    );
    update(&mut d, &[]);
    assert!(d.entries.is_empty());
    assert!(
        d.port
            .opened
            .iter()
            .all(|(_, _, q)| Arc::strong_count(q) == 1)
    );
    assert_eq!(
        plan(&w, 3, |_| true)
            .unwrap()
            .iter()
            .filter(|(_, w)| w.depth)
            .count(),
        1
    );
    assert_eq!(plan(&w, 3, |_| true).unwrap().len(), 2);
    assert!(
        plan(&[(contract(0), all())], 100, |_| true)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn tick_cooldown_follows_conid_across_routes_and_hidden_panels() {
    let mut d = desk();
    let mut c = contract(1);
    update(&mut d, &[(c.clone(), all())]);
    update(&mut d, &[]);
    c.exchange = "EX".into();
    let w = [(c.clone(), all())];
    d.port.now += Duration::from_millis(14999);
    update(&mut d, &w);
    assert_eq!(
        d.entries[&c].market.sales_feed,
        SalesFeed::Cooldown { until: 10001 }
    );
    assert!(d.entries[&c].ticks.is_none());
    d.port.now += Duration::from_millis(1);
    update(&mut d, &w);
    assert_eq!(d.entries[&c].market.sales_feed, SalesFeed::Live);
    d.port.connected = false;
    assert_eq!(d.poll(12000), Err(Fault::Lost));
    assert!(d.entries.is_empty());
}

fn l2(op: DepthOperation, pos: i32, size: f64) -> Event {
    Event::Depth(MarketDepths::MarketDepthL2(MarketDepthL2 {
        side: DepthSide::Bid,
        operation: op,
        position: pos,
        price: 10.25,
        size,
        market_maker: "EX".into(),
        is_smart_depth: true,
    }))
}

#[test]
fn both_reset_forms_clear_all_venue_and_simple_rows_before_rebuild() {
    use DepthOperation::*;
    let mut m = Market::new(contract(1));
    for reset in [
        Event::Notice(317, String::new()),
        Event::Depth(MarketDepths::Reset),
    ] {
        decode::apply(&mut m, l2(Insert, 0, 50.), 10).unwrap();
        decode::apply(&mut m, l2(Update, 0, 20.), 11).unwrap();
        decode::apply(&mut m, l2(Insert, 1, 100.), 12).unwrap();
        decode::apply(&mut m, l2(Delete, 1, 0.), 13).unwrap();
        let ask = MarketDepth {
            position: 0,
            side: DepthSide::Ask,
            price: 10.5,
            size: 25.,
            operation: Insert,
        };
        decode::apply(&mut m, Event::Depth(MarketDepths::MarketDepth(ask)), 14).unwrap();
        assert_eq!(m.book.total(Side::Bid), 20.);
        assert_eq!(m.book.total(Side::Ask), 25.);
        decode::apply(&mut m, reset, 15).unwrap();
        assert_eq!(m.book.bid_share(), None);
        assert_eq!(m.depth_feed, DepthFeed::Resetting);
    }
    for bad in [
        l2(Insert, -1, 4.),
        l2(Unknown(7), 0, 4.),
        l2(Insert, 0, f64::NAN),
    ] {
        assert_eq!(decode::apply(&mut m, bad, 20), Err(Fault::Gap));
    }
}

#[test]
fn a_gap_cannot_leave_a_live_book_or_reuse_queued_positions() {
    let mut d = desk();
    let c = contract(1);
    let w = [(c.clone(), all())];
    update(&mut d, &w);
    d.port
        .push(Ask::Depth, Ok(l2(DepthOperation::Insert, 0, 30.)));
    update(&mut d, &w);
    let before = d.entries[&c].market.clone();
    d.port.push(Ask::Depth, Err(Fault::Gap));
    d.port
        .push(Ask::Depth, Ok(l2(DepthOperation::Insert, 0, 200.)));
    update(&mut d, &w);
    assert_eq!(before.book.total(Side::Bid), 30.);
    assert_eq!(d.entries[&c].market.depth_feed, DepthFeed::Interrupted);
    assert_eq!(d.entries[&c].market.book.bid_share(), None);
    assert!(d.entries[&c].depth.is_none());
    update(&mut d, &w);
    assert!(d.entries[&c].depth.is_none());
    d.port.now += RETRY;
    update(&mut d, &w);
    assert_eq!(d.entries[&c].market.depth_feed, DepthFeed::Waiting);
    d.port.push(Ask::Depth, Err(Fault::Refused(309)));
    update(&mut d, &w);
    assert_eq!(d.entries[&c].market.depth_feed, DepthFeed::Full);
}

fn tick(stamp: i64, size: f64) -> TickLast {
    TickLast {
        time: time::OffsetDateTime::from_unix_timestamp(stamp).unwrap(),
        price: 10.2575,
        size,
        exchange: "EX".into(),
        special_conditions: "FI".into(),
        ..Default::default()
    }
}

#[test]
fn options_never_subscribe_live_and_repeated_pages_preserve_identical_trades() {
    let mut d = desk();
    let mut c = contract(4);
    c.product = Product::Option { expiry: 20270401 };
    let w = [(c.clone(), all())];
    update(&mut d, &w);
    assert_eq!(d.entries[&c].market.sales_feed, SalesFeed::Options);
    assert!(matches!(
        d.entries[&c].quote.as_ref().unwrap().ask,
        Ask::Quotes {
            odd: false,
            volume: false
        }
    ));
    d.port.push(
        Ask::Recent,
        Ok(Event::History(vec![tick(1, 3.), tick(2, 4.)])),
    );
    update(&mut d, &w);
    update(&mut d, &w);
    assert!(d.entries[&c].ticks.is_none());
    d.port.now += COOLDOWN;
    update(&mut d, &w);
    d.port.push(
        Ask::Recent,
        Ok(Event::History(vec![tick(2, 4.), tick(2, 4.), tick(3, 10.)])),
    );
    update(&mut d, &w);
    assert_eq!(
        d.entries[&c]
            .market
            .tape
            .iter()
            .map(|p| p.trade.size)
            .collect::<Vec<_>>(),
        [3., 4., 4., 10.]
    );
    assert_eq!(d.history.older(&c, 5).unwrap().len(), 4);
    assert!(!d.port.opened.iter().any(|(_, a, _)| *a == Ask::Sales));
}

#[test]
fn partial_quote_subscriptions_keep_the_permitted_book_fields() {
    for code in [10090, 10091] {
        let mut d = desk();
        let c = contract(1);
        update(&mut d, &[(c.clone(), all())]);
        let ask = Ask::Quotes {
            odd: true,
            volume: false,
        };
        let notice = ibapi::notices::Notice {
            request_id: Some(7),
            code,
            message: String::new(),
            error_time: None,
            advanced_order_reject_json: None,
        };
        // Like wire::Gateway, only pass error notices to the refusal meter.
        assert!(!notice.is_error(), "unexpected refusal for {code}");
        d.port
            .push(ask, Ok(Event::Notice(notice.code, notice.message)));
        d.port.push(
            ask,
            Ok(Event::Quote(TickTypes::Price(TickPrice {
                tick_type: T::Bid,
                price: 10.,
                ..Default::default()
            }))),
        );
        d.poll(10_100).unwrap();
        let entry = &d.entries[&c];
        assert!(entry.quote.is_some(), "partial subscription {code}");
        assert_eq!(entry.market.quotes.bid.price.unwrap().value.as_f64(), 10.);
    }
}

#[test]
fn a_quiet_book_quote_stays_live_only_while_its_reader_keeps_up() {
    let mut d = desk();
    let c = contract(1);
    update(&mut d, &[(c.clone(), all())]);
    let ask = Ask::Quotes {
        odd: true,
        volume: false,
    };
    d.port.push(
        ask,
        Ok(Event::Quote(TickTypes::MarketDataType(
            MarketDataType::Realtime,
        ))),
    );
    for (tick_type, price) in [(T::Bid, 10.), (T::Ask, 11.)] {
        d.port.push(
            ask,
            Ok(Event::Quote(TickTypes::Price(TickPrice {
                tick_type,
                price,
                ..Default::default()
            }))),
        );
    }
    d.poll(10_000).unwrap();
    let initial = d.entries[&c].market.quotes.live_pair(10_000).unwrap();
    for second in 1..=10 {
        d.port.now += Duration::from_secs(1);
        d.poll(10_000 + second * 1000).unwrap();
    }
    d.port.push(Ask::Sales, Ok(Event::Tick(tick(20, 1.))));
    d.poll(20_000).unwrap();
    let quotes = &d.entries[&c].market.quotes;
    assert_eq!(quotes.bid.price, Some(initial.bid));
    assert_eq!(quotes.ask.price, Some(initial.ask));
    assert!(quotes.live_pair(20_000).is_some());
    assert_eq!(d.history.older(&c, 2).unwrap()[0].mark(), Mark::Inside);
    assert!(quotes.live_pair(26_000).is_none(), "no further drains");
}

#[test]
fn quote_sizes_cannot_refresh_price_age_or_carry_a_delayed_price_into_live() {
    let mut m = Market::new(contract(1));
    let push = |m: &mut Market, t, at| decode::apply(m, Event::Quote(t), at).unwrap();
    push(
        &mut m,
        TickTypes::MarketDataType(MarketDataType::Realtime),
        1,
    );
    push(
        &mut m,
        TickTypes::PriceSize(TickPriceSize {
            price_tick_type: T::Bid,
            price: 123.4567,
            size_tick_type: T::BidSize,
            size: 500.,
            ..Default::default()
        }),
        5,
    );
    push(
        &mut m,
        TickTypes::Size(TickSize {
            tick_type: T::BidSize,
            size: 100.,
        }),
        10,
    );
    let l = m.quotes.bid.level().unwrap();
    assert_eq!(
        (l.price, l.size, l.at),
        (Price::parse("123.4567").unwrap(), 100., 5)
    );
    push(
        &mut m,
        TickTypes::Price(TickPrice {
            tick_type: T::Bid,
            price: 9.,
            ..Default::default()
        }),
        12,
    );
    assert!(m.quotes.bid.size.is_none());
    push(
        &mut m,
        TickTypes::Price(TickPrice {
            tick_type: T::DelayedAsk,
            price: 8.,
            ..Default::default()
        }),
        13,
    );
    assert_eq!(m.quotes.mode, Mode::Delayed);
    assert!(m.quotes.bid.price.is_none());
    push(
        &mut m,
        TickTypes::MarketDataType(MarketDataType::Realtime),
        14,
    );
    assert!(m.quotes.ask.price.is_none());
}

#[test]
fn option_refresh_after_sleep_matches_the_last_archived_second() {
    let mut d = desk();
    let mut c = contract(2);
    c.product = Product::Option { expiry: 20270101 };
    let wanted = [(c.clone(), all())];
    update(&mut d, &wanted);
    d.port
        .push(Ask::Recent, Ok(Event::History(vec![tick(5, 3.); 300])));
    update(&mut d, &wanted);
    update(&mut d, &[]);
    update(&mut d, &wanted);
    assert_eq!(d.entries[&c].market.sales_feed, SalesFeed::Options);
    assert!(d.entries[&c].ticks.is_none());
    d.port.now += COOLDOWN;
    update(&mut d, &wanted);
    assert_eq!(d.entries[&c].market.tape.len(), 300);
    d.port
        .push(Ask::Recent, Ok(Event::History(vec![tick(5, 3.); 301])));
    update(&mut d, &wanted);
    assert_eq!(d.history.newest(&c).unwrap(), 301);
    assert_eq!(d.entries[&c].market.tape.newest(), 301);
}

#[test]
fn volume_fallback_has_no_invented_exchange_and_odd_quotes_are_separate() {
    let mut m = Market::new(contract(2));
    let rt = |s: &str| {
        Event::Quote(TickTypes::String(TickString {
            tick_type: T::RtVolume,
            value: s.into(),
        }))
    };
    decode::apply(
        &mut m,
        Event::Quote(TickTypes::MarketDataType(MarketDataType::Realtime)),
        50,
    )
    .unwrap();
    decode::apply(
        &mut m,
        Event::Quote(TickTypes::PriceSize(TickPriceSize {
            price_tick_type: T::OddLotAsk,
            price: 8.,
            size_tick_type: T::OddLotAskSize,
            size: 3.,
            ..Default::default()
        })),
        50,
    )
    .unwrap();
    assert_eq!(m.quotes.odd_ask.level().unwrap().size, 3.);
    assert!(m.quotes.ask.price.is_none());
    decode::apply(&mut m, rt("8;0;100;90;7.4;true"), 101).unwrap();
    assert!(m.tape.is_empty());
    m.sales_feed = SalesFeed::Volume;
    for s in ["8;NaN;100;90;7.4;true", "8;0;100;NaN;7.4;true", "8;5"] {
        decode::apply(&mut m, rt(s), 101).unwrap();
    }
    assert!(m.tape.is_empty());
    decode::apply(&mut m, rt("8;0;100;90;7.4;true"), 101).unwrap();
    let p = m.tape.get(1).unwrap();
    assert_eq!(
        (p.trade.size, p.trade.source, p.day_volume.unwrap().value),
        (0., Source::RtVolume, 90.)
    );
    assert!(p.trade.venue.is_empty() && p.trade.conditions.is_empty());
}

#[test]
fn more_venues_requires_a_recognised_2152() {
    let mut m = Market::new(contract(1));
    decode::apply(
        &mut m,
        Event::Notice(2152, "Exchanges - Depth: A;".into()),
        1,
    )
    .unwrap();
    assert!(m.additional.is_empty());
    m.venues = vec![Arc::from("SMART"), Arc::from("A"), Arc::from("B")].into();
    decode::additional(&mut m);
    assert_eq!(m.additional.as_ref(), [Arc::from("B")]);
    for invalid in [
        "unknown",
        "Exchanges - Depth: ;",
        "Exchanges - Depth: C;",
        "Exchanges - Depth: SMART;",
    ] {
        decode::apply(
            &mut m,
            Event::Notice(2152, "Exchanges - Depth: B;".into()),
            2,
        )
        .unwrap();
        assert_eq!(m.additional.as_ref(), [Arc::from("A")]);
        decode::apply(&mut m, Event::Notice(2152, invalid.into()), 3).unwrap();
        assert!(m.additional.is_empty());
    }
    m.contract.exchange = "A".into();
    decode::apply(
        &mut m,
        Event::Notice(2152, "Exchanges - Depth: A;".into()),
        4,
    )
    .unwrap();
    assert!(m.additional.is_empty());
}

#[test]
fn a_failed_transaction_must_be_retried_before_retiring_a_feed() {
    let mut d = desk();
    let c = contract(1);
    update(&mut d, &[(c.clone(), all())]);
    let mut second = Tape::default();
    second
        .push(
            decode::last(tick(1, 9.), Source::AllLast).unwrap(),
            &Quotes::default(),
            1000,
        )
        .unwrap();
    d.history.append(&c, second.iter()).unwrap();
    d.port.push(Ask::Sales, Ok(Event::Tick(tick(1, 7.))));
    assert_eq!(d.poll(1000), Err(Fault::Archive));
    assert_eq!(d.reconcile(&[], 100, 1200), Err(Fault::Archive));
    assert!(
        d.port
            .opened
            .iter()
            .all(|(_, _, q)| Arc::strong_count(q) == 1)
    );
    let _ = d.poll(1300); // even a concurrent disconnect must preserve uncommitted rows
    d.port.connected = false;
    let _ = d.poll(1400);
    d.port.connected = true;
    let rows = &d.entries[&c].market.tape;
    assert_eq!(rows.get(1).unwrap().trade.size, 7.);
    d.history = History::memory().unwrap();
    update(&mut d, &[]);
    assert_eq!(d.history.older(&c, 2).unwrap()[0].trade.size, 7.);
}

#[test]
fn lost_and_competing_sessions_discard_sibling_streams() {
    for why in [Fault::Lost, Fault::Refused(10197)] {
        let mut d = desk();
        update(&mut d, &[(contract(1), all()), (contract(2), all())]);
        d.port.push(Ask::Sales, Err(why));
        assert_eq!(d.poll(10000), Err(Fault::Lost));
        assert!(d.entries.is_empty());
        if why == Fault::Refused(10197) {
            let opened = d.port.opened.len();
            let wanted = [(contract(1), all()), (contract(2), all())];
            d.port.now += Duration::from_millis(100);
            let _ = d.reconcile(&wanted, 100, 10_100);
            assert_eq!(d.port.opened.len(), opened, "lines reopened");
            d.port.now += Duration::from_secs(120);
            d.reconcile(&wanted, 100, 130_100).unwrap();
            assert!(d.port.opened.len() > opened);
        }
    }
}

#[test]
fn five_stock_streams_fit_beside_an_option() {
    let mut d = desk();
    let mut option = contract(6);
    option.product = Product::Option { expiry: 20270101 };
    let mut w = vec![(option, all())];
    w.extend((1..=5).map(|i| (contract(i), all())));
    update(&mut d, &w);
    assert_eq!(
        d.port
            .opened
            .iter()
            .filter(|(_, ask, _)| *ask == Ask::Sales)
            .count(),
        5
    );
}

#[test]
fn refused_depth_and_cooling_tapes_do_not_reserve_empty_places() {
    let mut d = desk();
    let mut w: Vec<_> = (1..=6).map(|id| (contract(id), all())).collect();
    update(&mut d, &w);
    d.port.push(Ask::Depth, Err(Fault::Refused(354)));
    d.poll(10000).unwrap();
    assert_eq!(
        d.entries[&contract(3)].market.depth_feed,
        DepthFeed::NoPermission
    );
    update(&mut d, &w);
    assert!(d.entries[&contract(4)].depth.is_some());
    assert_eq!(
        d.entries[&contract(3)].market.depth_feed,
        DepthFeed::NoPermission
    );
    // A momentary hide retires the first tape. When it returns its tick
    // cannot start before the cooldown, so do not drop the sixth tape yet.
    update(&mut d, &w[1..]);
    update(&mut d, &w);
    assert!(matches!(
        d.entries[&contract(1)].market.sales_feed,
        SalesFeed::Cooldown { .. }
    ));
    assert!(d.entries[&contract(6)].ticks.is_some());
    d.port.now += COOLDOWN;
    update(&mut d, &w);
    assert!(d.entries[&contract(1)].ticks.is_some());
    assert!(d.entries[&contract(6)].ticks.is_none());
    d.port.now += COOLDOWN;
    update(&mut d, &w);
    assert!(d.entries[&contract(3)].depth.is_some());
    assert!(d.entries[&contract(4)].depth.is_none());
    w.clear();
    update(&mut d, &w);
    assert!(d.entries.is_empty());
}

#[test]
fn idle_reconciliation_preserves_the_shared_read() {
    let mut d = desk();
    let w = [(contract(1), all())];
    update(&mut d, &w);
    let old = d.entries[&w[0].0].market.clone();
    for _ in 0..50 {
        update(&mut d, &w);
    }
    assert!(Arc::ptr_eq(&old, &d.entries[&w[0].0].market));
    assert_eq!(d.port.opened.len(), 3);
}

#[test]
fn alias_cannot_start_a_second_writer_for_the_same_archive_or_bypass_caps() {
    let mut d = desk();
    let c = contract(1);
    let mut alias = c.clone();
    alias.symbol = "ALIAS".into();
    assert_eq!(
        d.reconcile(&[(c.clone(), all()), (alias, all())], 100, 100),
        Err(Fault::Gap)
    );
    assert!(d.port.opened.is_empty());
    update(&mut d, &[(c, all())]);
    assert_eq!(d.port.opened.len(), 3);
}

#[test]
fn a_loss_during_open_cannot_leave_other_reads_live() {
    for why in [
        Fault::Lost,
        Fault::Refused(10197),
        Fault::Refused(1101),
        Fault::Refused(2110),
    ] {
        for ask in [
            Ask::Sales,
            Ask::Quotes {
                odd: true,
                volume: false,
            },
            Ask::Depth,
        ] {
            let mut d = desk();
            let first = contract(1);
            update(&mut d, &[(first.clone(), all())]);
            d.port.refuse = Some((ask, why));
            assert_eq!(
                d.reconcile(&[(first.clone(), all()), (contract(2), all())], 100, 100),
                Err(Fault::Lost)
            );
            assert!(d.entries.is_empty());
            assert!(
                d.port
                    .opened
                    .iter()
                    .all(|(_, _, q)| Arc::strong_count(q) == 1)
            );
            if why == Fault::Refused(10197) {
                assert_eq!(
                    d.reconcile(&[(first.clone(), all())], 100, 200),
                    Err(Fault::Lost)
                );
                d.port.now += ASK_TAKEN_AGAIN;
            }
            update(&mut d, &[(first.clone(), all())]);
            assert!(d.entries[&first].depth.is_some());
        }
    }
}

#[test]
fn released_depth_forgets_suppliers_and_recognises_deep_permission_errors() {
    let mut d = desk();
    let c = contract(1);
    let wanted = [(c.clone(), all())];
    update(&mut d, &wanted);
    d.entries.get_mut(&c).unwrap().changed().venues = vec![Arc::from("X"), Arc::from("Y")].into();
    d.port.push(
        Ask::Depth,
        Ok(Event::Notice(2152, "Exchanges - Depth: X;".into())),
    );
    update(&mut d, &wanted);
    assert_eq!(d.entries[&c].market.additional.as_ref(), [Arc::from("Y")]);
    let mut no = all();
    no.depth = false;
    update(&mut d, &[(c.clone(), no)]);
    assert!(d.entries[&c].market.suppliers.is_empty());
    assert!(d.entries[&c].market.additional.is_empty());
    update(&mut d, &wanted);
    d.port.push(Ask::Depth, Err(Fault::Refused(10092)));
    update(&mut d, &wanted);
    assert_eq!(d.entries[&c].market.depth_feed, DepthFeed::NoPermission);
}

#[test]
fn a_busy_stream_yields_to_its_siblings_and_cannot_publish_a_partial_book_as_current() {
    let mut d = desk();
    let c = contract(2);
    let w = [(c.clone(), all())];
    update(&mut d, &w);
    let ask = Ask::Quotes {
        odd: true,
        volume: false,
    };
    for i in 0..=BATCH {
        d.port.push(
            ask,
            Ok(Event::Quote(TickTypes::PriceSize(TickPriceSize {
                price_tick_type: T::Bid,
                price: if i == BATCH { 9. } else { 10. },
                size_tick_type: T::BidSize,
                size: 1.,
                ..Default::default()
            }))),
        );
    }
    d.port
        .push(Ask::Depth, Ok(l2(DepthOperation::Insert, 0, 130.)));
    d.port.push(Ask::Sales, Ok(Event::Tick(tick(10, 1.))));
    update(&mut d, &w);
    let partial = d.entries[&c].market.clone();
    assert!(partial.catching_up);
    assert_eq!(partial.quotes.bid.price.unwrap().value.as_f64(), 10.);
    assert_eq!(partial.tape.newest(), 1);
    assert_eq!(partial.depth_feed, DepthFeed::Level2);
    update(&mut d, &w);
    let current = &d.entries[&c].market;
    assert!(!current.catching_up);
    assert_eq!(current.quotes.bid.price.unwrap().value.as_f64(), 9.);
    assert!(partial.catching_up);
}

#[test]
fn retiring_only_the_tape_releases_its_rows_and_restores_exact_volume_and_cursor() {
    let mut d = desk();
    let c = contract(1);
    let w = [(c.clone(), all())];
    update(&mut d, &w);
    let count = PRINT_LIMIT + 37;
    for i in 0..count {
        d.port
            .push(Ask::Sales, Ok(Event::Tick(tick(10, (i + 1) as f64))));
    }
    for _ in 0..count.div_ceil(BATCH) {
        update(&mut d, &w);
    }
    let previous = d.entries[&c].market.clone();
    assert!(!previous.catching_up);
    assert_eq!(previous.tape.len(), PRINT_LIMIT);
    assert_eq!(d.history.newest(&c).unwrap(), count as u64);
    let price = Price::parse("10.2575").unwrap();
    let total = previous.tape.volume_between(price, price);
    assert_eq!(total, (38..=count).sum::<usize>() as f64);
    let depth = [(
        c.clone(),
        Wants {
            sales: false,
            ..all()
        },
    )];
    update(&mut d, &depth);
    assert!(d.entries[&c].depth.is_some());
    assert!(d.entries[&c].market.tape.is_empty());
    assert!(d.entries[&c].market.sales_at.is_none());
    assert_eq!(previous.tape.len(), PRINT_LIMIT);
    d.port.now += COOLDOWN;
    update(&mut d, &w);
    let restored = &d.entries[&c].market.tape;
    assert!(restored.iter().eq(previous.tape.iter()));
    assert_eq!(restored.volume_between(price, price), total);
    d.port.push(Ask::Sales, Ok(Event::Tick(tick(10, 7.))));
    update(&mut d, &w);
    let resumed = &d.entries[&c].market.tape;
    assert_eq!(resumed.volume_between(price, price), total - 38. + 7.);
    assert_eq!(d.history.newest(&c).unwrap(), count as u64 + 1);
}

#[test]
fn an_option_refresh_matches_all_fields_in_any_order_only_in_the_overlapping_second() {
    let mut c = contract(1);
    c.product = Product::Option { expiry: 20271119 };
    let mut m = Market::new(c);
    let first = tick(8, 3.);
    let mut rows = vec![first.clone(); 7];
    rows[1].price += 0.0001;
    rows[2].size += 1.;
    rows[3].exchange = "AB".into();
    rows[4].special_conditions = "F".into();
    rows[5].attributes.past_limit = true;
    rows[6].attributes.unreported = true;
    decode::apply(
        &mut m,
        Event::History(vec![first.clone(), first.clone()]),
        9_000,
    )
    .unwrap();
    let mut next = vec![tick(7, 10.)];
    next.extend(rows.iter().rev().cloned());
    next.push(first.clone());
    next.push(first.clone());
    decode::apply(&mut m, Event::History(next), 9_000).unwrap();
    assert_eq!(m.tape.len(), 9);
    let appended: Vec<_> = m.tape.iter().skip(2).map(|p| p.trade.clone()).collect();
    let expected: Vec<_> = rows
        .iter()
        .rev()
        .map(|t| decode::last(t.clone(), Source::Historical).unwrap())
        .collect();
    assert_eq!(appended, expected);
    rows.extend([first.clone(), first, tick(9, 3.)]);
    decode::apply(&mut m, Event::History(rows), 10_000).unwrap();
    assert_eq!(m.tape.len(), 10);
    assert_eq!(m.tape.get(10).unwrap().trade.at, 9000);
}

#[test]
fn a_depth_notice_can_neither_stop_a_healthy_tape_nor_change_the_quote_mode() {
    for (code, feed) in [
        (316, DepthFeed::Interrupted),
        (10167, DepthFeed::NoPermission),
    ] {
        let mut d = desk();
        let c = contract(2);
        let wanted = [(c.clone(), all())];
        update(&mut d, &wanted);
        let quotes = d.entries[&c].quote.as_ref().unwrap().ask;
        d.port.push(
            quotes,
            Ok(Event::Quote(TickTypes::MarketDataType(
                MarketDataType::Realtime,
            ))),
        );
        d.port
            .push(Ask::Depth, Ok(l2(DepthOperation::Insert, 0, 1.)));
        d.port
            .push(Ask::Depth, Ok(Event::Notice(code, String::new())));
        d.port.push(Ask::Sales, Ok(Event::Tick(tick(10, 2.))));
        update(&mut d, &wanted);
        let market = &d.entries[&c].market;
        assert_eq!(market.quotes.mode, Mode::Live);
        assert_eq!(market.depth_feed, feed);
        assert!(market.book.rows(Side::Bid).is_empty());
        assert_eq!(market.tape.newest(), 1);
        assert_eq!(market.sales_feed, SalesFeed::Live);
        d.port.push(quotes, Ok(Event::Notice(10167, String::new())));
        update(&mut d, &wanted);
        assert_eq!(d.entries[&c].market.quotes.mode, Mode::Delayed);
    }
}

#[test]
fn a_failed_tick_stream_and_a_full_allowance_have_different_reasons() {
    let mut d = desk();
    let c = contract(3);
    let wanted = [(c.clone(), all())];
    update(&mut d, &wanted);
    d.port.push(Ask::Sales, Err(Fault::Refused(354)));
    update(&mut d, &wanted);
    update(&mut d, &wanted);
    let e = &d.entries[&c];
    assert_eq!(e.market.sales_feed, SalesFeed::Volume);
    assert_eq!(e.market.sales_error, Some(FeedError::Refused(354)));
    let quote = e.quote.as_ref().unwrap().ask;
    d.port.push(quote, Err(Fault::Gap));
    update(&mut d, &wanted);
    assert_eq!(
        d.entries[&c].market.quote_error,
        Some(FeedError::Interrupted)
    );
    d.port.now += RETRY;
    update(&mut d, &wanted);
    let m = &d.entries[&c].market;
    assert_eq!(m.sales_feed, SalesFeed::Live);
    assert_eq!(m.sales_error, None);
    assert_eq!(m.quote_error, None);
}
