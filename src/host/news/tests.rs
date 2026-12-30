use super::*;
use crate::service::work_queue::{JOB_DEADLINE, wait_until};
use local_charts_market_core::lock::lock;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

#[derive(Default)]
struct Free {
    on: AtomicBool,
    revision: AtomicUsize,
    calls: Mutex<Vec<PublicFeed>>,
}

impl Public for Free {
    fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst) as u64
    }
    fn available(&self, feed: PublicFeed) -> bool {
        self.on.load(Ordering::SeqCst) && feed == PublicFeed::Finnhub
    }
    fn fetch(&self, feed: PublicFeed) -> Result<Vec<Story>, Failure> {
        lock(&self.calls).push(feed);
        let mut item = story(Source::Finnhub, "free", 200);
        item.topics = vec![Topic::Us("ABC".into())];
        item.article = Some(Article::from_text("", Some("https://news.test/report")));
        Ok(vec![item])
    }
}

fn story(source: Source, id: &str, time: i64) -> Story {
    Story::new(StoryId::new(source, id).unwrap(), Some(time), id).unwrap()
}

fn code() -> Code {
    Code::new("TEST").unwrap()
}
fn source() -> Source {
    Source::Ibkr(code())
}

struct Pause {
    started: mpsc::Sender<()>,
    resume: Mutex<mpsc::Receiver<()>>,
    wanted: mpsc::Sender<bool>,
}

struct Recorded {
    pause: Option<Pause>,
    providers: Vec<Provider>,
    history: Mutex<Vec<(i32, Option<i64>)>>,
    replies: Mutex<std::collections::VecDeque<Batch>>,
    opened: AtomicUsize,
    active: Arc<AtomicUsize>,
    lost: AtomicBool,
    articles: AtomicUsize,
    fail_article: AtomicBool,
    lose_article: AtomicBool,
    malformed: AtomicUsize,
    refusal: Option<(Code, i32)>,
    allow_first: bool,
}

impl Default for Recorded {
    fn default() -> Self {
        Self {
            pause: None,
            providers: vec![Provider {
                source: source(),
                name: "Example".into(),
            }],
            history: Mutex::default(),
            replies: Mutex::default(),
            opened: AtomicUsize::new(0),
            active: Arc::default(),
            lost: AtomicBool::new(false),
            articles: AtomicUsize::new(0),
            fail_article: AtomicBool::new(false),
            lose_article: AtomicBool::new(false),
            malformed: AtomicUsize::new(0),
            refusal: None,
            allow_first: false,
        }
    }
}

struct Stream(Arc<AtomicUsize>, Option<Story>, usize);

impl Drop for Stream {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Tape for Stream {
    fn next(&mut self) -> Result<Option<Story>, Failure> {
        if self.2 > 0 {
            self.2 -= 1;
            return Err(Failure::Incomplete);
        }
        Ok(self.1.take())
    }
}

impl Ibkr for Recorded {
    fn providers(&self) -> &[Provider] {
        &self.providers
    }
    fn current(&self) -> bool {
        !self.lost.load(Ordering::SeqCst)
    }
    fn history(&self, h: History<'_>) -> Result<Batch, Failure> {
        lock(&self.history).push((h.symbol.conid, h.before));
        if let Some(pause) = &self.pause {
            pause.started.send(()).unwrap();
            lock(&pause.resume).recv_timeout(JOB_DEADLINE).unwrap();
            // Return a real page even if the job no longer has a reader.
            pause.wanted.send((h.wanted)()).unwrap();
        }
        if let Some((bad, error)) = &self.refusal
            && h.codes.contains(bad)
        {
            if !self.allow_first || lock(&self.history).len() != 1 {
                return Err(Failure::Refused(*error));
            }
            assert_eq!(h.codes, [bad.clone(), code()]);
        } else {
            assert_eq!(h.codes, [code()]);
        }
        if let Some(batch) = lock(&self.replies).pop_front() {
            return Ok(batch);
        }
        let mut row = if h.before.is_none() {
            story(source(), "Recent", 1000)
        } else {
            story(source(), "Earlier", 500)
        };
        row.topics
            .push(Topic::Contract(h.symbol.conid, h.symbol.ticker.clone()));
        Ok(Batch {
            stories: vec![row],
            next: h.before.is_none().then_some(1000),
            incomplete: false,
        })
    }
    fn broad_tape(&self, c: &Code) -> Result<Box<dyn Tape>, Failure> {
        assert_eq!(*c, code());
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.active.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Stream(
            self.active.clone(),
            Some(story(source(), "Market", 3000)),
            self.malformed.load(Ordering::SeqCst),
        )))
    }
    fn article(&self, key: &StoryId) -> Result<Article, Failure> {
        self.articles.fetch_add(1, Ordering::SeqCst);
        if self.lose_article.load(Ordering::SeqCst) {
            return Err(Failure::Lost);
        }
        if self.fail_article.load(Ordering::SeqCst) {
            return Err(Failure::Unavailable);
        }
        Ok(Article::from_text(&format!("Article {}", key.id), None))
    }
}

fn setup() -> (Desk, Arc<Recorded>) {
    let mut desk = Desk::new(Archive::memory([8; 32]), Arc::new(Free::default()));
    let ib = Arc::new(Recorded::default());
    desk.connection(Some(ib.clone()), None);
    (desk, ib)
}

fn focused(desk: &mut Desk, id: Id, conid: i32) {
    desk.show(
        id,
        Context {
            symbol: Symbol::new(conid, "ABC"),
            ..Context::default()
        },
        Settings {
            scope: Scope::Symbol,
            ..Settings::default()
        },
    );
}

