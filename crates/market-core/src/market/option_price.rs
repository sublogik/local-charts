//! What an option is worth by the Black–Scholes model, from the implied volatility a venue quotes
//! for it: a theoretical price and a delta. Neither source sends greeks, so the chain works them
//! out; the model is the usual textbook one and its limits are the ones a trader expects of it:
//! European exercise (a share's option can be exercised early), no dividends, and one fixed
//! interest rate for every date. A contract is out of the model's reach when it lacks a volatility,
//! a price to measure against or any time left.

use super::option::Right;
use super::session;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The interest rate every contract is priced at: an assumption, as the venues name none. Its
/// effect is small on the dates a chain is read for (a point of rate moves a month's call by a
/// few cents on a share of 200).
pub const RISK_FREE_RATE: f64 = 0.04;

const YEAR_MS: f64 = 365.0 * DAY_MS as f64;

/// The model's answer for one contract.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Priced {
    /// The premium of one share of the contract (not multiplied by the contract's size).
    pub theoretical: f64,
    /// How much the premium moves with a dollar of the share: 0 to 1 for a call, -1 to 0 for a put.
    pub delta: f64,
}

const INV_SQRT_2PI: f64 = 0.398_942_280_401_432_7;

/// Standard normal density `φ(x)`, `Φ(x)`, and `Φ(-x)` (Abramowitz and Stegun 26.2.17,
/// within 8e-8), sharing the single exponential and avoiding `1.0 - Φ(x)` cancellation in
/// deep-OTM put tails.
#[inline]
pub fn normal_pdf_cdf_and_neg(x: f64) -> (f64, f64, f64) {
    const B: [f64; 5] = [
        0.319_381_530,
        -0.356_563_782,
        1.781_477_937,
        -1.821_255_978,
        1.330_274_429,
    ];
    let pdf = (-0.5 * x * x).exp() * INV_SQRT_2PI;
    let t = 1.0 / (1.0 + 0.231_641_9 * x.abs());
    let polynomial = t * (B[0] + t * (B[1] + t * (B[2] + t * (B[3] + t * B[4]))));
    let tail = pdf * polynomial;
    if x >= 0.0 {
        (pdf, 1.0 - tail, tail)
    } else {
        (pdf, tail, 1.0 - tail)
    }
}

/// Standard normal density `φ(x)` and cumulative distribution `Φ(x)`.
#[inline]
pub fn normal_pdf_and_cdf(x: f64) -> (f64, f64) {
    let (pdf, cdf, _) = normal_pdf_cdf_and_neg(x);
    (pdf, cdf)
}

/// Prices a contract: `volatility` is a fraction (`0.25` for 25%), `years` the time left and
/// `rate` the continuously compounded interest rate. `None` when any of them leaves nothing to
/// price.
#[inline]
pub fn black_scholes(
    right: Right,
    spot: f64,
    strike: f64,
    years: f64,
    volatility: f64,
    rate: f64,
) -> Option<Priced> {
    let usable = |value: f64| value.is_finite() && value > 0.0;
    if !(usable(spot) && usable(strike) && usable(years) && usable(volatility)) {
        return None;
    }
    let sqrt_t = years.sqrt();
    let spread = volatility * sqrt_t;
    if !spread.is_finite() || spread <= 0.0 {
        return None;
    }
    let d1 = ((spot / strike).ln() + (rate + 0.5 * volatility * volatility) * years) / spread;
    let d2 = d1 - spread;
    let discounted = strike * (-rate * years).exp();
    let (_, n_d1, n_neg_d1) = normal_pdf_cdf_and_neg(d1);
    let (_, n_d2, n_neg_d2) = normal_pdf_cdf_and_neg(d2);
    let (theoretical, delta) = match right {
        Right::Call => (spot * n_d1 - discounted * n_d2, n_d1),
        Right::Put => (
            discounted * n_neg_d2 - spot * n_neg_d1,
            -n_neg_d1,
        ),
    };
    (theoretical.is_finite() && delta.is_finite()).then_some(Priced { theoretical, delta })
}

/// Result of solving implied volatility alongside the converged Black–Scholes terms so callers
/// can compute all Greeks without re-evaluating `sqrt`, `ln`, `exp`, or `normal_cdf`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolvedIv {
    pub iv: f64,
    pub theoretical: f64,
    pub delta: f64,
    pub pdf_d1: f64,
    pub sqrt_t: f64,
    pub width: f64,
}

