//! A stand-in for IBKR Desktop's API server, on 127.0.0.1: HTTPS with a self-signed certificate of
//! the same shape, a token, one request at a time, and answers written as in IBKR's documentation.
//! What the real program does is not known to be the same; it says what this app does with the
//! documented answers.
//!
//! A market's prices are a function of the minute, so any page can be checked against any other.

use super::DesktopGateway;
use super::config::{Access, Settings};
use super::endpoint::tests::ALLOWED;
use super::queue::Limits;
use crate::service::wiring::gateway::is_trading_now;
use local_charts_market::ports::gateway::BarFeed;
use local_charts_market_core::DataSource;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::ibkr_listing;
use local_charts_market_core::market::session::is_weekday;
use rcgen::{CertificateParams, DnType, KeyPair};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_rustls::rustls;

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;

/// A certificate as IBKR Desktop makes its own, and its key.
pub(crate) struct Identity {
    certificate: rcgen::Certificate,
    key: KeyPair,
}

impl Identity {
    pub(crate) fn new() -> Self {
        Self::made(rcgen::IsCa::NoCa)
    }

    /// One marked as an authority of its own, as `openssl req -x509` makes them.
    pub(crate) fn authority() -> Self {
        Self::made(rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained))
    }

    fn made(is_ca: rcgen::IsCa) -> Self {
        let names = ["127.0.0.1".to_owned(), "localhost".to_owned()];
        let mut params = CertificateParams::new(names).unwrap();
        params
            .distinguished_name
            .push(DnType::CommonName, "nTWS Local API");
        params.is_ca = is_ca;
        let key = KeyPair::generate().unwrap();
        let certificate = params.self_signed(&key).unwrap();
        Self { certificate, key }
    }

    pub(crate) fn pem(&self) -> String {
        self.certificate.pem()
    }

    pub(crate) fn key_pem(&self) -> String {
        self.key.serialize_pem()
    }

    fn config(&self) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(self.key.serialize_der());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![self.certificate.der().clone()], key.into())
            .unwrap();
        Arc::new(config)
    }
}

/// A request as it arrived.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) at: Instant,
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: HashMap<String, String>,
    pub(crate) body: String,
    pub(crate) status: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) at: i64,
    pub(crate) open: f64,
    pub(crate) high: f64,
    pub(crate) low: f64,
    pub(crate) close: f64,
    pub(crate) volume: f64,
}