fn settle(desk: &mut Desk, now: i64, ready: impl Fn(&Snapshot) -> bool) {
    wait_until("recorded news ready", || {
        desk.advance(now, &[code()], None);
        ready(desk.snapshot(1).unwrap())
    });
}

#[test]
fn visible_slots_share_one_granted_tape_and_release_it_on_hide() {
    let (mut desk, ib) = setup();
    for id in [1, 2] {
        desk.show(id, Context::default(), Settings::default());
    }
    desk.advance(100, &[], None);
    assert_eq!(ib.opened.load(Ordering::SeqCst), 0);
    assert_eq!(&*desk.snapshot(1).unwrap().unavailable, &[source()]);
    settle(&mut desk, 101, |s| !s.page.rows.is_empty());
    assert_eq!(ib.opened.load(Ordering::SeqCst), 1);
    assert_eq!(desk.snapshot(2).unwrap().page.rows.len(), 1);
    desk.hide(2);
    assert_eq!(ib.active.load(Ordering::SeqCst), 1);
    desk.hide(1);
    assert_eq!(ib.active.load(Ordering::SeqCst), 0);
    assert_eq!(desk.advance(200, &[code()], None), None);
}

#[test]
fn history_is_shared_paged_on_demand_and_does_not_rewind_on_refresh() {
    let (mut desk, ib) = setup();
    focused(&mut desk, 1, 22);
    settle(&mut desk, 100, |s| s.more_history);
    // A second reader joining an active slot reuses its refresh deadline.
    focused(&mut desk, 2, 22);
    desk.advance(50_000, &[], None);
    assert!(!desk.snapshot(2).unwrap().refreshing);
    assert_eq!(*lock(&ib.history), [(22, None)]);
    desk.act(1, Action::More).unwrap();
    settle(&mut desk, 50_001, |s| s.page.rows.len() == 2);
    assert!(!desk.snapshot(1).unwrap().more_history);
    assert_eq!(desk.snapshot(2).unwrap().page.rows.len(), 2);
    assert_eq!(*lock(&ib.history), [(22, None), (22, Some(1000))]);

    // Switching away and back must not poll again or resurrect the old page cursor.
    desk.hide(1);
    desk.hide(2);
    assert_eq!(desk.advance(51_000, &[], None), None);
    focused(&mut desk, 1, 22);
    desk.advance(52_000, &[], None);
    let awake = desk.snapshot(1).unwrap();
    assert!(!awake.refreshing, "the same contract was just checked");
    assert!(!awake.more_history);
    assert_eq!(awake.checks.ibkr, Some(100));
    assert_eq!(lock(&ib.history).len(), 2);
    let rows = desk.snapshot(1).unwrap().page.rows.clone();
    settle(&mut desk, 60_101, |s| !s.refreshing);
    // A successful check moves the clock even when no list needs rebuilding.
    let snap = desk.snapshot(1).unwrap();
    assert_eq!(snap.checks.ibkr, Some(60_101));
    assert!(Arc::ptr_eq(&rows, &snap.page.rows));
    assert_eq!(lock(&ib.history).len(), 3);
    assert!(!desk.snapshot(1).unwrap().more_history);
    assert_eq!(desk.snapshot(1).unwrap().page.rows.len(), 2);

    // A new connection cannot inherit the previous connection's check.
    desk.hide(1);
    desk.connection(Some(ib.clone()), None);
    focused(&mut desk, 1, 22);
    settle(&mut desk, 60_200, |s| !s.refreshing);
    assert_eq!(desk.snapshot(1).unwrap().checks.ibkr, Some(60_200));
    assert_eq!(lock(&ib.history).len(), 4);
}

#[test]
fn list_filters_locally_and_disabling_a_source_stops_requests() {
    let (mut desk, ib) = setup();
    desk.show(
        1,
        Context {
            watchlist: [
                Symbol::new(11, "DEF").unwrap(),
                Symbol::new(33, "ABC").unwrap(),
            ]
            .into(),
            ..Context::default()
        },
        Settings {
            scope: Scope::Watchlist,
            ..Settings::default()
        },
    );
    // A linked symbol can join a long list after its jobs were planned.
    // It shares the existing request and gets the first available turn.
    focused(&mut desk, 2, 33);
    settle(&mut desk, 100, |s| {
        s.page.rows.first().is_some_and(|r| r.topics.len() == 2)
    });
    assert_eq!(*lock(&ib.history), [(33, None), (11, None)]);
    desk.hide(2);
    desk.act(1, Action::Refresh).unwrap();
    settle(&mut desk, 150, |s| !s.refreshing);
    assert_eq!(&lock(&ib.history)[2..], &[(11, None), (33, None)]);
    desk.act(1, Action::Source(source(), false)).unwrap();
    desk.advance(80_000, &[], None);
    assert!(desk.snapshot(1).unwrap().page.rows.is_empty());
    assert_eq!(lock(&ib.history).len(), 4);
    assert!(desk.snapshot(1).unwrap().wants().history.is_empty());
    desk.act(1, Action::Scope(Scope::Market)).unwrap();
    assert!(!desk.snapshot(1).unwrap().wants().tape);
    desk.act(1, Action::Scope(Scope::Positions)).unwrap();
    desk.act(1, Action::AllSources(true)).unwrap();
    desk.advance(80_001, &[], None);
    assert!(desk.snapshot(1).unwrap().page.rows.is_empty());
}

