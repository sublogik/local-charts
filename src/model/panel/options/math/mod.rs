//! European estimates. Reuse the market core's price and IV solver so an option
//! shown here and in the symbol picker has the same value on the same inputs.

use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::market::{option::Right, option_price};

#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub spot: f64,
    pub strike: f64,
    pub right: Right,
    pub years: f64,
    pub rate: f64,
    pub yield_rate: f64,
}

/// Per underlying unit. Theta per calendar day, vega and rho per percentage point.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Full Black-Scholes estimate fields kept for broker/test parity")
)]
pub struct Estimate {
    pub price: f64,
    pub delta: f64,
    pub gamma: f64,
    pub theta: f64,
    pub vega: f64,
    pub rho: f64,
}

impl Model {
    #[inline]
    fn discounted(self) -> Option<(f64, f64)> {
        let prepaid = if self.yield_rate == 0.0 {
            self.spot
        } else {
            self.spot * (-self.yield_rate * self.years).exp()
        };
        let discounted = self.strike * (-self.rate * self.years).exp();
        (self.yield_rate.is_finite()
            && prepaid.is_finite()
            && prepaid >= 0.0
            && discounted.is_finite()
            && discounted > 0.0
            && self.years.is_finite()
            && self.years > 0.0)
            .then_some((prepaid, discounted))
    }

    #[cfg(test)]
    pub fn implied_volatility(self, price: f64) -> Option<f64> {
        option_price::implied_volatility(
            self.right,
            self.discounted()?.0,
            self.strike,
            self.years,
            price,
            self.rate,
        )
    }

    /// Solves implied volatility from `price` and returns `(iv, Estimate)` in one fused pass,
    /// reusing `sqrt(t)`, `ln(S/K)`, `exp(-r*t)`, and the converged `(d1, d2)` normal evaluations.
    pub fn implied_volatility_and_greeks(self, price: f64) -> Option<(f64, Estimate)> {
        if !(self.spot.is_finite()
            && self.spot > 0.0
            && self.strike.is_finite()
            && self.strike > 0.0
            && self.years.is_finite()
            && self.years > 0.0
            && self.rate.is_finite()
            && self.yield_rate.is_finite())
        {
            return None;
        }
        let disc_q = if self.yield_rate == 0.0 {
            1.0
        } else {
            (-self.yield_rate * self.years).exp()
        };
        let prepaid = self.spot * disc_q;
        let solved = option_price::implied_volatility_solved(
            self.right,
            prepaid,
            self.strike,
            self.years,
            price,
            self.rate,
        )?;
        let theo = solved.theoretical.max(0.0);
        let delta = solved.delta * disc_q;
        let gamma = solved.pdf_d1 * disc_q / (self.spot * solved.width);
        let vega = prepaid * solved.pdf_d1 * solved.sqrt_t / 100.0;
        let rho = (self.spot * delta - theo) * self.years / 100.0;
        let theta = (self.rate * theo
            - (self.rate - self.yield_rate) * self.spot * delta
            - 0.5 * (solved.iv * self.spot).powi(2) * gamma)
            / 365.0;
        (solved.theoretical.is_finite()
            && delta.is_finite()
            && gamma.is_finite()
            && vega.is_finite()
            && theta.is_finite()
            && rho.is_finite())
            .then_some((
                solved.iv,
                Estimate {
                    price: theo,
                    delta,
                    gamma,
                    vega,
                    theta,
                    rho,
                },
            ))
    }

    // A deferred option still has a value at zero even though log(S/K)
    // and the usual Greek formulas are undefined there.
    #[inline]
    fn mark(self, iv: f64) -> Option<f64> {
        let (prepaid, discounted) = self.discounted()?;
        if self.spot == 0.0 {
            return (iv.is_finite() && iv > 0.0).then_some(match self.right {
                Right::Call => 0.0,
                Right::Put => discounted,
            });
        }
        let price = option_price::black_scholes(
            self.right,
            prepaid,
            self.strike,
            self.years,
            iv,
            self.rate,
        )?
        .theoretical;
        price.is_finite().then_some(price.max(0.0))
    }

