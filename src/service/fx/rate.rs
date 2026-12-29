//! What a rate is, and how two currencies are crossed through dollars.

use crate::model::portfolio::PortfolioCurrency;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conversion {
    pub rate: f64,
    /// The day (or fetch time) the rate was observed on; older than asked when the market was closed.
    pub observation_ms: i64,
    pub is_cached: bool,
}

pub(super) fn is_btc_or_usd(currency: PortfolioCurrency) -> bool {
    matches!(currency, PortfolioCurrency::Btc | PortfolioCurrency::Usd)
}

/// Whether `fiat_usd` can place `currency`: the dollar and bitcoin need no fiat rate.
pub(super) fn covers(fiat_usd: &HashMap<String, f64>, currency: PortfolioCurrency) -> bool {
    is_btc_or_usd(currency) || fiat_usd.get(currency.code()).is_some_and(usable)
}

fn usable(rate: &f64) -> bool {
    rate.is_finite() && *rate > 0.0
}

/// Units of `to` per unit of `from`, going through dollars. `fiat_usd` holds units per USD for
/// the fiat currencies, `btc_usd` the dollar price of one bitcoin.
pub fn cross_rate(
    from: PortfolioCurrency,
    to: PortfolioCurrency,
    fiat_usd: &HashMap<String, f64>,
    btc_usd: Option<f64>,
) -> Option<f64> {
    // Validate both legs, including older caches, and the result of crossing them.
    let units_per_usd = |currency: PortfolioCurrency| {
        match currency {
            PortfolioCurrency::Usd => Some(1.0),
            PortfolioCurrency::Btc => btc_usd.filter(usable).map(|price| 1.0 / price),
            other => fiat_usd.get(other.code()).copied(),
        }
        .filter(usable)
    };
    let destination = units_per_usd(to)?;
    let rate = if from == PortfolioCurrency::Btc {
        // Keep BTC → USD exactly the quoted price, without a double inversion.
        btc_usd.filter(usable)? * destination
    } else {
        destination / units_per_usd(from)?
    };
    usable(&rate).then_some(rate)
}
