//! The worker with feeds and a program made up here: nothing leaves the test.
use super::*;
use crate::service::notify::counting::counter;
use crate::service::work_queue::wait_until;
use crate::store::Store;
use std::sync::atomic::{AtomicBool, AtomicUsize};

/// What was asked of the made-up world.
#[derive(Default)]
pub(crate) struct World {
    /// Finnhub has its key.
    pub key: AtomicBool,
    pub fetched: AtomicUsize,
    pub published: std::sync::atomic::AtomicI64,
    /// The program is signed in.
    pub connected: AtomicBool,
    pub reached: AtomicUsize,
    pub asked: Mutex<Vec<String>>,
    pub history: Mutex<Vec<i32>>,
    pub lines: AtomicUsize,
    login: Mutex<String>,
}

struct Free(Arc<World>);

impl Public for Free {
    fn revision(&self) -> u64 {
        u64::from(self.0.key.load(Ordering::SeqCst))
    }
    fn available(&self, feed: PublicFeed) -> bool {
        feed == PublicFeed::Finnhub && self.0.key.load(Ordering::SeqCst)
    }
    fn fetch(&self, _: PublicFeed) -> Result<Vec<Story>, Failure> {
        self.0.fetched.fetch_add(1, Ordering::SeqCst);
        let mut story = story(Source::Finnhub, "Free");
        if let at @ 1.. = self.0.published.load(Ordering::SeqCst) {
            story.published = Some(at);
        }
        story.topics = vec![Topic::Us("ABC".into())];
        Ok(vec![story])
    }
}

fn story(source: Source, title: &str) -> Story {
    let id = StoryId::new(source, title).unwrap();
    Story::new(id, Some(1_000), title).unwrap()
}

struct Fake(Arc<World>);

impl Wire for Fake {
    fn generation(&self) -> Option<u64> {
        self.0.connected.load(Ordering::SeqCst).then_some(1)
    }
    fn connect(&self, _: u64) -> Result<Arc<dyn Ibkr>, Failure> {
        Ok(Arc::new(Session {
            world: self.0.clone(),
            providers: [Provider {
                source: Source::Ibkr(Code::new("TEST").unwrap()),
                name: "Example".into(),
            }],
            accounts: lock(&self.0.login)
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        }))
    }
    fn is_wanted(&self) -> bool {
        true
    }
    fn reach(&self) {
        self.0.reached.fetch_add(1, Ordering::SeqCst);
    }
    fn room(&self) -> usize {
        1
    }
}

struct Session {
    world: Arc<World>,
    providers: [Provider; 1],
    accounts: Vec<String>,
}

impl Ibkr for Session {
    fn providers(&self) -> &[Provider] {
        &self.providers
    }
    fn current(&self) -> bool {
        self.world.connected.load(Ordering::SeqCst)
    }
    fn history(&self, asked: History<'_>) -> Result<Batch, Failure> {
        lock(&self.world.history).push(asked.symbol.conid);
        let mut row = story(self.providers[0].source.clone(), "Contract");
        row.topics = asked.symbol.topics().collect();
        Ok(Batch {
            stories: vec![row],
            next: None,
            incomplete: false,
        })
    }
    fn broad_tape(&self, _: &Code) -> Result<Box<dyn Tape>, Failure> {
        self.world.lines.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Line(self.world.clone())))
    }
    fn article(&self, _: &StoryId) -> Result<Article, Failure> {
        Err(Failure::Unavailable)
    }
    fn conid(&self, ticker: &str) -> Result<Option<i32>, Failure> {
        lock(&self.world.asked).push(ticker.to_owned());
        Ok(Some(77))
    }
    fn accounts(&self) -> &[String] {
        &self.accounts
    }
}

struct Line(Arc<World>);