    /// Single-pass Black–Scholes theoretical price and Greeks (eliminates redundant `sqrt`, `ln`,
    /// `exp`, and `normal_cdf` evaluations).
    #[inline]
    pub fn greeks(self, iv: f64) -> Option<Estimate> {
        if !(self.spot.is_finite()
            && self.spot > 0.0
            && self.strike.is_finite()
            && self.strike > 0.0
            && self.years.is_finite()
            && self.years > 0.0
            && iv.is_finite()
            && iv > 0.0
            && self.rate.is_finite()
            && self.yield_rate.is_finite())
        {
            return None;
        }
        let disc_q = if self.yield_rate == 0.0 {
            1.0
        } else {
            (-self.yield_rate * self.years).exp()
        };
        let prepaid = self.spot * disc_q;
        let discounted = self.strike * (-self.rate * self.years).exp();
        if !prepaid.is_finite() || prepaid <= 0.0 || !discounted.is_finite() || discounted <= 0.0 {
            return None;
        }
        let sqrt_t = self.years.sqrt();
        let width = iv * sqrt_t;
        if !width.is_finite() || width <= 0.0 {
            return None;
        }
        let d1 = ((prepaid / self.strike).ln() + self.rate * self.years) / width + 0.5 * width;
        let d2 = d1 - width;
        let (density, n_d1, n_neg_d1) = option_price::normal_pdf_cdf_and_neg(d1);
        let (_, n_d2, n_neg_d2) = option_price::normal_pdf_cdf_and_neg(d2);
        let (theoretical, raw_delta) = match self.right {
            Right::Call => (prepaid * n_d1 - discounted * n_d2, n_d1),
            Right::Put => (discounted * n_neg_d2 - prepaid * n_neg_d1, -n_neg_d1),
        };
        let price = theoretical.max(0.0);
        let delta = raw_delta * disc_q;
        let gamma = density * disc_q / (self.spot * width);
        let vega = prepaid * density * sqrt_t / 100.0;
        let rho = (self.spot * delta - price) * self.years / 100.0;
        // Black-Scholes PDE, with the sign for one day passing.
        let theta = (self.rate * price
            - (self.rate - self.yield_rate) * self.spot * delta
            - 0.5 * (iv * self.spot).powi(2) * gamma)
            / 365.0;
        (theoretical.is_finite()
            && delta.is_finite()
            && gamma.is_finite()
            && vega.is_finite()
            && theta.is_finite()
            && rho.is_finite())
            .then_some(Estimate {
                price,
                delta,
                gamma,
                vega,
                theta,
                rho,
            })
    }
}

/// Precomputed Black–Scholes leg constants for evaluating many spots along a payoff curve
/// without recomputing `sqrt(t)`, `exp(-r*t)`, `exp(-q*t)`, or `iv * sqrt(t)`.
#[derive(Clone, Copy, Debug)]
pub struct PreparedMark {
    right: Right,
    disc_q: f64,
    discounted_strike: f64,
    inv_strike: f64,
    inv_width: f64,
    rt_plus_half_w2_over_w: f64,
    width: f64,
}

impl PreparedMark {
    #[inline]
    pub fn new(model: Model, iv: f64) -> Option<Self> {
        if !(model.strike.is_finite()
            && model.strike > 0.0
            && model.years.is_finite()
            && model.years > 0.0
            && iv.is_finite()
            && iv > 0.0
            && model.rate.is_finite()
            && model.yield_rate.is_finite())
        {
            return None;
        }
        let disc_q = if model.yield_rate == 0.0 {
            1.0
        } else {
            (-model.yield_rate * model.years).exp()
        };
        let discounted_strike = model.strike * (-model.rate * model.years).exp();
        if !disc_q.is_finite() || !discounted_strike.is_finite() || discounted_strike <= 0.0 {
            return None;
        }
        let width = iv * model.years.sqrt();
        if !width.is_finite() || width <= 0.0 {
            return None;
        }
        Some(Self {
            right: model.right,
            disc_q,
            discounted_strike,
            inv_strike: 1.0 / model.strike,
            inv_width: 1.0 / width,
            rt_plus_half_w2_over_w: (model.rate * model.years) / width + 0.5 * width,
            width,
        })
    }

