//! Coalesce demand before scheduling work. A contract's finite history is
//! polled at most once a minute, including when its broad feed is refused.
use super::*;
use std::collections::BTreeSet;

const MINUTE: i64 = 60_000;
/// Bound the number of contract/provider pairs remembered between showings.
const MAX_PAUSED: usize = 512;

#[derive(Default)]
pub(super) struct Changes {
    pub edits: Edits,
    pub lost: bool,
    pub storage_error: bool,
}

impl Changes {
    fn stored(&mut self, result: rusqlite::Result<Edits>) -> bool {
        let Ok(batch) = result else {
            self.storage_error = true;
            return false;
        };
        self.edits.added |= batch.added;
        self.edits.revised.extend(batch.revised);
        true
    }
}

struct Past {
    symbol: Symbol,
    check: HistoryCheck,
    older: bool,
    pending: Option<HistoryJob>,
}

/// A completed request's schedule and paging information. No symbol names,
/// list, queued work or permission to make another request.
#[derive(Default)]
struct HistoryCheck {
    codes: Vec<Code>,
    confirmed: Option<i64>,
    next: Option<i64>,
    due: i64,
    failed: bool,
    incomplete: bool,
    newest: Option<i64>,
    gap: Option<Gap>,
}

struct HistoryJob {
    older: bool,
    started: i64,
    reply: Job<Batch>,
}

#[derive(Clone, Copy)]
struct Gap {
    until: i64,
    resume: Option<i64>,
}

impl Past {
    fn new(symbol: Symbol, check: HistoryCheck) -> Self {
        Self {
            symbol,
            check,
            older: false,
            pending: None,
        }
    }

    fn wanted(&self, wants: &Wants<'_>) -> bool {
        self.check
            .codes
            .iter()
            .any(|code| !wants.disabled.contains(&Source::Ibkr(code.clone())))
    }

    fn split(&self, older: bool) -> Vec<Self> {
        // All sources were read through the same boundary. Keep that boundary
        // for each provider, including a pending gap between two polls.
        self.check
            .codes
            .iter()
            .map(|code| Self {
                symbol: self.symbol.clone(),
                check: HistoryCheck {
                    codes: vec![code.clone()],
                    due: if older { self.check.due } else { 0 },
                    failed: false,
                    ..self.check
                },
                older,
                pending: None,
            })
            .collect()
    }

    fn can_page(&self) -> bool {
        self.check.next.is_some() && !self.older && !self.pending.as_ref().is_some_and(|j| j.older)
    }
}

impl HistoryCheck {
    fn accept(&mut self, page: &Batch, older: bool, now: i64) {
        let times = page.stories.iter().filter_map(|s| s.published);
        let oldest = times.clone().min();
        self.incomplete |= page.incomplete;
        if older {
            self.next = page.next;
            if let Some(gap) = &self.gap {
                if oldest.is_some_and(|t| t <= gap.until) {
                    // We reached the previously downloaded window. Do not
                    // ask again for all the pages below it.
                    self.next = gap.resume;
                    self.gap = None;
                } else if self.next.is_none() {
                    self.incomplete = true;
                    self.gap = None;
                }
            }
        } else {
            if self.newest.is_none() {
                self.next = page.next;
            } else if let (Some(last), Some(first), Some(before)) = (self.newest, oldest, page.next)
                && first > last
            {
                // More than a page arrived between polls. Keep the earlier
                // bookmark until the reader has loaded the missing interval.
                self.gap.get_or_insert(Gap {
                    until: last,
                    resume: self.next,
                });
                self.next = Some(before);
            }
            self.newest = self.newest.max(times.max());
            self.confirmed = Some(now);
        }
    }
}

#[derive(Default)]
struct Live {
    opening: Option<Job<Box<dyn Tape>>>,
    stream: Option<Box<dyn Tape>>,
    incomplete: bool,
    retry: i64,
    confirmed: Option<i64>,
}

#[derive(Default)]
struct Free {
    pending: Option<(i64, Job<Vec<Story>>)>,
    confirmed: Option<i64>,
    due: i64,
    failed: bool,
}

