use super::*;
use crate::ui::render_tests::{Clicker, Screen};
use crate::ui::theme::{AppTheme, RestoreDefaultTheme};
use egui::{Event, PointerButton, Vec2};
use std::sync::Arc;

mod gallery;
mod measure;

const SMALL: Vec2 = vec2(320., 220.);
const MEDIUM: Vec2 = vec2(560., 360.);
const LARGE: Vec2 = vec2(1050., 600.);
const NOW: i64 = 1_798_034_500_000;

fn sample(n: usize) -> Snapshot {
    let names = [
        "Northwind expands its cloud business in Europe",
        "8-K · Northwind announces a new board member",
        "Retail sales beat expectations for a third month",
        "Markets open higher ahead of key inflation data",
        "Rail operator agrees to buy a regional carrier",
        "Quarterly dividends rise for industrial companies",
        "Chip makers plan new research partnership",
        "10-Q · Alder Systems reports quarterly earnings",
        "Bond yields fall after employment report",
        "Solar energy projects win an extension",
        "Jobs data points to a slower pace of hiring",
        "Oil prices steady as inventories decline",
    ];
    let providers: Arc<[Provider]> = [
        Provider {
            source: Source::Ibkr(Code::new("BRFG").unwrap()),
            name: "Briefing".into(),
        },
        Provider {
            source: Source::Sec,
            name: "SEC EDGAR".into(),
        },
        Provider {
            source: Source::Ibkr(Code::new("DJNL").unwrap()),
            name: "Dow Jones".into(),
        },
        Provider {
            source: Source::Finnhub,
            name: "Finnhub".into(),
        },
    ]
    .into();
    let rows = (0..n)
        .map(|i| Headline {
            cursor: Cursor {
                published: Some(NOW - 1_700_000 * i as i64 - 7_000),
                row: (n - i) as i64,
            },
            key: StoryId::new(providers[i % 4].source.clone(), &(i + 1).to_string()).unwrap(),
            title: names[i % names.len()].into(),
            topics: match i % 6 {
                0 => [Topic::Contract(11, "NWIN".into()), Topic::Us("ALDR".into())].into(),
                1 => [Topic::Cik(111)].into(),
                4 => [Topic::Contract(12, "RAIL".into())].into(),
                _ => Arc::default(),
            },
            read: i % 3 == 1,
            link: (i % 4 == 1).then(|| Link::parse("https://www.sec.gov/").unwrap()),
        })
        .collect();
    let mut symbol = Symbol::new(11, "NWIN").unwrap();
    symbol.cik = Some(111);
    Snapshot {
        revision: 1,
        now: NOW,
        as_of: Some(NOW - 1000),
        providers,
        state: State::Ready,
        context: Context {
            symbol: Some(symbol),
            ..Context::default()
        },
        page: Page {
            rows,
            ..Page::default()
        },
        ..Snapshot::default()
    }
}

fn article() -> Body {
    Body::Ready(Article::from_text(
        "<p>Northwind said on Tuesday it will add two data centres to its European cloud network next year.</p><p>The first site is scheduled to open in March. Construction at the second site will begin in June, subject to local approvals.</p><p>The company left its full-year outlook unchanged.</p>",
        Some("https://news.example/story"),
    ))
}

struct Scene {
    view: View,
    snap: Snapshot,
    screen: Clicker,
    acts: Vec<Action>,
}

impl Scene {
    fn new(size: Vec2, snap: Snapshot) -> Self {
        let mut s = Self {
            view: View::new(7),
            snap,
            screen: Clicker::new(size),
            acts: vec![],
        };
        s.settle();
        s
    }
    fn run(&mut self, draw: impl FnOnce(&mut Clicker, &mut dyn FnMut(&mut Ui))) {
        draw(&mut self.screen, &mut |ui| {
            self.acts.extend(self.view.show(ui, &self.snap))
        });
    }
    fn settle(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }
    fn frame(&mut self, events: Vec<Event>) {
        self.run(|screen, mut body| screen.frame(events, &mut body));
    }
    fn click(&mut self, word: &str) {
        self.run(|screen, mut body| screen.click_text(word, &mut body));
    }
    fn button(&mut self, name: &str) {
        self.run(|screen, mut body| screen.click(name, &mut body));
    }
    fn press(&mut self, key: Key) {
        self.run(|screen, mut body| screen.press_key(key, &mut body));
    }
    fn right_click(&mut self, index: usize) {
        let pos = self.screen.rects_of(&self.snap.page.rows[index].title)[0].center();
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        self.settle();
    }
    fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.acts)
    }
}

