//! Public US listing metadata shared by the equity searches. These two files
//! receive neither search terms nor account credentials. Quotes and history always
//! stay with the selected provider. Membership does not imply entitlement.
use super::{Catalog, FAILURE_BACKOFF};
use crate::error::ProviderError;
use crate::ports::context::MarketContext;
use crate::ports::http::{Http, Request};
use crate::venue::search::StockListing;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::asset_name::company_name;
use local_charts_market_core::{DataSource, Listing};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const NASDAQ: &str = "https://www.nasdaqtrader.com/dynamic/SymDir/nasdaqlisted.txt";
const OTHER: &str = "https://www.nasdaqtrader.com/dynamic/SymDir/otherlisted.txt";

pub(crate) struct Directory {
    http: Arc<dyn Http>,
    files: [File; 2],
}

struct File {
    url: &'static str,
    entries: Catalog<Security>,
    // A catalog already backs off if it has an older copy. Avoid another
    // request on every keystroke even when the very first attempt fails.
    failed: Mutex<Option<Instant>>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Security {
    pub ticker: String,
    pub name: String,
    pub fund: bool,
    exchange: char,
}

impl Security {
    pub fn listing(&self) -> StockListing {
        let exchange = match self.exchange {
            'Q' => Some("NASDAQ"),
            'N' => Some("NYSE"),
            'A' => Some("NYSE American"),
            'P' => Some("NYSE Arca"),
            'Z' => Some("Cboe BZX"),
            'V' => Some("IEX"),
            _ => None,
        };
        StockListing {
            company: self.name.clone(),
            exchange: exchange.map(str::to_owned),
        }
    }
}

pub(crate) struct Listings([Arc<Vec<Security>>; 2]);

impl Listings {
    pub fn iter(&self) -> impl Iterator<Item = &Security> {
        self.0.iter().flat_map(|file| file.iter())
    }

    pub fn find(&self, ticker: &str) -> Option<&Security> {
        self.0.iter().find_map(|file| {
            let index = file
                .binary_search_by(|item| item.ticker.as_str().cmp(ticker))
                .ok()?;
            file.get(index)
        })
    }

    pub fn is_fund(&self, ticker: &str) -> bool {
        if ticker.bytes().any(|b| b.is_ascii_lowercase()) {
            self.find(&ticker.to_ascii_uppercase())
                .is_some_and(|s| s.fund)
        } else {
            self.find(ticker).is_some_and(|s| s.fund)
        }
    }
}

impl Directory {
    pub fn new(context: &MarketContext) -> Arc<Self> {
        let file = |url, namespace| File {
            url,
            entries: Catalog::new(Listing::spot(DataSource::Alpaca), namespace, context),
            failed: Mutex::default(),
        };
        Arc::new(Self {
            http: context.http.clone(),
            files: [
                file(NASDAQ, "catalog_us_nasdaq_v2"),
                file(OTHER, "catalog_us_other_v2"),
            ],
        })
    }