/// Two timestamps per public feed survive an empty demand set. No task,
/// subscription, panel, list or timer is kept alive for the next showing.
struct PublicCheck {
    sent: i64,
    confirmed: Option<i64>,
}

pub(super) struct Subscriptions {
    pub ibkr: Option<Arc<dyn Ibkr>>,
    pub providers: Arc<[Provider]>,
    /// Public feeds that cannot be asked: no key, no contact.
    pub missing: Arc<[Source]>,
    public: Arc<dyn Public>,
    live: BTreeMap<Code, Live>,
    history: BTreeMap<i32, Vec<Past>>,
    paused: BTreeMap<(i32, Vec<Code>), Vec<HistoryCheck>>,
    linked: BTreeSet<i32>,
    free: BTreeMap<PublicFeed, Free>,
    pub(super) public_revision: u64,
    last_request: BTreeMap<PublicFeed, PublicCheck>,
}

impl Subscriptions {
    pub fn new(public: Arc<dyn Public>) -> Self {
        let mut s = Self {
            ibkr: None,
            public,
            providers: Arc::default(),
            missing: Arc::default(),
            live: BTreeMap::new(),
            history: BTreeMap::new(),
            paused: BTreeMap::new(),
            linked: BTreeSet::new(),
            free: BTreeMap::new(),
            public_revision: 0,
            last_request: BTreeMap::new(),
        };
        s.directory(&[]);
        s
    }

    fn directory(&mut self, providers: &[Provider]) {
        // Sample before availability. A key changed during the check must
        // invalidate this directory on the very next worker pass.
        let revision = self.public.revision();
        if self.public_revision != revision {
            self.free.remove(&PublicFeed::Finnhub);
            if let Some(check) = self.last_request.get_mut(&PublicFeed::Finnhub) {
                check.confirmed = None;
            }
        }
        self.public_revision = revision;
        let mut all = providers.to_vec();
        let mut missing = Vec::new();
        // Without a contact of its own the app does not ask EDGAR, but it can still be handed the
        // filings of a company.
        all.push(Provider {
            source: Source::Sec,
            name: "SEC EDGAR".into(),
        });
        if !self.public.available(PublicFeed::Sec) {
            missing.push(Source::Sec);
        }
        if self.public.available(PublicFeed::Finnhub) {
            all.push(Provider {
                source: Source::Finnhub,
                name: "Finnhub".into(),
            });
        } else {
            missing.push(Source::Finnhub);
        }
        self.providers = all.into();
        self.missing = missing.into();
    }

    pub fn connection(&mut self, ibkr: Option<Arc<dyn Ibkr>>) {
        self.live.clear();
        self.history.clear();
        self.paused.clear();
        if let Some(ib) = &ibkr {
            self.directory(ib.providers());
        }
        self.ibkr = ibkr;
    }

    pub fn keys_changed(&mut self) -> bool {
        if self.public.revision() == self.public_revision {
            return false;
        }
        let granted: Vec<_> = self
            .providers
            .iter()
            .filter(|p| matches!(p.source, Source::Ibkr(_)))
            .cloned()
            .collect();
        self.directory(&granted);
        true
    }

    pub fn refresh(&mut self, snap: &Snapshot) {
        let wants = snap.wants();
        for symbol in wants.history {
            for past in self.history.get_mut(&symbol.conid).into_iter().flatten() {
                if past.wanted(&wants) {
                    past.check.due = 0;
                }
            }
        }
        for source in wants.sources() {
            match source {
                Source::Ibkr(code) if wants.tape => {
                    if let Some(live) = self.live.get_mut(code) {
                        live.retry = 0;
                    }
                }
                Source::Ibkr(_) => {}
                _ => {
                    for (feed, free) in &mut self.free {
                        if feed.source() == *source {
                            free.due = 0;
                        }
                    }
                }
            }
        }
    }

    pub fn more(&mut self, snap: &Snapshot) {
        let wants = snap.wants();
        for symbol in wants.history {
            for past in self.history.get_mut(&symbol.conid).into_iter().flatten() {
                if past.wanted(&wants) && past.can_page() {
                    past.older = true;
                }
            }
        }
    }