#[test]
fn opening_an_unread_story_keeps_the_reader_and_marks_it_across_slots() {
    let (mut desk, ib) = setup();
    focused(&mut desk, 1, 22);
    focused(&mut desk, 2, 22);
    settle(&mut desk, 100, |s| s.more_history);
    desk.act(1, Action::Unread(true)).unwrap();
    desk.advance(100, &[], None);
    let key = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    for id in [1, 2] {
        desk.act(id, Action::Open(key.clone())).unwrap();
    }
    settle(&mut desk, 100, |s| {
        matches!(s.reader.as_ref().unwrap().body, Body::Ready(_))
    });
    assert!(desk.snapshot(1).unwrap().page.rows.is_empty());
    assert!(desk.snapshot(2).unwrap().page.rows[0].read);
    assert_eq!(ib.articles.load(Ordering::SeqCst), 1);

    // The open story in the unread panel is no longer on its own page.
    // Corrections still reach both readers, including link-only updates.
    for (now, address) in [(60_101, "https://a.test/1"), (120_102, "https://a.test/2")] {
        let mut update = story(source(), &key.id, 1100);
        update.title = "Revised on the wire".into();
        update.topics.push(Topic::Contract(23, "DEF".into()));
        update.article = Some(Article::from_text("", Some(address)));
        lock(&ib.replies).push_back(Batch {
            stories: vec![update],
            next: None,
            incomplete: false,
        });
        settle(&mut desk, now, |s| !s.refreshing);
        let head = &desk.snapshot(2).unwrap().page.rows[0];
        assert_eq!(&*head.title, "Revised on the wire");
        assert_eq!(head.cursor.published, Some(1100));
        assert_eq!(head.topics.len(), 2);
        assert_eq!(head.link.as_ref().unwrap().as_str(), address);
        for id in [1, 2] {
            let reader = desk.snapshot(id).unwrap().reader.as_ref().unwrap();
            assert_eq!(&reader.row, head);
            assert_eq!(
                reader.body,
                Body::Ready(Article::from_text("Article Recent", Some(address)))
            );
        }
    }
    desk.act(1, Action::Read(key.clone(), false)).unwrap();
    desk.act(1, Action::Back).unwrap();
    desk.advance(120_103, &[], None);
    assert!(!desk.snapshot(1).unwrap().page.rows[0].read);
    desk.act(1, Action::Open(key)).unwrap();
    assert!(matches!(
        desk.snapshot(1).unwrap().reader.as_ref().unwrap().body,
        Body::Ready(_)
    ));
    assert_eq!(ib.articles.load(Ordering::SeqCst), 1);
}

#[test]
fn loss_preserves_headlines_but_new_entitlements_replace_the_old_ones() {
    let (mut desk, ib) = setup();
    focused(&mut desk, 1, 22);
    settle(&mut desk, 100, |s| s.more_history);
    ib.lost.store(true, Ordering::SeqCst);
    desk.advance(200, &[], None);
    let snap = desk.snapshot(1).unwrap();
    assert_eq!(snap.state, State::Lost);
    assert_eq!(snap.as_of, Some(100));
    assert_eq!(snap.checks.ibkr, Some(100));
    assert!(!snap.wants().sources().any(|s| *s == source()));
    assert_eq!(snap.page.rows.len(), 1);
    assert!(snap.wants().history.is_empty());
    desk.act(1, Action::Search("Recent".into())).unwrap();
    desk.advance(201, &[], None);
    assert_eq!(desk.snapshot(1).unwrap().checks.ibkr, Some(100));
    desk.connection(
        Some(Arc::new(Recorded {
            providers: vec![],
            ..Recorded::default()
        })),
        Some("Read only".into()),
    );
    assert!(desk.snapshot(1).unwrap().page.rows.is_empty());
    desk.advance(300, &[], None);
    assert!(desk.snapshot(1).unwrap().page.rows.is_empty());
}

#[test]
fn an_in_flight_reply_cannot_cross_a_connection_change_for_the_same_contract() {
    let (mut desk, _) = setup();
    let (started, running) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (wanted, observed) = mpsc::channel();
    let old = Arc::new(Recorded {
        pause: Some(Pause {
            started,
            resume: Mutex::new(resume),
            wanted,
        }),
        ..Recorded::default()
    });
    let mut row = story(source(), "Superseded", 2000);
    row.topics.push(Topic::Contract(22, "ABC".into()));
    let stale = row.key.clone();
    lock(&old.replies).push_back(Batch {
        stories: vec![row],
        next: None,
        incomplete: false,
    });
    desk.connection(Some(old), None);
    focused(&mut desk, 1, 22);
    desk.advance(100, &[], None);
    running.recv_timeout(JOB_DEADLINE).unwrap();
    let original = desk.snapshot(1).unwrap().audience.clone();

    let fresh = Arc::new(Recorded::default());
    desk.connection(Some(fresh.clone()), None);
    assert_ne!(original, desk.snapshot(1).unwrap().audience);
    release.send(()).unwrap();
    assert!(!observed.recv_timeout(JOB_DEADLINE).unwrap());
    settle(&mut desk, 105, |s| !s.refreshing);
    assert_eq!(*lock(&fresh.history), [(22, None)]);
    let rows = &desk.snapshot(1).unwrap().page.rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].key.id, "Recent");
    assert!(desk.archive.headline(&stale, None).is_err());
}

