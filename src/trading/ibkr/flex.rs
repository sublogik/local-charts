//! IBKR's Flex reports: what a report says, and the words the service answers with. A report is
//! read the same way whether it was fetched with the person's token or opened from a file.
//!
//! Only the `Trades` section is read. The reader below knows as much XML as these reports use
//! (elements with attributes, and the few with text in them); it takes no entity beyond XML's own
//! five and character numbers, so a report cannot make it read or fetch anything else.

use super::contract::{AssetKind, Contract, ContractId};
use super::event::Occasion;
use super::snapshot::split_exec_id;
use super::standing::{AccountId, Standing, Standings};
use super::trade::{Origin, Side, Source, Trade};
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;

/// Statements are written in New York time.
const REPORT_ZONE: &str = "America/New_York";

/// The days one account's part of a report covers.
#[derive(Clone, Debug, PartialEq)]
pub struct Covered {
    pub account: AccountId,
    /// Whole days, in milliseconds of their first and past their last moment.
    pub from_ms: i64,
    pub to_ms: i64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub covered: Vec<Covered>,
    pub trades: Vec<Trade>,
    /// Accounts the report has that the person has not called live or paper; their trades are left
    /// out until then.
    pub unknown_accounts: Vec<AccountId>,
    /// Trades that could not be read. They are counted, never guessed at.
    pub unreadable: usize,
    /// The query gives orders or sums instead of single executions, so nothing could be matched.
    pub no_executions: bool,
}

/// Why no report came.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// IBKR is still making it, or is busy: ask again a little later.
    NotYet,
    /// More than one request a second or ten a minute.
    TooMany,
    TokenExpired,
    TokenInvalid,
    /// The token is tied to another internet address.
    WrongAddress,
    QueryInvalid,
    /// The Flex service is switched off for the account.
    Inactive,
    /// Not a Flex report.
    Unreadable,
    /// Anything else, by IBKR's number.
    Other(u16),
}

impl Refusal {
    /// The service's numbers:
    /// <https://www.ibkrguides.com/clientportal/performanceandstatements/flex3error.htm>.
    fn of(code: u16) -> Self {
        match code {
            1001 | 1004..=1009 | 1019 | 1021 => Self::NotYet,
            1018 => Self::TooMany,
            1012 => Self::TokenExpired,
            1015 => Self::TokenInvalid,
            1013 => Self::WrongAddress,
            1010 | 1014 => Self::QueryInvalid,
            1011 => Self::Inactive,
            other => Self::Other(other),
        }
    }
}

/// What the service answered.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// The number to fetch the report by.
    Reference(String),
    Refused(Refusal),
    /// The report itself.
    Report,
}

pub fn read_answer(xml: &str) -> Answer {
    let (mut status, mut reference, mut code) = (String::new(), String::new(), String::new());
    let mut inside = "";
    for piece in pieces(xml) {
        match piece {
            Piece::Open { name, .. } if name == "FlexQueryResponse" => return Answer::Report,
            Piece::Open { name, .. } => inside = name,
            Piece::Text(text) => match inside {
                "Status" => status.push_str(text.trim()),
                "ReferenceCode" => reference.push_str(text.trim()),
                "ErrorCode" => code.push_str(text.trim()),
                _ => {}
            },
            Piece::Close(_) => inside = "",
            Piece::Broken => return Answer::Refused(Refusal::Unreadable),
        }
    }
    if status == "Success"
        && !reference.is_empty()
        && reference.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Answer::Reference(reference);
    }
    Answer::Refused(code.parse().map_or(Refusal::Unreadable, Refusal::of))
}