#[test]
fn rows_and_ticker_chips_have_separate_actions_in_a_small_slot() {
    let mut scene = Scene::new(SMALL, sample(500));
    assert!(scene.take().is_empty());
    let row = scene.snap.page.rows[0].clone();
    scene.click("ALDR");
    assert_eq!(
        scene.take(),
        [Action::Intent(Intent::LinkSymbol(row.topics[1].clone()))]
    );
    scene.click(&row.title);
    assert_eq!(scene.take(), [Action::Open(row.key.clone())]);
    scene.snap.reader = Some(Reader {
        row,
        body: article(),
    });
    scene.settle();
    assert!(!scene.screen.words().contains(&"Watchlist".to_string()));
    scene.click("Back");
    assert_eq!(scene.take(), [Action::Back]);
}

#[test]
fn sources_unread_search_and_refresh_are_local_actions() {
    let mut scene = Scene::new(LARGE, sample(30));
    scene.click("Watchlist");
    assert_eq!(scene.take(), [Action::Scope(Scope::Watchlist)]);
    scene.button("Unread only");
    assert_eq!(scene.take(), [Action::Unread(true)]);
    scene.button("Refresh");
    assert_eq!(scene.take(), [Action::Refresh]);
    scene.click("Sources");
    assert!(scene.screen.popup_open());
    scene.run(|screen, mut body| screen.click_top_text("SEC", &mut body));
    assert_eq!(scene.take(), [Action::Source(Source::Sec, false)]);
    if scene.screen.popup_open() {
        scene.press(Key::Escape);
    }
    scene.button("Search");
    scene.frame(vec![Event::Text("revenue".into())]);
    assert_eq!(scene.take(), [Action::Search("revenue".into())]);
    scene.press(Key::Enter);
    assert!(scene.take().is_empty());
}

#[test]
fn keyboard_selection_opens_only_the_current_headline() {
    let mut scene = Scene::new(SMALL, sample(20));
    scene.frame(vec![Event::PointerMoved(egui::pos2(90., 90.))]);
    scene.press(Key::ArrowDown);
    scene.press(Key::ArrowDown);
    scene.press(Key::ArrowUp);
    scene.press(Key::Enter);
    let row = scene.snap.page.rows[0].clone();
    assert_eq!(scene.take(), [Action::Open(row.key.clone())]);
    scene.snap.reader = Some(Reader {
        row,
        body: article(),
    });
    scene.settle();
    scene.press(Key::Escape);
    assert_eq!(scene.take(), [Action::Back]);
    scene.snap.reader = None;
    scene.snap.page.rows = scene.snap.page.rows[1..].into();
    scene.press(Key::Enter);
    assert!(scene.take().is_empty());
}

#[test]
fn context_menu_never_offers_a_fabricated_article_link() {
    let mut scene = Scene::new(MEDIUM, sample(10));
    scene.right_click(0);
    assert!(scene.screen.popup_open());
    assert!(!scene.screen.words().iter().any(|s| s == "Open in browser"));
    scene.click("Copy headline");
    assert_eq!(
        scene.take(),
        [Action::Intent(Intent::Copy(
            scene.snap.page.rows[0].title.clone()
        ))]
    );
    scene.right_click(1);
    scene.click("Open in browser");
    assert_eq!(
        scene.take(),
        [Action::Intent(Intent::Browse(
            scene.snap.page.rows[1].link.clone().unwrap()
        ))]
    );
}

#[test]
fn external_text_cannot_make_an_egui_link_or_image() {
    let mut snap = sample(10);
    let url = Link::parse("https://example.test/story").unwrap();
    snap.reader = Some(Reader {
        row: snap.page.rows[0].clone(),
        body: Body::Ready(Article::from_text(
            "<script>doSomething()</script>![chart](https://example.test/pixel) [click](file:///no) <img src='https://elsewhere.test/image'>",
            Some(url.as_str()),
        )),
    });
    snap.context.canadian = true;
    let mut scene = Scene::new(LARGE, snap);
    assert!(scene.take().is_empty());
    scene.click("![chart](https://example.test/pixel) [click](file:///no)");
    assert!(scene.take().is_empty());
    scene.click("Open in browser");
    assert_eq!(scene.take(), [Action::Intent(Intent::Browse(url))]);
    scene.click("Open SEDAR+");
    assert_eq!(
        scene.take(),
        [Action::Intent(Intent::Browse(Link::sedar()))]
    );
}