#[test]
fn public_news_continues_without_a_gateway_or_any_private_request_arguments() {
    let free = Arc::new(Free {
        on: AtomicBool::new(true),
        ..Free::default()
    });
    let mut desk = Desk::new(Archive::memory([1; 32]), free.clone());
    desk.connection(None, None);
    let mut symbol = Symbol::new(99, "ABC").unwrap();
    symbol.us_ticker = Some("ABC".into());
    desk.show(
        1,
        Context {
            positions: [symbol].into(),
            ..Context::default()
        },
        Settings {
            scope: Scope::Positions,
            ..Settings::default()
        },
    );
    settle(&mut desk, 1, |s| !s.page.rows.is_empty());
    assert_eq!(*lock(&free.calls), [PublicFeed::Finnhub]);
    assert_eq!(desk.snapshot(1).unwrap().checks.finnhub, Some(1));
    let key = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    assert_eq!(desk.act(1, Action::Open(key)).unwrap(), None);
    let link = desk
        .snapshot(1)
        .unwrap()
        .reader
        .as_ref()
        .unwrap()
        .row
        .link
        .clone()
        .unwrap();
    let intent = Intent::Browse(link);
    assert_eq!(
        desk.act(1, Action::Intent(intent.clone())).unwrap(),
        Some(intent)
    );
    // A settings change replaces the directory and clears the revoked reader.
    free.on.store(false, Ordering::SeqCst);
    free.revision.fetch_add(1, Ordering::SeqCst);
    desk.advance(2000, &[], None);
    let snap = desk.snapshot(1).unwrap();
    assert!(snap.reader.is_none() && snap.page.rows.is_empty());
    assert!(!snap.providers.iter().any(|p| p.source == Source::Finnhub));
    free.on.store(true, Ordering::SeqCst);
    free.revision.fetch_add(1, Ordering::SeqCst);
    settle(&mut desk, 3000, |s| {
        !s.refreshing && !s.page.rows.is_empty()
    });
    assert_eq!(lock(&free.calls).len(), 2);
}

#[test]
fn waking_news_reuses_the_feeds_last_success_until_it_is_due() {
    let free = Arc::new(Free {
        on: AtomicBool::new(true),
        ..Free::default()
    });
    let mut desk = Desk::new(Archive::memory([1; 32]), free.clone());
    desk.connection(None, None);
    desk.show(1, Context::default(), Settings::default());
    settle(&mut desk, 1, |s| s.checks.finnhub == Some(1));
    desk.hide(1);
    assert_eq!(desk.advance(1_500, &[], None), None);
    desk.show(1, Context::default(), Settings::default());
    desk.advance(2_000, &[], None);
    let page = desk.snapshot(1).unwrap();
    assert_eq!(
        page.checks.finnhub,
        Some(1),
        "do not start a new clock on wake"
    );
    assert!(!page.refreshing && !page.page.rows.is_empty());
    settle(&mut desk, 60_001, |s| s.checks.finnhub == Some(60_001));
    assert_eq!(lock(&free.calls).len(), 2);
    desk.act(1, Action::Refresh).unwrap();
    settle(&mut desk, 62_000, |s| s.checks.finnhub == Some(62_000));
    assert_eq!(lock(&free.calls).len(), 3, "explicit refresh still works");

    desk.hide(1);
    free.revision.fetch_add(1, Ordering::SeqCst);
    desk.show(1, Context::default(), Settings::default());
    settle(&mut desk, 64_000, |s| s.checks.finnhub == Some(64_000));
    assert_eq!(lock(&free.calls).len(), 4, "a new key needs its own check");
}

#[test]
fn a_link_change_drops_the_old_reader_and_cannot_open_an_offscreen_key() {
    let (mut desk, _) = setup();
    focused(&mut desk, 1, 22);
    settle(&mut desk, 10, |s| s.more_history);
    let old = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    desk.act(1, Action::Open(old.clone())).unwrap();
    desk.advance(10, &[], None);
    focused(&mut desk, 1, 41);
    desk.act(1, Action::Open(old)).unwrap();
    assert!(desk.snapshot(1).unwrap().reader.is_none());
    settle(&mut desk, 20, |s| s.more_history);
    assert!(desk.snapshot(1).unwrap().reader.is_none());
}

#[test]
fn twelve_slots_share_the_resident_limit_and_hidden_slots_release_their_pages() {
    let (mut desk, _) = setup();
    let stories = (1..=600)
        .map(|n| story(source(), &n.to_string(), n))
        .collect::<Vec<_>>();
    desk.archive.ingest(&stories, 1000).unwrap();
    for id in 1..=12 {
        desk.show(id, Context::default(), Settings::default());
    }
    desk.advance(2000, &[], None);
    let resident = desk
        .panels
        .values()
        .map(|p| p.snapshot.page.rows.len())
        .sum::<usize>();
    assert!((400..=MAX_HEADLINES).contains(&resident));
    for id in 2..=12 {
        desk.hide(id);
    }
    desk.advance(2001, &[], None);
    let page = &desk.snapshot(1).unwrap().page;
    assert_eq!(page.rows.len(), MAX_HEADLINES);
    assert!(page.has_older);
}

#[test]
fn sleepers_want_nothing_and_read_only_is_still_a_news_reader() {
    let (mut desk, ib) = setup();
    desk.connection(Some(ib), Some("Read only".into()));
    focused(&mut desk, 1, 22);
    let mut snap = desk.snapshot(1).unwrap().clone();
    assert_eq!(snap.wants().history.len(), 1);
    snap.state = State::Loading;
    assert!(snap.wants().history.is_empty());
    snap.state = State::Asleep;
    let wants = snap.wants();
    assert_eq!(wants.sources().count(), 0);
    assert!(!wants.tape && wants.history.is_empty() && wants.article.is_none());
}

