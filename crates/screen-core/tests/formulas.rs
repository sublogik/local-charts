use local_charts_screen_core::{Factor::*, Inputs, Quote, Statement, growth};

#[test]
fn losses_missing_data_and_bad_denominators_stay_unrankable() {
    let mut inputs = Inputs::default();
    for factor in local_charts_screen_core::Factor::ALL {
        assert!(inputs.value(*factor).is_nan());
    }
    inputs.quote.last = Some(20.);
    inputs.current.shares = Some(100.);
    inputs.current.dividends_paid = Some(1.);
    for base in [0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        inputs.current.diluted_eps = Some(base);
        inputs.current.equity = Some(base);
        inputs.current.revenue = Some(base);
        inputs.current.net_income = Some(base);
        inputs.current.operating_cash_flow = Some(base);
        inputs.quote.previous_close = Some(base);
        inputs.quote.open = Some(10.);
        assert_eq!(growth(1., base), None);
        for factor in [
            PriceToEarnings,
            PriceToBook,
            PriceToSales,
            PriceToCashFlow,
            PayoutRatio,
            Change,
            Gap,
        ] {
            assert!(inputs.value(factor).is_nan(), "{factor:?} with {base}");
        }
    }
    inputs.current.diluted_eps = Some(1e-50);
    assert!(inputs.value(PriceToEarnings).is_nan());
    inputs.quote.dividends_per_share = Some(0.);
    inputs.quote.volume = Some(0.);
    assert_eq!(inputs.value(DividendYield), 0.);
    assert_eq!(inputs.value(DollarVolume), 0.);
    assert_eq!(growth(0., 1.), Some(-100.));
    assert_eq!(growth(-1., 2.), Some(-150.));
}

#[test]
fn formulas_match_direct_arithmetic() {
    let mut state = 73u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state % 10000 + 1) as f64
    };
    for _ in 0..1000 {
        let [
            price,
            shares,
            eps,
            sales,
            equity,
            assets,
            cash,
            dividends,
            paid,
            income,
            previous,
            volume,
            open,
            average,
            old_sales,
            old_income,
            old_eps,
            old_equity,
            old_assets,
            pre,
            post,
            low,
        ] = std::array::from_fn(|_| next());
        let [gross, operating, ebitda, free] = std::array::from_fn(|_| next() - 5000.);
        let anchors = std::array::from_fn(|_| Some(next()));
        let inputs = Inputs {
            quote: Quote {
                last: Some(price),
                previous_close: Some(previous),
                open: Some(open),
                high: Some(low + 3.),
                low: Some(low),
                volume: Some(volume),
                average_volume: Some(average),
                pre_market: Some(pre),
                after_hours: Some(post),
                dividends_per_share: Some(dividends),
                anchors,
                previous_year_close: Some(old_sales),
            },
            current: Statement {
                shares: Some(shares),
                diluted_eps: Some(eps),
                revenue: Some(sales),
                equity: Some(equity),
                assets: Some(assets),
                gross_profit: Some(gross),
                operating_income: Some(operating),
                net_income: Some(income),
                ebitda: Some(ebitda),
                operating_cash_flow: Some(cash),
                free_cash_flow: Some(free),
                dividends_paid: Some(paid),
            },
            year_ago: Statement {
                revenue: Some(old_sales),
                net_income: Some(old_income),
                diluted_eps: Some(old_eps),
                equity: Some(old_equity),
                assets: Some(old_assets),
                ..Statement::default()
            },
        };
        let cap = price * shares;
        let check = |factor, expected: f64| {
            let value = inputs.value(factor);
            assert!(
                (value - expected as f32).abs() <= 1e-5 * value.abs().max(1.),
                "{factor:?}: {value} vs {expected}"
            );
        };
        for (factor, expected) in [
            (MarketCap, cap),
            (PriceToEarnings, price / eps),
            (PriceToBook, cap / equity),
            (PriceToSales, cap / sales),
            (PriceToCashFlow, cap / cash),
            (DividendYield, 100. * dividends / price),
            (PayoutRatio, 100. * paid / income),
            (RevenueGrowth, 100. * sales / old_sales - 100.),
            (EarningsGrowth, 100. * income / old_income - 100.),
            (EpsGrowth, 100. * eps / old_eps - 100.),
            (GrossMargin, 100. * gross / sales),
            (OperatingMargin, 100. * operating / sales),
            (NetMargin, 100. * income / sales),
            (EbitdaMargin, 100. * ebitda / sales),
            (FreeCashFlowMargin, 100. * free / sales),
            (ReturnOnEquity, 200. * income / (equity + old_equity)),
            (ReturnOnAssets, 200. * income / (assets + old_assets)),
            (EarningsYield, 100. * eps / price),
            (FreeCashFlowYield, 100. * free / cap),
            (DollarVolume, price * volume),
            (RelativeVolume, volume / average),
            (Change, 100. * price / previous - 100.),
            (Gap, 100. * open / previous - 100.),
            (PreChange, 100. * pre / previous - 100.),
            (PostChange, 100. * post / price - 100.),
            (Range, 300. / low),
            (YearToDate, 100. * price / old_sales - 100.),
        ] {
            check(factor, expected);
        }
        for (factor, base) in [
            Return1Week,
            Return1Month,
            Return3Month,
            Return6Month,
            Return1Year,
            Return3Year,
            Return5Year,
        ]
        .into_iter()
        .zip(anchors)
        {
            check(factor, 100. * price / base.unwrap() - 100.);
        }
    }
}

#[test]
fn invalid_inputs_do_not_silently_become_zero() {
    let mut x = Inputs::default();
    x.quote.last = Some(10.);
    x.quote.open = Some(0.);
    x.quote.previous_close = Some(5.);
    x.quote.low = Some(7.);
    x.quote.high = Some(5.);
    x.quote.volume = Some(-1.);
    x.quote.average_volume = Some(0.);
    x.quote.dividends_per_share = Some(-1.);
    x.current.shares = Some(-10.);
    x.current.dividends_paid = Some(-10.);
    x.current.net_income = Some(1.);
    x.current.revenue = Some(-1.);
    x.current.equity = Some(10.);
    for factor in [
        Gap,
        Range,
        Volume,
        DollarVolume,
        RelativeVolume,
        DividendYield,
        MarketCap,
        PriceToBook,
        PayoutRatio,
        NetMargin,
        ReturnOnEquity,
    ] {
        assert!(x.value(factor).is_nan(), "{factor:?}");
    }
    x.quote.volume = Some(1.);
    assert!(x.value(RelativeVolume).is_nan());
    assert_eq!(x.value(Change), 100.);
    assert_eq!(growth(f64::INFINITY, 10.), None);
}