#[test]
fn a_sleeping_slot_keeps_only_its_visible_preview_and_waits_for_live_input() {
    let mut scene = Scene::new(SMALL, sample(500));
    let first = scene.snap.page.rows[0].title.clone();
    let last = scene.snap.page.rows[499].key.clone();
    let kept = scene.view.sleep(&scene.snap);
    assert!(kept.retained_bytes() < 256 * 1024);
    assert!(kept.resume(&scene.snap).is_none());
    assert!(kept.rows.iter().all(|r| r.link.is_none() && r.key != last));
    scene.view = View::wake(7, kept);
    scene.snap = Snapshot::default();
    scene.settle();
    assert!(scene.screen.words().iter().any(|s| s == &*first));
    scene.click(&first);
    assert!(scene.take().is_empty());
    scene.snap = sample(8);
    scene.settle();
    scene.click(&first);
    assert_eq!(
        scene.take(),
        [Action::Open(scene.snap.page.rows[0].key.clone())]
    );
}

#[test]
fn even_a_tall_slot_with_maximum_size_stories_has_a_bounded_preview() {
    let mut snap = sample(MAX_HEADLINES);
    for row in Arc::make_mut(&mut snap.page.rows) {
        row.title = "T".repeat(MAX_TITLE).into();
        row.key.id = format!("{:0256}", row.cursor.row).into();
        row.topics = (1..=MAX_TAGS)
            .map(|i| Topic::Contract(i as i32, "X".repeat(48).into()))
            .collect();
    }
    let mut view = View::new(7);
    view.visible = 0..MAX_HEADLINES;
    let kept = view.sleep(&snap);
    assert!(kept.retained_bytes() <= 256 * 1024);
    assert!(kept.rows.iter().all(|r| r.topics.len() <= 2));
}

#[test]
fn sleeping_dismisses_live_menus_including_one_over_a_kept_story() {
    for sources in [true, false] {
        let mut scene = Scene::new(SMALL, sample(10));
        if sources {
            scene.button("Sources");
        } else {
            scene.right_click(1);
        }
        assert!(scene.screen.popup_open());
        scene.snap.state = State::Asleep;
        scene.settle();
        assert!(!scene.screen.popup_open());
        assert!(scene.take().is_empty());
    }
}

#[test]
fn previews_cannot_cross_a_login_or_link_change() {
    for change_login in [false, true] {
        let mut snap = sample(30);
        snap.settings.scope = Scope::Symbol;
        snap.audience = Audience::fresh();
        let mut scene = Scene::new(SMALL, snap);
        let kept = scene.view.sleep(&scene.snap);
        let title = kept.rows[0].title.clone();
        scene.view = View::wake(7, kept);
        scene.snap.page = Page::default();
        scene.snap.state = State::Loading;
        if change_login {
            scene.snap.audience = Audience::fresh();
        } else {
            scene.snap.context.symbol = Symbol::new(22, "NEW");
        }
        scene.screen.frame(vec![], &mut |ui| scene.view.wait(ui));
        assert!(
            !scene.screen.words().iter().any(|s| s == &*title),
            "do not expose the previous audience before the worker validates the new one"
        );
        scene.frame(vec![]);
        assert!(!scene.screen.words().iter().any(|s| s == &*title));
        assert!(scene.view.preview.is_none());
    }
}

#[test]
fn older_pages_resume_only_with_the_same_filters() {
    let mut snap = sample(35);
    let seek = Seek::Older(Cursor {
        published: Some(NOW),
        row: 100,
    });
    snap.page.seek = seek;
    let scene = Scene::new(MEDIUM, snap);
    let kept = scene.view.sleep(&scene.snap);
    let mut next = scene.snap;
    next.page = Page::default();
    assert_eq!(kept.resume(&next), Some(Action::Page(seek)));
    next.settings.unread = true;
    assert!(kept.resume(&next).is_none());
    next.settings.unread = false;
    next.audience = Audience::fresh();
    assert!(kept.resume(&next).is_none());
}

#[test]
fn changing_a_held_company_updates_an_unchanged_filings_chip() {
    let mut snap = sample(50);
    snap.context.symbol = None;
    let holding = |ticker: &str| {
        let mut symbol = Symbol::new(44, ticker).unwrap();
        symbol.cik = Some(111);
        Arc::from([symbol])
    };
    snap.context.positions = holding("OLD");
    let mut scene = Scene::new(MEDIUM, snap);
    assert!(scene.screen.words().iter().any(|s| s == "OLD"));
    scene.snap.context.positions = holding("NEW");
    scene.settle();
    assert!(!scene.screen.words().iter().any(|s| s == "OLD"));
    scene.click("NEW");
    assert_eq!(
        scene.take(),
        [Action::Intent(Intent::LinkSymbol(Topic::Cik(111)))]
    );
}

