//! One News worker per confirmed login. The coordinator drops it on identity
//! change, and owns no worker when trading is off. No frame waits for SQLite.
mod feeds;
mod jobs;
pub(crate) mod pages;

pub use crate::model::news::*;
pub use crate::service::news::{
    Batch, Failure, Feeds, History, Ibkr, Public, PublicFeed, Tape, connect, filings,
};
pub use crate::service::notify::Notify;
pub use crate::store::news::{Archive, Filter};
pub use crate::ui::news::{Kept, View};

use crate::store::news::Edits;
use feeds::Subscriptions;
use jobs::{Job, Lane};
pub use pages::{Around, Listing, NewsHost, Wire};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Stable content id, supplied by the panel host.
pub type Id = u64;

#[derive(Default)]
struct Panel {
    snapshot: Snapshot,
    seek: Seek,
    reload: bool,
    reload_reader: bool,
    registering: bool,
}

impl Panel {
    fn reset(&mut self) {
        self.seek = Seek::Latest;
        self.snapshot.page = Page::default();
        self.snapshot.reader = None;
        self.reload = true;
        self.reload_reader = false;
        self.registering = false;
    }

    fn switch(&mut self, action: Action) {
        if matches!(
            action,
            Action::Scope(_) | Action::Source(..) | Action::AllSources(_)
        ) {
            self.snapshot.as_of = None;
            self.snapshot.checks = Checks::default();
        }
        let settings = &mut self.snapshot.settings;
        match action {
            Action::Scope(scope) => settings.scope = scope,
            Action::Search(search) => settings.search = search.chars().take(MAX_SEARCH).collect(),
            Action::Unread(on) => settings.unread = on,
            Action::Source(source, on) => {
                if on {
                    settings.disabled.remove(&source);
                } else if self.snapshot.providers.iter().any(|p| p.source == source) {
                    settings.disabled.insert(source);
                }
            }
            Action::AllSources(on) => {
                settings.disabled.clear();
                if !on {
                    settings
                        .disabled
                        .extend(self.snapshot.providers.iter().map(|p| p.source.clone()));
                }
            }
            Action::Page(seek) => {
                let page = &self.snapshot.page;
                // A registered but not yet loaded panel can resume its kept
                // cursor. A later click must be for a real page boundary.
                let boundary = match seek {
                    Seek::Latest => page.has_newer,
                    Seek::Newer(c) => {
                        page.has_newer && page.rows.first().is_some_and(|r| r.cursor == c)
                    }
                    Seek::Older(c) => {
                        page.has_older && page.rows.last().is_some_and(|r| r.cursor == c)
                    }
                };
                if !boundary && !self.registering {
                    return;
                }
                self.registering = false;
                self.seek = seek;
                self.snapshot.reader = None;
                self.reload = true;
                return;
            }
            Action::Back => {
                self.snapshot.reader = None;
                self.reload = true;
                return;
            }
            _ => return,
        }
        self.reset();
    }

    fn load(&mut self, archive: &Archive, limit: usize) -> Result<(), Failure> {
        self.registering = false;
        let snap = &mut self.snapshot;
        let wants = snap.wants();
        let sources: Vec<_> = wants.archive_sources().cloned().collect();
        let filter = Filter {
            symbols: wants.symbols,
            labels: Some(&snap.context),
            sources: &sources,
            search: &snap.settings.search,
            unread: snap.settings.unread,
        };
        let mut page = archive
            .page(&filter, self.seek, limit)
            .map_err(|_| Failure::Storage)?;
        if page.rows.is_empty() && self.seek != Seek::Latest {
            self.seek = Seek::Latest;
            page = archive
                .page(&filter, self.seek, limit)
                .map_err(|_| Failure::Storage)?;
        }
        if self.reload_reader
            && let Some(reader) = &snap.reader
        {
            let key = &reader.row.key;
            let row = archive
                .headline(key, filter.symbols)
                .map_err(|_| Failure::Storage)?;
            let body = match archive.article(key).map_err(|_| Failure::Storage)? {
                Some(article) if !matches!(&reader.body, Body::Ready(body) if *body == article) => {
                    Body::Ready(article)
                }
                _ => reader.body.clone(),
            };
            snap.reader = Some(Reader { row, body });
        }
        self.reload_reader = false;
        snap.page = page;
        snap.revision = snap.revision.wrapping_add(1);
        self.reload = false;
        Ok(())
    }
}

