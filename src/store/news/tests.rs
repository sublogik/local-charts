use super::*;
use crate::model::news::Code;

pub(crate) struct TestArchive(std::path::PathBuf);

impl TestArchive {
    pub(crate) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "news-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    pub(crate) fn open(&self, owner: [u8; 32]) -> Archive {
        Archive::open(&self.0, owner).unwrap()
    }

    pub(crate) fn bytes(&self) -> u64 {
        std::fs::metadata(self.0.join("news.sqlite")).unwrap().len()
    }
}

impl Drop for TestArchive {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("news.sqlite"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

fn row(id: i64) -> Story {
    Story::new(
        StoryId::new(Source::Ibkr(Code::new("TEST").unwrap()), &id.to_string()).unwrap(),
        Some(10_000 + id / 11),
        &format!("News {id}"),
    )
    .unwrap()
}

fn all(sources: &[Source]) -> Filter<'_> {
    Filter {
        sources,
        symbols: None,
        labels: None,
        unread: false,
        search: "",
    }
}

#[test]
fn page_through_same_second_ties_while_the_market_is_moving() {
    let mut db = Archive::memory([1; 32]);
    let sources = [row(1).key.source];
    let filter = all(&sources);
    let symbol = Symbol::new(7, "BUSY").unwrap();
    let stories = (1..=1203)
        .map(|id| {
            let mut r = row(id);
            r.topics = symbol.topics().collect();
            r
        })
        .collect::<Vec<_>>();
    db.ingest(&stories, 3000).unwrap();
    let first = db.page(&filter, Seek::Latest, usize::MAX).unwrap();
    assert_eq!(first.rows.len(), 500);
    assert!(!first.has_newer && first.has_older);
    db.ingest(&[row(1300)], 3100).unwrap();
    let second = db
        .page(&filter, Seek::Older(first.rows.last().unwrap().cursor), 500)
        .unwrap();
    assert!(second.has_newer && second.has_older);
    let third = db
        .page(
            &filter,
            Seek::Older(second.rows.last().unwrap().cursor),
            500,
        )
        .unwrap();
    assert!(third.has_newer && !third.has_older);
    let ids = first
        .rows
        .iter()
        .chain(second.rows.iter())
        .chain(third.rows.iter())
        .map(|r| r.key.id.parse::<i64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids, (1..=1203).rev().collect::<Vec<_>>());
    let prev = db
        .page(&filter, Seek::Newer(third.rows[0].cursor), 500)
        .unwrap();
    assert_eq!(prev.rows, second.rows);
    let prev = db
        .page(&filter, Seek::Newer(second.rows[0].cursor), 500)
        .unwrap();
    assert_eq!(prev.rows, first.rows);
    assert!(prev.has_newer);

    // A single symbol can cover most of the timeline. Neither walking it
    // nor searching the text index can admit the unrelated new story.
    let mut busy = Filter {
        symbols: Some(std::slice::from_ref(&symbol)),
        ..filter
    };
    assert_eq!(db.page(&busy, Seek::Latest, 500).unwrap().rows, first.rows);
    busy.search = "News 1";
    let matches = db.page(&busy, Seek::Latest, 500).unwrap();
    assert_eq!(matches.rows.len(), 315);
    assert_eq!(matches.rows[0].key, row(1203).key);
}

#[test]
fn search_matches_the_whole_archive_and_treats_wildcards_as_text() {
    let mut db = Archive::memory([1; 32]);
    let mut old = row(1);
    old.title = "Écart 50%_x's \"Q3\" 株式会社".to_owned();
    old.topics.push(Topic::Contract(17, "LATE".into()));
    old.topics.push(Topic::Contract(18, "ÅBC".into()));
    let sources = [old.key.source.clone()];
    db.ingest(&[old], 1).unwrap();
    db.ingest(&(2..=601).map(row).collect::<Vec<_>>(), 2)
        .unwrap();
    let numbered = db
        .page(
            &Filter {
                search: "50",
                ..all(&sources)
            },
            Seek::Latest,
            20,
        )
        .unwrap();
    assert_eq!(numbered.rows.len(), 17);
    for needle in [
        "åb",
        "Åbc",
        "écart",
        "50%_X'S",
        "late",
        "é",
        "0%",
        "\"q3\"",
        "株式会社",
    ] {
        let page = db
            .page(
                &Filter {
                    search: needle,
                    ..all(&sources)
                },
                Seek::Latest,
                20,
            )
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].key, row(1).key);
    }
    assert!(
        db.page(
            &Filter {
                search: "' OR 1=1 --",
                ..all(&sources)
            },
            Seek::Latest,
            20
        )
        .unwrap()
        .rows
        .is_empty()
    );
}