/// How the program and IBKR behave.
pub(crate) struct Behaviour {
    pub(crate) token: String,
    pub(crate) authenticated: bool,
    pub(crate) competing: bool,
    /// Whether asking for the session opens it.
    pub(crate) opens: bool,
    /// The paths have no `/v1/api`.
    pub(crate) bare: bool,
    /// The next answers, whatever is asked, for paths that hold the text.
    pub(crate) next: VecDeque<(&'static str, u16, Value)>,
    /// Paths that are always answered so.
    pub(crate) always: Vec<(&'static str, u16, Value)>,
    /// How long an answer takes.
    pub(crate) takes: Duration,
    /// The first letter of every contract's availability.
    pub(crate) availability: char,
    /// Days nothing traded, as days since 1970 in New York.
    pub(crate) closed_days: HashSet<i64>,
    /// Nothing traded before.
    pub(crate) listed: i64,
    /// Longer periods than the certain ones come in other bars.
    pub(crate) widens: bool,
    pub(crate) no_option_dates: bool,
    /// The only times anything trades, where given.
    pub(crate) only: Option<Vec<(i64, i64)>>,
    /// Bars shorter than a day are kept from here on.
    pub(crate) minutes_since: i64,
    /// Periods that are refused.
    pub(crate) refuses: Vec<&'static str>,
    /// Of more bars than an answer holds, the oldest are sent.
    pub(crate) keeps_oldest: bool,
}

struct State {
    behaviour: Behaviour,
    asked: Vec<Asked>,
    /// The contracts whose line is open, and how often each was read.
    lines: HashMap<i64, usize>,
    searched: bool,
}

struct Shared {
    now_ms: Arc<AtomicI64>,
    state: Mutex<State>,
    running: AtomicBool,
}

pub(crate) struct FakeDesktop {
    shared: Arc<Shared>,
    port: u16,
    pub(crate) identity: Arc<Identity>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// The markets it knows: the app's id, the number, kind, exchange, currency, name and type.
const MARKETS: [(&str, i64, &str, &str, &str, &str, &str); 25] = [
    ("SHOP", 2_000, "STK", "NYSE", "USD", "SHOPIFY INC", "COMMON"),
    (
        "AAPL",
        265_598,
        "STK",
        "NASDAQ.NMS",
        "USD",
        "APPLE INC",
        "COMMON",
    ),
    (
        "BRK B",
        72_063_691,
        "STK",
        "NYSE",
        "USD",
        "BERKSHIRE HATHAWAY INC-CL B",
        "COMMON",
    ),
    (
        "SPY",
        756_733,
        "STK",
        "ARCA",
        "USD",
        "SS SPDR S&P 500 ETF TRUST-US",
        "ETF",
    ),
    ("A0", 1_000, "STK", "NYSE", "USD", "A0 INC", "COMMON"),
    ("A1", 1_001, "STK", "NYSE", "USD", "A1 INC", "COMMON"),
    ("A2", 1_002, "STK", "NYSE", "USD", "A2 INC", "COMMON"),
    ("A3", 1_003, "STK", "NYSE", "USD", "A3 INC", "COMMON"),
    ("A4", 1_004, "STK", "NYSE", "USD", "A4 INC", "COMMON"),
    ("A5", 1_005, "STK", "NYSE", "USD", "A5 INC", "COMMON"),
    ("A6", 1_006, "STK", "NYSE", "USD", "A6 INC", "COMMON"),
    ("A7", 1_007, "STK", "NYSE", "USD", "A7 INC", "COMMON"),
    ("A8", 1_008, "STK", "NYSE", "USD", "A8 INC", "COMMON"),
    ("A9", 1_009, "STK", "NYSE", "USD", "A9 INC", "COMMON"),
    (
        "7203@TSEJ.JPY.14016545",
        14_016_545,
        "STK",
        "TSEJ",
        "JPY",
        "TOYOTA MOTOR CORP",
        "COMMON",
    ),
    (
        "BHP@ASX.AUD.4036812",
        4_036_812,
        "STK",
        "ASX",
        "AUD",
        "BHP GROUP LTD",
        "COMMON",
    ),
    (
        "SPX@CBOE.USD.IND.416904",
        416_904,
        "IND",
        "CBOE",
        "USD",
        "S&P 500 INDEX",
        "",
    ),
    (
        "ESH7@CME.USD.FUT.495512563",
        495_512_563,
        "FUT",
        "CME",
        "USD",
        "E-MINI S&P 500",
        "",
    ),
    (
        "ESM7@CME.USD.FUT.495512566",
        495_512_566,
        "FUT",
        "CME",
        "USD",
        "E-MINI S&P 500",
        "",
    ),
    (
        "EUR.USD@IDEALPRO.USD.CASH.12087792",
        12_087_792,
        "CASH",
        "IDEALPRO",
        "USD",
        "EUR.USD",
        "",
    ),
    (
        "BTC@PAXOS.USD.CRYPTO.479624278",
        479_624_278,
        "CRYPTO",
        "PAXOS",
        "USD",
        "BITCOIN",
        "",
    ),
    (
        "AAPL270115C00200000",
        700_200,
        "OPT",
        "SMART",
        "USD",
        "AAPL",
        "",
    ),
    (
        "AAPL270115P00200000",
        800_200,
        "OPT",
        "SMART",
        "USD",
        "AAPL",
        "",
    ),
    (
        "AAPL270122C00200000",
        710_200,
        "OPT",
        "SMART",
        "USD",
        "AAPL",
        "",
    ),
    (
        "AAPL270122P00200000",
        810_200,
        "OPT",
        "SMART",
        "USD",
        "AAPL",
        "",
    ),
];

fn market_of(conid: i64) -> Option<&'static str> {
    MARKETS
        .iter()
        .find(|market| market.1 == conid)
        .map(|market| market.0)
}

/// The candle of the minute that begins at `at`, as far as `now` has come in it.
fn minute(conid: i64, at: i64, now: i64) -> Row {
    let number = at.div_euclid(MINUTE);
    let price = |number: i64| 100.0 + ((number * 7 + conid) % 400) as f64 / 100.0;
    let (open, full) = (price(number), price(number + 1));
    let done = (now - at).clamp(0, MINUTE);
    let close = open + (full - open) * (done / 1_000) as f64 / 60.0;
    let reach = if done == MINUTE { 0.05 } else { 0.0 };
    Row {
        at,
        open,
        high: open.max(close) + reach,
        low: open.min(close) - reach,
        close,
        volume: ((100 + number % 50 * 100) * done / MINUTE) as f64,
    }
}

impl Behaviour {
    fn trades(&self, ticker: &str, feed: BarFeed, at: i64) -> bool {
        // What the app does not know: Sydney trades from 10:00 to 16:00, eleven hours from UTC here.
        let sydney = (at + 11 * 60 * MINUTE).rem_euclid(DAY);
        let open = !ticker.contains("@ASX.")
            || (10 * 60 * MINUTE..16 * 60 * MINUTE).contains(&sydney)
                && is_weekday((at + 11 * 60 * MINUTE).div_euclid(DAY));
        let trades = if ticker.contains("@ASX.") {
            open
        } else {
            is_trading_now(ticker, feed, at)
        };
        at >= self.listed
            && trades
            && self
                .only
                .as_ref()
                .is_none_or(|only| only.iter().any(|(from, to)| (*from..*to).contains(&at)))
            && !self
                .closed_days
                .contains(&local_charts_market_core::market::session::local_day(at))
    }

    /// The candles that began in `from..to`, up to `now`.
    pub(crate) fn candles(
        &self,
        ticker: &str,
        feed: BarFeed,
        length: i64,
        (from, to): (i64, i64),
        now: i64,
    ) -> Vec<Row> {
        let conid = MARKETS
            .iter()
            .find(|market| market.0 == ticker)
            .expect("a market it knows")
            .1;
        let listing = ibkr_listing::parse(ticker);
        let day = length == DAY;
        // Days are made of a minute in thirty, or three years of them would take a while.
        let step = if day { 30 * MINUTE } else { MINUTE };
        let grid = if listing.is_none() && feed == BarFeed::Extended {
            Grid::Us24h
        } else {
            DataSource::Ibkr.market_grid(ticker)
        };
        let volume = listing.is_none_or(|listing| listing.has_volume());
        let mut rows: Vec<Row> = Vec::new();
        let mut last = None;
        let mut at = from.div_euclid(step) * step;
        while at < to.min(now) {
            if at >= from && self.trades(ticker, feed, at) {
                let one = minute(conid, at, now);
                let bucket = if day {
                    grid.trading_day(at)
                } else {
                    at.div_euclid(length)
                };
                match rows.last_mut() {
                    Some(row) if last == Some(bucket) => {
                        row.high = row.high.max(one.high);
                        row.low = row.low.min(one.low);
                        row.close = one.close;
                        row.volume += one.volume;
                    }
                    _ => {
                        last = Some(bucket);
                        rows.push(Row {
                            // A day is stamped with the moment its session opened.
                            at: if day { at } else { bucket * length },
                            ..one
                        });
                    }
                }
            }
            at += step;
        }
        if !volume {
            rows.iter_mut().for_each(|row| row.volume = 0.0);
        }
        rows
    }

    fn history(&self, query: &HashMap<String, String>, now: i64) -> (u16, Value) {
        let conid: i64 = query["conid"].parse().unwrap();
        let Some(ticker) = market_of(conid) else {
            return (500, json!({"error":"invalid conid"}));
        };
        let feed = if query["exchange"] == "OVERNIGHT" {
            BarFeed::Overnight
        } else if query["outsideRth"] == "true" {
            BarFeed::Extended
        } else {
            BarFeed::Regular
        };
        if self.refuses.contains(&query["period"].as_str()) {
            return (500, json!({"error":"Bad period"}));
        }
        let (count, unit) = query["period"].split_at(query["period"].len() - 1);
        let count: i64 = count.parse().unwrap();
        let span = count
            * match unit {
                "h" => 60 * MINUTE,
                "d" => DAY,
                "w" => 7 * DAY,
                "m" => 30 * DAY,
                "y" => 365 * DAY,
                _ => return (400, json!({"error":"Bad Request: period"})),
            };
        let mut length = match query["bar"].as_str() {
            "1min" => MINUTE,
            "5min" => 5 * MINUTE,
            "15min" => 15 * MINUTE,
            "30min" => 30 * MINUTE,
            "1d" => DAY,
            _ => return (400, json!({"error":"Bad Request: bar"})),
        };
        if self.widens && length == 5 * MINUTE && span > DAY {
            length = 10 * MINUTE;
        }
        let end = query.get("startTime").map_or(now, |text| moment(text));
        let mut rows = self.candles(ticker, feed, length, (end - span, end), now);
        rows.retain(|row| length == DAY || row.at >= self.minutes_since);
        if rows.is_empty() {
            return (500, json!({"error":"Chart data unavailable: No data"}));
        }
        if self.keeps_oldest {
            rows.truncate(1_000);
        }
        let cut = rows.len().saturating_sub(1_000);
        rows.drain(..cut);
        let data: Vec<Value> = rows
            .iter()
            .map(|row| {
                json!({"o":row.open,"c":row.close,"h":row.high,"l":row.low,
                    "v":row.volume / 100.0,"t":row.at})
            })
            .collect();
        (
            200,
            json!({"symbol":ticker,"priceFactor":100,"volumeFactor":100,
                "high":"21394/2666/0","barLength":length / 1_000,"mdAvailability":"S",
                "outsideRth":feed != BarFeed::Regular,"points":data.len() - 1,"data":data}),
        )
    }

    /// The last price of `conid` and what has traded of it today, in shares.
    pub(crate) fn last(&self, conid: i64, now: i64) -> Option<(f64, f64)> {
        let ticker = market_of(conid)?;
        let mut at = now.div_euclid(MINUTE) * MINUTE;
        for _ in 0..5 * 24 * 60 {
            if self.trades(ticker, BarFeed::Extended, at) {
                let row = minute(conid, at, now);
                return Some((row.close, (at.div_euclid(MINUTE) * 100) as f64 + row.volume));
            }
            at -= MINUTE;
        }
        None
    }
}

/// The moment `YYYYMMDD-hh:mm:ss` names, in UTC.
fn moment(text: &str) -> i64 {
    let number = |range: std::ops::Range<usize>| text[range].parse::<i64>().unwrap();
    assert_eq!((text.len(), &text[8..9]), (17, "-"), "{text}");
    let day = days_from_civil(number(0..4), number(4..6), number(6..8));
    day * DAY + (number(9..11) * 3_600 + number(12..14) * 60 + number(15..17)) * 1_000
}

impl State {
    fn snapshot(&mut self, query: &HashMap<String, String>, now: i64) -> Value {
        let rows = query["conids"].split(',').map(|conid| {
            let conid: i64 = conid.parse().unwrap();
            let read = self.lines.entry(conid).or_default();
            *read += 1;
            let mut row = json!({"conid":conid,"conidEx":conid.to_string()});
            // The first answer only opens the line, and the slow figures come after the others.
            if *read < 2 {
                return row;
            }
            let Some((last, volume)) = self.behaviour.last(conid, now) else {
                return row;
            };
            row["_updated"] = json!(now);
            row["6509"] = json!(format!("{}pB", self.behaviour.availability));
            if self.behaviour.availability == 'N' {
                return row;
            }
            row["31"] = json!(format!("{last:.4}"));
            row["84"] = json!(format!("{:.4}", last - 0.01));
            row["86"] = json!(format!("{:.4}", last + 0.01));
            if *read >= 3 {
                row["7741"] = json!("1,290.5");
                row["7762"] = json!(format!("{volume:.0}"));
                row["7638"] = json!("3,410");
            }
            row
        });
        Value::Array(rows.collect())
    }

    fn answer(&mut self, path: &str, query: &HashMap<String, String>, now: i64) -> (u16, Value) {
        let behaviour = &mut self.behaviour;
        if let Some(at) = behaviour
            .next
            .iter()
            .position(|(part, ..)| path.contains(part))
        {
            let (_, status, body) = behaviour.next.remove(at).unwrap();
            return (status, body);
        }
        if let Some((_, status, body)) = behaviour
            .always
            .iter()
            .find(|(part, ..)| path.contains(part))
        {
            return (*status, body.clone());
        }
        let session = json!({"authenticated":behaviour.authenticated,
            "competing":behaviour.competing,"connected":true,"message":""});
        match path {
            "/iserver/auth/status" => return (200, session),
            "/tickle" => {
                return (
                    200,
                    json!({"session":"a-session-token","iserver":{"authStatus":session}}),
                );
            }
            "/iserver/auth/ssodh/init" => {
                behaviour.authenticated |= behaviour.opens;
                return (200, session);
            }
            _ => {}
        }
        if !behaviour.authenticated {
            return (401, json!({"error":"not authenticated"}));
        }
        match path {
            "/iserver/marketdata/history" => behaviour.history(query, now),
            "/iserver/marketdata/snapshot" => (200, self.snapshot(query, now)),
            "/trsrv/stocks" => (200, stocks(&query["symbols"])),
            "/trsrv/secdef" => (200, definitions(&query["conids"])),
            "/trsrv/futures" => (200, futures(&query["symbols"])),
            "/iserver/currency/pairs" => (
                200,
                if query["currency"] == "EUR" {
                    json!({"EUR":[{"symbol":"EUR.USD","conid":12_087_792,"ccyPair":"USD"}]})
                } else {
                    json!({"USD":[{"symbol":"USD.SGD","conid":37_928_772,"ccyPair":"SGD"}]})
                },
            ),
            "/iserver/secdef/search" => {
                self.searched = true;
                (200, search(query, behaviour.no_option_dates))
            }
            "/iserver/secdef/strikes" => {
                assert!(self.searched, "the symbol is searched before its strikes");
                let strikes: Vec<f64> = (0..60).map(|n| 50.0 + f64::from(n) * 5.0).collect();
                (200, json!({"call":strikes,"put":strikes}))
            }
            "/iserver/secdef/info" => (200, contracts(query)),
            "/iserver/scanner/run" => (
                200,
                json!({"contracts":[
                    {"server_id":"0","symbol":"AAPL","con_id":265_598,"company_name":"APPLE INC","sec_type":"STK"},
                    {"server_id":"1","symbol":"SPY","con_id":756_733,"company_name":"SPDR S&P 500","sec_type":"STK"},
                    {"server_id":"2","symbol":"BRK B","con_id":72_063_691,"company_name":"BERKSHIRE HATHAWAY","sec_type":"STK"},
                ],"scan_data_column_name":"Chg%"}),
            ),
            path => match path
                .strip_prefix("/iserver/contract/")
                .and_then(|rest| rest.strip_suffix("/info"))
            {
                Some(conid) => (200, info(conid.parse().unwrap())),
                None => (404, json!({"error":"Resource not found"})),
            },
        }
    }
}

fn stocks(symbols: &str) -> Value {
    let mut all = serde_json::Map::new();
    for symbol in symbols.split(',') {
        let listings = MARKETS
            .iter()
            .find(|market| market.0 == symbol)
            .map(|market| {
                json!([
                    {"name":"ELSEWHERE","assetClass":"STK","contracts":[
                        {"conid":9,"exchange":"MEXI","isUS":false}]},
                    {"name":market.5,"assetClass":"STK","contracts":[
                        {"conid":market.1,"exchange":market.3,"isUS":true}]},
                ])
            });
        all.insert(symbol.to_owned(), listings.unwrap_or_else(|| json!([])));
    }
    Value::Object(all)
}

fn definitions(conids: &str) -> Value {
    let rows: Vec<Value> = conids
        .split(',')
        .filter_map(|conid| {
            let conid: i64 = conid.parse().unwrap();
            let market = MARKETS.iter().find(|market| market.1 == conid)?;
            let ticker = market.0.split('@').next()?;
            Some(
                json!({"conid":conid,"currency":market.4,"listingExchange":market.3,
                "name":market.5,"assetClass":market.2,"ticker":ticker,"type":market.6}),
            )
        })
        .collect();
    json!({ "secdef": rows })
}

fn futures(symbols: &str) -> Value {
    if symbols != "ES" {
        return json!({});
    }
    json!({"ES":[
        {"symbol":"ES","conid":495_512_566,"underlyingConid":11_004_968,"expirationDate":20_270_618,"ltd":20_270_617},
        {"symbol":"ES","conid":495_512_563,"underlyingConid":11_004_968,"expirationDate":20_270_319,"ltd":20_270_318},
        {"symbol":"ES","conid":495_512_560,"underlyingConid":11_004_968,"expirationDate":20_201_218,"ltd":20_201_217},
    ]})
}

fn info(conid: i64) -> Value {
    let (local, month) = match conid {
        495_512_563 => ("ESH7", "202703"),
        _ => ("ESM7", "202706"),
    };
    json!({"con_id":conid,"local_symbol":local,"contract_month":month,"instrument_type":"FUT",
        "currency":"USD","exchange":"CME"})
}

fn search(query: &HashMap<String, String>, no_dates: bool) -> Value {
    let mut apple = json!({"conid":"265598","companyName":"APPLE INC","symbol":"AAPL",
        "description":"NASDAQ","opt":"20201218;20270115;20270122",
        "sections":[{"secType":"STK"},{"secType":"OPT","months":"JAN27","exchange":"SMART;AMEX"},
            {"secType":"CFD","conid":"120549942"}]});
    if no_dates {
        apple["opt"] = Value::Null;
    }
    match query["symbol"].to_uppercase().as_str() {
        "AAPL" | "APPLE" => json!([
            apple,
            {"conid":"2147483647","companyName":"APPLE INC","symbol":"AAPL","description":"Corporate Fixed Income",
                "sections":[{"secType":"BOND"}]},
        ]),
        // Toronto's comes first, with options of its own.
        "SHOP" => json!([
            {"conid":"2001","companyName":"SHOPIFY INC","symbol":"SHOP","description":"TSE",
                "opt":"20270115","sections":[{"secType":"STK"},{"secType":"OPT","months":"JAN27"}]},
            {"conid":"2000","companyName":"SHOPIFY INC","symbol":"SHOP","description":"NYSE",
                "opt":"20270115;20270122","sections":[{"secType":"STK"},{"secType":"OPT","months":"JAN27"}]}]),
        "ES" => json!([
            {"conid":"11004968","companyName":"E-mini S&P 500","symbol":"ES","description":"CME",
                "sections":[{"secType":"FUT","months":"MAR27;JUN27","exchange":"CME"}]}]),
        "BTC" => json!([
            {"conid":"479624278","companyName":"Bitcoin","symbol":"BTC","description":"PAXOS",
                "sections":[{"secType":"CRYPTO","exchange":"PAXOS"}]}]),
        "SPX" => json!([
            {"conid":"416904","companyName":"S&P 500 Index","symbol":"SPX","description":"CBOE",
                "sections":[{"secType":"IND","exchange":"CBOE"}]}]),
        "SPY" => json!([
            {"conid":"756733","companyName":"SPDR","symbol":"SPY","description":"ARCA",
                "sections":[{"secType":"STK"}]}]),
        "7203" => json!([
            {"conid":"14016545","companyName":"TOYOTA MOTOR CORP","symbol":"7203","description":"TSEJ",
                "sections":[{"secType":"STK"}]}]),
        "BRK B" => json!([
            {"conid":"72063691","companyName":"BERKSHIRE HATHAWAY INC-CL B","symbol":"BRK B","description":"NYSE",
                "sections":[{"secType":"STK"}]}]),
        _ => json!({"error":"No symbol found"}),
    }
}

fn contracts(query: &HashMap<String, String>) -> Value {
    let strike: f64 = query["strike"].parse().unwrap();
    let id = strike as i64;
    if let Some(currency) = match query["conid"].as_str() {
        "2000" => Some("USD"),
        "2001" => Some("CAD"),
        _ => None,
    } {
        return json!([{"conid":3_000_000 + id,"symbol":"SHOP","secType":"OPT","right":"C",
            "strike":strike,"currency":currency,"maturityDate":"20270115","multiplier":"100",
            "tradingClass":"SHOP"}]);
    }
    let row = |conid: i64, right: &str, date: &str, class: &str| {
        json!({"conid":conid,"symbol":"AAPL","secType":"OPT","right":right,"strike":strike,
            "currency":"USD","maturityDate":date,"multiplier":"100","tradingClass":class})
    };
    json!([
        row(700_000 + id, "C", "20270115", "AAPL"),
        row(800_000 + id, "P", "20270115", "AAPL"),
        row(710_000 + id, "C", "20270122", "AAPL"),
        row(810_000 + id, "P", "20270122", "AAPL"),
        row(910_000 + id, "P", "20270122", "AAPL1"),
    ])
}

impl FakeDesktop {
    pub(crate) fn start(now_ms: Arc<AtomicI64>) -> Self {
        Self::start_as(now_ms, 0, Arc::new(Identity::new()))
    }

    /// The program on `port` (0: a free one), which proves itself with `identity`.
    pub(crate) fn start_as(now_ms: Arc<AtomicI64>, port: u16, identity: Arc<Identity>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("the port is free");
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            now_ms,
            state: Mutex::new(State {
                behaviour: Behaviour {
                    token: "aB3-_".repeat(9)[..43].to_owned(),
                    authenticated: true,
                    competing: false,
                    opens: true,
                    bare: false,
                    next: VecDeque::new(),
                    always: Vec::new(),
                    takes: Duration::ZERO,
                    availability: 'R',
                    closed_days: HashSet::new(),
                    listed: 0,
                    widens: false,
                    no_option_dates: false,
                    only: None,
                    minutes_since: 0,
                    refuses: Vec::new(),
                    keeps_oldest: false,
                },
                asked: Vec::new(),
                lines: HashMap::new(),
                searched: false,
            }),
            running: AtomicBool::new(true),
        });
        let config = identity.config();
        let serving = Arc::clone(&shared);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if !serving.running.load(Ordering::Acquire) {
                    return;
                }
                if let Ok(stream) = stream {
                    // One at a time, as the program does. A look at the port ends here.
                    let _ = serve(&serving, stream, &config);
                }
            }
        });
        Self {
            shared,
            port,
            identity,
            thread: Mutex::new(Some(thread)),
        }
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn token(&self) -> String {
        lock(&self.shared.state).behaviour.token.clone()
    }

    pub(crate) fn set(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut lock(&self.shared.state).behaviour);
    }

    pub(crate) fn candles(
        &self,
        ticker: &str,
        feed: BarFeed,
        length: i64,
        span: (i64, i64),
    ) -> Vec<Row> {
        let now = self.shared.now_ms.load(Ordering::Acquire);
        lock(&self.shared.state)
            .behaviour
            .candles(ticker, feed, length, span, now)
    }

    pub(crate) fn asked(&self) -> Vec<Asked> {
        lock(&self.shared.state).asked.clone()
    }

    pub(crate) fn asked_of(&self, path: &str) -> Vec<Asked> {
        let mut asked = self.asked();
        asked.retain(|asked| asked.path.contains(path));
        asked
    }

    /// Closes the program.
    pub(crate) fn stop(&self) {
        self.shared.running.store(false, Ordering::Release);
        // The knock ends its wait for the next request.
        crate::service::net::agent::listens_locally(self.port);
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }
}

