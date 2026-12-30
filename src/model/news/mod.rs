//! Values shared by the news archive, its readers and the panel. Times are UTC milliseconds.
mod panel;
mod reaction;
pub(crate) use reaction::{Prices, Reaction};
mod saved;
mod text;
pub use panel::*;
pub use saved::Saved;

use std::sync::Arc;
pub use text::{Link, clean};
pub(crate) use text::{decode, plain};

pub const MAX_HEADLINES: usize = 500;
pub const MAX_TITLE: usize = 1024;
pub const MAX_BODY: usize = 128 * 1024;
pub const MAX_SEARCH: usize = 128;
pub const MAX_TAGS: usize = 16;

/// IBKR joins codes with '+'. A provider must not be able to add another one.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Code(Arc<str>);

impl Code {
    pub fn new(value: &str) -> Option<Self> {
        (!value.is_empty()
            && value.len() <= 32
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')))
        .then(|| Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Source {
    Ibkr(Code),
    Sec,
    Finnhub,
}

impl Source {
    pub fn label(&self) -> &str {
        match self {
            Self::Ibkr(code) => code.as_str(),
            Self::Sec => "SEC",
            Self::Finnhub => "Finnhub",
        }
    }

    pub(crate) fn key(&self) -> String {
        match self {
            Self::Ibkr(code) => format!("ib:{}", code.as_str()),
            Self::Sec => "sec".into(),
            Self::Finnhub => "fh".into(),
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "sec" => Some(Self::Sec),
            "fh" => Some(Self::Finnhub),
            _ => Code::new(value.strip_prefix("ib:")?).map(Self::Ibkr),
        }
    }
}

/// Public feeds identify a US company by ticker or CIK. Only the host's verified US
/// listing may supply those aliases. Two contracts with the same ticker stay separate.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Symbol {
    /// IBKR's number of the contract; 0 while it is not known.
    pub conid: i32,
    pub ticker: Arc<str>,
    pub us_ticker: Option<Arc<str>>,
    pub cik: Option<u64>,
}

impl Symbol {
    pub fn new(conid: i32, ticker: &str) -> Option<Self> {
        (conid > 0 && valid_ticker(ticker)).then(|| Self {
            conid,
            ticker: ticker.into(),
            us_ticker: None,
            cik: None,
        })
    }

    /// A market IBKR's number is not known for: found by its other names until it is.
    pub fn unnumbered(ticker: &str) -> Option<Self> {
        valid_ticker(ticker).then(|| Self {
            conid: 0,
            ticker: ticker.into(),
            us_ticker: None,
            cik: None,
        })
    }

    /// The same listing, whether or not its number was known at the time.
    pub fn is_same_market(&self, other: &Self) -> bool {
        self.ticker == other.ticker
            && self.us_ticker == other.us_ticker
            && (self.conid == other.conid || self.conid == 0 || other.conid == 0)
    }

    pub fn topics(&self) -> impl Iterator<Item = Topic> {
        (self.conid > 0)
            .then(|| Topic::Contract(self.conid, self.ticker.clone()))
            .into_iter()
            .chain(self.us_ticker.clone().map(Topic::Us))
            .chain(self.cik.map(Topic::Cik))
    }
}

pub(crate) fn valid_ticker(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 48
        && s.chars()
            .all(|c| c.is_alphanumeric() || ".:/ !-_^".contains(c))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Topic {
    Contract(i32, Arc<str>),
    Us(Arc<str>),
    Cik(u64),
}

impl Topic {
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Contract(id, _) => format!("ib:{id}"),
            Self::Us(ticker) => format!("us:{}", ticker.to_ascii_uppercase()),
            Self::Cik(cik) => format!("sec:{cik}"),
        }
    }

    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Contract(id, ticker) => *id > 0 && valid_ticker(ticker),
            Self::Us(ticker) => valid_ticker(ticker),
            Self::Cik(id) => (1..=9_999_999_999).contains(id),
        }
    }

    pub fn ticker(&self) -> Option<&str> {
        match self {
            Self::Contract(_, ticker) | Self::Us(ticker) => Some(ticker),
            Self::Cik(_) => None,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct StoryId {
    pub source: Source,
    pub id: Arc<str>,
}

impl StoryId {
    pub(crate) fn valid_id(id: &str) -> bool {
        !id.is_empty() && id.len() <= 256 && id.bytes().all(|b| b.is_ascii_graphic())
    }

    pub fn new(source: Source, id: &str) -> Option<Self> {
        Self::valid_id(id).then(|| Self {
            source,
            id: id.into(),
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Article {
    pub text: Arc<str>,
    pub link: Option<Link>,
}

impl Article {
    pub fn from_text(raw: &str, url: Option<&str>) -> Self {
        let (text, embedded) = text::article(raw);
        let link = url.and_then(Link::parse).or(embedded);
        Self {
            text: text.into(),
            link,
        }
    }
}

/// Inbound data. Article bodies go straight to disk, never into list rows.
pub struct Story {
    pub key: StoryId,
    pub published: Option<i64>,
    pub title: String,
    pub topics: Vec<Topic>,
    pub article: Option<Article>,
}

impl Story {
    pub fn new(key: StoryId, published: Option<i64>, title: &str) -> Option<Self> {
        let title = clean(title, MAX_TITLE);
        if title.is_empty() {
            return None;
        }
        Some(Self {
            key,
            published: published.filter(|t| valid_time(*t)),
            title,
            topics: Vec::new(),
            article: None,
        })
    }
}

pub(crate) fn valid_time(ms: i64) -> bool {
    (1..=253_402_300_799_999).contains(&ms)
}

/// A unique tie-breaker for articles published in the same second. Unknown times sort last.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Cursor {
    pub published: Option<i64>,
    pub row: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Headline {
    pub cursor: Cursor,
    pub key: StoryId,
    pub title: Arc<str>,
    pub topics: Arc<[Topic]>,
    pub read: bool,
    pub link: Option<Link>,
}

/// The source page and permission set behind a headline shown outside News.
/// A click may open only that story in that same reader.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoryTarget {
    pub page: u64,
    pub audience: Audience,
    pub key: StoryId,
}

/// A compact read-only preview. No article, link, watchlist or position data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Brief {
    pub target: StoryTarget,
    pub published: Option<i64>,
    pub title: Arc<str>,
}

pub type Briefs = Arc<[Arc<Brief>]>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Marker {
    pub conid: i32,
    pub at: i64,
    pub key: StoryId,
    pub title: Arc<str>,
}

impl Headline {
    /// A market-wide story, ticker coincidence or receipt time cannot place a chart marker.
    pub fn marker(&self, symbol: &Symbol) -> Option<Marker> {
        let at = self.cursor.published?;
        self.topics
            .iter()
            .any(|topic| match topic {
                Topic::Contract(id, _) => *id == symbol.conid,
                Topic::Us(ticker) => symbol
                    .us_ticker
                    .as_ref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(ticker)),
                Topic::Cik(id) => symbol.cik == Some(*id),
            })
            .then(|| Marker {
                conid: symbol.conid,
                at,
                key: self.key.clone(),
                title: self.title.clone(),
            })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Seek {
    #[default]
    Latest,
    Older(Cursor),
    Newer(Cursor),
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub seek: Seek,
    pub rows: Arc<[Headline]>,
    pub has_older: bool,
    pub has_newer: bool,
}

#[cfg(test)]
mod tests;