#[test]
fn arrow_keys_reveal_each_selection_including_next_to_an_open_reader() {
    for size in [SMALL, vec2(780., 280.)] {
        let mut snap = sample(MAX_HEADLINES);
        if size != SMALL {
            snap.reader = Some(Reader {
                row: snap.page.rows[0].clone(),
                body: article(),
            });
        }
        let mut scene = Scene::new(size, snap);
        scene.frame(vec![Event::PointerMoved(egui::pos2(100., 65.))]);
        for index in 0..21 {
            scene.press(Key::ArrowDown);
            assert!(
                scene.view.visible.contains(&index),
                "missing selection {index}"
            );
        }
        scene.press(Key::Enter);
        assert_eq!(
            scene.take(),
            [Action::Open(scene.snap.page.rows[20].key.clone())]
        );
        scene.snap.settings.unread = true;
        scene.press(Key::Enter);
        assert!(scene.take().is_empty());
    }
}

#[test]
fn enter_in_search_never_opens_a_previously_selected_story() {
    let mut scene = Scene::new(SMALL, sample(30));
    scene.frame(vec![Event::PointerMoved(egui::pos2(100., 65.))]);
    scene.press(Key::ArrowDown);
    assert!(scene.view.selected.is_some());
    scene.button("Search");
    scene.frame(vec![Event::Text("news".into())]);
    assert_eq!(scene.take(), [Action::Search("news".into())]);
    scene.press(Key::Enter);
    assert!(scene.take().is_empty());
    scene.snap.settings.search = "news".into();
    scene.settle();
    scene.button("Search");
    assert_eq!(scene.take(), [Action::Search(String::new())]);
    assert!(scene.view.input.is_empty() && !scene.view.search_open);
}

#[test]
fn source_menu_and_footer_return_the_requested_operation() {
    let mut snap = sample(10);
    snap.state = State::Lost;
    snap.page.has_newer = true;
    snap.page.has_older = true;
    let mut scene = Scene::new(SMALL, snap);
    scene.button("Reconnect");
    assert_eq!(scene.take(), [Action::Intent(Intent::Reconnect)]);
    scene.click("Latest");
    assert_eq!(scene.take(), [Action::Page(Seek::Latest)]);
    scene.button("Newer headlines");
    assert_eq!(
        scene.take(),
        [Action::Page(Seek::Newer(scene.snap.page.rows[0].cursor))]
    );
    scene.click("Older headlines");
    assert_eq!(
        scene.take(),
        [Action::Page(Seek::Older(scene.snap.page.rows[9].cursor))]
    );
    scene.snap.more_history = true;
    scene.snap.incomplete = true;
    scene.settle();
    scene.click("Load more headlines");
    assert_eq!(scene.take(), [Action::More]);
    scene.button("Older headlines");
    assert_eq!(
        scene.take(),
        [Action::Page(Seek::Older(scene.snap.page.rows[9].cursor))]
    );
    scene.snap.incomplete = false;
    scene.snap.page.has_older = false;
    scene.settle();
    scene.click("Load more headlines");
    assert_eq!(scene.take(), [Action::More]);
    scene.button("Sources");
    scene.click("All sources");
    assert_eq!(scene.take(), [Action::AllSources(false)]);
    if !scene.screen.popup_open() {
        scene.button("Sources");
    }
    scene.click("Finnhub settings…");
    assert_eq!(scene.take(), [Action::Intent(Intent::ConfigureFinnhub)]);
}

#[test]
fn article_buttons_return_only_the_current_story() {
    let mut snap = sample(15);
    let row = snap.page.rows[1].clone();
    snap.reader = Some(Reader {
        row: row.clone(),
        body: Body::Failed,
    });
    let mut scene = Scene::new(SMALL, snap);
    scene.button("Mark as unread");
    assert_eq!(scene.take(), [Action::Read(row.key.clone(), false)]);
    scene.button("Copy headline");
    assert_eq!(scene.take(), [Action::Intent(Intent::Copy(row.title))]);
    scene.click("Retry");
    assert_eq!(scene.take(), [Action::RetryArticle(row.key)]);
}