/// Solves implied volatility and returns the converged Black–Scholes terms in one pass.
pub fn implied_volatility_solved(
    right: Right,
    spot: f64,
    strike: f64,
    years: f64,
    price: f64,
    rate: f64,
) -> Option<SolvedIv> {
    const LOWEST: f64 = 0.001;
    const HIGHEST: f64 = 5.0;
    let usable = |value: f64| value.is_finite() && value > 0.0;
    if !(usable(spot) && usable(strike) && usable(years) && usable(price) && rate.is_finite()) {
        return None;
    }
    let sqrt_t = years.sqrt();
    let rt = rate * years;
    let ln_s_k_plus_rt = (spot / strike).ln() + rt;
    let discounted = strike * (-rt).exp();
    let intrinsic = match right {
        Right::Call => (spot - discounted).max(0.0),
        Right::Put => (discounted - spot).max(0.0),
    };
    if price <= intrinsic {
        return None;
    }

    let eval = |vol: f64| -> (f64, f64, f64, f64) {
        let spread = vol * sqrt_t;
        let d1 = ln_s_k_plus_rt / spread + 0.5 * spread;
        let d2 = d1 - spread;
        let (pdf_d1, n_d1, n_neg_d1) = normal_pdf_cdf_and_neg(d1);
        let (_, n_d2, n_neg_d2) = normal_pdf_cdf_and_neg(d2);
        let (theo, delta) = match right {
            Right::Call => (spot * n_d1 - discounted * n_d2, n_d1),
            Right::Put => (discounted * n_neg_d2 - spot * n_neg_d1, -n_neg_d1),
        };
        (theo, delta, pdf_d1, spread)
    };

    let (mut low, mut high) = (LOWEST, HIGHEST);
    let mut saw_below = false;
    let mut saw_above = false;
    let mut checked_low = false;
    let mut checked_high = false;

    let mut out_of_bounds = |below: bool, above: bool| -> bool {
        if !below && !checked_low {
            checked_low = true;
            if price <= eval(LOWEST).0 {
                return true;
            }
        }
        if !above && !checked_high {
            checked_high = true;
            if price >= eval(HIGHEST).0 {
                return true;
            }
        }
        false
    };

    // Manaster–Koehler / Brenner–Subrahmanyam seed gives 3–4 step Newton convergence.
    let seed = if ln_s_k_plus_rt.abs() < 0.05 {
        (price / spot) * (std::f64::consts::TAU / years).sqrt()
    } else {
        (2.0 * ln_s_k_plus_rt.abs() / years).sqrt()
    };
    let mut vol = if seed.is_finite() {
        seed.clamp(low + 1e-4, high - 1e-4)
    } else {
        0.5 * (low + high)
    };

    let mut prev_abs_diff = f64::INFINITY;
    for iter in 0..48 {
        let (theo, delta, pdf_d1, width) = eval(vol);
        let diff = theo - price;
        let vega = spot * sqrt_t * pdf_d1;
        if diff == 0.0 || (vega > 1e-12 && (diff / vega).abs() <= 1e-7) {
            // Guard IEEE-754 flat plateaus (e.g. short-DTE deep-ITM where bs(4.91) == bs(5.0)):
            // if we haven't seen both sides of `price`, verify price is strictly inside (LOWEST, HIGHEST).
            if out_of_bounds(saw_below, saw_above) {
                return None;
            }
            return Some(SolvedIv {
                iv: vol,
                theoretical: theo,
                delta,
                pdf_d1,
                sqrt_t,
                width,
            });
        }
        if diff < 0.0 {
            low = vol;
            saw_below = true;
        } else {
            high = vol;
            saw_above = true;
        }
        if high - low <= 1e-7 {
            if out_of_bounds(saw_below, saw_above) {
                return None;
            }
            let mid = 0.5 * (low + high);
            let (theo, delta, pdf_d1, width) = eval(mid);
            return Some(SolvedIv {
                iv: mid,
                theoretical: theo,
                delta,
                pdf_d1,
                sqrt_t,
                width,
            });
        }

        let use_newton = iter < 10 && vega > 1e-12 && diff.abs() < prev_abs_diff * 0.9;
        prev_abs_diff = diff.abs();
        let next = if use_newton {
            vol - diff / vega
        } else {
            0.5 * (low + high)
        };
        if next <= LOWEST {
            if out_of_bounds(false, true) {
                return None;
            }
        } else if next >= HIGHEST && out_of_bounds(true, false) {
            return None;
        }
        vol = if next > low && next < high {
            next
        } else {
            0.5 * (low + high)
        };
    }
    if out_of_bounds(saw_below, saw_above) {
        return None;
    }
    let mid = 0.5 * (low + high);
    let (theo, delta, pdf_d1, width) = eval(mid);
    Some(SolvedIv {
        iv: mid,
        theoretical: theo,
        delta,
        pdf_d1,
        sqrt_t,
        width,
    })
}