    #[inline]
    pub fn mark_at(self, spot: f64) -> Option<f64> {
        if !spot.is_finite() || spot < 0.0 {
            return None;
        }
        if spot == 0.0 {
            return Some(match self.right {
                Right::Call => 0.0,
                Right::Put => self.discounted_strike,
            });
        }
        let prepaid = spot * self.disc_q;
        let d1 = (prepaid * self.inv_strike).ln() * self.inv_width + self.rt_plus_half_w2_over_w;
        let d2 = d1 - self.width;
        let (_, n_d1, n_neg_d1) = option_price::normal_pdf_cdf_and_neg(d1);
        let (_, n_d2, n_neg_d2) = option_price::normal_pdf_cdf_and_neg(d2);
        let price = match self.right {
            Right::Call => prepaid * n_d1 - self.discounted_strike * n_d2,
            Right::Put => self.discounted_strike * n_neg_d2 - prepaid * n_neg_d1,
        };
        price.is_finite().then_some(price.max(0.0))
    }
}

/// Prepared multi-leg evaluator for fast T+0 or deferred payoff sweeps across many spot prices.
#[derive(Clone, Debug)]
pub struct PreparedPayoff {
    legs: Vec<(f64, Right, i32, Option<PreparedMark>)>,
}

impl PreparedPayoff {
    pub fn from_payoff_legs(legs: &[PayoffLeg]) -> Option<Self> {
        if legs.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(legs.len());
        for leg in legs {
            if leg.quantity == 0 || !leg.strike.is_finite() || leg.strike <= 0.0 {
                return None;
            }
            let mark = match leg.remaining {
                Some((model, iv)) => Some(PreparedMark::new(
                    Model {
                        right: leg.right,
                        strike: leg.strike,
                        ..model
                    },
                    iv,
                )?),
                None => None,
            };
            out.push((leg.strike, leg.right, leg.quantity, mark));
        }
        Some(Self { legs: out })
    }

    pub fn from_t0_legs(legs: &[(Model, f64, i32)]) -> Option<Self> {
        if legs.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(legs.len());
        for &(model, iv, quantity) in legs {
            out.push((
                model.strike,
                model.right,
                quantity,
                Some(PreparedMark::new(model, iv)?),
            ));
        }
        Some(Self { legs: out })
    }

    #[inline]
    pub fn eval(&self, net_entry: f64, multiplier: f64, spot: f64) -> Option<f64> {
        if !spot.is_finite() || spot < 0.0 || multiplier <= 0.0 {
            return None;
        }
        let mut net = -net_entry;
        for &(strike, right, quantity, mark) in &self.legs {
            let value = match mark {
                Some(m) => m.mark_at(spot)?,
                None => intrinsic(right, spot, strike),
            };
            net += value * f64::from(quantity);
        }
        let pnl = net * multiplier;
        pnl.is_finite().then_some(pnl)
    }
}

pub fn intrinsic(right: Right, spot: f64, strike: f64) -> f64 {
    match right {
        Right::Call => (spot - strike).max(0.0),
        Right::Put => (strike - spot).max(0.0),
    }
}

/// The underlying price at which buying one option recovers the premium.
pub fn break_even(right: Right, strike: f64, premium: f64) -> Option<f64> {
    let price = match right {
        Right::Call => strike + premium,
        Right::Put => strike - premium,
    };
    (price.is_finite() && price >= 0.0 && premium >= 0.0 && strike > 0.0).then_some(price)
}

/// A quote for one unit of a strategy. Positive means debit, negative credit.
/// Never add the two bids for a spread with one leg sold.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub bid: f64,
    pub ask: f64,
}