#[test]
fn waking_after_new_arrivals_keeps_the_story_being_read() {
    let mut scene = Scene::new(SMALL, sample(100));
    scene.view.restore = Some(920.);
    scene.settle();
    let kept = scene.view.sleep(&scene.snap);
    let first = kept.rows[0].key.clone();
    assert_ne!(first, scene.snap.page.rows[0].key);
    scene.view = View::wake(7, kept);
    let mut rows = scene.snap.page.rows.to_vec();
    scene.snap.page = Page::default();
    scene.snap.as_of = None;
    scene.snap.refreshing = true;
    scene.settle();
    let again = scene.view.sleep(&scene.snap);
    assert_eq!(again.rows[0].key, first);
    scene.view = View::wake(7, again);
    let mut latest = rows[0].clone();
    latest.cursor.row += 1;
    latest.key.id = "NEW".into();
    rows.insert(0, latest);
    scene.snap.refreshing = false;
    scene.snap.page.rows = rows.into();
    scene.snap.revision += 1;
    scene.settle();
    assert_eq!(scene.view.sleep(&scene.snap).rows[0].key, first);
}

#[test]
fn steady_frames_reuse_visible_rows_and_only_rebuild_the_changed_story() {
    let mut scene = Scene::new(SMALL, sample(MAX_HEADLINES));
    let warm = scene.view.lines.built;
    assert!(warm > 0 && warm < MAX_HEADLINES);
    scene.settle();
    assert_eq!(scene.view.lines.built, warm);
    Arc::make_mut(&mut scene.snap.page.rows)[400].title = "Off screen".into();
    scene.snap.revision += 1;
    scene.settle();
    assert_eq!(scene.view.lines.built, warm);
    Arc::make_mut(&mut scene.snap.page.rows)[0].title = "Correction".into();
    scene.snap.revision += 1;
    scene.settle();
    assert_eq!(scene.view.lines.built, warm + 1);
    assert!(scene.screen.words().iter().any(|s| s == "Correction"));
    assert!(!scene.screen.words().iter().any(|s| s == "Off screen"));
}

#[test]
fn long_articles_only_keep_visible_layouts_and_release_them_on_close() {
    let mut snap = sample(50);
    snap.reader = Some(Reader {
        row: snap.page.rows[0].clone(),
        body: Body::Ready(Article::from_text(&"Story line. ".repeat(15_000), None)),
    });
    let mut scene = Scene::new(MEDIUM, snap);
    let (shown, total) = scene.view.article.layout_counts();
    assert!(shown > 0 && shown < total);
    scene.snap.reader.as_mut().unwrap().body = Body::Ready(Article::from_text("Correction", None));
    scene.settle();
    assert_eq!(scene.view.article.layout_counts(), (1, 1));
    assert!(scene.screen.words().iter().any(|s| s == "Correction"));
    scene.snap.reader = None;
    scene.settle();
    assert_eq!(scene.view.article.layout_counts(), (0, 0));
}

#[test]
fn an_empty_news_directory_offers_recovery_before_source_selection() {
    let mut snap = sample(0);
    snap.state = State::Lost;
    snap.providers = snap.providers[1..2].into();
    snap.missing = [Source::Sec, Source::Finnhub].into();
    let mut scene = Scene::new(SMALL, snap);
    let words = scene.screen.words();
    assert!(
        words.iter().any(|word| word == "Reconnect")
            && !words.iter().any(|word| word == "Choose a news source"),
        "there is no selectable source while disconnected: {words:?}"
    );
    scene.click("Reconnect");
    assert_eq!(scene.take(), [Action::Intent(Intent::Reconnect)]);

    // Once a provider is available, distinguish disabled from simply quiet.
    scene.snap.missing = [Source::Finnhub].into();
    scene.snap.settings.disabled.insert(Source::Sec);
    scene.settle();
    assert!(!scene.screen.rects_of("Choose a news source").is_empty());
    scene.snap.settings.disabled.clear();
    scene.settle();
    assert!(!scene.screen.rects_of("No headlines yet").is_empty());
}

#[test]
fn a_source_that_lacks_something_says_what_and_cannot_be_picked() {
    let mut snap = sample(3);
    snap.state = State::Lost;
    snap.providers = snap.providers[..2].into();
    snap.missing = [Source::Sec, Source::Finnhub].into();
    let mut scene = Scene::new(LARGE, snap);
    assert!(
        scene
            .screen
            .words()
            .iter()
            .any(|word| word == "Add Finnhub…"),
        "the page offers what it could still read"
    );
    scene.click("Sources");
    scene.acts.clear();
    scene.click("SEC · Not available in this version");
    scene.click("Sources");
    scene.click("Finnhub · Needs an API key");
    assert_eq!(scene.acts, []);
}