#[test]
fn older_archives_gain_search_without_losing_ownership_or_read_marks() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("schema.sql")).unwrap();
    let owner = [5_u8; 32];
    conn.execute(
        "INSERT INTO story(owner,source,external,published,title,search,received,read)
         VALUES (?1,'ib:TEST','1',10000,'Old headline','test old headline',100,1)",
        [owner],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO subject(story,topic,ticker) VALUES (1,'ib:17','OLD')",
        [],
    )
    .unwrap();
    let mut db = Archive::init(conn, owner).unwrap();
    let sources = [row(1).key.source];
    let hits = |db: &Archive, search| {
        db.page(
            &Filter {
                search,
                ..all(&sources)
            },
            Seek::Latest,
            100,
        )
        .unwrap()
        .rows
    };
    assert!(hits(&db, "headline")[0].read);
    assert_eq!(hits(&db, "OLD").len(), 1);
    db.owner = [6; 32];
    assert!(hits(&db, "headline").is_empty());
    db.owner = owner;

    let mut fresh = row(1);
    fresh.title = "Updated".to_owned();
    db.ingest(&[fresh], 101).unwrap();
    assert!(hits(&db, "headline").is_empty());
    assert!(hits(&db, "updated")[0].read);
    assert_eq!(hits(&db, "OLD").len(), 1);

    // A delayed delivery adds a new contract but must not index its stale title.
    let mut late = row(1);
    late.topics.push(Topic::Contract(18, "NEXT".into()));
    db.ingest(&[late], 99).unwrap();
    assert_eq!(&*hits(&db, "NEXT")[0].title, "Updated");
    assert!(hits(&db, "News 1").is_empty());

    let mut broken = row(2);
    broken.title.clear();
    assert!(db.ingest(&[row(1), broken], 110).is_err());
    assert!(hits(&db, "News 1").is_empty());
    assert_eq!(hits(&db, "Updated").len(), 1);
}

#[test]
fn upgrading_the_ascii_index_keeps_marks_and_folds_every_ticker() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("schema.sql")).unwrap();
    let owner = [2_u8; 32];
    conn.execute(
        "INSERT INTO story(owner,source,external,published,title,search,received,read)
         VALUES (?1,'ib:TEST','1',10000,'Report','test report',100,1)",
        [owner],
    )
    .unwrap();
    // More associations than fit in one migration page, all on one row.
    for n in 1..=501 {
        conn.execute(
            "INSERT INTO subject(story,topic,ticker) VALUES (1,?1,?2)",
            params![format!("ib:{n}"), format!("ØRN{n}")],
        )
        .unwrap();
    }
    conn.execute_batch(
        "CREATE VIEW searchable AS SELECT id,search AS entry FROM story;
         CREATE VIRTUAL TABLE terms USING fts5(entry, content='', tokenize='trigram case_sensitive 1');
         INSERT INTO terms(rowid,entry) SELECT id,entry FROM searchable;
         PRAGMA user_version = 2;",
    ).unwrap();
    let db = Archive::init(conn, owner).unwrap();
    for query in ["ør", "ørn1", "ørn99", "ørn501"] {
        let page = db
            .page(
                &Filter {
                    search: query,
                    ..all(&[row(1).key.source])
                },
                Seek::Latest,
                10,
            )
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert!(page.rows[0].read);
        assert_eq!(&*page.rows[0].title, "Report");
    }
    let symbol = Symbol::new(501, "ØRN501").unwrap();
    let row = db.headline(&row(1).key, Some(&[symbol])).unwrap();
    assert_eq!(row.topics[0].ticker(), Some("ØRN501"));
}

