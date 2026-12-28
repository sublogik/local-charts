//! Fiat conversions for chart scales. Raw prices and all trading calculations stay in
//! instrument units. A single dated reference rate applies to the whole visible scale.

use crate::model::portfolio::PortfolioCurrency as Fiat;
use local_charts_market_core::DataSource;
use local_charts_market_core::market::{contract, ibkr_listing, metatrader, yahoo_listing};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

pub const FIAT: [Fiat; 7] = [
    Fiat::Usd,
    Fiat::Eur,
    Fiat::Gbp,
    Fiat::Jpy,
    Fiat::Chf,
    Fiat::Cad,
    Fiat::Vnd,
];
const DAY_MS: i64 = 86_400_000;
const MAX_REFERENCE_DAYS: i64 = 5;

/// Native follows the next market when a chart changes symbols.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DisplayCurrency(pub Option<Fiat>);

impl DisplayCurrency {
    pub fn is_native(&self) -> bool {
        self.0.is_none()
    }

    pub fn request(self, source: DataSource, symbol: &str) -> Option<(Fiat, Fiat)> {
        let to = self.0.filter(|currency| FIAT.contains(currency))?;
        let from = native(source, symbol)?;
        (from != to).then_some((from, to))
    }
}

/// Exact price denomination only. A stablecoin, index point, penny, unit of volume
/// or an unrecognized quote is never treated as a US dollar.
pub fn native(source: DataSource, symbol: &str) -> Option<Fiat> {
    let symbol = symbol.trim();
    if symbol.is_empty()
        || source.open_interest_of(symbol).is_some()
        || source.is_prediction_market()
        || source == DataSource::CoinMarketCap
        || (source != DataSource::CryptoCap && source.is_index(symbol))
    {
        return None;
    }
    if source.contract_kind(symbol) == Some(contract::ContractKind::Future) {
        return future_unit(source, symbol);
    }
    // A number of feeds fall back to USD if a quote cannot be determined. Keep that
    // convention for US stocks only, and require the actual quote on pairs.
    match source {
        DataSource::Ibkr if symbol.contains('@') => {
            let listing = ibkr_listing::parse(symbol)?;
            if listing.kind == ibkr_listing::Kind::Bond {
                return None;
            }
            fiat(listing.currency)
        }
        DataSource::Yahoo if symbol.starts_with('^') => None,
        DataSource::Yahoo if symbol.contains('.') => fiat(yahoo_listing::currency(symbol)?),
        DataSource::Yahoo if symbol.contains('=') => fiat(source.contract(symbol)?.currency),
        DataSource::Yahoo
            if symbol
                .rsplit_once('-')
                .is_some_and(|(_, quote)| quote.len() > 1) =>
        {
            fiat(symbol.rsplit_once('-')?.1)
        }
        DataSource::MetaTrader => fiat(&metatrader::find(symbol)?.currency),
        DataSource::DxFeed if symbol.starts_with('/') => None,
        DataSource::TwelveData | DataSource::DxFeed if symbol.contains(':') => {
            fiat(&source.quote_asset(symbol)?)
        }
        DataSource::CoinGecko
        | DataSource::DexScreener
        | DataSource::CryptoCap
        | DataSource::Ibkr
        | DataSource::Yahoo
        | DataSource::Schwab
        | DataSource::Massive
        | DataSource::Vci
        | DataSource::Alpaca
        | DataSource::Custom
        | DataSource::TwelveData
        | DataSource::DxFeed
        | DataSource::Biquote => fiat(&source.written_currency(symbol)?),
        _ => fiat(&source.quote_asset(symbol)?),
    }
}

fn fiat(code: &str) -> Option<Fiat> {
    Fiat::of_code(code).filter(|currency| FIAT.contains(currency))
}

/// A futures settlement currency can differ from the unit of the quoted price.
/// Check the same catalog as broker sizing, and skip point and fractional-point quotes.
fn future_unit(source: DataSource, symbol: &str) -> Option<Fiat> {
    let specification = match source {
        DataSource::Ibkr | DataSource::Schwab => {
            let ticker = if source == DataSource::Ibkr {
                ibkr_listing::parse(symbol)?.ticker
            } else {
                symbol
            };
            let root = ibkr_listing::future_query(ticker)?.root;
            if source.money_point_value(symbol) <= 0. {
                return None;
            }
            contract::listed_by(DataSource::Yahoo)
                .find(|spec| spec.symbol.strip_suffix("=F") == Some(root))?
        }
        _ => source.contract(symbol)?,
    };
    if specification.in_points
        || specification.steps_per_point.is_some()
        || matches!(
            specification.symbol,
            "ES=F" | "MES=F" | "NQ=F" | "MNQ=F" | "YM=F" | "MYM=F" | "RTY=F" | "M2K=F"
        )
    {
        return None;
    }
    fiat(specification.currency)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conversion {
    pub factor: f64,
    pub day_ms: i64,
}

/// One shared, immutable table delivered by the FX worker. The date is the provider's
/// observation day (not the instant a cached response was read).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    fetched_at: i64,
    entries: [Option<Conversion>; FIAT.len()],
}

impl Rates {
    pub fn is_fresh(self, now: i64) -> bool {
        (0..DAY_MS).contains(&now.saturating_sub(self.fetched_at))
    }

    pub fn new(fetched_at: i64, units_per_usd: impl Iterator<Item = (Fiat, f64, i64)>) -> Self {
        let mut table = Self {
            fetched_at,
            ..Self::default()
        };
        for (currency, factor, day_ms) in units_per_usd {
            if let Some(index) = FIAT.iter().position(|code| *code == currency)
                && currency != Fiat::Usd
                && factor.is_finite()
                && factor > 0.
                && day_ms <= fetched_at
                && day_ms.rem_euclid(DAY_MS) == 0
            {
                table.entries[index] = Some(Conversion { factor, day_ms });
            }
        }
        table
    }

    /// Reuse today's or a recent holiday/weekend fixing for 24 hours after retrieval.
    /// Refuse a failed refresh, a stale date, a future timestamp or a mixed-date cross.
    pub fn conversion(self, from: Fiat, to: Fiat, now: i64) -> Option<Conversion> {
        if from == to || !self.is_fresh(now) {
            return None;
        }
        let lookup = |code: Fiat| -> Option<Conversion> {
            self.entries[FIAT.iter().position(|currency| *currency == code)?]
        };
        let (factor, day_ms) = if from == Fiat::Usd {
            let quote = lookup(to)?;
            (quote.factor, quote.day_ms)
        } else if to == Fiat::Usd {
            let base = lookup(from)?;
            (1. / base.factor, base.day_ms)
        } else {
            let (base, quote) = (lookup(from)?, lookup(to)?);
            if base.day_ms != quote.day_ms {
                return None;
            }
            (quote.factor / base.factor, base.day_ms)
        };
        let days = now.div_euclid(DAY_MS) - day_ms.div_euclid(DAY_MS);
        (factor.is_finite() && factor > 0. && (0..=MAX_REFERENCE_DAYS).contains(&days))
            .then_some(Conversion { factor, day_ms })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DisplayRates {
    #[default]
    Loading,
    Ready(Rates),
    Unavailable,
}