#[test]
fn public_refresh_cannot_move_the_paused_gateway_clock() {
    let free = Arc::new(Free {
        on: AtomicBool::new(true),
        ..Free::default()
    });
    let mut desk = Desk::new(Archive::memory([1; 32]), free);
    let ib = Arc::new(Recorded::default());
    desk.connection(Some(ib.clone()), None);
    focused(&mut desk, 1, 22);
    settle(&mut desk, 500, |s| !s.refreshing);
    assert_eq!(desk.snapshot(1).unwrap().checks.finnhub, Some(500));
    ib.lost.store(true, Ordering::SeqCst);
    settle(&mut desk, 60_501, |s| !s.refreshing);
    let snap = desk.snapshot(1).unwrap();
    assert_eq!(snap.state, State::Lost);
    assert_eq!(snap.checks.ibkr, Some(500));
    assert_eq!(snap.checks.finnhub, Some(60_501));
    assert_eq!(snap.as_of, Some(60_501));
    assert_eq!(snap.page.rows.len(), 1);
}

#[test]
fn a_pending_article_has_a_short_wakeup_even_without_a_notify() {
    let (mut desk, _) = setup();
    focused(&mut desk, 1, 22);
    settle(&mut desk, 500, |s| s.more_history);
    let key = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    desk.act(1, Action::Open(key)).unwrap();
    assert!(desk.advance(501, &[], None).unwrap() <= 500);
    settle(&mut desk, 502, |s| {
        matches!(s.reader.as_ref().unwrap().body, Body::Ready(_))
    });
    assert!(desk.advance(503, &[], None).unwrap() > 500);
}

#[test]
fn retry_only_fetches_the_open_article_and_never_restarts_the_watchlist() {
    let (mut desk, ib) = setup();
    focused(&mut desk, 1, 22);
    ib.fail_article.store(true, Ordering::SeqCst);
    settle(&mut desk, 100, |s| s.more_history);
    let key = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    desk.act(1, Action::Open(key.clone())).unwrap();
    settle(&mut desk, 101, |s| {
        s.reader.as_ref().unwrap().body == Body::Failed
    });
    ib.fail_article.store(false, Ordering::SeqCst);
    let wrong = StoryId::new(source(), "Different").unwrap();
    desk.act(1, Action::RetryArticle(wrong)).unwrap();
    desk.advance(102, &[], None);
    assert!(!desk.snapshot(1).unwrap().refreshing);
    assert_eq!(
        desk.snapshot(1).unwrap().reader.as_ref().unwrap().body,
        Body::Failed
    );
    desk.act(1, Action::RetryArticle(key)).unwrap();
    desk.advance(103, &[], None);
    // The work queue may not have run a newly scheduled job yet. Check
    // demand immediately, then wait for the reader and all jobs to settle.
    assert!(!desk.snapshot(1).unwrap().refreshing);
    settle(&mut desk, 103, |s| {
        !s.refreshing && matches!(s.reader.as_ref().unwrap().body, Body::Ready(_))
    });
    assert_eq!(ib.articles.load(Ordering::SeqCst), 2);
    assert_eq!(*lock(&ib.history), [(22, None)]);
}

#[test]
fn an_old_page_click_cannot_jump_out_of_the_current_selection() {
    let (mut desk, _) = setup();
    let stories: Vec<_> = (1..=550)
        .map(|i| story(source(), &i.to_string(), i))
        .collect();
    desk.archive.ingest(&stories, 1000).unwrap();
    desk.show(1, Context::default(), Settings::default());
    desk.advance(1000, &[], None);
    let older = Seek::Older(desk.snapshot(1).unwrap().page.rows[499].cursor);
    desk.act(1, Action::Page(older)).unwrap();
    desk.advance(1001, &[], None);
    assert_eq!(desk.snapshot(1).unwrap().page.rows.len(), 50);
    desk.act(1, Action::Page(Seek::Latest)).unwrap();
    desk.advance(1002, &[], None);
    assert_eq!(desk.snapshot(1).unwrap().page.rows.len(), 500);
    desk.act(1, Action::Search("5".into())).unwrap();
    desk.act(1, Action::Page(older)).unwrap();
    desk.advance(1003, &[], None);
    assert_eq!(desk.snapshot(1).unwrap().page.seek, Seek::Latest);
    desk.act(1, Action::Page(older)).unwrap();
    desk.advance(1004, &[], None);
    assert_eq!(desk.snapshot(1).unwrap().page.seek, Seek::Latest);
    assert_eq!(&*desk.snapshot(1).unwrap().page.rows[0].key.id, "550");
    desk.hide(1);
    desk.show(1, Context::default(), Settings::default());
    desk.act(1, Action::Page(older)).unwrap();
    desk.advance(1005, &[], None);
    assert_eq!(desk.snapshot(1).unwrap().page.rows.len(), 50);
}

#[test]
fn a_burst_between_polls_exposes_the_gap_then_returns_to_the_old_bookmark() {
    let (mut desk, ib) = setup();
    let batch = |range: std::ops::RangeInclusive<i64>, next| Batch {
        stories: range
            .rev()
            .map(|n| {
                let mut item = story(source(), &n.to_string(), n * 1000);
                item.topics = vec![Topic::Contract(22, "ABC".into())];
                item
            })
            .collect(),
        next,
        incomplete: false,
    };
    lock(&ib.replies).extend([
        batch(11..=20, Some(12_000)),
        batch(52..=351, Some(53_000)),
        batch(19..=52, Some(20_000)),
        batch(1..=11, None),
    ]);
    focused(&mut desk, 1, 22);
    settle(&mut desk, 100, |s| s.more_history);
    settle(&mut desk, 60_101, |s| !s.refreshing);
    assert!(desk.snapshot(1).unwrap().incomplete);
    desk.act(1, Action::More).unwrap();
    settle(&mut desk, 60_102, |s| !s.refreshing);
    assert!(!desk.snapshot(1).unwrap().incomplete);
    desk.act(1, Action::More).unwrap();
    settle(&mut desk, 60_103, |s| !s.refreshing);
    let snap = desk.snapshot(1).unwrap();
    assert!(!snap.more_history);
    assert_eq!(snap.page.rows.len(), 351);
    assert_eq!(
        *lock(&ib.history),
        [
            (22, None),
            (22, None),
            (22, Some(53_000)),
            (22, Some(12_000))
        ]
    );
}