#[test]
fn repeated_headlines_gain_contracts_but_never_lose_read_marks_or_bodies() {
    let mut db = Archive::memory([1; 32]);
    let mut news = row(1);
    let sources = [news.key.source.clone()];
    let a = Symbol::new(1, "XYZ").unwrap();
    let b = Symbol::new(2, "XYZ").unwrap();
    let c = Symbol::new(3, "XYZ").unwrap();
    news.topics.push(a.topics().next().unwrap());
    news.title = "Corrected title".into();
    let inserted = db.ingest(&[news], 12).unwrap();
    assert!(inserted.added && inserted.revised.is_empty());
    let mut older = row(1);
    let key = older.key.clone();
    assert!(db.set_read(&key, true).unwrap());
    let article = Article::from_text("Full story", Some("https://a.test/read"));
    db.save_article(&key, &article).unwrap();
    older.topics.push(b.topics().next().unwrap());
    let associated = db.ingest(&[older], 10).unwrap();
    let filter = all(&sources);
    let page = db.page(&filter, Seek::Latest, 10).unwrap();
    assert_eq!(page.rows.len(), 1);
    let entry = &page.rows[0];
    assert_eq!(associated.revised, [entry.cursor.row]);
    assert_eq!(&*entry.title, "Corrected title");
    assert_eq!(entry.link, article.link);
    assert!(entry.read && entry.marker(&a).is_some() && entry.marker(&b).is_some());
    // A second arrival in the same millisecond can still be an older version.
    let mut stale = row(1);
    stale.published = Some(1);
    stale.article = Some(Article::from_text("Stale", Some("https://stale.test")));
    let rejected = db.ingest(&[stale], 12).unwrap();
    assert!(!rejected.added && rejected.revised.is_empty());
    let current = db.page(&filter, Seek::Latest, 10).unwrap();
    assert_eq!(current.rows[0].cursor.published, entry.cursor.published);
    db.save_article(&key, &Article::default()).unwrap();
    assert_eq!(Some(article.clone()), db.article(&key).unwrap());

    // A plain replay changes only the check time. A change in capitalization
    // still revises the displayed text even though the search terms are equal.
    let mut replay = row(1);
    replay.title = entry.title.to_string();
    replay.article = Some(article);
    let unchanged = db.ingest(std::slice::from_ref(&replay), 13).unwrap();
    assert!(!unchanged.added && unchanged.revised.is_empty());
    replay.title.make_ascii_uppercase();
    let revision = db.ingest(&[replay], 14).unwrap();
    assert!(!revision.added);
    assert_eq!(revision.revised, [entry.cursor.row]);
    let second_frame = db.ingest(&[row(1)], 14).unwrap();
    assert_eq!(second_frame.revised, [entry.cursor.row]);
    assert_eq!(&*db.headline(&key, None).unwrap().title, "News 1");
    let new_link = Some("https://a.test/new");
    db.save_article(&key, &Article::from_text("", new_link))
        .unwrap();
    assert_eq!(
        db.article(&key).unwrap(),
        Some(Article::from_text("Full story", new_link))
    );
    for symbols in [&[][..], &[c]] {
        assert!(
            db.page(
                &Filter {
                    symbols: Some(symbols),
                    ..filter
                },
                Seek::Latest,
                10
            )
            .unwrap()
            .rows
            .is_empty()
        );
    }
    assert!(
        db.page(
            &Filter {
                unread: true,
                ..filter
            },
            Seek::Latest,
            10
        )
        .unwrap()
        .rows
        .is_empty()
    );
    assert!(db.set_read(&key, false).unwrap());
    assert_eq!(
        db.page(
            &Filter {
                unread: true,
                symbols: Some(&[a, b]),
                ..filter
            },
            Seek::Latest,
            10
        )
        .unwrap()
        .rows
        .len(),
        1
    );
}

#[test]
fn login_and_source_are_both_part_of_article_identity() {
    let mut db = Archive::memory([1; 32]);
    let a = row(1);
    let mut b = row(1);
    b.key.source = Source::Finnhub;
    let key = a.key.clone();
    let sources = [key.source.clone(), b.key.source.clone()];
    db.ingest(&[a, b], 1).unwrap();
    db.set_read(&key, true).unwrap();
    db.save_article(&key, &Article::from_text("Private", None))
        .unwrap();
    assert_eq!(
        db.page(&all(&sources), Seek::Latest, 10)
            .unwrap()
            .rows
            .len(),
        2
    );
    assert!(!db.page(&all(&sources[1..]), Seek::Latest, 10).unwrap().rows[0].read);
    let separate = StoryId::new(Source::Finnhub, &key.id).unwrap();
    assert!(!db.headline(&separate, None).unwrap().read);
    assert!(db.headline(&key, None).unwrap().read);
    assert!(
        db.page(&all(&[]), Seek::Latest, 10)
            .unwrap()
            .rows
            .is_empty()
    );
    db.owner = [2; 32];
    assert!(
        db.page(&all(&sources), Seek::Latest, 10)
            .unwrap()
            .rows
            .is_empty()
    );
    assert!(db.article(&key).is_err());
    assert!(db.headline(&key, None).is_err());
    assert!(!db.set_read(&key, false).unwrap());
    db.ingest(&[row(1)], 2).unwrap();
    assert!(db.article(&key).unwrap().is_none());
    let mut other = row(1);
    other.article = Some(Article::from_text("Other copy", None));
    db.ingest(&[other], 3).unwrap();
    assert_eq!(&*db.article(&key).unwrap().unwrap().text, "Other copy");
    db.owner = [1; 32];
    assert_eq!(&*db.article(&key).unwrap().unwrap().text, "Private");
    assert!(db.page(&all(&sources[..1]), Seek::Latest, 10).unwrap().rows[0].read);
}

