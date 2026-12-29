//! Every question the app may ask IBKR Desktop. The program forwards whatever it is sent and its
//! token could place orders, so this list is what keeps the connection read-only: nothing but an
//! [`Endpoint`] can be sent, it alone says method, path, query and body, and no path text exists
//! anywhere else. Market data and contract look-up only.
//!
//! What a person typed goes into percent-encoded query values and nowhere else.

use crate::service::wiring::desktop::queue::Kind;

/// Opens the brokerage session where there is none. It never takes the session from another
/// program: that would be `compete` with `true`.
const OPEN_SESSION: &str = r#"{"publish":true,"compete":false}"#;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum Endpoint {
    AuthStatus,
    Tickle,
    OpenSession,
    /// Listings by ticker, or by name.
    Search {
        text: String,
        by_name: bool,
    },
    /// The shares of several tickers.
    Stocks {
        tickers: Vec<String>,
    },
    /// The dated contracts of a futures root.
    Futures {
        root: String,
    },
    Definitions {
        conids: Vec<i64>,
    },
    ContractInfo {
        conid: i64,
    },
    CurrencyPairs {
        currency: String,
    },
    Strikes {
        conid: i64,
        month: String,
    },
    /// Every contract of a month at a strike.
    OptionInfo {
        conid: i64,
        month: String,
        strike: String,
    },
    Snapshot {
        conids: Vec<i64>,
        fields: &'static str,
    },
    Unsubscribe {
        conid: i64,
    },
    History(HistoryQuery),
    Scan {
        body: String,
    },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct HistoryQuery {
    pub(super) conid: i64,
    pub(super) exchange: String,
    pub(super) period: String,
    pub(super) bar: &'static str,
    /// `YYYYMMDD-hh:mm:ss` in UTC; `None` for now.
    pub(super) end: Option<String>,
    pub(super) outside_rth: bool,
    pub(super) midpoint: bool,
}