    /// The directories are independent. One exchange being temporarily
    /// unavailable must not discard valid entries from the other file.
    pub fn listings(&self, source: DataSource) -> Listings {
        Listings(self.files.each_ref().map(|file| {
            file.entries
                .get(|| {
                    if lock(&file.failed).is_some_and(|t| t.elapsed() < FAILURE_BACKOFF) {
                        return Err(ProviderError::malformed(
                            source,
                            "US directory temporarily unavailable",
                        ));
                    }
                    let result = self
                        .http
                        .fetch(
                            source,
                            &Request::get(file.url).max_body_bytes(8 * 1024 * 1024),
                        )
                        .and_then(|body| parse(&body, source));
                    *lock(&file.failed) = result.is_err().then(Instant::now);
                    result
                })
                .unwrap_or_default()
        }))
    }
}

// https://www.nasdaqtrader.com/Trader.aspx?id=SymbolDirDefs
fn parse(body: &str, source: DataSource) -> Result<Vec<Security>, ProviderError> {
    let bad = || ProviderError::malformed(source, "invalid US symbol directory");
    let mut lines = body.lines();
    let header = lines.next().ok_or_else(bad)?.trim_start_matches('\u{feff}');
    let column = |name: &str| header.split('|').position(|h| h.trim() == name);
    let symbol = column("Symbol")
        .or_else(|| column("ACT Symbol"))
        .ok_or_else(bad)?;
    let name = column("Security Name").ok_or_else(bad)?;
    let etf = column("ETF").ok_or_else(bad)?;
    let test = column("Test Issue").ok_or_else(bad)?;
    let venue = column("Exchange");
    let mut rows = Vec::new();
    let mut fields = Vec::with_capacity(10);
    for line in lines {
        fields.clear();
        fields.extend(line.split('|').map(str::trim));
        if fields.get(test) != Some(&"N") {
            continue;
        }
        let (Some(&ticker), Some(&company), Some(&fund)) =
            (fields.get(symbol), fields.get(name), fields.get(etf))
        else {
            continue;
        };
        if ticker.is_empty()
            || ticker.len() > 14
            || company.is_empty()
            || !matches!(fund, "Y" | "N")
        {
            continue;
        }
        let exchange = venue
            .map(|i| fields.get(i).and_then(|s| s.chars().next()).unwrap_or('?'))
            .unwrap_or('Q');
        rows.push(Security {
            ticker: ticker.to_ascii_uppercase(),
            name: company_name(company),
            fund: fund == "Y",
            exchange,
        });
    }
    if rows.is_empty() {
        return Err(bad());
    }
    rows.sort_unstable_by(|a, b| a.ticker.cmp(&b.ticker));
    rows.dedup_by(|a, b| a.ticker == b.ticker);
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpaca::Alpaca;
    use crate::venues::Venues;
    fn venue(rig: &Rig) -> Alpaca {
        rig.credentials.save_alpaca("key-id", "secret");
        Alpaca::new(&rig.context())
    }
    use crate::ports::fakes::Rig;
    use crate::venue::search::SymbolSearch;

    const NASDAQ: &str = "Symbol|Security Name|Market Category|Test Issue|Financial Status|Round Lot Size|ETF|NextShares\n\
        AAPL|Apple Inc. - Common Stock|Q|N|N|100|N|N\n\
        QQQ|Invesco QQQ Trust, Series 1|G|N|N|100|Y|N\n\
        File Creation Time: 1209202607:00|||||||\n";
    const OTHER: &str = "ACT Symbol|Security Name|Exchange|CQS Symbol|ETF|Round Lot Size|Test Issue|NASDAQ Symbol\n\
        GS.PRD|Goldman Sachs Preferred|N|GS PRD|N|100|N|GS-D\n\
        SPY|State Street SPDR S&P 500 ETF Trust|P|SPY|Y|100|N|SPY\n\
        File Creation Time: 1209202607:00||||||\n";

    #[test]
    fn a_directory_names_its_funds_by_its_etf_column_wherever_that_is() {
        let source = DataSource::Alpaca;
        let funds = Listings([
            Arc::new(parse(NASDAQ, source).unwrap()),
            Arc::new(parse(OTHER, source).unwrap()),
        ]);
        assert!(funds.is_fund("QQQ"));
        assert!(funds.is_fund("spy"));
        assert!(!funds.is_fund("AAPL"));
        assert!(!funds.is_fund("GS.PRD"));
        assert!(!funds.is_fund("unknown"));
        assert!(parse("Symbol|Name\nAAPL|Apple", source).is_err());
        assert!(parse("", source).is_err());
        assert_eq!(funds.find("AAPL").unwrap().name, "Apple Inc.");
        assert_eq!(
            funds.find("SPY").unwrap().listing().exchange.as_deref(),
            Some("NYSE Arca")
        );
        let with_test = format!("{NASDAQ}ZZT|Synthetic Test|Q|Y|N|100|N|N\n");
        assert_eq!(parse(&with_test, source).unwrap().len(), 2);
    }

    #[test]
    fn names_and_etfs_cross_no_accounts_or_per_query_network_boundaries() {
        let rig = Rig::new();
        directories(&rig);
        let feeds = Venues::new(&rig.context());
        let missing = feeds.schwab.search_tickers("Apple").unwrap_err();
        assert_eq!(missing.kind, crate::error::ErrorKind::MissingKey);
        assert!(rig.http.sent().is_empty());
        rig.credentials
            .save_equity_token(DataSource::Schwab, "sample-key");
        rig.credentials
            .save_equity_token(DataSource::Massive, "other-key");
        for search in [
            feeds.schwab.search_tickers("apple"),
            feeds.massive.search_tickers("APPLE"),
        ] {
            let found = search.unwrap();
            let first = &found.hits[0];
            assert_eq!(first.full_symbol, "AAPL");
            assert_eq!(first.company(), Some("Apple Inc."));
            assert!(!first.etf);
        }
        assert_eq!(
            feeds.schwab.stock_listing("aapl").unwrap().unwrap().company,
            "Apple Inc."
        );
        let found = feeds.massive.search_tickers("s&p 500").unwrap();
        assert!(found.hits[0].etf);
        assert_eq!(found.hits[0].source, DataSource::Massive);
        assert_eq!(found.hits[0].full_symbol, "SPY");
        assert!(found.hits.iter().any(|hit| hit.full_symbol == "I:SPX"));
        let schwab = feeds.schwab.search_tickers("s&p 500").unwrap();
        assert_eq!(schwab.hits[0].full_symbol, "SPY");
        assert!(schwab.hits.iter().any(|hit| hit.full_symbol == "/MES"));
        let found = feeds.schwab.search_tickers("SPY").unwrap();
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].source, DataSource::Schwab);
        let sent = rig.http.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|s| s.headers.is_empty()
            && s.body.is_none()
            && [super::NASDAQ, super::OTHER].contains(&s.url.as_str())));
        rig.credentials.save_alpaca("key-id", "secret");
        let found = feeds.alpaca.search_tickers("SPY").unwrap();
        assert!(found.hits[0].etf);
        assert_eq!(
            rig.http.sent().len(),
            3,
            "only Alpaca's own asset list remains to fetch"
        );
    }

    #[test]
    fn a_common_prefix_does_not_let_shares_hide_etfs_or_an_exact_ticker() {
        let rig = Rig::new();
        rig.credentials
            .save_equity_token(DataSource::Massive, "dummy");
        let mut body = String::from("Symbol|Security Name|ETF|Test Issue\n");
        for i in 0..90 {
            body.push_str(&format!("TEST{i}|Test company|N|N\n"));
        }
        body.push_str("TESTZ|Test Fund|Y|N\n");
        rig.http.on("nasdaqlisted.txt", &body);
        let feeds = Venues::new(&rig.context());
        let found = feeds.massive.search_tickers("test").unwrap();
        assert!(found.hits.iter().any(|r| r.full_symbol == "TESTZ" && r.etf));
        assert_eq!(
            feeds.massive.search_tickers("test89").unwrap().hits[0].full_symbol,
            "TEST89"
        );
        assert!(found.hits.len() <= crate::catalog::search::WIDE_HITS + 2);
    }

    #[test]
    fn a_failed_file_backs_off_without_losing_the_other_or_direct_entry() {
        let rig = Rig::new();
        rig.credentials
            .save_equity_token(DataSource::Schwab, "dummy");
        rig.http.on("otherlisted.txt", OTHER);
        let feeds = Venues::new(&rig.context());
        let search = &feeds.schwab;
        for ticker in ["QQQ", "ACME", "ZZZZF", "BRK.B"] {
            assert_eq!(
                search.search_tickers(ticker).unwrap().hits[0].full_symbol,
                ticker
            );
        }
        assert_eq!(
            search.search_tickers("State Street").unwrap().hits[0].full_symbol,
            "SPY"
        );
        assert_eq!(rig.http.sent().len(), 2, "no retry per letter");
    }

    fn directories(rig: &Rig) {
        rig.http.on("/v2/assets?", ASSETS);
        rig.http.on("nasdaqlisted.txt", NASDAQ);
        rig.http.on("otherlisted.txt", OTHER);
    }

    const ASSETS: &str = r#"[
        {"symbol":"AAPL","name":"Apple Inc. Common Stock","tradable":true},
        {"symbol":"QQQ","name":"Invesco QQQ Trust, Series 1","tradable":true},
        {"symbol":"SPY","name":"SPDR S&P 500 ETF Trust","tradable":true}]"#;

    #[test]
    fn a_fund_is_marked_though_its_name_does_not_say_so_and_the_lists_are_read_once() {
        let rig = Rig::new();
        directories(&rig);
        let hits = venue(&rig).search_tickers("").expect("hits").hits;
        let funds: Vec<_> = hits
            .iter()
            .map(|hit| (hit.full_symbol.as_str(), hit.etf))
            .collect();
        assert_eq!(funds, [("AAPL", false), ("QQQ", true), ("SPY", true)]);
        venue(&rig).search_tickers("q").expect("hits");
        let sent = rig.http.sent();
        let asked = |part: &str| {
            sent.iter()
                .filter(|request| request.url.contains(part))
                .count()
        };
        assert_eq!(
            (
                asked("/v2/assets"),
                asked("nasdaqlisted"),
                asked("otherlisted")
            ),
            (1, 1, 1)
        );
    }

    #[test]
    fn with_the_directories_down_search_still_answers_with_every_asset_a_share() {
        let rig = Rig::new();
        rig.http.on("/v2/assets?", ASSETS);
        let hits = venue(&rig).search_tickers("").expect("hits").hits;
        assert_eq!(hits.len(), 3);
        assert!(hits.iter().all(|hit| !hit.etf));
    }
}
