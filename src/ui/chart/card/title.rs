//! Preferred title text comes from known listing details and the chart's own
//! label. The symbol info sheet can read these facts even when they are hidden.
use super::{ChartCard, DataSource};
use crate::model::chart::canvas::TitleFormat;
use local_charts_market_core::market::ibkr_listing;

fn venue(text: &str) -> Option<String> {
    let name = text.trim();
    // A routing strategy can have a suffix ("SMART.USD", "AUTO.…").
    // Neither the route nor its qualifier is a primary exchange.
    let route = name.split('.').next().unwrap_or(name).trim();
    (!name.is_empty()
        && !["SMART", "AUTO", "UNKNOWN", "-", "N/A"]
            .iter()
            .any(|value| route.eq_ignore_ascii_case(value)))
    .then(|| name.to_owned())
}

impl ChartCard {
    pub(crate) fn symbol_name(&self, symbol: &str, source: DataSource) -> Option<String> {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                self.listing
                    .as_ref()
                    .filter(|_| source.is_named_by_listing(symbol))
                    .map(|listing| listing.company.trim())
                    .filter(|name| !name.is_empty())
            })
            .or_else(|| source.index(symbol).map(|index| index.name))
            .or_else(|| source.contract(symbol).map(|contract| contract.name))
            .or_else(|| source.crypto_cap(symbol).map(|market| market.name))
            .map(str::to_owned)
    }

    pub(crate) fn symbol_exchange(&self, symbol: &str, source: DataSource) -> Option<String> {
        if let Some(exchange) = self
            .listing
            .as_ref()
            .filter(|_| source.is_named_by_listing(symbol))
            .and_then(|listing| listing.exchange.as_deref())
            .and_then(venue)
        {
            return Some(exchange);
        }
        match source {
            DataSource::Ibkr => ibkr_listing::parse(symbol).and_then(|id| venue(id.exchange)),
            DataSource::Yahoo => local_charts_market_core::market::yahoo_listing::find(symbol)
                .and_then(|id| id.exchange)
                .and_then(venue),
            // Direct exchange feeds are their own venue. Never present an
            // aggregator, data vendor or brokerage as the listing exchange.
            DataSource::Binance
            | DataSource::Coinbase
            | DataSource::Okx
            | DataSource::Kraken
            | DataSource::Bybit
            | DataSource::Bitget
            | DataSource::KuCoin
            | DataSource::BingX
            | DataSource::Gate
            | DataSource::Mexc
            | DataSource::Bitvavo
            | DataSource::Bitstamp
            | DataSource::Hyperliquid
            | DataSource::Moex => Some(source.display_name().into()),
            _ => None,
        }
    }

    pub(super) fn title_text(&self, symbol: &str, source: DataSource) -> String {
        if source.is_prediction_market()
            || source.is_opaque(symbol)
            || source == DataSource::CoinMarketCap
        {
            return self.display_title(symbol, source);
        }
        let format = self.appearance.canvas.status_line.title_format;
        if format == TitleFormat::Symbol {
            return source.display_symbol(symbol);
        }
        let Some(name) = self.symbol_name(symbol, source) else {
            return source.display_symbol(symbol);
        };
        if format == TitleFormat::Name {
            return name;
        }
        let ticker = source.display_symbol(symbol);
        if name.eq_ignore_ascii_case(&ticker) {
            ticker
        } else {
            format!("{ticker} · {name}")
        }
    }
}