#[test]
fn a_refused_provider_cannot_silence_a_different_slots_history() {
    let bad = Code::new("BAD").unwrap();
    let refused = Source::Ibkr(bad.clone());
    let port = |error, allow_first| {
        let mut ib = Recorded {
            allow_first,
            refusal: Some((bad.clone(), error)),
            ..Recorded::default()
        };
        ib.providers.push(Provider {
            source: refused.clone(),
            name: "Other".into(),
        });
        Arc::new(ib)
    };
    let (mut desk, _) = setup();
    let ib = port(321, false);
    desk.connection(Some(ib.clone()), None);
    focused(&mut desk, 1, 22);
    focused(&mut desk, 2, 22);
    desk.act(2, Action::Source(refused.clone(), false)).unwrap();
    settle(&mut desk, 100, |s| !s.refreshing);
    let both = desk.snapshot(1).unwrap();
    assert_eq!(&*both.unavailable, std::slice::from_ref(&refused));
    assert_eq!(both.page.rows.len(), 1);
    assert_eq!(lock(&ib.history).len(), 3);
    let one = desk.snapshot(2).unwrap();
    assert!(one.unavailable.is_empty() && one.more_history);
    desk.act(2, Action::More).unwrap();
    settle(&mut desk, 101, |s| !s.refreshing);
    assert_eq!(desk.snapshot(2).unwrap().page.rows.len(), 2);
    desk.act(2, Action::Refresh).unwrap();
    settle(&mut desk, 102, |s| !s.refreshing);
    assert_eq!(lock(&ib.history).len(), 5);
    // If the refusal came while paging, resume both at the saved cursor.
    let part = port(354, true);
    desk.connection(Some(part.clone()), None);
    settle(&mut desk, 150, |s| !s.refreshing);
    desk.act(1, Action::More).unwrap();
    settle(&mut desk, 151, |s| !s.refreshing);
    assert_eq!(
        *lock(&part.history),
        [
            (22, None),
            (22, Some(1000)),
            (22, Some(1000)),
            (22, Some(1000))
        ]
    );
    assert!(desk.snapshot(1).unwrap().more_history);
    assert!(!desk.snapshot(2).unwrap().more_history);
    desk.act(2, Action::More).unwrap();
    settle(&mut desk, 152, |s| !s.refreshing);
    assert_eq!(lock(&part.history).len(), 4);

    // A pace refusal is not evidence against a particular provider.
    let paced = port(100, false);
    desk.connection(Some(paced.clone()), None);
    settle(&mut desk, 200, |s| !s.refreshing);
    assert_eq!(lock(&paced.history).len(), 1);
    assert_eq!(desk.snapshot(1).unwrap().unavailable.len(), 2);
    // A quick tab switch also respects a provider's pacing refusal.
    desk.hide(1);
    desk.hide(2);
    focused(&mut desk, 1, 22);
    desk.advance(300, &[], None);
    let resumed = desk.snapshot(1).unwrap();
    assert!(!resumed.refreshing);
    assert_eq!(resumed.unavailable.len(), 2);
    assert_eq!(lock(&paced.history).len(), 1);
}

#[test]
fn a_slow_history_answer_cannot_undo_a_live_correction() {
    // A worker can process two notifications in one clock millisecond.
    for received in [200, 100] {
        let (mut desk, _) = setup();
        focused(&mut desk, 1, 22);
        desk.advance(100, &[], None);
        let mut live = story(source(), "Recent", 1000);
        live.title = "Corrected on the tape".into();
        live.published = None;
        desk.archive.ingest(&[live], received).unwrap();
        settle(&mut desk, 300, |s| s.more_history);
        let snap = desk.snapshot(1).unwrap();
        assert_eq!(&*snap.page.rows[0].title, "Corrected on the tape");
        assert_eq!(snap.page.rows[0].cursor.published, Some(1000));
        assert_eq!(
            &*snap.page.rows[0].topics,
            &[Topic::Contract(22, "ABC".into())]
        );
        assert_eq!(snap.checks.ibkr, Some(300));
    }
}

#[test]
fn a_change_during_the_key_probe_is_seen_on_the_next_pass() {
    #[derive(Default)]
    struct Changing(AtomicUsize);
    impl Public for Changing {
        fn revision(&self) -> u64 {
            self.0.load(Ordering::SeqCst) as u64
        }
        fn available(&self, feed: PublicFeed) -> bool {
            feed == PublicFeed::Finnhub && self.0.swap(1, Ordering::SeqCst) != 0
        }
        fn fetch(&self, _: PublicFeed) -> Result<Vec<Story>, Failure> {
            Ok(Vec::new())
        }
    }
    let mut desk = Desk::new(Archive::memory([1; 32]), Arc::new(Changing::default()));
    desk.show(1, Context::default(), Settings::default());
    desk.advance(100, &[], None);
    assert!(
        desk.snapshot(1)
            .unwrap()
            .providers
            .iter()
            .any(|p| p.source == Source::Finnhub)
    );
}