/// Reads a report. Trades of an account count as live or paper by what the person said of it.
pub fn read_report(xml: &str, standings: &Standings) -> Result<Report, Refusal> {
    let mut report = Report::default();
    let mut is_flex = false;
    let mut elements = Vec::new();
    let mut account = AccountId::default();
    let mut other_levels = false;
    let mut executions = false;
    for piece in pieces(xml) {
        // A statement names its coverage before any of its trades arrive. Do not
        // hand that coverage to the store until the whole report is accounted for.
        let (name, attributes) = match piece {
            Piece::Open {
                name,
                attributes,
                empty,
            } => {
                if elements.is_empty() {
                    if is_flex || name != "FlexQueryResponse" {
                        return Err(Refusal::Unreadable);
                    }
                    is_flex = true;
                }
                if !empty {
                    elements.push(name);
                }
                (name, attributes)
            }
            Piece::Close(name) if elements.pop() == Some(name) => continue,
            Piece::Text(_) if !elements.is_empty() => continue,
            _ => return Err(Refusal::Unreadable),
        };
        match name {
            "FlexStatement" => {
                account = AccountId::new(attributes.get("accountId"));
                if let (Some(from), Some(to)) = (
                    date(attributes.get("fromDate")),
                    date(attributes.get("toDate")),
                ) && let (Some(from_ms), Some(to_ms)) = (
                    instant(from.to_datetime(Time::midnight())),
                    to.tomorrow()
                        .ok()
                        .and_then(|day| instant(day.to_datetime(Time::midnight()))),
                ) && standings.of(&account).is_some()
                {
                    report.covered.push(Covered {
                        account: account.clone(),
                        from_ms,
                        to_ms,
                    });
                }
            }
            "Trade" => {
                let level = attributes.get("levelOfDetail");
                if !level.is_empty() && level != "EXECUTION" {
                    other_levels = true;
                    continue;
                }
                executions = true;
                let named = attributes.get("accountId");
                let account = if named.is_empty() {
                    account.clone()
                } else {
                    AccountId::new(named)
                };
                let Some(standing) = standings.of(&account) else {
                    if !report.unknown_accounts.contains(&account) {
                        report.unknown_accounts.push(account);
                    }
                    continue;
                };
                match trade(&attributes, account) {
                    Some(trade) => report.trades.push(Trade { standing, ..trade }),
                    None => report.unreadable += 1,
                }
            }
            // The other levels of detail have elements of their own.
            "Order" | "SymbolSummary" | "AssetSummary" => other_levels = true,
            _ => {}
        }
    }
    if !is_flex || !elements.is_empty() {
        return Err(Refusal::Unreadable);
    }
    report.no_executions = other_levels && !executions;
    Ok(report)
}

fn trade(row: &Attributes, account: AccountId) -> Option<Trade> {
    let quantity = number(row.get("quantity"))?;
    let price = number(row.get("tradePrice"))?;
    let when = match row.get("dateTime") {
        "" => format!("{};{}", row.get("tradeDate"), row.get("tradeTime")),
        together => together.to_owned(),
    };
    let time_ms = moment(&when)?;
    let exec_id = row.get("ibExecID");
    // An expiry, an assignment and a reinvestment have no execution id; IBKR's number of the
    // trade is as good a key, and no Gateway row can carry it.
    let (base, revision) = if exec_id.is_empty() {
        let own = [row.get("tradeID"), row.get("transactionID")]
            .into_iter()
            .find(|id| !id.is_empty())?;
        (format!("flex:{own}"), 0)
    } else {
        let (base, revision) = split_exec_id(exec_id);
        (base.to_owned(), revision)
    };
    let side = match row.get("buySell") {
        // A cancelled trade comes back with its sign turned, which takes the first one away.
        cancelled if cancelled.contains("Ca.") && quantity < 0.0 => Side::Sell,
        cancelled if cancelled.contains("Ca.") => Side::Buy,
        bought if bought.starts_with("BUY") => Side::Buy,
        sold if sold.starts_with("SELL") => Side::Sell,
        _ if quantity < 0.0 => Side::Sell,
        _ => Side::Buy,
    };
    let notes: Vec<&str> = row.get("notes").split([';', ',', ' ']).collect();
    let occasion = if notes.contains(&"Ep") {
        Occasion::Expired
    } else if notes.contains(&"A") {
        Occasion::Assigned
    } else if notes.contains(&"Ex") || notes.contains(&"AEx") {
        Occasion::Exercised
    } else if notes.contains(&"R") {
        Occasion::DividendReinvested
    } else {
        Occasion::Trade
    };
    let opens =
        row.get("openCloseIndicator") == "O" || (notes.contains(&"O") && !notes.contains(&"C"));
    let currency = row.get("currency").to_owned();
    let commission_currency = row.get("ibCommissionCurrency");
    let kind = AssetKind::of(row.get("assetCategory"));
    let symbol = match row.get("underlyingSymbol") {
        underlying if !underlying.is_empty() && kind != AssetKind::Stock => underlying,
        _ => row.get("symbol"),
    };
    Some(Trade {
        // The caller knows it.
        standing: Standing::Live,
        account,
        base,
        revision,
        source: Source::Flex,
        perm_id: row.get("ibOrderID").parse().unwrap_or(0),
        contract: Contract {
            id: ContractId {
                conid: row.get("conid").parse().unwrap_or(0),
                exchange: row.get("exchange").to_owned(),
                currency: currency.clone(),
                expiry: row.get("expiry").replace('-', ""),
                multiplier: number(row.get("multiplier")).unwrap_or(0.0),
            },
            kind,
            symbol: symbol.to_owned(),
            local_symbol: row.get("symbol").to_owned(),
            listing_exchange: row.get("listingExchange").to_owned(),
            strike: number(row.get("strike")).unwrap_or(0.0),
            right: row.get("putCall").chars().next(),
        },
        side,
        quantity: quantity.abs(),
        price,
        time_ms,
        venue: row.get("exchange").to_owned(),
        // Flex writes a cost as money lost; the Gateway writes it as money paid.
        commission: number(row.get("ibCommission"))
            .map(|paid| if paid == 0.0 { 0.0 } else { -paid }),
        commission_currency: if commission_currency.is_empty() {
            currency
        } else {
            commission_currency.to_owned()
        },
        // A trade that only opens has no result; a report writes that as 0.
        realized: number(row.get("fifoPnlRealized")).filter(|result| *result != 0.0 || !opens),
        occasion,
        order_kind: row.get("orderType").to_owned(),
        origin: Origin::Unknown,
    })
}

