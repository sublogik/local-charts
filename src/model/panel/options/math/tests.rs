use super::*;
use Right::{Call, Put};

fn vanilla(right: Right) -> Model {
    Model {
        spot: 100.,
        strike: 100.,
        right,
        years: 1.,
        rate: 0.05,
        yield_rate: 0.,
    }
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.00002, "{a} != {b}");
}

#[test]
fn known_black_scholes_values_in_traders_units() {
    for (right, price, delta, theta, rho) in [
        (Call, 10.450584, 0.636831, -0.017573, 0.532325),
        (Put, 5.573526, -0.363169, -0.004542, -0.418905),
    ] {
        let model = vanilla(right);
        let result = model.greeks(0.2).unwrap();
        near(result.price, price);
        near(result.delta, delta);
        near(result.theta, theta);
        near(result.rho, rho);
        near(result.gamma, 0.018762);
        near(result.vega, 0.375240);
        near(model.implied_volatility(price).unwrap(), 0.2);
    }
}

#[test]
fn dividends_negative_rates_and_put_call_parity() {
    for rate in [-0.02, 0., 0.05] {
        let model = Model {
            rate,
            yield_rate: 0.02,
            ..vanilla(Call)
        };
        let call = model.greeks(0.2).unwrap();
        let put = Model {
            right: Put,
            ..model
        }
        .greeks(0.2)
        .unwrap();
        near(
            call.price - put.price,
            100. * ((-0.02f64).exp() - (-rate).exp()),
        );
        near(call.delta - put.delta, (-0.02f64).exp());
        if rate == 0.05 {
            near(call.price, 9.227006);
            near(call.delta, 0.586851);
            near(call.gamma, 0.018951);
            near(call.vega, 0.379012);
        }
    }
}

#[test]
fn expiry_impossible_premiums_and_non_finite_inputs_give_no_estimate() {
    let model = vanilla(Call);
    for price in [0., 3., 100., f64::NAN, f64::INFINITY] {
        assert!(model.implied_volatility(price).is_none());
    }
    for invalid in [0., -1., f64::INFINITY, f64::NAN] {
        for bad in [
            Model {
                years: invalid,
                ..model
            },
            Model {
                spot: invalid,
                ..model
            },
            Model {
                strike: invalid,
                ..model
            },
        ] {
            assert!(bad.greeks(0.2).is_none());
            assert!(bad.implied_volatility(5.).is_none());
        }
        assert!(model.greeks(invalid).is_none());
    }
    assert!(
        Model {
            rate: f64::NAN,
            ..model
        }
        .greeks(0.2)
        .is_none()
    );
    assert!(
        Model {
            yield_rate: f64::INFINITY,
            ..model
        }
        .implied_volatility(5.)
        .is_none()
    );
}

#[test]
fn spread_reverses_the_short_side_and_keeps_a_credit_negative() {
    let credit = Spread::default()
        .add(-2, 4., 4.25)
        .unwrap()
        .add(1, 2., 2.5)
        .unwrap();
    assert_eq!(
        credit,
        Spread {
            bid: -6.5,
            ask: -5.5
        }
    );
    for (qty, bid, ask) in [
        (0, 1., 2.),
        (1, 0., 0.1),
        (1, 2., 1.),
        (1, f64::NAN, 2.),
        (1, 1., f64::INFINITY),
    ] {
        assert_eq!(credit.add(qty, bid, ask), None);
    }
}

fn sample(strategy: Strategy) -> Vec<PayoffLeg> {
    strategy
        .legs()
        .iter()
        .map(|&(offset, right, quantity)| PayoffLeg {
            strike: 100. + 5. * offset as f64,
            right,
            quantity,
            remaining: None,
        })
        .collect()
}

