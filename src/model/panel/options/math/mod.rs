//! European estimates. Reuse the market core's price and IV solver so an option
//! shown here and in the symbol picker has the same value on the same inputs.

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    Vertical,
    Straddle,
    Strangle,
    IronCondor,
    Calendar,
    RiskReversal,
    Custom,
}

/// Relative strike index, option right and signed contracts. The last calendar
/// leg uses the next listed date. The caller must find each actual contract.
impl Strategy {
    pub const ALL: [Self; 7] = [
        Self::Vertical,
        Self::Straddle,
        Self::Strangle,
        Self::IronCondor,
        Self::Calendar,
        Self::RiskReversal,
        Self::Custom,
    ];

    pub fn legs(self) -> &'static [(isize, Right, i32)] {
        use Right::{Call, Put};
        match self {
            Self::Vertical => &[(0, Call, 1), (1, Call, -1)],
            Self::Straddle => &[(0, Call, 1), (0, Put, 1)],
            Self::Strangle => &[(-1, Put, 1), (1, Call, 1)],
            Self::IronCondor => &[(-2, Put, 1), (-1, Put, -1), (1, Call, -1), (2, Call, 1)],
            Self::Calendar => &[(0, Call, -1), (0, Call, 1)],
            Self::RiskReversal => &[(-1, Put, -1), (1, Call, 1)],
            Self::Custom => &[],
        }
    }
}

#[cfg(test)]
mod tests;