#[test]
fn unknown_times_sink_and_verified_public_aliases_do_not_cross_listings() {
    let mut db = Archive::memory([1; 32]);
    let mut fh = row(1);
    fh.key.source = Source::Finnhub;
    fh.published = None;
    fh.topics.push(Topic::Us("SAME".into()));
    let mut sec = row(2);
    sec.key.source = Source::Sec;
    sec.topics.push(Topic::Cik(123));
    db.ingest(&[fh, sec], 1).unwrap();
    let watch = |symbol: Symbol| {
        db.page(
            &Filter {
                symbols: Some(&[symbol]),
                ..all(&[Source::Sec, Source::Finnhub])
            },
            Seek::Latest,
            10,
        )
        .unwrap()
    };
    let mut symbol = Symbol::new(41, "SAME").unwrap();
    assert!(watch(symbol.clone()).rows.is_empty());
    symbol.cik = Some(123);
    symbol.us_ticker = Some("same".into());
    let context = Context {
        symbol: Some(symbol.clone()),
        ..Context::default()
    };
    let page = watch(symbol);
    let filings = db
        .page(
            &Filter {
                search: "same",
                labels: Some(&context),
                ..all(&[Source::Sec])
            },
            Seek::Latest,
            20,
        )
        .unwrap();
    assert_eq!(filings.rows.len(), 1);
    assert!(
        filings.rows[0]
            .marker(context.symbol.as_ref().unwrap())
            .is_some()
    );
    let other = Symbol::new(55, "SAME").unwrap();
    let isolated = db
        .page(
            &Filter {
                search: "same",
                labels: Some(&context),
                symbols: Some(&[other]),
                ..all(&[Source::Sec])
            },
            Seek::Latest,
            20,
        )
        .unwrap();
    assert!(isolated.rows.is_empty());
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0].key.source, Source::Sec);
    assert_eq!(page.rows[1].cursor.published, None);
}

#[test]
fn a_failed_batch_rolls_back_and_a_newer_schema_is_refused() {
    let mut db = Archive::memory([1; 32]);
    let mut bad = row(2);
    bad.title.clear();
    assert!(db.ingest(&[row(1), bad], 1).is_err());
    assert!(
        db.page(&all(&[row(1).key.source]), Seek::Latest, 100)
            .unwrap()
            .rows
            .is_empty()
    );
    db.db.pragma_update(None, "user_version", 4).unwrap();
    assert!(Archive::init(db.db, [1; 32]).is_err());
}

#[test]
#[ignore = "measures local pagination and search over 50,000 synthetic stories"]
fn measure_news_archive() {
    use std::time::Instant;
    let file = TestArchive::new();
    let mut db = file.open([3; 32]);
    let sources = [row(1).key.source];
    let begin = Instant::now();
    for batch in 0..200 {
        let stories = (1..=250)
            .map(|i| {
                let id = batch * 250 + i;
                let mut r = row(id);
                let conid = (id % 1000 + 1) as i32;
                r.topics
                    .push(Topic::Contract(conid, format!("SYM{conid}").into()));
                r
            })
            .collect::<Vec<_>>();
        db.ingest(&stories, batch + 1).unwrap();
    }
    drop(db);
    eprintln!(
        "50,000 stories, {} bytes ingested and closed in {:?}",
        file.bytes(),
        begin.elapsed()
    );
    let mut db = file.open([3; 32]);
    let repeated = (1..=250).map(row).collect::<Vec<_>>();
    let repeats = Instant::now();
    for time in 201..=210 {
        db.ingest(&repeated, time).unwrap();
    }
    eprintln!(
        "repeated 250-story window, mean {:?}",
        repeats.elapsed() / 10
    );
    drop(db);
    let db = file.open([3; 32]);
    let symbols: Vec<_> = (1..=1000)
        .map(|id| Symbol::new(id, &format!("SYM{id}")).unwrap())
        .collect();
    for (name, group, search, expected) in [
        ("market", None, "", 500),
        ("symbol", Some(&symbols[..1]), "", 50),
        ("list of 1,000", Some(&symbols[..]), "", 500),
        ("headline search", None, "News 1012", 11),
        ("ticker search", None, "SYM1000", 50),
        ("missing", None, "nonexistent", 0),
        ("common", None, "news", 500),
        ("list search", Some(&symbols[..100]), "SYM1000", 0),
    ] {
        let filter = Filter {
            symbols: group,
            search,
            ..all(&sources)
        };
        let mut times = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let page = db.page(&filter, Seek::Latest, MAX_HEADLINES).unwrap();
            times.push(start.elapsed());
            assert_eq!(page.rows.len(), expected);
        }
        times.sort();
        eprintln!("{name}: median {:?}, worst {:?}", times[2], times[4]);
    }
}