fn number(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', "");
    text.parse().ok().filter(|n: &f64| n.is_finite())
}

/// `20260115`, which is Client Portal's default, or `2026-01-15`. The forms with a slash are refused:
/// `01/02/2026` is a day in January for one setting and in February for another.
fn date(text: &str) -> Option<Date> {
    let digits: String = text.trim().split('-').collect();
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let part = |range: std::ops::Range<usize>| digits[range].parse::<i16>().ok();
    Date::new(part(0..4)?, part(4..6)? as i8, part(6..8)? as i8).ok()
}

/// A date and a time with one of the separators Client Portal offers: `;`, `,`, a space or `T`.
fn moment(text: &str) -> Option<i64> {
    let text = text.trim();
    let cut = text.find([';', ',', ' ', 'T']).unwrap_or(text.len());
    let day = date(&text[..cut])?;
    let clock: String = text[cut..]
        .chars()
        .skip(1)
        .filter(char::is_ascii_digit)
        .take(6)
        .collect();
    let time = if clock.len() == 6 {
        let part = |range: std::ops::Range<usize>| clock[range].parse::<i8>().ok();
        Time::new(part(0..2)?, part(2..4)?, part(4..6)?, 0).ok()?
    } else {
        // A booking has a day and no time.
        Time::midnight()
    };
    instant(day.to_datetime(time))
}

fn instant(at: DateTime) -> Option<i64> {
    let zone = TimeZone::get(REPORT_ZONE).ok()?;
    Some(zone.to_timestamp(at).ok()?.as_millisecond())
}

struct Attributes<'a>(Vec<(&'a str, String)>);

impl Attributes<'_> {
    /// Empty where the report leaves it out.
    fn get(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|(key, _)| *key == name)
            .map_or("", |(_, value)| value)
    }
}

enum Piece<'a> {
    Open {
        name: &'a str,
        attributes: Attributes<'a>,
        empty: bool,
    },
    Text(String),
    Close(&'a str),
    Broken,
}

/// XML tokens, including a broken token when the text ends midway through one.
fn pieces(xml: &str) -> impl Iterator<Item = Piece<'_>> {
    let mut rest = xml.trim_start_matches('\u{feff}');
    std::iter::from_fn(move || {
        loop {
            if rest.is_empty() {
                return None;
            }
            if let Some(tag) = rest.strip_prefix('<') {
                if let Some(comment) = tag.strip_prefix("!--") {
                    let Some(end) = comment.find("-->") else {
                        rest = "";
                        return Some(Piece::Broken);
                    };
                    rest = &comment[end + 3..];
                    continue;
                }
                let Some(end) = tag_end(tag) else {
                    rest = "";
                    return Some(Piece::Broken);
                };
                let body = &tag[..end];
                rest = &tag[end + 1..];
                if body.starts_with(['?', '!']) {
                    continue;
                }
                if let Some(name) = body.strip_prefix('/') {
                    return Some(Piece::Close(name.trim_end()));
                }
                return Some(open(body));
            }
            let end = rest.find('<').unwrap_or(rest.len());
            let text = &rest[..end];
            rest = &rest[end..];
            if !text.trim().is_empty() {
                return Some(Piece::Text(plain(text)));
            }
        }
    })
}

/// Where a tag ends; a `>` inside quotes does not end it.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    tag.bytes().position(|byte| match (quote, byte) {
        (Some(open), byte) => {
            if open == byte {
                quote = None;
            }
            false
        }
        (None, b'"' | b'\'') => {
            quote = Some(byte);
            false
        }
        (None, byte) => byte == b'>',
    })
}

fn open(body: &str) -> Piece<'_> {
    let empty = body.ends_with('/');
    let body = body.strip_suffix('/').unwrap_or(body);
    let name_end = body
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(body.len());
    let mut attributes = Vec::new();
    let mut rest = &body[name_end..];
    while let Some(equals) = rest.find('=') {
        let key = rest[..equals].trim();
        let after = rest[equals + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        attributes.push((key, plain(&after[1..=end])));
        rest = &after[end + 2..];
    }
    Piece::Open {
        name: &body[..name_end],
        attributes: Attributes(attributes),
        empty,
    }
}

/// The text with XML's own escapes undone.
fn plain(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let name = &rest[1..end];
            let sign = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((sign, end + 1))
        });
        match known {
            Some((sign, length)) => {
                out.push(sign);
                rest = &rest[length..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
