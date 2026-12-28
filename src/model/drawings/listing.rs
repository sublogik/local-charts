//! A stricter identity for projecting drawings between stock feeds. Never
//! change market keys elsewhere: quotes, history, alerts and saved drawings
//! belong to the original provider. This only compares two of those keys.
use local_charts_market_core::{DataSource, InstrumentId, market::well_known};
use std::collections::HashMap;

/// The domestic US share IDs used by the equity feeds. IBKR SMART USD stock
/// hits have a plain ticker. Its qualified, non-US and non-stock contracts
/// carry extra fields and must never be reduced to their display ticker.
/// Don't translate dots, hyphens or class suffixes across providers.
fn equity(key: &str) -> Option<(&str, &str)> {
    let (slug, ticker) = key.split_once(':')?;
    if !(1..=5).contains(&ticker.len()) || !ticker.bytes().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    let source = match slug {
        "YAHOO" => DataSource::Yahoo,
        "IBKR" => DataSource::Ibkr,
        "ALPACA" => DataSource::Alpaca,
        "SCHWAB" => DataSource::Schwab,
        "MASSIVE" => DataSource::Massive,
        _ => return None,
    };
    source.is_us_stock(ticker).then_some((slug, ticker))
}

/// Used by clipboard code without a live workspace. A plain ticker on its
/// own is not proof of a US listing.
pub(crate) fn same_listing(a: &InstrumentId, b: &InstrumentId) -> bool {
    a.is_same_market(b) || EquityListings::default().matches(&a.key(), &b.key())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Venue {
    Nasdaq,
    Nyse,
    American,
    Arca,
    AmericanOrArca,
    Bats,
    Iex,
    Conflict,
}

/// Session evidence from the chart headers. No requests, disk writes or
/// account details. A contradictory listing disables matching that ticker.
#[derive(Default)]
pub(crate) struct EquityListings {
    venues: HashMap<String, Venue>,
    revision: u64,
}

impl EquityListings {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn observe(&mut self, key: &str, exchange: &str) {
        let Some((slug, ticker)) = equity(key) else {
            return;
        };
        let venue = match exchange {
            "NASDAQ" | "ISLAND" => Venue::Nasdaq,
            "NYSE" => Venue::Nyse,
            // Yahoo and Alpaca intentionally display both NYSE American
            // and NYSE Arca as AMEX. Keep exact venue evidence when we get it.
            "AMEX" if matches!(slug, "YAHOO" | "ALPACA") => Venue::AmericanOrArca,
            "NYSE American" | "AMEX" => Venue::American,
            "NYSE Arca" | "ARCA" | "NYSEARCA" => Venue::Arca,
            "Cboe BZX" | "BATS" | "BZX" => Venue::Bats,
            "IEX" => Venue::Iex,
            "" => return,
            _ => Venue::Conflict,
        };
        let old = self.venues.get(ticker).copied();
        let next = match (old, venue) {
            (None, v) => v,
            (Some(previous), current) if previous == current => previous,
            (Some(Venue::AmericanOrArca), v @ (Venue::American | Venue::Arca))
            | (Some(v @ (Venue::American | Venue::Arca)), Venue::AmericanOrArca) => v,
            _ => Venue::Conflict,
        };
        if old == Some(next) {
            return;
        }
        self.venues.insert(ticker.to_owned(), next);
        self.revision += 1;
    }

    /// Check the ticker once per chart, then compare it to the stored rows.
    pub(crate) fn verified<'a>(&self, key: &'a str) -> Option<Verified<'a>> {
        let (slug, ticker) = equity(key)?;
        match self.venues.get(ticker) {
            Some(Venue::Conflict) => None,
            None if well_known::company(ticker).is_none() => None,
            _ => Some(Verified { slug, ticker }),
        }
    }

    pub(crate) fn matches(&self, a: &str, b: &str) -> bool {
        a == b
            || self
                .verified(a)
                .is_some_and(|verified| verified.other_feed(b))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Verified<'a> {
    slug: &'a str,
    ticker: &'a str,
}

impl Verified<'_> {
    pub(crate) fn other_feed(self, key: &str) -> bool {
        // Most shared drawings are of other stocks. Reject those before any
        // provider-specific market classification.
        key.split_once(':').is_some_and(|(slug, symbol)| {
            symbol == self.ticker && slug != self.slug && equity(key).is_some()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domestic_smart_stock_keys_match_public_feeds_but_lookalikes_do_not() {
        for ticker in ["AMD", "NVDA", "SPY"] {
            let ib = InstrumentId::new(DataSource::Ibkr, ticker);
            for source in [
                DataSource::Yahoo,
                DataSource::Schwab,
                DataSource::Alpaca,
                DataSource::Massive,
            ] {
                let other = InstrumentId::new(source, ticker);
                assert!(same_listing(&ib, &other));
                assert!(same_listing(&other, &ib));
            }
        }
        let book = EquityListings::default();
        for key in [
            "IBKR:AMD@TSE.CAD.123",
            "IBKR:AMD@LSE.USD.123",
            "IBKR:AMD@SMART.USD.CFD.321",
            "IBKR:AMD@NASDAQ.USD.123",
            "IBKR:AMD.B",
            "YAHOO:AMD.TO",
            "YAHOO:AMD-A",
            "IBKR:NVDA",
            "BINANCE:AMD",
            "CUSTOM:AMD",
            "MASSIVE:I:AMD",
            "SCHWAB:/AMD",
            "IBKR:AMD260119C00100000",
            "FORMULA:AMD",
            "IBKR:AMD=F",
        ] {
            assert!(!book.matches("YAHOO:AMD", key), "{key}");
            assert!(book.matches(key, key));
        }
        for ticker in [
            "BRK.B", "BRK-B", "AMD.TO", "SPX=F", "000660", "ZZZZZ", "^GSPC", "EURUSD",
        ] {
            assert!(!book.matches(&format!("IBKR:{ticker}"), &format!("YAHOO:{ticker}")));
        }
    }

    #[test]
    fn grouped_amex_labels_do_not_mask_or_introduce_conflicting_venues() {
        for grouped in ["YAHOO:SPY", "ALPACA:SPY"] {
            for grouped_first in [true, false] {
                let mut book = EquityListings::default();
                if grouped_first {
                    book.observe(grouped, "AMEX");
                }
                book.observe("MASSIVE:SPY", "NYSE Arca");
                book.observe(grouped, "AMEX");
                assert!(book.matches(grouped, "IBKR:SPY"));
                book.observe("SCHWAB:SPY", "NYSE American");
                book.observe(grouped, "AMEX");
                assert!(!book.matches(grouped, "IBKR:SPY"));
            }
        }
    }

    #[test]
    fn other_plain_stock_ids_need_listing_evidence_and_disagreement_wins() {
        let mut book = EquityListings::default();
        assert!(!book.matches("YAHOO:F", "IBKR:F"));
        book.observe("CUSTOM:F", "NYSE");
        assert_eq!(book.revision(), 0);
        book.observe("YAHOO:F", "NYSE");
        assert!(book.matches("YAHOO:F", "IBKR:F"));
        book.observe("ALPACA:F", "NYSE");
        assert_eq!(book.revision(), 1);
        book.observe("SCHWAB:F", "NASDAQ");
        assert!(!book.matches("YAHOO:F", "IBKR:F"));
        book.observe("MASSIVE:F", "NYSE");
        assert!(!book.matches("IBKR:F", "YAHOO:F"));
        book.observe("ALPACA:AMD", "TSX");
        assert!(!book.matches("IBKR:AMD", "YAHOO:AMD"));
    }
}