/// The volatility at which [`black_scholes`] prices the contract at `price`: the implied volatility,
/// as a fraction. `None` when no volatility between 0.1% and 500% gives that price: it is not above
/// what the contract is worth at none, or not below what it is worth at the most, or there is
/// nothing to price.
pub fn implied_volatility(
    right: Right,
    spot: f64,
    strike: f64,
    years: f64,
    price: f64,
    rate: f64,
) -> Option<f64> {
    implied_volatility_solved(right, spot, strike, years, price, rate).map(|s| s.iv)
}

/// The middle of a quote's bid and ask. `None` unless both stand and the bid is above nothing and
/// not above the ask: a crossed quote is a stale one.
pub fn mid_price(bid: Option<f64>, ask: Option<f64>) -> Option<f64> {
    let (bid, ask) = (bid?, ask?);
    (bid.is_finite() && ask.is_finite() && bid > 0.0 && ask >= bid).then(|| (bid + ask) / 2.0)
}

/// When the contracts that expire on `expiry_day` (days since 1970-01-01) stop trading: 16:00 in
/// New York.
pub fn expiry_close_ms(expiry_day: i64) -> i64 {
    let local = expiry_day * DAY_MS + 16 * HOUR_MS;
    // The zone's offset is read at the close itself: a change of clocks is never that day's.
    local - session::eastern_offset_ms(local + 5 * HOUR_MS)
}

/// The New York calendar days from `now_ms` to `expiry_day`: 0 on the day itself. `None` once the
/// close has passed, whatever the date.
pub fn days_to_expiry(expiry_day: i64, now_ms: i64) -> Option<i64> {
    if now_ms >= expiry_close_ms(expiry_day) {
        return None;
    }
    let today = (now_ms + session::eastern_offset_ms(now_ms)).div_euclid(DAY_MS);
    Some((expiry_day - today).max(0))
}

/// The instant the quotes of a contract's market stand for at `now_ms`: now while the regular
/// session is open, else the close of the last session. TradingView counts a contract's time from
/// the same moment (measured on a Sunday: it priced Monday's contracts as of Friday's close), and
/// a price struck at the close is not older for the weekend that follows.
pub fn quoted_at_ms(now_ms: i64) -> i64 {
    if session::is_trading(now_ms) {
        return now_ms;
    }
    let today = (now_ms + session::eastern_offset_ms(now_ms)).div_euclid(DAY_MS);
    // A holiday week and a weekend are never more than ten days.
    (0..=10)
        .map(|back| today - back)
        .filter(|day| session::is_trading_day(*day))
        .map(session::close_ms)
        .find(|close| *close <= now_ms)
        .unwrap_or(now_ms)
}