fn panel_reload(panels: &mut BTreeMap<Id, Panel>) {
    for panel in panels.values_mut() {
        panel.reload = true;
    }
}

pub struct Desk {
    archive: Archive,
    audience: Audience,
    panels: BTreeMap<Id, Panel>,
    feeds: Subscriptions,
    articles: Vec<(StoryId, Job<Article>)>,
    connection: State,
    storage_error: bool,
}

impl Desk {
    /// Construct on a worker. The archive's opaque owner is stable across
    /// restarts for one login only, independent of the connection generation.
    pub fn new(archive: Archive, public: Arc<dyn Public>) -> Self {
        Self {
            archive,
            audience: Audience::fresh(),
            panels: BTreeMap::new(),
            feeds: Subscriptions::new(public),
            articles: Vec::new(),
            connection: State::Loading,
            storage_error: false,
        }
    }

    /// Supply only a fresh connection for the same login. On loss the last
    /// directory stays readable until the new login's entitlements are known.
    pub fn connection(&mut self, ibkr: Option<Arc<dyn Ibkr>>, reason: Option<Arc<str>>) {
        self.connection = if ibkr.is_none() {
            State::Lost
        } else {
            reason.map_or(State::Ready, State::ReadOnly)
        };
        self.articles.clear();
        if ibkr.is_some() {
            self.audience = Audience::fresh();
        }
        self.feeds.connection(ibkr);
        self.directory();
    }

    fn directory(&mut self) {
        for panel in self.panels.values_mut() {
            let snap = &mut panel.snapshot;
            snap.state = self.connection.clone();
            snap.audience = self.audience.clone();
            if snap.providers != self.feeds.providers {
                // Never expose a revoked source, even before the page reloads or if SQLite fails.
                snap.page = Page::default();
                snap.as_of = None;
                snap.checks = Checks::default();
            }
            snap.providers = self.feeds.providers.clone();
            if snap
                .reader
                .as_ref()
                .is_some_and(|r| !snap.providers.iter().any(|p| p.source == r.row.key.source))
            {
                snap.reader = None;
            }
            panel.reload = true;
        }
        self.feeds.plan(&self.panels);
    }

    /// Register or replace a visible slot. Updating a linked symbol clears
    /// that slot's selection and pagination before anything new can arrive.
    pub fn show(&mut self, id: Id, context: Context, settings: Settings) {
        let fresh = !self.panels.contains_key(&id);
        let panel = self.panels.entry(id).or_default();
        panel.reset();
        panel.registering = fresh;
        panel.snapshot.as_of = None;
        panel.snapshot.checks = Checks::default();
        panel.snapshot.audience = self.audience.clone();
        panel.snapshot.context = context;
        panel.snapshot.settings = settings;
        panel.snapshot.providers = self.feeds.providers.clone();
        panel.snapshot.state = self.connection.clone();
        panel.snapshot.missing = self.feeds.missing.clone();
        self.retain_articles();
        self.feeds.plan(&self.panels);
        for slot in self.panels.values_mut() {
            slot.reload = true;
        }
    }

    /// What surrounds a page changed: another chart, another list, or only a contract's number,
    /// which leaves the reader and the place in the list alone.
    pub fn follow(&mut self, id: Id, context: Context) {
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        let snap = &mut panel.snapshot;
        if snap.context == context {
            return;
        }
        let same = match (&snap.context.symbol, &context.symbol) {
            (Some(old), Some(new)) => old.is_same_market(new),
            (old, new) => old == new,
        };
        snap.context = context;
        if snap.settings.scope == Scope::Symbol && !same {
            snap.as_of = None;
            snap.checks = Checks::default();
            panel.reset();
            self.retain_articles();
        }
        panel_reload(&mut self.panels);
        self.feeds.plan(&self.panels);
    }

    /// Whether IBKR's news is connected.
    pub fn is_connected(&self) -> bool {
        self.feeds.ibkr.is_some()
    }

    /// Whether the pages say that IBKR's news is not connected.
    pub fn is_lost(&self) -> bool {
        self.connection == State::Lost
    }