#[test]
fn a_bad_tape_burst_is_bounded_and_does_not_hide_the_next_story() {
    let (mut desk, ib) = setup();
    ib.malformed.store(100, Ordering::SeqCst);
    desk.show(1, Context::default(), Settings::default());
    settle(&mut desk, 1, |s| !s.refreshing);
    let first = desk.snapshot(1).unwrap();
    assert!(first.incomplete && first.page.rows.is_empty());
    assert!(first.unavailable.is_empty());
    desk.advance(2, &[code()], None);
    let next = desk.snapshot(1).unwrap();
    assert_eq!(&*next.page.rows[0].title, "Market");
    assert_eq!(next.state, State::Ready);
    assert_eq!(ib.opened.load(Ordering::SeqCst), 1);
}

#[test]
fn existing_filings_supply_links_and_markers_even_without_a_network_feed() {
    use degenview_fundamentals::{Cik, CompanyFilings, Day, Filing};
    let company = CompanyFilings {
        cik: Cik::new(123),
        name: "Northwind &amp; Co".into(),
        industry: None,
        filings: vec![Filing {
            accession: "0000000123-26-000001".into(),
            form: "8-K".into(),
            filed: Day::from_ymd(2026, 1, 2).unwrap(),
            period: None,
            accepted_ms: 1_767_391_200_000,
            document: "report.htm".into(),
            description: "Board changes".into(),
            items: vec![],
        }],
    };
    let public = Arc::new(Free::default());
    let mut desk = Desk::new(Archive::memory([1; 32]), public.clone());
    desk.connection(None, None);
    let now = 1_767_395_200_000;
    let mut symbol = Symbol::new(700, "NWIN").unwrap();
    symbol.cik = Some(company.cik.number());
    let settings = Settings {
        scope: Scope::Symbol,
        search: "nwin".into(),
        ..Settings::default()
    };
    desk.show(
        1,
        Context {
            symbol: Some(symbol.clone()),
            ..Context::default()
        },
        settings,
    );
    desk.act(1, Action::Source(Source::Sec, false)).unwrap();
    desk.company(&company, now).unwrap();
    desk.act(1, Action::Source(Source::Sec, true)).unwrap();
    desk.advance(now, &[], None);
    assert!(desk.snapshot(1).unwrap().page.rows.is_empty());
    desk.company(&company, now).unwrap();
    desk.company(&company, now).unwrap();
    desk.advance(now, &[], None);
    let rows = &desk.snapshot(1).unwrap().page.rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].title, "8-K · Northwind & Co Board changes");
    assert_eq!(
        rows[0].marker(&symbol).unwrap().at,
        company.filings[0].accepted_ms
    );
    assert_eq!(
        rows[0].link.as_ref().unwrap().as_str(),
        company.filings[0].index_url(company.cik)
    );
    let key = rows[0].key.clone();
    assert!(desk.act(1, Action::Open(key)).unwrap().is_none());
    let article = &desk.snapshot(1).unwrap().reader.as_ref().unwrap().body;
    assert!(matches!(article, Body::Ready(a) if a.text.is_empty() && a.link.is_some()));
    assert!(lock(&public.calls).is_empty());
    desk.archive.query_only(true);
    assert_eq!(desk.company(&company, now), Err(Failure::Storage));
    desk.advance(now, &[], None);
    assert!(desk.snapshot(1).unwrap().storage_error);

    // An already pending market feed can describe the same filing. Its
    // shorter, older title must not overwrite the new company snapshot.
    struct MarketCopy(StoryId, i64);
    impl Public for MarketCopy {
        fn available(&self, feed: PublicFeed) -> bool {
            feed == PublicFeed::Sec
        }
        fn fetch(&self, _: PublicFeed) -> Result<Vec<Story>, Failure> {
            Ok(vec![
                Story::new(self.0.clone(), Some(self.1), "8-K").unwrap(),
            ])
        }
    }
    let public = MarketCopy(
        filings(&company).next().unwrap().key,
        company.filings[0].accepted_ms,
    );
    let mut desk = Desk::new(Archive::memory([1; 32]), Arc::new(public));
    desk.show(1, Context::default(), Settings::default());
    desk.advance(now, &[], None);
    desk.company(&company, now).unwrap();
    settle(&mut desk, now + 100, |s| s.checks.sec.is_some());
    let page = &desk.snapshot(1).unwrap().page;
    assert_eq!(page.rows.len(), 1);
    assert_eq!(&*page.rows[0].title, "8-K · Northwind & Co Board changes");
}

