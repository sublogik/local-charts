//! What the phone says, read and checked. Fields that are not known are left alone; one that is missing,
//! out of range or of another type is an answer, not the end of the connection.

use super::pc::{Code, ToPhone};
use local_charts_market_core::Timeframe;
use local_charts_market_core::market::session::SessionMode;
use serde::Deserialize;
use serde_json::Value;

const MAX_ID: u64 = 2_147_483_647;
const MAX_SYMBOL: usize = 128;
const MAX_QUERY: usize = 64;
const MAX_APP: usize = 32;
/// The times a page can be asked for before: 1900 to 2100.
const TIMES: std::ops::RangeInclusive<i64> = -2_208_988_800_000..=4_102_444_800_000;
/// Room for more versions than there will be.
const MAX_VERSIONS: usize = 32;

/// What a phone last applied of a series.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub(in crate::link) struct Have {
    pub epoch: String,
    pub rev: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::link) struct Subscribe {
    pub sub: u32,
    pub symbol: String,
    pub timeframe: Timeframe,
    pub session: SessionMode,
    pub have: Option<Have>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::link) enum FromPhone {
    Hello { versions: Vec<u32> },
    Subscribe(Subscribe),
    Unsubscribe { sub: u32 },
    History { id: u32, sub: u32, before: i64 },
    Search { id: u32, query: String },
    Ping { id: u32 },
}

/// A message that is not one of [`FromPhone`].
#[derive(Clone, Debug, PartialEq)]
pub(in crate::link) enum Unread {
    /// Not a JSON object: whoever sent it does not speak this protocol.
    Foreign,
    /// Answered with this.
    Answer(Box<ToPhone>),
}

#[derive(Deserialize)]
struct Hello {
    v: Vec<u32>,
    app: String,
}

#[derive(Deserialize)]
struct RawSubscribe {
    sub: u32,
    feed: String,
    symbol: String,
    interval: String,
    session: String,
    #[serde(default)]
    have: Option<Have>,
}

#[derive(Deserialize)]
struct Unsubscribe {
    sub: u32,
}

#[derive(Deserialize)]
struct History {
    id: u32,
    sub: u32,
    before: i64,
}

#[derive(Deserialize)]
struct Search {
    id: u32,
    feed: String,
    query: String,
}

#[derive(Deserialize)]
struct Ping {
    id: u32,
}

/// Reads one text message.
pub(in crate::link) fn read(text: &str) -> Result<FromPhone, Unread> {
    let value: Value = serde_json::from_str(text).map_err(|_| Unread::Foreign)?;
    let Value::Object(fields) = &value else {
        return Err(Unread::Foreign);
    };
    let number = |name: &str| {
        fields
            .get(name)
            .and_then(Value::as_u64)
            .filter(|number| (1..=MAX_ID).contains(number))
            .map(|number| number as u32)
    };
    let id = number("id");
    // An answer names the request, or the chart where the request has no number of its own.
    let sub = number("sub").filter(|_| id.is_none());
    let kind = fields.get("type").and_then(Value::as_str);
    let refused = |code| {
        Unread::Answer(Box::new(match sub {
            // How a subscription is doing is said in its `feed`, this too.
            Some(sub) if kind == Some("subscribe") => ToPhone::refused(sub, code),
            _ => ToPhone::Error {
                id,
                sub,
                code,
                retry_ms: None,
            },
        }))
    };
    let Some(kind) = kind else {
        return Err(refused(Code::BadRequest));
    };
    let known = matches!(
        kind,
        "hello" | "subscribe" | "unsubscribe" | "history" | "search" | "ping"
    );
    if !known {
        return Err(refused(Code::UnknownType));
    }
    checked(kind, &value).map_err(refused)
}

fn fields<T: for<'de> Deserialize<'de>>(value: &Value) -> Result<T, Code> {
    T::deserialize(value).map_err(|_| Code::BadRequest)
}

fn number(value: u32) -> Result<u32, Code> {
    ((1..=MAX_ID).contains(&u64::from(value)))
        .then_some(value)
        .ok_or(Code::BadRequest)
}

/// `text` without the space around it, if it holds something and at most `most` characters.
fn words(text: &str, most: usize) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= most && !text.contains(char::is_control))
        .then_some(text)
}

fn checked(kind: &str, value: &Value) -> Result<FromPhone, Code> {
    Ok(match kind {
        "hello" => {
            let hello: Hello = fields(value)?;
            if hello.v.is_empty()
                || hello.v.len() > MAX_VERSIONS
                || hello.app.chars().count() > MAX_APP
            {
                return Err(Code::BadRequest);
            }
            FromPhone::Hello { versions: hello.v }
        }
        "subscribe" => {
            let raw: RawSubscribe = fields(value)?;
            let sub = number(raw.sub)?;
            if raw.feed != "IBKR" {
                return Err(Code::UnsupportedFeed);
            }
            if raw.symbol.len() > MAX_SYMBOL {
                return Err(Code::BadRequest);
            }
            FromPhone::Subscribe(Subscribe {
                sub,
                symbol: words(&raw.symbol, MAX_SYMBOL)
                    .filter(|symbol| symbol.is_ascii())
                    .ok_or(Code::UnknownSymbol)?
                    .to_owned(),
                timeframe: super::timeframe(&raw.interval).ok_or(Code::UnsupportedInterval)?,
                session: super::session_mode(&raw.session).ok_or(Code::BadRequest)?,
                have: raw.have,
            })
        }
        "unsubscribe" => FromPhone::Unsubscribe {
            sub: number(fields::<Unsubscribe>(value)?.sub)?,
        },
        "history" => {
            let raw: History = fields(value)?;
            if !TIMES.contains(&raw.before) {
                return Err(Code::BadRequest);
            }
            FromPhone::History {
                id: number(raw.id)?,
                sub: number(raw.sub)?,
                before: raw.before,
            }
        }
        "search" => {
            let raw: Search = fields(value)?;
            let id = number(raw.id)?;
            if raw.feed != "IBKR" {
                return Err(Code::UnsupportedFeed);
            }
            FromPhone::Search {
                id,
                query: words(&raw.query, MAX_QUERY)
                    .ok_or(Code::BadRequest)?
                    .to_owned(),
            }
        }
        _ => FromPhone::Ping {
            id: number(fields::<Ping>(value)?.id)?,
        },
    })
}