impl Tape for Line {
    fn next(&mut self) -> Result<Option<Story>, Failure> {
        Ok(None)
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.0.lines.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A host over the made-up world, with its archive in a folder of its own.
pub(crate) struct Rig {
    pub host: NewsHost,
    pub world: Arc<World>,
    folder: PathBuf,
}

impl Rig {
    pub fn new(name: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("lc-news-pages-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let world = Arc::<World>::default();
        *lock(&world.login) = "one".into();
        let (free, wire) = (world.clone(), world.clone());
        let host = NewsHost::over(Setup {
            folder: Some(folder.clone()),
            store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())),
            public: Arc::new(move || Arc::new(Free(free.clone()))),
            wire: Arc::new(Fake(wire)),
            notify: counter().0,
        });
        Self {
            host,
            world,
            folder,
        }
    }

    pub fn has_archive(&self) -> bool {
        self.folder.exists()
    }

    fn until(&self, id: Id, what: &str, ready: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        wait_until(what, || {
            self.host
                .snapshot(id)
                .is_some_and(|snapshot| ready(&snapshot))
        });
        self.host.snapshot(id).unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.host.keep(&[]);
        // The worker lets the file go a moment later.
        for _ in 0..200 {
            if std::fs::remove_dir_all(&self.folder).is_ok() || !self.folder.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

fn titles(snapshot: &Snapshot) -> Vec<&str> {
    let rows = snapshot.page.rows.iter();
    rows.map(|row| row.title.as_ref()).collect()
}

fn symbol_only() -> Settings {
    Settings {
        scope: Scope::Symbol,
        ..Settings::default()
    }
}

/// A market whose number is not known here.
fn abc() -> Listing {
    let mut symbol = Symbol::unnumbered("ABC").unwrap();
    symbol.us_ticker = Some("ABC".into());
    Listing {
        symbol,
        lookup: Some("ABC".into()),
        instrument: None,
    }
}

#[test]
fn nothing_runs_before_a_page_is_shown_or_after_the_last_one_closes() {
    let rig = Rig::new("closed");
    rig.world.key.store(true, Ordering::SeqCst);
    rig.host.follow(Around::default());
    rig.host.keep(&[1]);
    assert!(!rig.host.is_running() && !rig.has_archive());
    assert_eq!(rig.world.fetched.load(Ordering::SeqCst), 0);
    assert_eq!(rig.world.reached.load(Ordering::SeqCst), 0);

    rig.host.show(1, Settings::default(), None);
    let page = rig.until(1, "the headline", |snap| !snap.page.rows.is_empty());
    assert_eq!(titles(&page), ["Free"]);
    assert!(rig.has_archive());
    let instrument = InstrumentId::new(local_charts_market_core::DataSource::Yahoo, "ABC");
    let rows = rig.host.headlines(&instrument).expect("published news");
    assert_eq!(&*rows[0].title, "Free");
    assert_eq!(rows[0].target.page, 1);
    assert!(Arc::ptr_eq(
        &rows,
        &rig.host.headlines(&instrument).unwrap()
    ));
    rig.host.hide(1);
    assert!(rig.host.snapshot(1).is_none());
    assert!(
        rig.host.headlines(&instrument).is_some(),
        "still on the chart"
    );

    rig.host.keep(&[]);
    assert!(!rig.host.is_running());
    assert!(rig.host.snapshot(1).is_none());
    assert!(rig.host.headlines(&instrument).is_none(), "closed");
    // The worker ends and lets go of its file, which Windows refuses to remove while it is open.
    wait_until("the archive is closed", || {
        std::fs::remove_dir_all(&rig.folder).is_ok()
    });
    let asked = rig.world.fetched.load(Ordering::SeqCst);
    rig.host.follow(Around {
        chart: Some(abc()),
        ..Around::default()
    });
    assert!(!rig.has_archive());
    assert_eq!(rig.world.fetched.load(Ordering::SeqCst), asked);
}

#[test]
fn without_interactive_brokers_the_page_says_so_and_reads_the_rest() {
    let rig = Rig::new("alone");
    rig.host.show(1, Settings::default(), None);
    let page = rig.until(1, "the lost connection", |snap| snap.state == State::Lost);
    assert!(page.page.rows.is_empty());
    assert_eq!(*page.missing, [Source::Sec, Source::Finnhub]);
    assert_eq!(rig.world.fetched.load(Ordering::SeqCst), 0);

    rig.world.key.store(true, Ordering::SeqCst);
    let page = rig.until(1, "the free feed", |snap| !snap.page.rows.is_empty());
    assert_eq!(page.state, State::Lost);
    assert_eq!(*page.missing, [Source::Sec]);
    let market = InstrumentId::new(local_charts_market_core::DataSource::Yahoo, "ABC");
    rig.host.hide(1);
    assert!(rig.host.headlines(&market).is_some());
    rig.world.key.store(false, Ordering::SeqCst);
    assert!(
        rig.host.headlines(&market).is_none(),
        "key removed during sleep"
    );
}

#[test]
fn a_page_out_of_sight_gives_its_line_back_and_takes_it_up_again() {
    let rig = Rig::new("asleep");
    rig.world.connected.store(true, Ordering::SeqCst);
    let line = |open| {
        wait_until("the live line", || {
            rig.world.lines.load(Ordering::SeqCst) == open
        });
    };
    rig.host.show(1, Settings::default(), None);
    line(1);
    rig.host.hide(1);
    line(0);
    assert!(rig.host.is_running(), "the tab is still open");
    rig.host.show(1, Settings::default(), None);
    line(1);
}

#[test]
fn it_follows_the_chart_and_finds_the_contract_behind_it() {
    let rig = Rig::new("follow");
    rig.world.connected.store(true, Ordering::SeqCst);
    let near = |chart| Around {
        chart: Some(chart),
        ..Around::default()
    };
    rig.host.follow(near(abc()));
    rig.host.show(1, symbol_only(), None);
    let page = rig.until(1, "the contract's news", |snap| !snap.page.rows.is_empty());
    assert_eq!(titles(&page), ["Contract"]);
    assert_eq!(page.context.symbol.as_ref().unwrap().conid, 77);
    assert_eq!(*lock(&rig.world.asked), ["ABC"], "asked once");
    assert_eq!(*lock(&rig.world.history), [77]);
    let us = InstrumentId::new(local_charts_market_core::DataSource::Yahoo, "ABC");
    let foreign = InstrumentId::new(
        local_charts_market_core::DataSource::Ibkr,
        "ABC@TSE.CAD.278",
    );
    let rows = rig.host.headlines(&us).unwrap();
    assert_eq!(rows.len(), 1, "one story, multiple matching topics");
    assert_eq!(&*rows[0].title, "Contract");
    assert!(
        rig.host.headlines(&foreign).is_none(),
        "a different contract"
    );
    assert_eq!(*lock(&rig.world.history), [77], "charts never ask for news");

    // A coin: no feed has a name for it, which is not the same as all the news there is.
    let coin = Listing {
        symbol: Symbol::unnumbered("BTCUSDT").unwrap(),
        lookup: None,
        instrument: None,
    };
    rig.host.follow(near(coin));
    let page = rig.until(1, "the coin", |snap| {
        snap.context.symbol.as_ref().unwrap().ticker.as_ref() == "BTCUSDT"
    });
    assert!(page.page.rows.is_empty());
    assert_eq!(*lock(&rig.world.asked), ["ABC"]);
}

#[test]
fn public_headlines_follow_the_confirmed_login_even_with_no_broker_stories() {
    let rig = Rig::new("audience-public");
    rig.world.key.store(true, Ordering::SeqCst);
    rig.world.connected.store(true, Ordering::SeqCst);
    rig.host.show(1, Settings::default(), None);
    let page = rig.until(1, "public story with a login", |snap| {
        snap.state == State::Ready && !snap.refreshing && !snap.page.rows.is_empty()
    });
    assert_eq!(titles(&page), ["Free"]);
    assert!(rig.host.allows_reactions(1, &page));
    // Even public rows carry the login's read marks and selection.
    rig.world.connected.store(false, Ordering::SeqCst);
    assert!(!rig.host.allows_reactions(1, &page));
    assert!(
        rig.host
            .snapshot(1)
            .is_none_or(|s| s.audience != page.audience || s.state != State::Ready)
    );
}

#[test]
fn a_pending_login_does_not_poll_the_public_feed_for_two_owners() {
    let rig = Rig::new("pending-login");
    rig.world.key.store(true, Ordering::SeqCst);
    rig.world.connected.store(true, Ordering::SeqCst);
    // Hold the adapter before it can identify the archive's owner.
    let login = lock(&rig.world.login);
    rig.host.show(1, Settings::default(), None);
    let first = rig.until(1, "checking the login", |s| s.state == State::Loading);
    let calls = rig.world.fetched.load(Ordering::SeqCst);
    drop(login);
    let page = rig.until(1, "confirmed login's public story", |s| {
        s.state == State::Ready && !s.refreshing && !s.page.rows.is_empty()
    });
    assert_eq!(titles(&page), ["Free"]);
    assert_eq!(rig.world.fetched.load(Ordering::SeqCst), 1);
    assert!(first.page.rows.is_empty() && !first.refreshing && calls == 0);
}

#[test]
fn another_login_does_not_see_the_archive_of_the_last_one() {
    let rig = Rig::new("logins");
    rig.world.connected.store(true, Ordering::SeqCst);
    rig.host.follow(Around {
        chart: Some(abc()),
        ..Around::default()
    });
    rig.host.show(1, symbol_only(), None);
    let current = rig.until(1, "the first login", |snap| !snap.page.rows.is_empty());
    assert!(rig.host.allows_reactions(1, &current));
    // The window can draw between invalidation and the worker handling it.
    rig.world.connected.store(false, Ordering::SeqCst);
    assert!(!rig.host.allows_reactions(1, &current));
    assert!(
        rig.host.snapshot(1).is_none(),
        "a revoked snapshot must not reach a frame"
    );
    rig.world.connected.store(true, Ordering::SeqCst);
    let us = InstrumentId::new(local_charts_market_core::DataSource::Yahoo, "ABC");
    rig.host.hide(1);
    assert!(rig.host.headlines(&us).is_some());
    rig.world.connected.store(false, Ordering::SeqCst);
    assert!(rig.host.headlines(&us).is_none(), "unknown login");
    assert!(!rig.host.allows_reactions(1, &current));
    rig.host.keep(&[]);

    // Offline, the last login's archive is still read.
    rig.world.connected.store(false, Ordering::SeqCst);
    let owner = login::last_owner(&rig.host.0.setup.store);
    let archive = Archive::open(&rig.folder, owner).unwrap();
    let source = [Source::Ibkr(Code::new("TEST").unwrap())];
    let all = Filter {
        symbols: None,
        labels: None,
        sources: &source,
        search: "",
        unread: false,
    };
    assert_eq!(archive.page(&all, Seek::Latest, 10).unwrap().rows.len(), 1);
    drop(archive);

    // A connected adapter that has not supplied its accounts is not
    // confirmation that the new session belongs to the previous reader.
    lock(&rig.world.login).clear();
    rig.world.connected.store(true, Ordering::SeqCst);
    rig.host.show(1, Settings::default(), None);
    let unknown = rig.until(1, "no confirmed owner", |s| s.state != State::Loading);
    assert!(unknown.page.rows.is_empty(), "old login's stories");
    assert!(unknown.reader.is_none() && rig.host.headlines(&us).is_none());
    assert_eq!(unknown.state, State::Lost);
    assert_eq!(login::last_owner(&rig.host.0.setup.store), owner);
    rig.host.keep(&[]);

    *lock(&rig.world.login) = "two".into();
    rig.world.connected.store(true, Ordering::SeqCst);
    rig.host.show(1, Settings::default(), None);
    let page = rig.until(1, "the second login", |snap| {
        snap.state == State::Ready && !snap.refreshing
    });
    assert!(page.page.rows.is_empty());
    assert_ne!(login::last_owner(&rig.host.0.setup.store), owner);
}

#[test]
fn a_ticker_in_a_story_opens_the_market_it_names() {
    let mine = InstrumentId::new(local_charts_market_core::DataSource::Alpaca, "ABC");
    let around = Around {
        chart: Some(Listing {
            instrument: Some(mine.clone()),
            symbol: Symbol {
                conid: 5,
                ..abc().symbol
            },
            lookup: None,
        }),
        ..Around::default()
    };
    let opened = |topic| around.instrument(&topic);
    assert_eq!(opened(Topic::Contract(5, "ABC".into())), Some(mine.clone()));
    assert_eq!(opened(Topic::Us("abc".into())), Some(mine));
    assert_eq!(opened(Topic::Contract(6, "ABC".into())), None);
    assert_eq!(opened(Topic::Us("XYZ".into())).unwrap().symbol, "XYZ");

    let mut pending = around;
    pending.chart.as_mut().unwrap().symbol.conid = 0;
    let other = Topic::Contract(6, "ABC".into());
    assert!(
        pending.instrument(&other).is_none(),
        "an unresolved chart cannot stand in for a same-spelled contract"
    );
    let mut context = Context::default();
    assert!(pending.linked_instrument(&other, &context).is_none());
    context.symbol = Some(Symbol {
        conid: 6,
        ..abc().symbol
    });
    assert_eq!(
        pending.linked_instrument(&other, &context),
        pending.chart.as_ref().unwrap().instrument
    );
    assert!(
        pending
            .linked_instrument(&Topic::Contract(7, "ABC".into()), &context)
            .is_none()
    );
    context.watchlist = [Symbol {
        conid: 6,
        us_ticker: Some("OTHER".into()),
        ..abc().symbol
    }]
    .into();
    assert!(
        pending.linked_instrument(&other, &context).is_none(),
        "ambiguous alias"
    );
}

#[test]
fn waking_a_reader_recovers_the_open_story_without_marking_it_read_again() {
    let rig = Rig::new("story-wake");
    rig.world.key.store(true, Ordering::SeqCst);
    rig.host.show(1, Settings::default(), None);
    let page = rig.until(1, "public story", |snap| !snap.page.rows.is_empty());
    let story = page.page.rows[0].key.clone();
    rig.host.act(1, Action::Open(story.clone()));
    rig.until(1, "article opened", |snap| snap.reader.is_some());
    rig.host.act(1, Action::Read(story.clone(), false));
    let open = rig.until(1, "marked unread", |snap| {
        snap.reader.as_ref().is_some_and(|r| !r.row.read)
    });
    let kept = View::new(1).sleep(&open);
    rig.host.hide(1);
    rig.host.show(1, Settings::default(), Some(&kept));
    let awake = rig.until(1, "page restored", |snap| !snap.page.rows.is_empty());
    let reader = awake.reader.as_ref().expect("still reading that story");
    assert_eq!(reader.row.key, story);
    assert!(!reader.row.read);
    assert_eq!(rig.world.fetched.load(Ordering::SeqCst), 1);
    rig.host.hide(1);
    rig.host.show(
        1,
        Settings {
            unread: true,
            ..Settings::default()
        },
        Some(&kept),
    );
    let changed = rig.until(1, "different filter", |snap| !snap.page.rows.is_empty());
    assert!(changed.reader.is_none());
}