impl Spread {
    pub fn add(self, quantity: i32, bid: f64, ask: f64) -> Option<Self> {
        if quantity == 0 || bid <= 0.0 || ask < bid {
            return None;
        }
        let (sell, buy) = if quantity > 0 { (bid, ask) } else { (ask, bid) };
        let bid = self.bid + f64::from(quantity) * sell;
        let ask = self.ask + f64::from(quantity) * buy;
        (bid.is_finite() && ask.is_finite()).then_some(Self { bid, ask })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PayoffLeg {
    pub strike: f64,
    pub right: Right,
    pub quantity: i32,
    /// At the front expiry a deferred leg still has time value.
    pub remaining: Option<(Model, f64)>,
}

/// P&L at the first expiry including the trade's premium but excluding fees.
/// For a calendar this is a scenario at constant IV, not a promised payoff.
pub fn payoff(legs: &[PayoffLeg], net_ask: f64, multiplier: f64, spot: f64) -> Option<f64> {
    if legs.is_empty() || !spot.is_finite() || spot < 0.0 || multiplier <= 0.0 {
        return None;
    }
    let mut net = -net_ask;
    for leg in legs {
        if leg.quantity == 0 || !leg.strike.is_finite() || leg.strike <= 0.0 {
            return None;
        }
        let value = match leg.remaining {
            Some((model, iv)) => Model {
                spot,
                right: leg.right,
                strike: leg.strike,
                ..model
            }
            .mark(iv)?,
            None => intrinsic(leg.right, spot, leg.strike),
        };
        net += value * f64::from(leg.quantity);
    }
    let pnl = net * multiplier;
    pnl.is_finite().then_some(pnl)
}

/// Risk/reward summary of a multi-leg strategy at the first expiry.
/// `None` for `max_profit` or `max_loss` indicates unbounded upside or downside.
#[derive(Clone, Debug, PartialEq)]
pub struct PayoffSummary {
    pub max_profit: Option<f64>,
    pub max_loss: Option<f64>,
    pub breakevens: Vec<f64>,
}

/// Computes max profit, max loss, and exact breakeven spot prices for `legs`.
pub fn payoff_summary(
    legs: &[PayoffLeg],
    net_ask: f64,
    multiplier: f64,
    spot: f64,
) -> Option<PayoffSummary> {
    if legs.is_empty() || !spot.is_finite() || spot <= 0.0 || multiplier <= 0.0 {
        return None;
    }
    let slope_inf: f64 = legs
        .iter()
        .filter(|l| l.right == Right::Call)
        .map(|l| f64::from(l.quantity) * multiplier)
        .sum();
    let has_deferred = legs.iter().any(|l| l.remaining.is_some());
    if has_deferred {
        let prepared = PreparedPayoff::from_payoff_legs(legs)?;
        let mut min_k = spot;
        let mut max_k = spot;
        for leg in legs {
            min_k = min_k.min(leg.strike);
            max_k = max_k.max(leg.strike);
        }
        let span = (spot * 0.25).max((max_k - min_k) * 0.75).max(1.0);
        let low = (min_k - span).max(0.0);
        let high = max_k + span;
        const STEPS: usize = 128;
        let mut max_p = f64::NEG_INFINITY;
        let mut min_p = f64::INFINITY;
        let mut breakevens: Vec<f64> = Vec::new();
        let mut prev_x = low;
        let mut prev_y = prepared.eval(net_ask, multiplier, prev_x)?;
        max_p = max_p.max(prev_y);
        min_p = min_p.min(prev_y);
        for i in 1..=STEPS {
            let x = low + (high - low) * (i as f64 / STEPS as f64);
            let y = prepared.eval(net_ask, multiplier, x)?;
            max_p = max_p.max(y);
            min_p = min_p.min(y);
            if prev_y.abs() < 1e-6 && prev_x > 0.0 {
                if breakevens.last().is_none_or(|&p| (p - prev_x).abs() > 1e-3) {
                    breakevens.push(prev_x);
                }
            } else if (prev_y < 0.0 && y > 0.0) || (prev_y > 0.0 && y < 0.0) {
                let cross = prev_x + (x - prev_x) * (-prev_y) / (y - prev_y);
                if breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-3) {
                    breakevens.push(cross);
                }
            }
            prev_x = x;
            prev_y = y;
        }
        if prev_y.abs() < 1e-6 && prev_x > 0.0 {
            if breakevens.last().is_none_or(|&p| (p - prev_x).abs() > 1e-3) {
                breakevens.push(prev_x);
            }
        } else if slope_inf.abs() > 1e-9 && prev_y * slope_inf < 0.0 {
            let cross = prev_x - prev_y / slope_inf;
            if cross.is_finite()
                && cross > prev_x
                && breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-3)
            {
                breakevens.push(cross);
            }
        }
        if slope_inf > 1e-9 {
            max_p = f64::INFINITY;
        } else if slope_inf < -1e-9 {
            min_p = f64::NEG_INFINITY;
        }
        breakevens.sort_unstable_by(f64::total_cmp);
        breakevens.dedup_by(|a, b| (*a - *b).abs() <= 1e-3);
        return Some(PayoffSummary {
            max_profit: max_p.is_finite().then_some(max_p),
            max_loss: min_p.is_finite().then_some(min_p),
            breakevens,
        });
    }