    /// The live feeds that pages of the whole market want now.
    pub fn tapes(&self) -> Vec<Code> {
        let mut codes = Vec::new();
        for panel in self.panels.values() {
            let wants = panel.snapshot.wants();
            for source in wants.sources().filter(|_| wants.tape) {
                if let Source::Ibkr(code) = source
                    && !codes.contains(code)
                {
                    codes.push(code.clone());
                }
            }
        }
        codes
    }

    pub fn hide(&mut self, id: Id) {
        self.panels.remove(&id);
        self.feeds.plan(&self.panels);
        self.retain_articles();
        for slot in self.panels.values_mut() {
            slot.reload = true;
        }
    }

    pub fn snapshot(&self, id: Id) -> Option<&Snapshot> {
        self.panels.get(&id).map(|p| &p.snapshot)
    }

    /// Local data only. Called with existing company snapshots, never to
    /// trigger a lookup. Stream batches to SQLite instead of retaining them.
    pub fn company(
        &mut self,
        company: &degenview_fundamentals::CompanyFilings,
        now: i64,
    ) -> Result<(), Failure> {
        if !self
            .panels
            .values()
            .any(|p| p.snapshot.wants().sources().any(|s| *s == Source::Sec))
        {
            return Ok(());
        }
        let mut rows = filings(company);
        loop {
            let batch: Vec<_> = rows.by_ref().take(100).collect();
            if batch.is_empty() {
                break;
            }
            let Ok(edits) = self.archive.ingest(&batch, now) else {
                self.storage_error = true;
                return Err(Failure::Storage);
            };
            self.changed(edits);
        }
        Ok(())
    }

    fn changed(&mut self, edits: Edits) {
        if !edits.added && edits.revised.is_empty() {
            return;
        }
        for slot in self.panels.values_mut() {
            slot.reload = true;
            slot.reload_reader |= slot
                .snapshot
                .reader
                .as_ref()
                .is_some_and(|r| edits.revised.contains(&r.row.cursor.row));
        }
    }

    fn archived_body(archive: &Archive, key: &StoryId) -> Result<Body, Failure> {
        Ok(match archive.article(key).map_err(|_| Failure::Storage)? {
            Some(body) => Body::Ready(body),
            None if matches!(key.source, Source::Ibkr(_)) => Body::Loading,
            None => Body::Ready(Article::default()),
        })
    }

    /// After checking the saved audience and filters, resume a completed
    /// article locally. Reopening a view neither marks it read nor refetches it.
    fn restore_reader(&mut self, id: Id, key: &StoryId) {
        if let Some(panel) = self.panels.get_mut(&id)
            && let Ok(body @ Body::Ready(_)) = Self::archived_body(&self.archive, key)
            && let Ok(row) = self.archive.headline(key, panel.snapshot.wants().symbols)
        {
            panel.snapshot.reader = Some(Reader { row, body });
        }
    }

    /// Apply local operations on the worker. External actions always leave
    /// through the coordinator, never through a service or an egui callback.
    pub fn act(&mut self, id: Id, action: Action) -> Result<Option<Intent>, Failure> {
        let result = self.apply(id, action);
        if result == Err(Failure::Storage) {
            self.storage_error = true;
        }
        result
    }

    fn apply(&mut self, id: Id, action: Action) -> Result<Option<Intent>, Failure> {
        let Some(panel) = self.panels.get_mut(&id) else {
            return Ok(None);
        };
        let replan = matches!(
            action,
            Action::Scope(_) | Action::AllSources(_) | Action::Source(..)
        );
        let snap = &mut panel.snapshot;
        match action {
            Action::Intent(intent) => return Ok(Some(intent)),
            Action::Refresh => {
                self.storage_error = false;
                self.feeds.refresh(snap);
                panel.reload = true;
            }
            Action::RetryArticle(key) => {
                if let Some(reader) = &mut snap.reader
                    && reader.row.key == key
                    && reader.body == Body::Failed
                {
                    if snap.state == State::Lost {
                        return Ok(Some(Intent::Reconnect));
                    }
                    reader.body = Body::Loading;
                }
            }
            Action::More => self.feeds.more(snap),
            Action::Read(key, read) => {
                if snap.page.rows.iter().any(|r| r.key == key)
                    || snap.reader.as_ref().is_some_and(|r| r.row.key == key)
                {
                    self.mark(&key, read)?;
                }
            }
            Action::Open(key) => {
                let Some(row) = snap.page.rows.iter().find(|r| r.key == key).cloned() else {
                    return Ok(None);
                };
                let body = Self::archived_body(&self.archive, &key)?;
                self.mark(&key, true)?;
                let mut reader = Reader { row, body };
                reader.row.read = true;
                self.panels.get_mut(&id).expect("open slot").snapshot.reader = Some(reader);
            }
            other => panel.switch(other),
        }
        self.retain_articles();
        if replan {
            self.feeds.plan(&self.panels);
        }
        Ok(None)
    }