#[test]
fn expiry_payoffs_at_wings_body_and_break_evens() {
    assert_eq!(break_even(Call, 100., 3.), Some(103.));
    assert_eq!(break_even(Put, 100., 3.), Some(97.));
    assert_eq!(break_even(Put, 2., 3.), None);
    assert_eq!(break_even(Call, 2., -1.), None);
    for (strategy, premium, expected) in [
        (Strategy::Vertical, 2., [-200., -200., 300.]),
        (Strategy::Straddle, 6., [400., -600., 400.]),
        (Strategy::Strangle, 4., [100., -400., 100.]),
        (Strategy::IronCondor, -2., [-300., 200., -300.]),
        (Strategy::RiskReversal, 1., [-600., -100., 400.]),
    ] {
        let legs = sample(strategy);
        for (spot, pnl) in [90., 100., 110.].into_iter().zip(expected) {
            assert_eq!(
                payoff(&legs, premium, 100., spot),
                Some(pnl),
                "{strategy:?}"
            );
        }
    }
    let legs = sample(Strategy::IronCondor);
    for spot in [93., 107.] {
        assert_eq!(payoff(&legs, -2., 100., spot), Some(0.));
    }
    for bad in [f64::NAN, f64::INFINITY, -1.] {
        assert_eq!(payoff(&legs, -2., 100., bad), None);
        let mut invalid = legs.clone();
        invalid[0].strike = bad;
        assert_eq!(payoff(&invalid, -2., 100., 100.), None);
    }
    let mut invalid = legs.clone();
    invalid[0].quantity = 0;
    assert_eq!(payoff(&invalid, -2., 100., 100.), None);
    assert_eq!(payoff(&legs, -2., 0., 100.), None);
    assert_eq!(payoff(&[], 0., 100., 100.), None);
}

#[test]
fn calendar_marks_the_back_leg_at_the_first_expiry() {
    let mut calendar = sample(Strategy::Calendar);
    calendar[1].remaining = Some((vanilla(Call), 0.2));
    near(payoff(&calendar, 5., 1., 100.).unwrap(), 5.450584);
    assert_eq!(payoff(&calendar, 5., 1., 0.), Some(-5.));
    for leg in &mut calendar {
        leg.right = Put;
    }
    near(
        payoff(&calendar, 5., 1., 0.).unwrap(),
        -100. - 5. + 100. * (-0.05_f64).exp(),
    );
    assert_eq!(payoff(&calendar, 5., 1., -1.), None);
    for invalid in [0., -1., f64::NAN, f64::INFINITY] {
        calendar[1].remaining = Some((vanilla(Put), invalid));
        assert_eq!(payoff(&calendar, 5., 1., 0.), None);
        calendar[1].remaining = Some((
            Model {
                years: invalid,
                ..vanilla(Put)
            },
            0.2,
        ));
        assert_eq!(payoff(&calendar, 5., 1., 0.), None);
    }
    for leg in &mut calendar {
        leg.right = Call;
    }
    for rate in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        calendar[1].remaining = Some((
            Model {
                yield_rate: rate,
                ..vanilla(Call)
            },
            0.2,
        ));
        assert_eq!(payoff(&calendar, 5., 1., 0.), None);
        calendar[1].remaining = Some((
            Model {
                rate,
                ..vanilla(Call)
            },
            0.2,
        ));
        assert_eq!(payoff(&calendar, 5., 1., 0.), None);
    }
    calendar[1].remaining = Some((vanilla(Call), f64::NAN));
    assert_eq!(payoff(&calendar, 5., 1., 100.), None);
}

#[test]
fn non_atm_prices_and_greeks_match_independent_normal_integrals() {
    // Reference values use erfc for the normal integral. Include a negative
    // rate, a dividend yield and a tight one-day expiry on a high index.
    for (right, spot, strike, years, rate, yield_rate, iv, reference) in [
        (
            Call,
            102.,
            96.,
            0.4,
            0.031,
            0.017,
            0.26,
            [
                10.184515467,
                0.681494572,
                0.021003185,
                -0.022036530,
                0.227257824,
                0.237311724,
            ],
        ),
        (
            Put,
            180.,
            190.,
            2.2,
            -0.01,
            0.014,
            0.25,
            [
                38.068105836,
                -0.524530070,
                0.005765214,
                -0.023243643,
                1.027361081,
                -2.914637405,
            ],
        ),
        (
            Put,
            6050.,
            6075.,
            1. / 365.,
            0.05,
            0.005,
            0.165,
            [
                35.213259427,
                -0.676831401,
                0.006872043,
                -8.871172713,
                1.137071333,
                -0.113151870,
            ],
        ),
    ] {
        let model = Model {
            right,
            spot,
            strike,
            years,
            rate,
            yield_rate,
        };
        let g = model.greeks(iv).unwrap();
        // The market core's normal CDF is accurate to 8e-8. Each discounted
        // notional in the price multiplies that bound.
        assert!((g.price - reference[0]).abs() < 1e-7 * (spot + strike));
        for (actual, expected) in [g.delta, g.gamma, g.theta, g.vega, g.rho]
            .into_iter()
            .zip(&reference[1..])
        {
            near(actual, *expected);
        }
        near(model.implied_volatility(reference[0]).unwrap(), iv);
    }
}
