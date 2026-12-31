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
    fn discounted(self) -> Option<(f64, f64)> {
        let prepaid = self.spot * (-self.yield_rate * self.years).exp();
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

    fn priced(self, prepaid: f64, iv: f64) -> Option<option_price::Priced> {
        option_price::black_scholes(self.right, prepaid, self.strike, self.years, iv, self.rate)
    }

    // A deferred option still has a value at zero even though log(S/K)
    // and the usual Greek formulas are undefined there.
    fn mark(self, iv: f64) -> Option<f64> {
        let (prepaid, discounted) = self.discounted()?;
        if self.spot == 0.0 {
            return (iv.is_finite() && iv > 0.0).then_some(match self.right {
                Right::Call => 0.0,
                Right::Put => discounted,
            });
        }
        let price = self.priced(prepaid, iv)?.theoretical;
        price.is_finite().then_some(price.max(0.0))
    }

    pub fn greeks(self, iv: f64) -> Option<Estimate> {
        let prepaid = self.discounted()?.0;
        let priced = self.priced(prepaid, iv)?;
        let width = iv * self.years.sqrt();
        let d1 = ((prepaid / self.strike).ln() + self.rate * self.years) / width + width * 0.5;
        let density = (-0.5 * d1 * d1).exp() / std::f64::consts::TAU.sqrt();
        let price = priced.theoretical.max(0.0);
        let delta = priced.delta * prepaid / self.spot;
        let gamma = density * prepaid / (self.spot * self.spot * width);
        let vega = prepaid * density * self.years.sqrt() / 100.0;
        let rho = (self.spot * delta - price) * self.years / 100.0;
        // Black-Scholes PDE, with the sign for one day passing.
        let theta = (self.rate * price
            - (self.rate - self.yield_rate) * self.spot * delta
            - 0.5 * (iv * self.spot).powi(2) * gamma)
            / 365.0;
        [priced.theoretical, delta, gamma, vega, theta, rho]
            .iter()
            .all(|x| x.is_finite())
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
        let mut min_k = spot;
        let mut max_k = spot;
        for leg in legs {
            if leg.quantity == 0 || !leg.strike.is_finite() || leg.strike <= 0.0 {
                return None;
            }
            min_k = min_k.min(leg.strike);
            max_k = max_k.max(leg.strike);
        }
        let span = (spot * 0.25).max((max_k - min_k) * 0.75).max(1.0);
        let low = (min_k - span).max(0.0);
        let high = max_k + span;
        let steps = 128usize;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let x = low + (high - low) * (i as f64 / steps as f64);
            pts.push((x, payoff(legs, net_ask, multiplier, x)?));
        }
        let mut max_p = f64::NEG_INFINITY;
        let mut min_p = f64::INFINITY;
        for &(_, y) in &pts {
            max_p = max_p.max(y);
            min_p = min_p.min(y);
        }
        let mut breakevens: Vec<f64> = Vec::new();
        for pair in pts.windows(2) {
            let (x1, y1) = pair[0];
            let (x2, y2) = pair[1];
            if y1.abs() < 1e-6 && x1 > 0.0 {
                if breakevens.last().is_none_or(|&p| (p - x1).abs() > 1e-3) {
                    breakevens.push(x1);
                }
            } else if (y1 < 0.0 && y2 > 0.0) || (y1 > 0.0 && y2 < 0.0) {
                let cross = x1 + (x2 - x1) * (-y1) / (y2 - y1);
                if breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-3) {
                    breakevens.push(cross);
                }
            }
        }
        if let Some(&(last_x, last_y)) = pts.last() {
            if last_y.abs() < 1e-6 && last_x > 0.0 {
                if breakevens.last().is_none_or(|&p| (p - last_x).abs() > 1e-3) {
                    breakevens.push(last_x);
                }
            } else if slope_inf.abs() > 1e-9 && last_y * slope_inf < 0.0 {
                let cross = last_x - last_y / slope_inf;
                if cross.is_finite()
                    && cross > last_x
                    && breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-3)
                {
                    breakevens.push(cross);
                }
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

    // Single-expiry piecewise-linear exact analysis.
    let mut knots = vec![0.0_f64];
    for leg in legs {
        if leg.quantity == 0 || !leg.strike.is_finite() || leg.strike <= 0.0 {
            return None;
        }
        knots.push(leg.strike);
    }
    knots.sort_unstable_by(f64::total_cmp);
    knots.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let pts: Vec<(f64, f64)> = knots
        .into_iter()
        .map(|x| Some((x, payoff(legs, net_ask, multiplier, x)?)))
        .collect::<Option<Vec<_>>>()?;

    let mut max_p = pts.iter().map(|(_, y)| *y).fold(f64::NEG_INFINITY, f64::max);
    let mut min_p = pts.iter().map(|(_, y)| *y).fold(f64::INFINITY, f64::min);
    let mut breakevens = Vec::new();
    for pair in pts.windows(2) {
        let (x1, y1) = pair[0];
        let (x2, y2) = pair[1];
        if y1.abs() < 1e-6 && x1 > 0.0 {
            if breakevens.last().is_none_or(|&p: &f64| (p - x1).abs() > 1e-4) {
                breakevens.push(x1);
            }
        } else if (y1 < 0.0 && y2 > 0.0) || (y1 > 0.0 && y2 < 0.0) {
            let cross = x1 + (x2 - x1) * (-y1) / (y2 - y1);
            if breakevens.last().is_none_or(|&p| (p - cross).abs() > 1e-4) {
                breakevens.push(cross);
            }
        }
    }
    if let Some(&(last_x, last_y)) = pts.last() {
        if last_y.abs() < 1e-6 && last_x > 0.0 {
            if breakevens.last().is_none_or(|&p| (p - last_x).abs() > 1e-4) {
                breakevens.push(last_x);
            }
        } else if slope_inf.abs() > 1e-9 && last_y * slope_inf < 0.0 {
            let cross = last_x - last_y / slope_inf;
            if cross.is_finite()
                && cross > last_x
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
    }

    Some(PayoffSummary {
        max_profit: max_p.is_finite().then_some(max_p),
        max_loss: min_p.is_finite().then_some(min_p),
        breakevens,
    })
}

/// Theoretical Black-Scholes T+0 P&L curve at `spot` given each leg's current `(Model, iv, quantity)`.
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