    /// Only a change of demand rebuilds this union. In particular, a tape tick
    /// need not walk every watchlist once for every contract.
    pub fn plan(&mut self, panels: &BTreeMap<Id, Panel>) {
        let mut requests = BTreeMap::<i32, (&Symbol, BTreeSet<Code>)>::new();
        let mut tapes = BTreeSet::new();
        let mut public = BTreeSet::new();
        self.linked.clear();
        for panel in panels.values() {
            let wants = panel.snapshot.wants();
            if panel.snapshot.settings.scope == Scope::Symbol
                && let [symbol] = wants.history
                && symbol.conid > 0
            {
                self.linked.insert(symbol.conid);
            }
            for source in wants.sources() {
                match source {
                    Source::Ibkr(code) if wants.tape => {
                        tapes.insert(code.clone());
                    }
                    Source::Ibkr(code) => {
                        for symbol in wants.history.iter().filter(|symbol| symbol.conid > 0) {
                            requests
                                .entry(symbol.conid)
                                .or_insert_with(|| (symbol, BTreeSet::new()))
                                .1
                                .insert(code.clone());
                        }
                    }
                    Source::Sec => {
                        public.insert(PublicFeed::Sec);
                    }
                    Source::Finnhub => {
                        public.insert(PublicFeed::Finnhub);
                    }
                }
            }
        }
        self.live.retain(|code, _| tapes.contains(code));
        for code in tapes {
            self.live.entry(code).or_default();
        }
        self.free.retain(|feed, _| public.contains(feed));
        for feed in public {
            if self.public.available(feed) {
                self.free.entry(feed).or_insert_with(|| {
                    if let Some(check) = self.last_request.get(&feed)
                        && check.confirmed.is_some()
                    {
                        return Free {
                            confirmed: check.confirmed,
                            due: check.sent.saturating_add(MINUTE),
                            ..Free::default()
                        };
                    }
                    Free::default()
                });
            }
        }
        // A hidden page cancels every pending job. A completed check, even
        // a pacing refusal, must not restart just because a tab was hidden.
        let mut count: usize = self.paused.values().flatten().map(|p| p.codes.len()).sum();
        self.history.retain(|id, group| {
            if let Some((symbol, codes)) = requests.get(id)
                && group.iter().flat_map(|p| &p.check.codes).eq(codes.iter())
            {
                // Updated labels do not change a contract's identity.
                for past in group {
                    past.symbol.clone_from(symbol);
                }
                return true;
            }
            let size = group.iter().map(|p| p.check.codes.len()).sum::<usize>();
            if count + size <= MAX_PAUSED
                && group
                    .iter()
                    .all(|p| p.pending.is_none() && (p.check.confirmed.is_some() || p.check.failed))
            {
                count += size;
                let codes = group.iter().flat_map(|p| &p.check.codes).cloned().collect();
                self.paused
                    .insert((*id, codes), group.drain(..).map(|p| p.check).collect());
            }
            false
        });
        for (id, (symbol, codes)) in requests {
            if self.history.contains_key(&id) {
                continue;
            }
            let key = (id, codes.into_iter().collect());
            let group = match self.paused.remove(&key) {
                Some(saved) => saved
                    .into_iter()
                    .map(|check| Past::new(symbol.clone(), check))
                    .collect(),
                _ => vec![Past::new(
                    symbol.clone(),
                    HistoryCheck {
                        codes: key.1,
                        ..HistoryCheck::default()
                    },
                )],
            };
            self.history.insert(id, group);
        }
    }