    fn mark(&mut self, key: &StoryId, read: bool) -> Result<(), Failure> {
        if !self
            .archive
            .set_read(key, read)
            .map_err(|_| Failure::Storage)?
        {
            return Err(Failure::Storage);
        }
        for slot in self.panels.values_mut() {
            if let Some(reader) = &mut slot.snapshot.reader
                && reader.row.key == *key
            {
                reader.row.read = read;
            }
            slot.reload = true;
        }
        Ok(())
    }

    fn retain_articles(&mut self) {
        self.articles.retain(|(key, _)| {
            self.panels
                .values()
                .any(|p| p.snapshot.wants().article == Some(key))
        });
    }

    fn readers(&mut self, notify: Option<&Notify>) {
        self.retain_articles();
        let mut lost = false;
        self.articles.retain_mut(|(key, job)| {
            let Some(result) = job.poll() else {
                return true;
            };
            lost |= matches!(result, Err(Failure::Lost));
            if let Ok(article) = &result
                && self.archive.save_article(key, article).is_err()
            {
                self.storage_error = true;
            }
            for panel in self.panels.values_mut() {
                if let Some(reader) = &mut panel.snapshot.reader
                    && reader.row.key == *key
                {
                    reader.body = result.clone().map_or(Body::Failed, Body::Ready);
                    panel.reload = true;
                }
            }
            false
        });
        if lost {
            self.connection(None, None);
        }
        for panel in self.panels.values_mut() {
            let requested = panel.snapshot.wants().article.is_some();
            let Some(reader) = &mut panel.snapshot.reader else {
                continue;
            };
            let key = &reader.row.key;
            if reader.body != Body::Loading || self.articles.iter().any(|(k, _)| k == key) {
                continue;
            }
            let Some(ibkr) = self.feeds.ibkr.clone().filter(|_| requested) else {
                reader.body = Body::Failed;
                continue;
            };
            let request = key.clone();
            let job = Job::start(Lane::Ibkr, notify, move |_| ibkr.article(&request));
            self.articles.push((key.clone(), job));
        }
    }

    /// Run off the frame thread after a change, a Notify, or the returned
    /// delay (milliseconds). No timer or requests when no panel is visible.
    /// The demand planner grants one line per accepted broad tape code.
    pub fn advance(&mut self, now: i64, grants: &[Code], notify: Option<&Notify>) -> Option<u64> {
        if self.panels.is_empty() {
            return None;
        }
        if self.feeds.ibkr.as_ref().is_some_and(|ib| !ib.current()) {
            self.connection(None, None);
        }
        if self.feeds.keys_changed() {
            self.audience = Audience::fresh();
            self.directory();
        }
        self.readers(notify);
        let changes = self.feeds.step(grants, now, notify, &mut self.archive);
        if changes.lost {
            self.connection(None, None);
        }
        if changes.storage_error {
            self.storage_error = true;
        }
        self.changed(changes.edits);
        // Leave room for the open reader even when it moves off the page.
        let share = MAX_HEADLINES / self.panels.len();
        for panel in self.panels.values_mut() {
            let snap = &mut panel.snapshot;
            snap.now = now;
            self.feeds.status(snap);
            let limit = share.saturating_sub(usize::from(snap.reader.is_some()));
            if panel.reload && panel.load(&self.archive, limit).is_err() {
                self.storage_error = true;
            }
        }
        for panel in self.panels.values_mut() {
            panel.snapshot.storage_error = self.storage_error;
        }
        let delay = self.feeds.delay(now);
        Some(if self.articles.is_empty() {
            delay
        } else {
            delay.min(500)
        })
    }
}

#[cfg(test)]
mod tests;
