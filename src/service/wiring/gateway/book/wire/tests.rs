use super::*;

#[test]
fn an_extra_worker_cannot_open_a_second_budget_and_history_is_rate_limited() {
    let mut a = Access::default();
    let one = a.acquire().unwrap();
    assert!(a.acquire().is_err());
    drop(one);
    let _two = a.acquire().unwrap();
    let now = Instant::now();
    assert!(a.history(1, now));
    assert!(!a.history(1, now + Duration::from_secs(14)));
    assert!(a.history(1, now + COOLDOWN));
    for id in 2..=58 {
        assert!(a.history(id, now + COOLDOWN));
    }
    assert!(!a.history(59, now + COOLDOWN));
    assert!(a.history(59, now + Duration::from_secs(600)));
}

#[test]
fn exchanges_and_rules_must_belong_to_the_qualified_contract() {
    let c = Contract {
        conid: 4,
        symbol: "EXAMPLE".into(),
        currency: "USD".into(),
        exchange: "SMART".into(),
        product: Product::Stock(Default::default()),
        price_magnifier: 1,
        multiplier: Price::parse("1").unwrap(),
    };
    let mut detail = ContractDetails {
        contract: instrument(&c),
        price_magnifier: 1,
        valid_exchanges: vec![
            "SMART".into(),
            "A".into(),
            "B".into(),
            "C".into(),
            "D".into(),
        ],
        ..Default::default()
    };
    detail.contract.primary_exchange = "LIST".into();
    assert!(qualified(&c, vec![detail.clone()]).is_ok());
    assert!(qualified(&c, vec![detail.clone(), detail.clone()]).is_err());
    for n in 0..4 {
        let mut bad = detail.clone();
        match n {
            0 => bad.contract.contract_id = 12,
            1 => bad.contract.currency = "EUR".into(),
            2 => bad.contract.security_type = Some(SecurityType::Option),
            _ => {
                bad.valid_exchanges.remove(0);
            }
        }
        assert!(qualified(&c, vec![bad]).is_err());
    }
    let venue = |exchange: &str, kind, listing: &str, service: &str| DepthMarketDataDescription {
        exchange: exchange.into(),
        security_type: Some(kind),
        listing_exchange: listing.into(),
        service_data_type: service.into(),
        ..Default::default()
    };
    let a = venue("A", SecurityType::Stock, "LIST", "Deep2");
    let names = routes(
        &detail,
        vec![
            a.clone(),
            a,
            venue("B", SecurityType::Future, "", "Deep"),
            venue("C", SecurityType::Stock, "OTHER", "Deep"),
            venue("D", SecurityType::Stock, "", "Top"),
            venue("Z", SecurityType::Stock, "", "Deep"),
        ],
    );
    assert_eq!(names, [Arc::from("A"), Arc::from("SMART")]);
}

#[test]
fn corn_ticks_and_value_use_the_same_units_as_the_stream() {
    use ibapi::contracts::{MarketRule, PriceIncrement};
    let price = |s| Price::parse(s).unwrap();
    let c = Contract {
        conid: 7,
        symbol: "ZC".into(),
        currency: "USD".into(),
        exchange: "CBOT".into(),
        product: Product::Future { expiry: 202703 },
        multiplier: price("5000"),
        price_magnifier: 100,
    };
    let mut detail = ContractDetails {
        contract: instrument(&c),
        valid_exchanges: vec!["CBOT".into()],
        price_magnifier: 100,
        contract_month: Some("202703".parse().unwrap()),
        ..Default::default()
    };
    detail.contract.multiplier = Some(5000.);
    detail.contract.last_trade_date_or_contract_month = Some("20270312".parse().unwrap());
    assert!(qualified(&c, vec![detail.clone()]).is_ok());
    for n in 0..4 {
        let mut bad = detail.clone();
        match n {
            0 => bad.price_magnifier = 1,
            1 => bad.contract.multiplier = None,
            2 => bad.contract.multiplier = Some(50.),
            _ => bad.contract_month = Some("202704".parse().unwrap()),
        }
        assert!(qualified(&c, vec![bad]).is_err());
    }
    let rule = || MarketRule {
        market_rule_id: 11,
        price_increments: vec![
            PriceIncrement {
                low_edge: 0.,
                increment: 0.0025,
            },
            PriceIncrement {
                low_edge: 5.,
                increment: 0.005,
            },
        ],
    };
    let grid = route_grid(11, rule(), 100).unwrap();
    assert_eq!(grid.tick(price("449")), price("0.25"));
    assert_eq!(grid.tick(price("500")), price("0.5"));
    assert!(grid.contains(price("449.25")));
    assert!(!grid.contains(price("449.05")));
    assert_eq!(c.notional(price("449"), 1.), 22450.);
    assert!(route_grid(12, rule(), 100).is_err());
    assert!(route_grid(11, rule(), 0).is_err());
    let mut zero = rule();
    zero.market_rule_id = 0;
    assert!(route_grid(0, zero, 1).is_err());
    let mut option = c;
    option.product = Product::Option { expiry: 20270312 };
    detail.contract.security_type = Some(SecurityType::Option);
    assert!(qualified(&option, vec![detail.clone()]).is_ok());
    option.product = Product::Option { expiry: 20270315 };
    assert!(qualified(&option, vec![detail]).is_err());
}

#[test]
fn one_unanswered_or_malformed_read_does_not_mean_a_dead_session() {
    assert_eq!(fault(Error::TimedOut), Fault::Busy);
    assert_eq!(fault(Error::Malformed(String::new())), Fault::Gap);
    for err in [
        Error::NotRunning(String::new()),
        Error::Disconnected,
        Error::ConnectionLost,
        Error::Desktop(local_charts_market::ports::gateway::DesktopFault::Agreement),
    ] {
        assert_eq!(fault(err), Fault::Lost);
    }
}