impl Drop for FakeDesktop {
    fn drop(&mut self) {
        self.stop();
    }
}

fn decoded(text: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let pair: String = bytes.by_ref().take(2).map(char::from).collect();
            out.push(u8::from_str_radix(&pair, 16).unwrap());
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).unwrap()
}

fn serve(
    shared: &Shared,
    stream: TcpStream,
    config: &Arc<rustls::ServerConfig>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let session = rustls::ServerConnection::new(Arc::clone(config)).unwrap();
    let mut stream = rustls::StreamOwned::new(session, stream);
    let mut held = Vec::new();
    let mut part = [0_u8; 4_096];
    let head = loop {
        let read = stream.read(&mut part)?;
        if read == 0 {
            return Ok(());
        }
        held.extend_from_slice(&part[..read]);
        if let Some(at) = held.windows(4).position(|end| end == b"\r\n\r\n") {
            break at;
        }
    };
    let text = String::from_utf8(held[..head].to_vec()).unwrap();
    let header = |name: &str| {
        text.lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(held, _)| held.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_owned())
    };
    let length: usize = header("content-length").map_or(0, |text| text.parse().unwrap());
    let mut body = held.split_off(head + 4);
    while body.len() < length {
        let read = stream.read(&mut part)?;
        if read == 0 {
            return Ok(());
        }
        body.extend_from_slice(&part[..read]);
    }
    let mut first = text.lines().next().unwrap().split(' ');
    let method = first.next().unwrap().to_owned();
    let target = first.next().unwrap().to_owned();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query: HashMap<String, String> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), decoded(value)))
        .collect();
    let at = Instant::now();
    let takes = lock(&shared.state).behaviour.takes;
    std::thread::sleep(takes);
    let (status, answer) = {
        let mut state = lock(&shared.state);
        let prefix = if state.behaviour.bare { "" } else { "/v1/api" };
        let token = format!("Bearer {}", state.behaviour.token);
        let now = shared.now_ms.load(Ordering::Acquire);
        let inner = path.strip_prefix(prefix).unwrap_or("").to_owned();
        assert!(allowed(&method, path), "{method} {path} was sent");
        let (status, answer) = if header("authorization") != Some(token) {
            (
                401,
                json!({"error":"Missing or invalid bearer token","source":"proxy","status":401}),
            )
        } else if state.behaviour.bare && path.starts_with("/v1/api") {
            (404, json!({"error":"Resource not found"}))
        } else {
            state.answer(&inner, &query, now)
        };
        state.asked.push(Asked {
            at,
            method,
            path: path.to_owned(),
            query,
            body: String::from_utf8(body).unwrap(),
            status,
        });
        (status, answer.to_string())
    };
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )?;
    stream.conn.send_close_notify();
    stream.flush()
}