    pub fn step(
        &mut self,
        grants: &[Code],
        now: i64,
        notify: Option<&Notify>,
        db: &mut Archive,
    ) -> Changes {
        // Expire old bookmarks on an existing worker turn, never on a timer of their own.
        self.paused
            .retain(|_, group| group.iter().any(|p| p.due > now));
        let mut changes = Changes::default();
        self.poll_free(now, notify, db, &mut changes);
        if let Some(ib) = self.ibkr.clone() {
            self.poll_tapes(&ib, grants, now, notify, db, &mut changes);
            // Only one history request can be in flight across all slots.
            for group in self.history.values_mut() {
                let Some(past) = group.iter_mut().find(|p| p.pending.is_some()) else {
                    continue;
                };
                let job = past.pending.as_mut().expect("in flight");
                let Some(answer) = job.reply.poll() else {
                    return changes;
                };
                let (older, started) = (job.older, job.started);
                past.pending = None;
                past.check.failed = answer.is_err();
                match answer {
                    Ok(page) => {
                        // An older reply can arrive after a corrected live
                        // headline with the same publication time.
                        if changes.stored(db.reply(&page.stories, started)) {
                            past.check.accept(&page, older, now);
                        }
                    }
                    Err(Failure::Lost) => changes.lost = true,
                    // A rejected code or permission can sink a valid sibling.
                    // Isolate them once, in the same queue. A pacing refusal
                    // must never multiply the number of requests.
                    Err(Failure::Refused(321 | 354 | 10089)) if past.check.codes.len() > 1 => {
                        *group = past.split(older);
                    }
                    Err(_) => {}
                }
                break;
            }
            if !changes.lost
                && let Some(past) = self
                    .history
                    .values_mut()
                    .flatten()
                    .filter(|p| p.older || p.check.due <= now)
                    .min_by_key(|p| {
                        // A new linked selection or an explicit page gets the
                        // next turn. Ordinary refreshes still rotate by age.
                        let linked =
                            (p.check.due == 0 || p.older) && self.linked.contains(&p.symbol.conid);
                        (!linked, !p.older, p.check.due)
                    })
            {
                let symbol = past.symbol.clone();
                let codes = past.check.codes.clone();
                let older = std::mem::take(&mut past.older);
                let before = if older {
                    past.check.next
                } else {
                    past.check.due = now.saturating_add(MINUTE);
                    None
                };
                past.pending = Some(HistoryJob {
                    older,
                    started: now,
                    reply: Job::start(Lane::Background, notify, move |wanted| {
                        ib.history(History {
                            symbol: &symbol,
                            codes: &codes,
                            before,
                            wanted,
                        })
                    }),
                });
            }
        }
        changes
    }

    fn poll_tapes(
        &mut self,
        ib: &Arc<dyn Ibkr>,
        grants: &[Code],
        now: i64,
        notify: Option<&Notify>,
        db: &mut Archive,
        changes: &mut Changes,
    ) {
        for (code, tape) in &mut self.live {
            if !grants.contains(code) {
                *tape = Live {
                    retry: -1,
                    ..Live::default()
                };
                continue;
            }
            if let Some(job) = &mut tape.opening
                && let Some(result) = job.poll()
            {
                tape.opening = None;
                match result {
                    Ok(stream) => {
                        tape.stream = Some(stream);
                        tape.retry = 0;
                    }
                    Err(error) => {
                        changes.lost |= error == Failure::Lost;
                        tape.retry = now.saturating_add(MINUTE);
                    }
                }
            }
            if let Some(stream) = &mut tape.stream {
                let mut batch = Vec::new();
                // Count attempts too. An endless run of malformed frames
                // cannot monopolize the worker.
                for _ in 0..100 {
                    match stream.next() {
                        Ok(Some(story)) => batch.push(story),
                        Ok(None) => break,
                        Err(Failure::Incomplete) => tape.incomplete = true,
                        Err(error) => {
                            changes.lost |= error == Failure::Lost;
                            tape.retry = now.saturating_add(MINUTE);
                            tape.stream = None;
                            break;
                        }
                    }
                }
                if !batch.is_empty() && changes.stored(db.ingest(&batch, now)) {
                    tape.confirmed = Some(now);
                }
            } else if tape.opening.is_none() && now >= tape.retry {
                let ib = ib.clone();
                let code = code.clone();
                tape.opening = Some(Job::start(Lane::Ibkr, notify, move |_| {
                    ib.broad_tape(&code)
                }));
            }
        }
    }