#[test]
fn a_story_with_many_contracts_keeps_the_requested_ones_first() {
    let mut db = Archive::memory([8; 32]);
    let symbols: Vec<_> = (1..=50)
        .map(|id| Symbol::new(id, "TWINS").unwrap())
        .collect();
    for symbol in &symbols {
        let mut story = row(1);
        story.topics = symbol.topics().collect();
        db.ingest(&[story], 1).unwrap();
    }
    for list in [&symbols[49..], &symbols[36..]] {
        let page = db
            .page(
                &Filter {
                    symbols: Some(list),
                    ..all(&[row(1).key.source])
                },
                Seek::Latest,
                500,
            )
            .unwrap();
        let first = &page.rows[0];
        assert_eq!(first.topics.len(), MAX_TAGS);
        for s in list {
            assert!(first.marker(s).is_some());
        }
        assert!(
            first.topics[..list.len()]
                .iter()
                .all(|t| matches!(t,Topic::Contract(id,_) if *id>=list[0].conid))
        );
    }
}

#[test]
fn a_real_archive_reopens_with_marks_and_bodies_only_for_its_owner() {
    let file = TestArchive::new();
    let key = row(1).key;
    let sources = [key.source.clone()];
    let filter = all(&sources);
    let article = Article::from_text("Line one\nLine two", Some("https://news.test/article"));
    {
        let mut db = file.open([3; 32]);
        db.ingest(&[row(1)], 100).unwrap();
        db.set_read(&key, true).unwrap();
        db.save_article(&key, &article).unwrap();
    }
    {
        let other = file.open([4; 32]);
        assert!(
            other
                .page(&filter, Seek::Latest, 20)
                .unwrap()
                .rows
                .is_empty()
        );
        assert!(other.article(&key).is_err());
        let same = file.open([3; 32]);
        let writer = file.open([3; 32]);
        writer.db.busy_timeout(std::time::Duration::ZERO).unwrap();
        // A page still being read keeps its own snapshot. It must not
        // block a read mark or expose half of the next committed state.
        let snapshot = same.db.unchecked_transaction().unwrap();
        assert!(same.page(&filter, Seek::Latest, 20).unwrap().rows[0].read);
        assert!(writer.set_read(&key, false).unwrap());
        assert!(same.headline(&key, None).unwrap().read);
        snapshot.commit().unwrap();
        assert!(!same.headline(&key, None).unwrap().read);
        assert_eq!(same.article(&key).unwrap(), Some(article));
    }
}

#[test]
fn invalid_rows_cannot_make_the_archive_unreadable() {
    let mut db = Archive::memory([1; 32]);
    let key = row(1).key;
    let sources = [key.source.clone()];
    db.ingest(&[row(1)], 100).unwrap();
    let original = db.page(&all(&sources), Seek::Latest, 50).unwrap().rows;
    let cases: [fn(&mut Story); 8] = [
        |input| input.title = "a".repeat(MAX_TITLE + 1),
        |input| input.title = "left\u{202e}right".into(),
        |input| input.published = Some(-42),
        |input| input.key.id = "\n".into(),
        |input| input.topics.push(Topic::Contract(0, "ABC".into())),
        |input| input.topics.push(Topic::Us("A\n".into())),
        |input| input.topics.push(Topic::Cik(0)),
        |input| {
            input.article = Some(Article {
                text: "x".repeat(MAX_BODY + 1).into(),
                link: None,
            })
        },
    ];
    for change in cases {
        let mut bad = row(3);
        change(&mut bad);
        assert!(db.ingest(&[row(2), bad], 200).is_err());
        assert_eq!(
            db.page(&all(&sources), Seek::Latest, 50).unwrap().rows,
            original
        );
    }
    assert!(
        db.save_article(
            &key,
            &Article {
                text: "\0".into(),
                link: None
            }
        )
        .is_err()
    );
    assert_eq!(db.article(&key).unwrap(), None);
}