    // Single-expiry piecewise-linear exact analysis (stack-allocated for <= 8 legs).
    let mut stack_knots = [0.0_f64; 16];
    let mut knot_len = 1usize;
    let mut overflow_knots: Vec<f64> = Vec::new();
    for leg in legs {
        if leg.quantity == 0 || !leg.strike.is_finite() || leg.strike <= 0.0 {
            return None;
        }
        if overflow_knots.is_empty() && knot_len < stack_knots.len() {
            stack_knots[knot_len] = leg.strike;
            knot_len += 1;
        } else {
            if overflow_knots.is_empty() {
                overflow_knots.extend_from_slice(&stack_knots[..knot_len]);
            }
            overflow_knots.push(leg.strike);
        }
    }
    let knots_slice: &mut [f64] = if overflow_knots.is_empty() {
        &mut stack_knots[..knot_len]
    } else {
        &mut overflow_knots
    };
    knots_slice.sort_unstable_by(f64::total_cmp);
    // In-place dedup
    let mut uniq_len = 0usize;
    for i in 0..knots_slice.len() {
        let v = knots_slice[i];
        if uniq_len == 0 || (v - knots_slice[uniq_len - 1]).abs() >= 1e-9 {
            knots_slice[uniq_len] = v;
            uniq_len += 1;
        }
    }

    let mut max_p = f64::NEG_INFINITY;
    let mut min_p = f64::INFINITY;
    let mut breakevens = Vec::with_capacity(2);
    let mut prev_x = knots_slice[0];
    let mut prev_y = payoff(legs, net_ask, multiplier, prev_x)?;
    max_p = max_p.max(prev_y);
    min_p = min_p.min(prev_y);
    for &x in &knots_slice[1..uniq_len] {
        let y = payoff(legs, net_ask, multiplier, x)?;
        max_p = max_p.max(y);
        min_p = min_p.min(y);
        if prev_y.abs() < 1e-6 && prev_x > 0.0 {
            if breakevens.last().is_none_or(|&p: &f64| (p - prev_x).abs() > 1e-4) {
                breakevens.push(prev_x);
            }
        } else if (prev_y < 0.0 && y > 0.0) || (prev_y > 0.0 && y < 0.0) {
            let cross = prev_x + (x - prev_x) * (-prev_y) / (y - prev_y);
            if breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-4) {
                breakevens.push(cross);
            }
        }
        prev_x = x;
        prev_y = y;
    }
    if prev_y.abs() < 1e-6 && prev_x > 0.0 {
        if breakevens.last().is_none_or(|&p| (p - prev_x).abs() > 1e-4) {
            breakevens.push(prev_x);
        }
    } else if slope_inf.abs() > 1e-9 && prev_y * slope_inf < 0.0 {
        let cross = prev_x - prev_y / slope_inf;
        if cross.is_finite()
            && cross > prev_x
            && breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-4)
        {
            breakevens.push(cross);
        }
    }
    if slope_inf > 1e-9 {
        max_p = f64::INFINITY;
    } else if slope_inf < -1e-9 {
        min_p = f64::NEG_INFINITY;
    }

    Some(PayoffSummary {
        max_profit: max_p.is_finite().then_some(max_p),
        max_loss: min_p.is_finite().then_some(min_p),
        breakevens,
    })
}

