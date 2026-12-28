//! Asset classification and session helpers for multi-asset REST brokers (Charles Schwab and
//! Massive / Polygon). Pure and allocation-free so `DataSource`, symbol picker routing, URL
//! encoding, and chart grids all agree on every symbol spelling.

use super::bucket::Grid;
use super::source::CURRENCIES;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BrokerAsset {
    Stock,
    Future,
    Index,
    Forex,
    Crypto,
}

fn is_currency(code: &str) -> bool {
    code.len() == 3 && CURRENCIES.contains(&code)
}

fn is_metal_or_fx(pair: &str) -> bool {
    pair.len() == 6
        && pair.bytes().all(|b| b.is_ascii_uppercase())
        && (is_currency(&pair[..3]) || matches!(&pair[..3], "XAU" | "XAG" | "XPT" | "XPD"))
        && is_currency(&pair[3..6])
}

/// Classifies a Charles Schwab Market Data symbol:
/// - `/ES`, `/MES`, `/ZC` -> `Future`
/// - `$SPX`, `$VIX`, `$NDX` -> `Index`
/// - `EUR/USD`, `USD/JPY` -> `Forex`
/// - everything else -> `Stock`
pub fn schwab_asset(symbol: &str) -> BrokerAsset {
    let upper = symbol.trim().to_ascii_uppercase();
    if upper.starts_with('/') && upper.len() > 1 {
        return BrokerAsset::Future;
    }
    if upper.starts_with('$') && upper.len() > 1 {
        return BrokerAsset::Index;
    }
    if let Some((base, quote)) = upper.split_once('/')
        && is_currency(base)
        && is_currency(quote)
    {
        return BrokerAsset::Forex;
    }
    BrokerAsset::Stock
}

/// Classifies a Massive (Polygon.io) ticker:
/// - `I:SPX` -> `Index`
/// - `C:EURUSD` -> `Forex`
/// - `X:BTCUSD` -> `Crypto`
/// - everything else -> `Stock`
pub fn massive_asset(symbol: &str) -> BrokerAsset {
    let upper = symbol.trim().to_ascii_uppercase();
    if upper.starts_with("I:") && upper.len() > 2 {
        BrokerAsset::Index
    } else if upper.starts_with("C:") && upper.len() > 2 {
        BrokerAsset::Forex
    } else if upper.starts_with("X:") && upper.len() > 2 {
        BrokerAsset::Crypto
    } else {
        BrokerAsset::Stock
    }
}

pub fn schwab_grid(symbol: &str) -> Grid {
    let upper = symbol.trim().to_ascii_uppercase();
    match schwab_asset(&upper) {
        BrokerAsset::Future => {
            let root = &upper[1..];
            if ["ZC", "ZW", "ZS", "ZM", "ZL", "ZO", "ZR", "KE"]
                .iter()
                .any(|grain| root.starts_with(grain))
            {
                Grid::Grains
            } else {
                Grid::Globex
            }
        }
        BrokerAsset::Forex => Grid::Forex,
        BrokerAsset::Index if upper == "$VIX" => Grid::CboeFull,
        BrokerAsset::Index | BrokerAsset::Stock => Grid::UsEquities,
        BrokerAsset::Crypto => Grid::Utc,
    }
}

pub fn massive_grid(symbol: &str) -> Grid {
    let upper = symbol.trim().to_ascii_uppercase();
    match massive_asset(&upper) {
        BrokerAsset::Forex => Grid::Forex,
        BrokerAsset::Crypto => Grid::Utc,
        BrokerAsset::Index if upper == "I:VIX" => Grid::CboeFull,
        BrokerAsset::Index | BrokerAsset::Stock => Grid::UsEquities,
        BrokerAsset::Future => Grid::Globex,
    }
}

pub fn schwab_currency(symbol: &str) -> Option<&str> {
    let trimmed = symbol.trim();
    if schwab_asset(trimmed) == BrokerAsset::Forex
        && let Some((_, quote)) = trimmed.split_once('/')
    {
        return Some(quote);
    }
    None
}

pub fn massive_currency(symbol: &str) -> Option<&str> {
    let trimmed = symbol.trim();
    if let Some(rest) = trimmed
        .strip_prefix("C:")
        .or_else(|| trimmed.strip_prefix("c:"))
        && rest.len() == 6
    {
        return Some(&rest[3..6]);
    }
    if let Some(rest) = trimmed
        .strip_prefix("X:")
        .or_else(|| trimmed.strip_prefix("x:"))
    {
        for quote in ["USDT", "USDC", "USD", "EUR", "GBP", "JPY", "BTC", "ETH"] {
            if rest.len() > quote.len()
                && rest[rest.len() - quote.len()..].eq_ignore_ascii_case(quote)
            {
                return Some(&rest[rest.len() - quote.len()..]);
            }
        }
    }
    None
}

pub fn is_valid_fx_pair(pair: &str) -> bool {
    is_metal_or_fx(pair)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_schwab_and_massive_multi_asset_symbols() {
        assert_eq!(schwab_asset("/MES"), BrokerAsset::Future);
        assert_eq!(schwab_asset("/ZC"), BrokerAsset::Future);
        assert_eq!(schwab_asset("$SPX"), BrokerAsset::Index);
        assert_eq!(schwab_asset("EUR/USD"), BrokerAsset::Forex);
        assert_eq!(schwab_asset("BRK.B"), BrokerAsset::Stock);
        assert_eq!(schwab_asset("AAPL"), BrokerAsset::Stock);

        assert_eq!(schwab_grid("/MES"), Grid::Globex);
        assert_eq!(schwab_grid("/ZC"), Grid::Grains);
        assert_eq!(schwab_grid("$VIX"), Grid::CboeFull);
        assert_eq!(schwab_grid("$SPX"), Grid::UsEquities);
        assert_eq!(schwab_grid("EUR/USD"), Grid::Forex);
        assert_eq!(schwab_currency("EUR/USD"), Some("USD"));
        assert_eq!(schwab_currency("USD/JPY"), Some("JPY"));

        assert_eq!(massive_asset("I:SPX"), BrokerAsset::Index);
        assert_eq!(massive_asset("C:EURUSD"), BrokerAsset::Forex);
        assert_eq!(massive_asset("X:BTCUSD"), BrokerAsset::Crypto);
        assert_eq!(massive_asset("SPY"), BrokerAsset::Stock);

        assert_eq!(massive_grid("I:VIX"), Grid::CboeFull);
        assert_eq!(massive_grid("I:SPX"), Grid::UsEquities);
        assert_eq!(massive_grid("C:EURUSD"), Grid::Forex);
        assert_eq!(massive_grid("X:BTCUSD"), Grid::Utc);
        assert_eq!(massive_currency("C:USDJPY"), Some("JPY"));
        assert_eq!(massive_currency("X:BTCUSD"), Some("USD"));

        // Wed 2026-12-23 03:30 ET (08:30 UTC): Globex open, US Equities closed.
        let wed_0330_et =
            crate::market::session::open_ms(crate::calendar::days_from_civil(2026, 12, 23))
                - 6 * 3_600_000;
        assert!(Grid::Globex.is_market_open(wed_0330_et));
        assert!(Grid::Forex.is_market_open(wed_0330_et));
        assert!(Grid::Utc.is_market_open(wed_0330_et));
        assert!(!Grid::UsEquities.is_market_open(wed_0330_et));
    }
}
