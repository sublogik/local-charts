//! Symbol grammars for Charles Schwab and Massive (Polygon), extending plain US stock tickers
//! with futures (`/MES`), indices (`$SPX`, `I:SPX`), forex (`EUR/USD`, `C:EURUSD`), and crypto
//! (`X:BTCUSD`).

use super::SymbolGrammar;
use crate::market::broker_asset::{self, BrokerAsset};

pub struct SchwabGrammar;

impl SymbolGrammar for SchwabGrammar {
    fn id(&self, symbol: &str) -> String {
        symbol
            .to_uppercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(".")
    }

    fn display(&self, symbol: &str) -> String {
        self.id(symbol)
    }

    fn base_asset(&self, symbol: &str) -> String {
        let upper = symbol.to_uppercase();
        let token = upper.split(' ').next().unwrap_or_default();
        match broker_asset::schwab_asset(token) {
            BrokerAsset::Future => token.strip_prefix('/').unwrap_or(token).to_owned(),
            BrokerAsset::Forex => token
                .split_once('/')
                .map_or(token, |(base, _)| base)
                .to_owned(),
            BrokerAsset::Index | BrokerAsset::Stock | BrokerAsset::Crypto => token.to_owned(),
        }
    }

    fn quote_asset(&self, symbol: &str) -> Option<String> {
        let upper = symbol.to_uppercase();
        let token = upper.split(' ').next()?;
        if broker_asset::schwab_asset(token) == BrokerAsset::Forex {
            token.split_once('/').map(|(_, quote)| quote.to_owned())
        } else {
            None
        }
    }
}

pub struct MassiveGrammar;

impl SymbolGrammar for MassiveGrammar {
    fn id(&self, symbol: &str) -> String {
        symbol
            .to_uppercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(".")
    }

    fn display(&self, symbol: &str) -> String {
        self.id(symbol)
    }

    fn base_asset(&self, symbol: &str) -> String {
        let upper = symbol.to_uppercase();
        let token = upper.split(' ').next().unwrap_or_default();
        match broker_asset::massive_asset(token) {
            BrokerAsset::Index => token.strip_prefix("I:").unwrap_or(token).to_owned(),
            BrokerAsset::Forex => {
                let pair = token.strip_prefix("C:").unwrap_or(token);
                if pair.len() == 6 {
                    pair[..3].to_owned()
                } else {
                    pair.to_owned()
                }
            }
            BrokerAsset::Crypto => {
                let pair = token.strip_prefix("X:").unwrap_or(token);
                broker_asset::massive_currency(token)
                    .and_then(|quote| pair.strip_suffix(quote))
                    .unwrap_or(pair)
                    .to_owned()
            }
            BrokerAsset::Stock | BrokerAsset::Future => token.to_owned(),
        }
    }

    fn quote_asset(&self, symbol: &str) -> Option<String> {
        let upper = symbol.to_uppercase();
        let token = upper.split(' ').next()?;
        match broker_asset::massive_asset(token) {
            BrokerAsset::Forex | BrokerAsset::Crypto => {
                broker_asset::massive_currency(token).map(str::to_owned)
            }
            BrokerAsset::Stock | BrokerAsset::Index | BrokerAsset::Future => None,
        }
    }
}