#[test]
fn losing_the_session_while_loading_an_article_requires_reconnect() {
    let (mut desk, ib) = setup();
    focused(&mut desk, 1, 22);
    settle(&mut desk, 20, |s| !s.refreshing);
    let key = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    ib.lose_article.store(true, Ordering::SeqCst);
    desk.act(1, Action::Open(key.clone())).unwrap();
    settle(&mut desk, 21, |s| {
        s.reader.as_ref().unwrap().body != Body::Loading
    });
    let snap = desk.snapshot(1).unwrap();
    assert_eq!(snap.reader.as_ref().unwrap().body, Body::Failed);
    assert_eq!(snap.state, State::Lost);
    assert_eq!(
        desk.act(1, Action::RetryArticle(key)).unwrap(),
        Some(Intent::Reconnect)
    );
    desk.advance(90_000, &[], None);
    assert_eq!(lock(&ib.history).len(), 1);
    assert_eq!(ib.articles.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_read_mark_does_not_partially_open_the_reader() {
    let (mut desk, ib) = setup();
    focused(&mut desk, 1, 22);
    settle(&mut desk, 20, |s| !s.refreshing);
    let key = desk.snapshot(1).unwrap().page.rows[0].key.clone();
    desk.archive.query_only(true);
    assert_eq!(
        desk.act(1, Action::Open(key.clone())),
        Err(Failure::Storage)
    );
    desk.advance(21, &[], None);
    let snap = desk.snapshot(1).unwrap();
    assert!(snap.storage_error && snap.reader.is_none());
    assert!(!snap.page.rows[0].read);
    assert_eq!(ib.articles.load(Ordering::SeqCst), 0);
    desk.archive.query_only(false);
    desk.act(1, Action::Refresh).unwrap();
    settle(&mut desk, 22, |s| !s.refreshing);
    assert!(!desk.snapshot(1).unwrap().storage_error);
    desk.act(1, Action::Open(key)).unwrap();
    assert!(desk.snapshot(1).unwrap().reader.as_ref().unwrap().row.read);
}

#[test]
#[ignore = "replays 390 minutes and checks every archived page without a gateway"]
fn replay_news_session() {
    let started = std::time::Instant::now();
    let file = crate::store::news::TestArchive::new();
    let mut desk = Desk::new(file.open([8; 32]), Arc::new(Free::default()));
    let ib = Arc::new(Recorded::default());
    desk.connection(Some(ib.clone()), None);
    let symbols: Arc<[Symbol]> = (1..=4)
        .map(|n| Symbol::new(n, &format!("EX{n}")).unwrap())
        .collect();
    desk.show(
        1,
        Context {
            watchlist: symbols.clone(),
            ..Context::default()
        },
        Settings {
            scope: Scope::Watchlist,
            ..Settings::default()
        },
    );
    desk.show(
        2,
        Context {
            symbol: Some(symbols[0].clone()),
            ..Context::default()
        },
        Settings {
            scope: Scope::Symbol,
            ..Settings::default()
        },
    );
    desk.show(3, Context::default(), Settings::default());
    for minute in 0..390 {
        let now = 1_780_000_000_000 + 60_000 * minute;
        if matches!(minute, 110 | 285) {
            let last = desk.snapshot(1).unwrap().checks.ibkr;
            desk.connection(None, None);
            desk.advance(now - 100, &[], None);
            let paused = desk.snapshot(1).unwrap();
            assert_eq!(paused.state, State::Lost);
            assert_eq!(paused.checks.ibkr, last);
            assert!(!paused.page.rows.is_empty());
            assert_eq!(ib.active.load(Ordering::SeqCst), 0);
            desk.connection(Some(ib.clone()), Some("Read only".into()));
        }
        // Per minute, one story about all four contracts plus 31 distinct
        // stories per contract, with many tied publication times.
        let shared = format!("{minute}-all");
        for symbol in &*symbols {
            let mut stories = vec![story(source(), &shared, now)];
            for second in 1..=31 {
                let name = format!("{minute}-{}-{second}", symbol.conid);
                stories.push(story(source(), &name, now - second * 1000));
            }
            for row in &mut stories {
                row.topics = symbol.topics().collect();
            }
            lock(&ib.replies).push_back(Batch {
                stories,
                next: None,
                incomplete: false,
            });
        }
        settle(&mut desk, now, |s| !s.refreshing);
        let newest = &desk.snapshot(1).unwrap().page.rows[0];
        assert_eq!(&*newest.key.id, shared);
        assert_eq!(newest.topics.len(), symbols.len());
        assert_eq!(newest.cursor.published, Some(now));
        if minute % 10 == 0 {
            desk.act(2, Action::Read(newest.key.clone(), true)).unwrap();
            desk.advance(now, &[code()], None);
            assert!(desk.snapshot(1).unwrap().page.rows[0].read);
        }
        let live: usize = (1..=3)
            .map(|id| desk.snapshot(id).unwrap().page.rows.len())
            .sum();
        assert!(live <= MAX_HEADLINES);
    }
    assert_eq!(lock(&ib.history).len(), 390 * symbols.len());
    assert_eq!(ib.opened.load(Ordering::SeqCst), 3);
    for slot in 1..=3 {
        desk.hide(slot);
    }
    assert_eq!(ib.active.load(Ordering::SeqCst), 0);
    assert_eq!(desk.advance(1_800_000_000_000, &[code()], None), None);
    drop(desk);
    let saved = started.elapsed();
    let archive = file.open([8; 32]);
    let filter = Filter {
        symbols: Some(&symbols),
        labels: None,
        sources: &[source()],
        search: "",
        unread: false,
    };
    let mut seek = Seek::Latest;
    let (mut rows, mut marked, mut previous) = (0, 0, None);
    loop {
        let page = archive.page(&filter, seek, MAX_HEADLINES).unwrap();
        for row in &*page.rows {
            assert!(previous.is_none_or(|last| last > row.cursor));
            previous = Some(row.cursor);
            rows += 1;
            marked += usize::from(row.read);
        }
        if !page.has_older {
            break;
        }
        seek = Seek::Older(previous.unwrap());
    }
    assert_eq!(rows, 390 * (4 * 31 + 1));
    assert_eq!(marked, 39);
    eprintln!(
        "390 minutes in {saved:?}, reopened {} bytes with {rows} unique stories and {marked} read marks in {:?}",
        file.bytes(),
        started.elapsed() - saved
    );
}
