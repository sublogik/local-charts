//! Market-wide feeds only. No list, ticker, account, search or user contact
//! enters either request. Publisher links are data for the reader, never GETs.
use super::Failure;
use crate::model::news::{
    Article, Link, MAX_TAGS, Source, Story, StoryId, Topic, decode, valid_ticker,
};
use crate::service::{keychain::api_keys::ApiKeyStore, net::agent::FollowingAgent};
use degenview_fundamentals::CompanyFilings;
use http::HeaderValue;
use serde::Deserialize;
use std::time::Duration;
use zeroize::Zeroizing;

const MARKET: &str = "https://finnhub.io/api/v1/news?category=general";
const EDGAR: &str = "https://www.sec.gov/cgi-bin/browse-edgar?action=getcurrent&owner=include&count=100&output=atom";
const LIMIT: usize = 300;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PublicFeed {
    Sec,
    Finnhub,
}

impl PublicFeed {
    pub fn source(self) -> Source {
        match self {
            Self::Sec => Source::Sec,
            Self::Finnhub => Source::Finnhub,
        }
    }
}

pub trait Public: Send + Sync {
    /// Changes when a key is added, removed or replaced. Never reads the key.
    fn revision(&self) -> u64 {
        0
    }
    fn available(&self, feed: PublicFeed) -> bool;
    fn fetch(&self, feed: PublicFeed) -> Result<Vec<Story>, Failure>;
}

// The distributor can supply a project contact at build time. The
// person's own EDGAR setting is never an argument to a News request.
const PROJECT: Option<&str> = option_env!("LOCAL_CHARTS_SEC_PROJECT_CONTACT");

fn contact(project: Option<&str>) -> Option<&str> {
    project
        .map(str::trim)
        .filter(|s| degenview_fundamentals::is_contact(s))
}

fn request(
    feed: PublicFeed,
    project: Option<&str>,
    read_key: impl FnOnce() -> Option<String>,
) -> Result<(&'static str, &'static str, HeaderValue), Failure> {
    match feed {
        PublicFeed::Sec => {
            let address = contact(project).ok_or(Failure::Unavailable)?;
            let agent = HeaderValue::from_str(&format!("Local Charts {address}"))
                .map_err(|_| Failure::Unavailable)?;
            Ok((EDGAR, "User-Agent", agent))
        }
        PublicFeed::Finnhub => {
            let key = Zeroizing::new(read_key().ok_or(Failure::Unavailable)?);
            let mut token = HeaderValue::from_str(&key).map_err(|_| Failure::Unavailable)?;
            token.set_sensitive(true);
            Ok((MARKET, "X-Finnhub-Token", token))
        }
    }
}

pub struct Feeds {
    agent: FollowingAgent,
}

impl Default for Feeds {
    fn default() -> Self {
        Self {
            agent: FollowingAgent::new(|c| {
                c.https_only(true)
                    .timeout_global(Some(Duration::from_secs(12)))
                    .http_status_as_error(false)
            }),
        }
    }
}

impl Public for Feeds {
    fn revision(&self) -> u64 {
        ApiKeyStore::finnhub().stamp().revision
    }

    fn available(&self, feed: PublicFeed) -> bool {
        match feed {
            PublicFeed::Sec => contact(PROJECT).is_some(),
            PublicFeed::Finnhub => ApiKeyStore::finnhub().is_configured(),
        }
    }

    fn fetch(&self, feed: PublicFeed) -> Result<Vec<Story>, Failure> {
        let (url, header, value) = request(feed, PROJECT, || ApiKeyStore::finnhub().api_key())?;
        // get_for disables redirects, including same-host redirects with a key.
        let mut answer = self
            .agent
            .get_for(url)
            .get(url)
            .header(header, value)
            .call()
            .map_err(|_| Failure::Unavailable)?;
        if answer.status().as_u16() != 200 {
            return Err(Failure::Refused(answer.status().as_u16().into()));
        }
        let bytes = answer
            .body_mut()
            .with_config()
            .limit(2_000_000)
            .read_to_vec()
            .map_err(|_| Failure::Malformed)?;
        match feed {
            PublicFeed::Sec => edgar(std::str::from_utf8(&bytes).map_err(|_| Failure::Malformed)?),
            PublicFeed::Finnhub => market(&bytes),
        }
    }
}