/// Theoretical Black-Scholes T+0 P&L curve at `spot` given each leg's current `(Model, iv, quantity)`.
#[cfg(test)]
pub fn payoff_t0(
    legs: &[(Model, f64, i32)],
    net_entry: f64,
    multiplier: f64,
    spot: f64,
) -> Option<f64> {
    if legs.is_empty() || !spot.is_finite() || spot < 0.0 || multiplier <= 0.0 {
        return None;
    }
    let mut net = -net_entry;
    for &(model, iv, quantity) in legs {
        let mark = Model { spot, ..model }.mark(iv)?;
        net += mark * f64::from(quantity);
    }
    let pnl = net * multiplier;
    pnl.is_finite().then_some(pnl)
}

/// Standard normal cumulative distribution function `Φ(z)` (Abramowitz & Stegun 7.1.26,
/// max absolute error `< 1.5e-7`).
pub fn normal_cdf(z: f64) -> f64 {
    if z.is_nan() {
        return f64::NAN;
    }
    if !z.is_finite() {
        return if z.is_sign_positive() { 1.0 } else { 0.0 };
    }
    let sign = if z < 0.0 { -1.0 } else { 1.0 };
    let x = z.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let poly = ((((1.061_405_429 * t - 1.453_152_027) * t + 1.421_413_741) * t - 0.284_496_736)
        * t
        + 0.254_829_592)
        * t;
    let erf = 1.0 - poly * (-x * x).exp();
    (0.5 * (1.0 + sign * erf)).clamp(0.0, 1.0)
}

/// Standard US monthly equity options expire on the third Friday of the month (days 15–21).
/// Any other expiration date is a weekly (or non-standard) expiration.
pub fn is_weekly_expiry(day: i64) -> bool {
    let (_, _, dom) = civil_from_days(day);
    // 1970-01-01 (day 0) was a Thursday (4); Friday is 5.
    let weekday = (day + 4).rem_euclid(7);
    let is_third_friday = weekday == 5 && (15..=21).contains(&dom);
    !is_third_friday
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    Vertical,
    Straddle,
    Strangle,
    IronCondor,
    Butterfly,
    Calendar,
    RiskReversal,
    Custom,
}

/// Relative strike index, option right and signed contracts. The last calendar
/// leg uses the next listed date. The caller must find each actual contract.
impl Strategy {
    pub const ALL: [Self; 8] = [
        Self::Vertical,
        Self::Straddle,
        Self::Strangle,
        Self::IronCondor,
        Self::Butterfly,
        Self::Calendar,
        Self::RiskReversal,
        Self::Custom,
    ];

    /// Compact 1-click presets displayed directly in the Strategy Builder drawer.
    pub const QUICK: [Self; 5] = [
        Self::Vertical,
        Self::Straddle,
        Self::Strangle,
        Self::IronCondor,
        Self::Butterfly,
    ];

    pub fn legs(self) -> &'static [(isize, Right, i32)] {
        use Right::{Call, Put};
        match self {
            Self::Vertical => &[(0, Call, 1), (1, Call, -1)],
            Self::Straddle => &[(0, Call, 1), (0, Put, 1)],
            Self::Strangle => &[(-1, Put, 1), (1, Call, 1)],
            Self::IronCondor => &[(-2, Put, 1), (-1, Put, -1), (1, Call, -1), (2, Call, 1)],
            Self::Butterfly => &[(-1, Call, 1), (0, Call, -2), (1, Call, 1)],
            Self::Calendar => &[(0, Call, -1), (0, Call, 1)],
            Self::RiskReversal => &[(-1, Put, -1), (1, Call, 1)],
            Self::Custom => &[],
        }
    }
}

#[cfg(test)]
mod tests;