/// The years from `now_ms` (see [`quoted_at_ms`]) to the close of `expiry_day`, on a 365-day year;
/// 0 once it has passed.
pub fn years_to_expiry(expiry_day: i64, now_ms: i64) -> f64 {
    (expiry_close_ms(expiry_day) - now_ms).max(0) as f64 / YEAR_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::days_from_civil;

    fn priced(right: Right, rate: f64) -> Priced {
        black_scholes(right, 100.0, 100.0, 1.0, 0.2, rate).expect("priced")
    }

    #[test]
    fn it_gives_the_textbook_prices_and_deltas() {
        // Hull, Options, Futures and Other Derivatives: S = K = 100, one year, 20%, 5%.
        let call = priced(Right::Call, 0.05);
        let put = priced(Right::Put, 0.05);
        assert!((call.theoretical - 10.4506).abs() < 1e-3, "{call:?}");
        assert!((put.theoretical - 5.5735).abs() < 1e-3, "{put:?}");
        assert!((call.delta - 0.6368).abs() < 1e-3);
        assert!((put.delta + 0.3632).abs() < 1e-3);
    }

    #[test]
    fn a_call_and_a_put_keep_to_put_call_parity() {
        for (spot, strike, years) in [
            (338.65, 340.0, 0.0075),
            (200.0, 150.0, 0.5),
            (50.0, 80.0, 2.0),
        ] {
            let call = black_scholes(Right::Call, spot, strike, years, 0.3, 0.04).expect("call");
            let put = black_scholes(Right::Put, spot, strike, years, 0.3, 0.04).expect("put");
            let parity = spot - strike * (-0.04_f64 * years).exp();
            assert!((call.theoretical - put.theoretical - parity).abs() < 1e-4);
            assert!((call.delta - put.delta - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_contract_far_in_or_out_of_the_money_tends_to_its_limits() {
        let deep = black_scholes(Right::Call, 300.0, 100.0, 0.05, 0.25, 0.04).expect("deep");
        assert!((deep.delta - 1.0).abs() < 1e-6);
        assert!((deep.theoretical - (300.0 - 100.0 * (-0.04_f64 * 0.05).exp())).abs() < 1e-3);
        let far = black_scholes(Right::Call, 100.0, 300.0, 0.05, 0.25, 0.04).expect("far");
        assert!(far.delta < 1e-6 && far.theoretical < 1e-6);
    }

    #[test]
    fn nothing_is_priced_without_a_volatility_a_price_or_time() {
        let call = |spot: f64, strike: f64, years: f64, volatility: f64| {
            black_scholes(Right::Call, spot, strike, years, volatility, 0.04)
        };
        assert!(call(100.0, 100.0, 1.0, 0.2).is_some());
        assert!(call(100.0, 100.0, 1.0, 0.0).is_none());
        assert!(call(100.0, 100.0, 0.0, 0.2).is_none());
        assert!(call(0.0, 100.0, 1.0, 0.2).is_none());
        assert!(call(100.0, 100.0, 1.0, f64::NAN).is_none());
    }

    #[test]
    fn the_volatility_comes_back_from_the_price_it_made() {
        for right in [Right::Call, Right::Put] {
            for (strike, volatility) in [(180.0, 0.45), (200.0, 0.25), (210.0, 0.12), (250.0, 0.9)]
            {
                let years = 30.0 / 365.0;
                let price = black_scholes(right, 200.0, strike, years, volatility, 0.04)
                    .expect("priced")
                    .theoretical;
                let solved = implied_volatility(right, 200.0, strike, years, price, 0.04);
                // A price that rounds to nothing pins the volatility down only so far.
                if price > 0.01 {
                    let solved = solved.expect("a volatility");
                    assert!(
                        (solved - volatility).abs() < 1e-4,
                        "{right:?} {strike}: {solved}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_volatility_makes_a_price_the_model_cannot_reach() {
        let call = |price: f64, years: f64| {
            implied_volatility(Right::Call, 200.0, 190.0, years, price, 0.04)
        };
        let years = 30.0 / 365.0;
        // Below what the call is worth without any volatility (10 and a little interest).
        assert_eq!(call(9.0, years), None);
        assert_eq!(call(1_000.0, years), None);
        assert_eq!(call(0.0, years), None);
        assert_eq!(call(f64::NAN, years), None);
        assert_eq!(call(12.0, 0.0), None);
        assert_eq!(
            implied_volatility(Right::Put, 200.0, 190.0, years, 0.05, 0.04).map(|v| v < 0.2),
            Some(true)
        );
    }

    #[test]
    fn a_quote_has_a_middle_only_when_it_is_whole_and_uncrossed() {
        assert!((mid_price(Some(2.85), Some(2.95)).expect("a middle") - 2.9).abs() < 1e-9);
        assert!((mid_price(Some(1.63), Some(1.63)).expect("a middle") - 1.63).abs() < 1e-9);
        assert_eq!(mid_price(None, Some(1.0)), None);
        assert_eq!(mid_price(Some(1.0), None), None);
        assert_eq!(mid_price(Some(0.0), Some(0.05)), None);
        assert_eq!(mid_price(Some(0.85), Some(0.80)), None);
        assert_eq!(mid_price(Some(f64::NAN), Some(1.0)), None);
    }

    #[test]
    fn days_to_expiry_counts_new_york_days_and_ends_at_the_close() {
        let day = days_from_civil(2026, 12, 18);
        let close = expiry_close_ms(day);
        assert_eq!(days_to_expiry(day, close - 1), Some(0));
        assert_eq!(days_to_expiry(day, close), None);
        assert_eq!(days_to_expiry(day, close - 5 * DAY_MS), Some(5));
        // Late on the evening before, in New York, is already the day before the close.
        assert_eq!(days_to_expiry(day, close - 17 * HOUR_MS), Some(1));
    }

    #[test]
    fn a_closed_market_is_priced_as_of_its_last_close() {
        let friday = days_from_civil(2026, 12, 11);
        let close = session::close_ms(friday);
        // Open: now. Sunday morning, after hours, and before Monday's open: Friday's close.
        assert_eq!(quoted_at_ms(close - 60_000), close - 60_000);
        for later in [close, close + 17 * HOUR_MS, close + 40 * HOUR_MS] {
            assert_eq!(quoted_at_ms(later), close, "{later}");
        }
        // Monday midday: the session is open again.
        let monday = session::open_ms(friday + 3) + HOUR_MS;
        assert_eq!(quoted_at_ms(monday), monday);
        // Monday's contracts, read on the Sunday, have three days to run, as TradingView counts.
        let sunday = close + 41 * HOUR_MS;
        let years = years_to_expiry(friday + 3, quoted_at_ms(sunday));
        assert!((years * 365.0 - 3.0).abs() < 0.01, "{years}");
    }

    #[test]
    fn newton_iv_matches_reference_bisection_and_rejects_flat_plateaus() {
        let ref_bisect = |right: Right, spot: f64, strike: f64, years: f64, price: f64, rate: f64| {
            let mut lo = 0.001_f64;
            let mut hi = 5.0_f64;
            if price <= black_scholes(right, spot, strike, years, lo, rate)?.theoretical {
                return None;
            }
            if price >= black_scholes(right, spot, strike, years, hi, rate)?.theoretical {
                return None;
            }
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                if black_scholes(right, spot, strike, years, mid, rate)?.theoretical < price {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            Some(0.5 * (lo + hi))
        };

        for right in [Right::Call, Right::Put] {
            for &spot in &[50.0, 200.0, 500.0] {
                for &mult in &[0.65, 0.85, 0.95, 1.0, 1.05, 1.15, 1.45] {
                    let strike = spot * mult;
                    for &years in &[1.0 / 365.0, 7.0 / 365.0, 30.0 / 365.0, 0.5, 1.5] {
                        for &vol in &[0.05, 0.25, 0.75, 2.2] {
                            let bs = black_scholes(right, spot, strike, years, vol, 0.04).unwrap();
                            let expected = ref_bisect(right, spot, strike, years, bs.theoretical, 0.04);
                            let solved = implied_volatility_solved(right, spot, strike, years, bs.theoretical, 0.04);
                            match (expected, solved) {
                                (Some(e), Some(s)) => {
                                    assert!(
                                        (s.iv - e).abs() < 1e-4,
                                        "{right:?} S={spot} K={strike} T={years} V={vol}: got {} vs ref {e}",
                                        s.iv
                                    );
                                    let check = black_scholes(right, spot, strike, years, s.iv, 0.04).unwrap();
                                    assert!((s.delta - check.delta).abs() < 1e-9);
                                    assert!((s.theoretical - check.theoretical).abs() < 1e-9);
                                }
                                (None, None) => {}
                                (e, s) => panic!(
                                    "bound mismatch {right:?} S={spot} K={strike} T={years} V={vol}: ref={e:?} got={s:?}"
                                ),
                            }
                        }
                    }
                }
            }
        }

        // IEEE-754 flat plateau: short-DTE deep-ITM where bs(4.91) == bs(5.0) in f64.
        let ten_min = 10.0 / (365.0 * 24.0 * 60.0);
        let at_max = black_scholes(Right::Call, 500.0, 425.0, ten_min, 5.0, 0.04)
            .unwrap()
            .theoretical;
        assert_eq!(
            implied_volatility_solved(Right::Call, 500.0, 425.0, ten_min, at_max, 0.04),
            None,
            "flat upper plateau at vol=5.0 must return None"
        );
        let at_min = black_scholes(Right::Put, 500.0, 575.0, ten_min, 0.001, 0.04)
            .unwrap()
            .theoretical;
        assert_eq!(
            implied_volatility_solved(Right::Put, 500.0, 575.0, ten_min, at_min, 0.04),
            None,
            "flat lower plateau at vol=0.001 must return None"
        );
    }

    #[test]
    fn a_contract_stops_trading_at_four_in_new_york_and_its_time_runs_out() {
        // 16:00 EST is 21:00 UTC in December and 16:00 EDT is 20:00 UTC in July.
        let december = days_from_civil(2026, 12, 18);
        assert_eq!(expiry_close_ms(december), december * DAY_MS + 21 * HOUR_MS);
        let july = days_from_civil(2026, 7, 17);
        assert_eq!(expiry_close_ms(july), july * DAY_MS + 20 * HOUR_MS);
        let close = expiry_close_ms(december);
        assert!((years_to_expiry(december, close - 365 * DAY_MS) - 1.0).abs() < 1e-12);
        assert_eq!(years_to_expiry(december, close + 1), 0.0);
    }
}
