//! Synthetic records shared by behavior tests and headless pictures.
use super::*;

pub fn n(raw: &str) -> Number {
    Number::from_str_exact(raw).unwrap()
}

pub fn step_at(kind: Kind, price: &str, amount: &str) -> Step {
    Step {
        fields: Fields {
            kind,
            limit: if kind.limit() {
                price.into()
            } else {
                String::new()
            },
            trigger: if kind.trigger() {
                price.into()
            } else {
                String::new()
            },
            ..Default::default()
        },
        amount: amount.into(),
        percent: true,
    }
}

pub fn draft() -> Draft {
    Draft {
        fields: Fields {
            limit: "121.40".into(),
            ..Default::default()
        },
        amount: "100".into(),
        ..Default::default()
    }
}

pub fn bracket() -> Draft {
    Draft {
        method: Method::Master,
        targets: vec![
            step_at(Kind::Limit, "126.50", "50"),
            step_at(Kind::Limit, "129.00", "30"),
            step_at(Kind::Limit, "132.75", "20"),
        ],
        stops: vec![step_at(Kind::Stop, "117.50", "100")],
        ..draft()
    }
}

pub fn sample() -> Snapshot {
    let now = "2026-12-15T18:42:11Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond();
    let zone = jiff::tz::TimeZone::get("America/Toronto").unwrap();
    let account = Account {
        code: "DEMO".into(),
        name: "Practice".into(),
        currency: "CAD".into(),
        environment: Some(Environment::Paper),
        securities: true,
    };
    let contract = Contract {
        conid: 1,
        symbol: "SAMP".into(),
        exchange: "NASDAQ".into(),
        listing: Listing::Us,
        currency: "USD".into(),
        product: Product::Stock,
        expiry: None,
        last_trade: None,
        multiplier: Number::ONE,
        magnifier: 1,
    };
    let mut choices = vec![];
    for kind in [
        Kind::Limit,
        Kind::Market,
        Kind::Stop,
        Kind::StopLimit,
        Kind::Trail,
        Kind::TrailLimit,
    ] {
        for tif in [Tif::Day, Tif::Gtc, Tif::Ioc] {
            for session in [
                Session::Regular,
                Session::Extended,
                Session::EarlyAndDay,
                Session::AllWeek,
            ] {
                choices.push((kind, tif, session));
            }
        }
    }
    let route = Route {
        name: "SMART".into(),
        bands: vec![Band {
            low: Number::ZERO,
            tick: n("0.01"),
        }]
        .into(),
        choices: choices.into(),
        triggers: vec![Trigger::Default, Trigger::Last].into(),
    };
    let proof = Proof {
        live: true,
        single_stop: true,
        pairs: true,
        early: true,
        ..Default::default()
    };
    let hour = 3_600_000;
    let start = now - 9 * hour / 2 + 18 * 60_000 - 11_000;
    let hours = vec![
        (
            Session::Regular,
            Window {
                start,
                end: start + 13 * hour / 2,
            },
        ),
        (
            Session::Extended,
            Window {
                start: start - 25 * hour / 2,
                end: start + 21 * hour / 2,
            },
        ),
        (
            Session::EarlyAndDay,
            Window {
                start: start - 27 * hour / 2,
                end: start + 21 * hour / 2,
            },
        ),
    ];
    let market = Arc::new(Market {
        contract,
        routes: vec![route].into(),
        hours: hours.into(),
        proof,
        proven_bracket: None,
        as_of: now - hour,
    });
    let level = |price: &str, size: i32, venue: &str| {
        Some(Level {
            price: n(price),
            size: Some(size.into()),
            venue: venue.into(),
            at: now - 800,
            received: now - 700,
        })
    };
    let timed = |v: &str| {
        Some(Timed {
            value: n(v),
            at: now - 1500,
        })
    };
    let quote = Arc::new(Quote {
        conid: 1,
        bid: level("121.42", 300, "NSDQ"),
        ask: level("121.45", 200, "ARCA"),
        last: timed("121.44"),
        change_percent: timed("1.24"),
        shortable: timed("12000"),
        fee_percent: timed("0.25"),
        ..Default::default()
    });
    let position = Position {
        held: n("100"),
        average: Some(n("112.25")),
        pnl: timed("919.00"),
        protected: n("100"),
        reserved: n("100"),
        at: now,
    };
    let identity = Identity {
        account: account.clone(),
        endpoint: "fixture".into(),
        generation: 1,
    };
    let book = Arc::new(Book {
        period: TradingPeriod::Regular,
        identity,
        conid: 1,
        revision: 1,
        position,
        orders: Orders::default(),
        complete_at: now,
        unconfirmed: false,
        exercise_conflict: false,
        journal_ok: true,
    });
    let balances = Arc::new(Balances {
        identity: Some(book.identity.clone()),
        margin_conid: None,
        at: now - 4000,
        buying_power: Some(n("72000")),
        excess: Some(n("42000")),
        available: Some(n("36000")),
        futures_margin: None,
    });
    let samples = (0..100)
        .map(|i| Timed {
            at: now - (100 - i) * 60_000,
            value: Number::new(11600 + i * 5 + i * 17 % 93 - i * 7 % 77, 2),
        })
        .collect();
    let history = Some(Arc::new(History {
        conid: 1,
        period: Period::Today,
        samples,
    }));
    Snapshot {
        state: State::Ready,
        now,
        zone,
        accounts: vec![account].into(),
        header_account: None,
        instant: None,
        market,
        presets: Arc::default(),
        us_listing: None,
        book,
        quote,
        trades: Arc::default(),
        history,
        reply: None,
        balances,
        privacy: false,
        replay: false,
        synthetic: false,
        gap_limit: GapLimit::default(),
    }
}

pub fn accepted(s: &Snapshot, r: Request) -> Preview {
    let row = |now: i32, change: i32| Margin {
        now: Some(now.into()),
        change: Some(change.into()),
        after: Some((now + change).into()),
    };
    let regular = Impact {
        equity: row(50000, -2),
        initial: row(14000, 8200),
        maintenance: row(8000, 6200),
    };
    Preview {
        id: 1,
        requested: s.now - 3000,
        arrived: s.now - 2000,
        decision: Decision::Accepted,
        regular,
        extended: Some(Impact {
            initial: row(15500, 11200),
            ..regular
        }),
        currency: "CAD".into(),
        commission: Some(Money {
            amount: n("1.25"),
            currency: "USD".into(),
        }),
        rate: Some(ExchangeRate {
            from: "USD".into(),
            to: "CAD".into(),
            value: n("1.3852"),
            at: s.now - 4500,
        }),
        warnings: Arc::default(),
        layout: r.layout.clone(),
        maximum_gap: r.exits.gap(),
        request: Arc::new(r),
    }
}

pub fn order(s: &Snapshot, id: i64, role: Role, kind: Kind, price: &str) -> Working {
    let fields = step_at(kind, price, "100").fields;
    Working {
        permanent_id: id,
        plan: Some(1),
        owner: true,
        role,
        group: None,
        side: Side::Sell,
        total: n("100"),
        filled: Number::ZERO,
        terms: fields.terms(&s.market.routes[0]).unwrap(),
        route: "SMART".into(),
        session: Session::Regular,
        tif: Tif::Gtc,
        status: Status::Working,
        proposed: None,
        at: s.now - 500,
    }
}