#[derive(Deserialize)]
struct MarketItem {
    id: u64,
    datetime: i64,
    headline: String,
    #[serde(default)]
    related: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

fn market(bytes: &[u8]) -> Result<Vec<Story>, Failure> {
    let items: Vec<serde_json::Value> =
        serde_json::from_slice(bytes).map_err(|_| Failure::Malformed)?;
    let empty = items.is_empty();
    let stories: Vec<_> = items
        .into_iter()
        .filter_map(|item| {
            let item: MarketItem = serde_json::from_value(item).ok()?;
            if item.id == 0 {
                return None;
            }
            let key = StoryId::new(Source::Finnhub, &item.id.to_string())?;
            let mut story = Story::new(key, item.datetime.checked_mul(1000), &item.headline)?;
            if let Some(related) = item.related {
                story.topics = related
                    .split(',')
                    .map(str::trim)
                    .filter(|s| valid_ticker(s))
                    .take(MAX_TAGS)
                    .map(|s| Topic::Us(s.to_ascii_uppercase().into()))
                    .collect();
            }
            // A summary is not a licensed full article. Link to the original.
            story.article = Some(Article::from_text("", item.url.as_deref()));
            Some(story)
        })
        .take(LIMIT)
        .collect();
    if !empty && stories.is_empty() {
        Err(Failure::Malformed)
    } else {
        Ok(stories)
    }
}

fn filing(cik: u64, accession: &str, title: &str, at: i64, url: &str) -> Option<Story> {
    if !Topic::Cik(cik).valid()
        || accession.is_empty()
        || !accession.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    let key = StoryId::new(Source::Sec, &format!("{cik}:{accession}"))?;
    let mut story = Story::new(key, Some(at), title)?;
    story.topics.push(Topic::Cik(cik));
    story.article = Some(Article {
        text: "".into(),
        link: Some(Link::parse(url)?),
    });
    Some(story)
}

/// Accept only an already available Fundamentals snapshot. Do not ask the
/// fundamentals service for holdings (it can consult another data provider).
pub fn filings(company: &CompanyFilings) -> impl Iterator<Item = Story> + '_ {
    company.filings.iter().filter_map(|f| {
        let title = format!("{} · {} {}", f.form, company.name, f.description);
        filing(
            company.cik.number(),
            &f.accession,
            &title,
            f.accepted_ms,
            &f.index_url(company.cik),
        )
    })
}

fn edgar(feed: &str) -> Result<Vec<Story>, Failure> {
    // Read just the documented Atom fields. No XML parser, entity resolution
    // or arbitrary paths from links. EDGAR emits one entry per filer.
    if !feed.contains("<feed") || !feed.contains("</feed>") {
        return Err(Failure::Malformed);
    }
    let mut entries = feed.split("<entry>").skip(1).peekable();
    let empty = entries.peek().is_none();
    let stories: Vec<_> = entries
        .take(LIMIT)
        .filter_map(|entry| edgar_entry(entry).ok())
        .collect();
    if !empty && stories.is_empty() {
        Err(Failure::Malformed)
    } else {
        Ok(stories)
    }
}

fn edgar_entry(entry: &str) -> Result<Story, Failure> {
    let entry = entry.split_once("</entry>").ok_or(Failure::Malformed)?.0;
    let field = |start: &str, end: &str| {
        entry
            .split_once(start)?
            .1
            .split_once(end)
            .map(|v| v.0.trim())
    };
    let title = field("<title>", "</title>").ok_or(Failure::Malformed)?;
    let at = field("<updated>", "</updated>")
        .and_then(|s| s.parse::<jiff::Timestamp>().ok())
        .ok_or(Failure::Malformed)?;
    let url = decode(field("href=\"", "\"").ok_or(Failure::Malformed)?);
    let path = url
        .strip_prefix("https://www.sec.gov/Archives/edgar/data/")
        .ok_or(Failure::Malformed)?;
    let (cik, path) = path.split_once('/').ok_or(Failure::Malformed)?;
    let (folder, file) = path.split_once('/').ok_or(Failure::Malformed)?;
    if !cik.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Failure::Malformed);
    }
    let cik = cik.parse().map_err(|_| Failure::Malformed)?;
    let accession = file
        .strip_suffix("-index.htm")
        .or_else(|| file.strip_suffix("-index.html"))
        .ok_or(Failure::Malformed)?;
    if folder.is_empty() || folder != accession.replace('-', "") {
        return Err(Failure::Malformed);
    }
    filing(cik, accession, title, at.as_millisecond(), &url).ok_or(Failure::Malformed)
}

#[cfg(test)]
mod tests;
