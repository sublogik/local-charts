use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Provider {
    pub source: Source,
    pub name: Arc<str>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Symbol,
    Watchlist,
    Positions,
    #[default]
    Market,
}

/// Supplied by the slot's link group and the local list/position owners.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Context {
    pub symbol: Option<Symbol>,
    pub watchlist: Arc<[Symbol]>,
    pub positions: Arc<[Symbol]>,
    pub canadian: bool,
}

impl Context {
    pub(crate) fn listings(&self) -> impl Iterator<Item = &Symbol> {
        self.symbol
            .iter()
            .chain(&*self.watchlist)
            .chain(&*self.positions)
    }
}

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Settings {
    pub scope: Scope,
    pub disabled: BTreeSet<Source>,
    pub search: String,
    pub unread: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum State {
    #[default]
    Loading,
    Ready,
    Asleep,
    Lost,
    ReadOnly(Arc<str>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Body {
    Loading,
    Ready(Article),
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reader {
    pub row: Headline,
    pub body: Body,
}

/// A non-identifying lifetime shared by snapshots of one entitlement directory.
/// A new worker or a changed provider list invalidates all saved previews.
#[derive(Clone, Debug, Default)]
pub struct Audience(Option<Arc<()>>);

impl Audience {
    pub(crate) fn fresh() -> Self {
        Self(Some(Arc::new(())))
    }
}

impl PartialEq for Audience {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for Audience {}

/// Latest successful check for the visible selection, even when a later
/// attempt failed. A public feed must never advance the paused IBKR clock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Checks {
    pub ibkr: Option<i64>,
    pub sec: Option<i64>,
    pub finnhub: Option<i64>,
}

impl Checks {
    pub fn latest(self) -> Option<i64> {
        self.ibkr.max(self.sec).max(self.finnhub)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub audience: Audience,
    pub revision: u64,
    pub state: State,
    pub as_of: Option<i64>,
    pub checks: Checks,
    pub now: i64,
    pub context: Context,
    pub settings: Settings,
    pub providers: Arc<[Provider]>,
    pub page: Page,
    pub reader: Option<Reader>,
    pub refreshing: bool,
    pub more_history: bool,
    pub unavailable: Arc<[Source]>,
    /// Sources that need something first, a key or a contact, and are not asked meanwhile.
    pub missing: Arc<[Source]>,
    pub storage_error: bool,
    pub incomplete: bool,
}

/// A borrow, so a frame can report the same wishes without copying a list.
/// The planner grants broad tape lines separately from finite history.
pub struct Wants<'a> {
    pub symbols: Option<&'a [Symbol]>,
    pub history: &'a [Symbol],
    pub tape: bool,
    ibkr: bool,
    providers: &'a [Provider],
    pub disabled: &'a BTreeSet<Source>,
    pub article: Option<&'a StoryId>,
}

impl Wants<'_> {
    pub fn sources(&self) -> impl Iterator<Item = &Source> {
        self.archive_sources()
            .filter(|source| self.ibkr || !matches!(source, Source::Ibkr(_)))
    }

    /// During a disconnection the last directory still authorizes local reads.
    pub(crate) fn archive_sources(&self) -> impl Iterator<Item = &Source> {
        self.providers
            .iter()
            .map(|p| &p.source)
            .filter(|source| !self.disabled.contains(*source))
    }
}

impl Snapshot {
    /// Whether a page would draw both alike. The clock counts by the minute, as headlines show it.
    pub fn looks_like(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.now / 60_000 == other.now / 60_000
            && self.state == other.state
            && self.audience == other.audience
            && self.checks == other.checks
            && self.context == other.context
            && self.settings == other.settings
            && self.providers == other.providers
            && self.page.rows.len() == other.page.rows.len()
            && self.reader == other.reader
            && self.unavailable == other.unavailable
            && self.missing == other.missing
            && (self.refreshing, self.more_history) == (other.refreshing, other.more_history)
            && (self.storage_error, self.incomplete) == (other.storage_error, other.incomplete)
    }

    pub fn wants(&self) -> Wants<'_> {
        let symbols = match self.settings.scope {
            Scope::Market => None,
            Scope::Watchlist => Some(&*self.context.watchlist),
            Scope::Positions => Some(&*self.context.positions),
            Scope::Symbol => Some(self.context.symbol.as_slice()),
        };
        let awake = self.state != State::Asleep;
        let providers = if awake && !symbols.is_some_and(<[_]>::is_empty) {
            &*self.providers
        } else {
            &[]
        };
        let ibkr = matches!(self.state, State::Ready | State::ReadOnly(_))
            && providers.iter().any(|p| {
                matches!(p.source, Source::Ibkr(_)) && !self.settings.disabled.contains(&p.source)
            });
        Wants {
            symbols,
            ibkr,
            history: if ibkr {
                symbols.unwrap_or_default()
            } else {
                &[]
            },
            tape: ibkr && symbols.is_none(),
            providers,
            disabled: &self.settings.disabled,
            article: self
                .reader
                .as_ref()
                .filter(|r| {
                    ibkr && r.body == Body::Loading
                        && matches!(r.row.key.source, Source::Ibkr(_))
                        && providers.iter().any(|p| p.source == r.row.key.source)
                        && !self.settings.disabled.contains(&r.row.key.source)
                })
                .map(|r| &r.row.key),
        }
    }
}

/// A browser, clipboard, settings or group navigation request leaves News.
/// The coordinator handles it only in response to the person's gesture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Intent {
    Browse(Link),
    Copy(Arc<str>),
    LinkSymbol(Topic),
    ConfigureFinnhub,
    Reconnect,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Scope(Scope),
    Source(Source, bool),
    AllSources(bool),
    Search(String),
    Unread(bool),
    Read(StoryId, bool),
    Open(StoryId),
    RetryArticle(StoryId),
    Back,
    Page(Seek),
    More,
    Refresh,
    Intent(Intent),
}