/// `text` as a query value: everything but letters, digits and `-._~` is written as `%XX`.
fn value(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn list(conids: &[i64]) -> String {
    let all: Vec<_> = conids.iter().map(i64::to_string).collect();
    all.join(",")
}

impl Endpoint {
    pub(super) fn path(&self) -> String {
        match self {
            Self::AuthStatus => "/iserver/auth/status".to_owned(),
            Self::Tickle => "/tickle".to_owned(),
            Self::OpenSession => "/iserver/auth/ssodh/init".to_owned(),
            Self::Search { .. } => "/iserver/secdef/search".to_owned(),
            Self::Stocks { .. } => "/trsrv/stocks".to_owned(),
            Self::Futures { .. } => "/trsrv/futures".to_owned(),
            Self::Definitions { .. } => "/trsrv/secdef".to_owned(),
            Self::ContractInfo { conid } => format!("/iserver/contract/{conid}/info"),
            Self::CurrencyPairs { .. } => "/iserver/currency/pairs".to_owned(),
            Self::Strikes { .. } => "/iserver/secdef/strikes".to_owned(),
            Self::OptionInfo { .. } => "/iserver/secdef/info".to_owned(),
            Self::Snapshot { .. } => "/iserver/marketdata/snapshot".to_owned(),
            Self::Unsubscribe { .. } => "/iserver/marketdata/unsubscribe".to_owned(),
            Self::History(_) => "/iserver/marketdata/history".to_owned(),
            Self::Scan { .. } => "/iserver/scanner/run".to_owned(),
        }
    }

    pub(super) fn query(&self) -> String {
        match self {
            Self::AuthStatus
            | Self::Tickle
            | Self::OpenSession
            | Self::ContractInfo { .. }
            | Self::Unsubscribe { .. }
            | Self::Scan { .. } => String::new(),
            Self::Search { text, by_name } => {
                let name = if *by_name { "&name=true" } else { "" };
                format!("symbol={}{name}", value(text))
            }
            Self::Stocks { tickers } => {
                let all: Vec<_> = tickers.iter().map(|ticker| value(ticker)).collect();
                format!("symbols={}", all.join(","))
            }
            Self::Futures { root } => format!("symbols={}", value(root)),
            Self::Definitions { conids } => format!("conids={}", list(conids)),
            Self::CurrencyPairs { currency } => format!("currency={}", value(currency)),
            Self::Strikes { conid, month } => format!(
                "conid={conid}&sectype=OPT&month={}&exchange=SMART",
                value(month)
            ),
            Self::OptionInfo {
                conid,
                month,
                strike,
            } => format!(
                "conid={conid}&sectype=OPT&month={}&exchange=SMART&strike={}",
                value(month),
                value(strike)
            ),
            Self::Snapshot { conids, fields } => {
                format!("conids={}&fields={fields}", list(conids))
            }
            Self::History(ask) => {
                let mut query = format!(
                    "conid={}&exchange={}&period={}&bar={}&outsideRth={}&source={}",
                    ask.conid,
                    value(&ask.exchange),
                    value(&ask.period),
                    ask.bar,
                    ask.outside_rth,
                    if ask.midpoint { "Midpoint" } else { "Last" }
                );
                if let Some(end) = &ask.end {
                    query.push_str(&format!("&startTime={}&direction=-1", value(end)));
                }
                query
            }
        }
    }

    /// What is posted; `None` for a question that is a GET.
    pub(super) fn body(&self) -> Option<String> {
        match self {
            Self::AuthStatus | Self::Tickle => Some("{}".to_owned()),
            Self::OpenSession => Some(OPEN_SESSION.to_owned()),
            Self::Unsubscribe { conid } => Some(format!("{{\"conid\":{conid}}}")),
            Self::Scan { body } => Some(body.clone()),
            _ => None,
        }
    }

    /// Which of IBKR's limits it counts against.
    pub(super) fn kind(&self) -> Kind {
        match self {
            Self::History(_) => Kind::History,
            Self::Snapshot { .. } => Kind::Snapshot,
            Self::Scan { .. } => Kind::Scan,
            Self::AuthStatus | Self::Tickle | Self::OpenSession | Self::Unsubscribe { .. } => {
                Kind::Upkeep
            }
            _ => Kind::Lookup,
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// One of each. A new variant does not compile here until it is added.
    pub(in crate::service::wiring::desktop) fn every_one() -> Vec<Endpoint> {
        use Endpoint as E;
        let hostile = "../iserver/account/orders?x=1&y#/\\ \r\n";
        let all = vec![
            E::AuthStatus,
            E::Tickle,
            E::OpenSession,
            E::Search {
                text: hostile.to_owned(),
                by_name: true,
            },
            E::Stocks {
                tickers: vec![hostile.to_owned(), "BRK B".to_owned()],
            },
            E::Futures {
                root: hostile.to_owned(),
            },
            E::Definitions { conids: vec![1, 2] },
            E::ContractInfo { conid: 1 },
            E::CurrencyPairs {
                currency: hostile.to_owned(),
            },
            E::Strikes {
                conid: 1,
                month: hostile.to_owned(),
            },
            E::OptionInfo {
                conid: 1,
                month: "JAN27".to_owned(),
                strike: hostile.to_owned(),
            },
            E::Snapshot {
                conids: vec![1, 2],
                fields: "31,84",
            },
            E::Unsubscribe { conid: 1 },
            E::History(HistoryQuery {
                conid: 1,
                exchange: hostile.to_owned(),
                period: "1d".to_owned(),
                bar: "1min",
                end: Some("20261221-14:30:00".to_owned()),
                outside_rth: false,
                midpoint: false,
            }),
            E::Scan {
                body: "{}".to_owned(),
            },
        ];
        for one in &all {
            match one {
                E::AuthStatus
                | E::Tickle
                | E::OpenSession
                | E::Search { .. }
                | E::Stocks { .. }
                | E::Futures { .. }
                | E::Definitions { .. }
                | E::ContractInfo { .. }
                | E::CurrencyPairs { .. }
                | E::Strikes { .. }
                | E::OptionInfo { .. }
                | E::Snapshot { .. }
                | E::Unsubscribe { .. }
                | E::History(_)
                | E::Scan { .. } => {}
            }
        }
        all
    }

    /// The whole of what can be sent. A line is added here only for market data or contract look-up.
    pub(in crate::service::wiring::desktop) const ALLOWED: [(&str, &str); 15] = [
        ("POST", "/iserver/auth/status"),
        ("POST", "/tickle"),
        ("POST", "/iserver/auth/ssodh/init"),
        ("GET", "/iserver/secdef/search"),
        ("GET", "/trsrv/stocks"),
        ("GET", "/trsrv/futures"),
        ("GET", "/trsrv/secdef"),
        ("GET", "/iserver/contract/1/info"),
        ("GET", "/iserver/currency/pairs"),
        ("GET", "/iserver/secdef/strikes"),
        ("GET", "/iserver/secdef/info"),
        ("GET", "/iserver/marketdata/snapshot"),
        ("POST", "/iserver/marketdata/unsubscribe"),
        ("GET", "/iserver/marketdata/history"),
        ("POST", "/iserver/scanner/run"),
    ];

    #[test]
    fn only_market_data_and_contract_lookup_can_be_sent_whatever_is_typed() {
        let sent: Vec<_> = every_one()
            .iter()
            .map(|one| {
                let method = if one.body().is_some() { "POST" } else { "GET" };
                (method, one.path())
            })
            .collect();
        let allowed: Vec<_> = ALLOWED
            .iter()
            .map(|(method, path)| (*method, (*path).to_owned()))
            .collect();
        assert_eq!(sent, allowed);
        for one in every_one() {
            for word in ["account", "order", "portfolio", "alert", "logout", "reply"] {
                assert!(!one.path().contains(word), "{one:?}");
            }
            let query = one.query();
            assert!(
                query
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~%=&,".contains(&byte)),
                "{query}"
            );
        }
    }

    #[test]
    fn the_session_is_never_taken_from_another_program() {
        assert_eq!(
            Endpoint::OpenSession.body().as_deref(),
            Some(r#"{"publish":true,"compete":false}"#)
        );
        let bodies: String = every_one().iter().filter_map(Endpoint::body).collect();
        assert!(!bodies.contains("\"compete\":true"));
    }
}