/// Whether the app may send this at all: the same list the client is checked against.
fn allowed(method: &str, path: &str) -> bool {
    let path = path.strip_prefix("/v1/api").unwrap_or(path);
    let path = if path.starts_with("/iserver/contract/") && path.ends_with("/info") {
        "/iserver/contract/1/info"
    } else {
        path
    };
    ALLOWED.contains(&(method, path))
}

/// Limits that let a test finish soon. Nothing about them is IBKR's.
pub(super) fn quick() -> Limits {
    let ms = Duration::from_millis;
    Limits {
        gap: ms(1),
        history: 10_000,
        history_low: 10_000,
        scan_gap: ms(1),
        live_gap: ms(40),
        pauses: [ms(400); 5],
        shown_waits: Duration::from_secs(20),
        others_wait: Duration::from_secs(20),
        believed: ms(50),
        session_opens: ms(5),
        ..Limits::default()
    }
}

impl FakeDesktop {
    /// The app's client of this program, on the program's clock.
    pub(in crate::service::wiring) fn gateway(&self) -> DesktopGateway {
        self.gateway_with(quick(), &self.token(), &self.identity)
    }

    /// A client that waits so long for an answer.
    pub(in crate::service::wiring) fn gateway_waiting(&self, wait: Duration) -> DesktopGateway {
        let limits = Limits {
            shown_waits: wait,
            ..quick()
        };
        self.gateway_with(limits, &self.token(), &self.identity)
    }

    /// A client no certificate was chosen for.
    pub(in crate::service::wiring) fn gateway_without_certificate(&self) -> DesktopGateway {
        self.gateway_saved(quick(), &self.token(), String::new())
    }

    pub(super) fn gateway_with(
        &self,
        limits: Limits,
        token: &str,
        trusts: &Identity,
    ) -> DesktopGateway {
        self.gateway_saved(limits, token, trusts.pem())
    }

    fn gateway_saved(&self, limits: Limits, token: &str, certificate: String) -> DesktopGateway {
        let settings = Settings {
            port: Some(self.port),
            certificate,
        };
        let token = token.to_owned();
        let clock = Arc::clone(&self.shared.now_ms);
        let mut gateway = DesktopGateway::new(
            limits,
            move || Access::new(&settings, Some(token.clone())),
            move || clock.load(Ordering::Acquire),
        );
        gateway.reserved_lines = || 0;
        gateway
    }
}