    fn poll_free(
        &mut self,
        now: i64,
        notify: Option<&Notify>,
        db: &mut Archive,
        changes: &mut Changes,
    ) {
        for (&feed, task) in &mut self.free {
            if let Some((started, job)) = &mut task.pending
                && let Some(answer) = job.poll()
            {
                let started = *started;
                task.pending = None;
                task.failed = answer.is_err();
                if let Ok(rows) = answer
                    && changes.stored(db.reply(&rows, started))
                {
                    task.confirmed = Some(now);
                    if let Some(check) = self.last_request.get_mut(&feed) {
                        check.confirmed = Some(now);
                    }
                }
            }
            if task.pending.is_none()
                && now >= task.due
                && self
                    .last_request
                    .get(&feed)
                    .is_none_or(|last| now.saturating_sub(last.sent) >= 1_000)
            {
                let public = self.public.clone();
                self.last_request.insert(
                    feed,
                    PublicCheck {
                        sent: now,
                        confirmed: None,
                    },
                );
                task.due = now.saturating_add(MINUTE);
                task.pending = Some((
                    now,
                    Job::start(Lane::Public, notify, move |_| public.fetch(feed)),
                ));
            }
        }
    }

    pub fn status(&self, snap: &mut Snapshot) {
        let wants = snap.wants();
        let mut errors = BTreeSet::new();
        let mut refreshing = false;
        let mut checks = snap.checks;
        let mut more = false;
        let mut incomplete = false;
        for symbol in wants.history {
            for p in self.history.get(&symbol.conid).into_iter().flatten() {
                if !p.wanted(&wants) {
                    continue;
                }
                refreshing |= p.pending.is_some() || p.older || p.check.due <= snap.now;
                checks.ibkr = checks.ibkr.max(p.check.confirmed);
                more |= p.can_page();
                incomplete |= p.check.incomplete || p.check.gap.is_some();
                if p.check.failed {
                    errors.extend(
                        p.check
                            .codes
                            .iter()
                            .cloned()
                            .map(Source::Ibkr)
                            .filter(|code| !wants.disabled.contains(code)),
                    );
                }
            }
        }
        for source in wants.sources() {
            if let Source::Ibkr(code) = source
                && wants.tape
                && let Some(tape) = self.live.get(code)
            {
                refreshing |= tape.opening.is_some();
                incomplete |= tape.incomplete;
                checks.ibkr = checks.ibkr.max(tape.confirmed);
                if tape.retry != 0 {
                    errors.insert(source.clone());
                }
            }
            for (&feed, task) in &self.free {
                if feed.source() == *source {
                    refreshing |= task.pending.is_some();
                    let last = match feed {
                        PublicFeed::Sec => &mut checks.sec,
                        PublicFeed::Finnhub => &mut checks.finnhub,
                    };
                    *last = (*last).max(task.confirmed);
                    if task.failed {
                        errors.insert(source.clone());
                    }
                }
            }
        }
        snap.missing = self.missing.clone();
        snap.unavailable = errors.into_iter().collect();
        snap.refreshing = refreshing;
        snap.more_history = more;
        snap.incomplete = incomplete;
        snap.checks = checks;
        snap.as_of = checks.latest();
    }

    pub fn delay(&self, now: i64) -> u64 {
        if self
            .live
            .values()
            .any(|t| t.stream.is_some() || t.opening.is_some())
            || self.history.values().flatten().any(|p| p.pending.is_some())
            || self.free.values().any(|t| t.pending.is_some())
        {
            return 500;
        }
        if self.free.values().any(|t| t.due <= now) {
            return 1000;
        }
        let due = self
            .history
            .values()
            .flatten()
            .map(|p| p.check.due)
            .chain(self.free.values().map(|p| p.due))
            .chain(self.live.values().map(|t| t.retry))
            .filter(|&at| at > 0)
            .min()
            .unwrap_or_else(|| now.saturating_add(MINUTE));
        due.saturating_sub(now).clamp(1000, MINUTE) as u64
    }
}
