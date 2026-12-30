use super::*;

#[test]
fn only_explicit_safe_browser_destinations_survive() {
    for bad in [
        "javascript:alert(1)",
        "data:text/plain,a",
        "file:///home",
        "ftp://news.test/path",
        "//site.test",
        "https://user@site.test",
        "http://127.0.0.1/x",
        "http://localhost",
        "https://[::1]",
        "https://site.test\\@else.test",
        "https://site.test/ x",
        "https://site.test/\u{202e}exe",
        "https://site.test:7000",
        "https:///site.test",
        "https://home.local/",
    ] {
        assert_eq!(Link::parse(bad), None, "{bad}");
    }
    let expanded = format!("https://news.test/{}", "é".repeat(700));
    assert!(Link::parse(&expanded).is_none());
    let small = Link::parse("https://news.test/écart").unwrap();
    assert_eq!(Link::parse(small.as_str()).as_ref(), Some(&small));
    assert_eq!(
        Link::parse("https://sedarplus.ca/filing?q=x"),
        Some(Link::sedar())
    );
    assert_eq!(
        Link::parse("https://news.test/a?b=1").unwrap().as_str(),
        "https://news.test/a?b=1"
    );
}

#[test]
fn articles_keep_paragraphs_and_never_turn_an_image_into_a_destination() {
    let article = Article::from_text(
        r#"<html><head>Title</head><body><style>bad</style><script>no</script>
        <p>A <b>gain</b> &amp; a &#x3c; 4% loss</p><br> Next&nbsp;step&#46;
        <img src="https://images.test"><a href="javascript:x">no</a>
        <A HREF='https://news.test/a?one=1&amp;two=2'>Article</A></body></html>"#,
        None,
    );
    assert_eq!(
        &*article.text,
        "A gain & a < 4% loss\nNext step. no Article"
    );
    assert_eq!(
        article.link.unwrap().as_str(),
        "https://news.test/a?one=1&two=2"
    );
    assert_eq!(
        Article::from_text(
            "<img src='https://img.test' href='https://img.test/fake'>",
            None
        ),
        Article::default()
    );
    assert_eq!(
        &*Article::from_text("First line\nSecond line", None).text,
        "First line\nSecond line"
    );
    assert_eq!(
        &*Article::from_text("<p>A <span title='x > y'>detail</span></p><p>B</p>", None).text,
        "A detail\nB"
    );
    let only_link = Article::from_text("https://news.test/story", None);
    assert!(only_link.text.is_empty() && only_link.link.is_some());
}

#[test]
fn untrusted_text_is_bounded_and_cannot_reverse_or_hide_the_source() {
    assert_eq!(
        clean(
            "\u{2067}ABC&#x202e;D\n 10 &lt; 20 <!--hidden--> &gt; 8 \0",
            MAX_TITLE
        ),
        "ABCD 10 < 20 > 8"
    );
    assert_eq!(
        clean("&lt;b&gt;Fresh&lt;/b&gt; <script>unfinished", MAX_TITLE),
        "Fresh"
    );
    let title = clean(&"消息".repeat(20_000), MAX_TITLE);
    assert!(title.len() <= MAX_TITLE && title.ends_with('…'));
    assert!(Article::from_text(&"€".repeat(MAX_BODY), None).text.len() <= MAX_BODY);
}

#[test]
fn provider_cannot_request_another_source_or_smuggle_a_field() {
    for code in ["", "BRFG+BZ", "BTC\0", "A,B", "a:b", "a b", "🙂"] {
        assert!(Code::new(code).is_none());
    }
    assert!(StoryId::new(Source::Sec, "bad\nid").is_none());
    let code = Source::Ibkr(Code::new("DJ-RTG").unwrap());
    assert_eq!(Source::parse(&code.key()), Some(code));
    assert_ne!(Source::Sec, Source::Ibkr(Code::new("SEC").unwrap()));
}

#[test]
fn markers_use_verified_listing_identity_and_publication_time() {
    let mut row = Headline {
        cursor: Cursor {
            published: Some(8000),
            row: 10,
        },
        title: "Update".into(),
        key: StoryId::new(Source::Sec, "1").unwrap(),
        topics: [Topic::Cik(10)].into(),
        read: false,
        link: None,
    };
    let mut symbol = Symbol::new(55, "ABC").unwrap();
    assert!(row.marker(&symbol).is_none());
    symbol.cik = Some(10);
    assert_eq!(row.marker(&symbol).unwrap().at, 8000);
    row.topics = [Topic::Contract(21, "ABC".into())].into();
    assert!(row.marker(&symbol).is_none());
    row.topics = [Topic::Contract(55, "ABC".into())].into();
    assert_eq!(row.marker(&symbol).unwrap().conid, 55);
    row.cursor.published = None;
    assert!(row.marker(&symbol).is_none());
}

#[test]
fn news_reactions_require_an_exact_time_and_verified_market() {
    use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};
    let first = 1_796_654_400_000;
    let candle = |i: i64, price: f64| Kline {
        open_time: first + i * 60_000,
        close_time: first + (i + 1) * 60_000 - 1,
        open: price,
        high: price,
        low: price,
        close: price,
        volume: 1.,
    };
    let bars = Arc::new(vec![
        candle(0, 100.),
        candle(1, 99.),
        candle(2, 98.),
        candle(3, 97.),
    ]);
    let market = InstrumentId::new(DataSource::Yahoo, "ABC");
    let us = Topic::Us("ABC".into());
    let through = first + 150_000;
    let read = |series: &Arc<Vec<Kline>>, tf, at| {
        Prices::new(market.clone(), us.clone(), series, tf, at, at, false)
    };
    let prices = read(&bars, Timeframe::MINUTE_1, through).unwrap();
    let source = Source::Finnhub;
    let mut snap = Snapshot {
        state: State::Ready,
        providers: [Provider {
            source: source.clone(),
            name: "Feed".into(),
        }]
        .into(),
        ..Default::default()
    };
    let mut row = Headline {
        cursor: Cursor {
            published: Some(first),
            row: 1,
        },
        key: StoryId::new(source.clone(), "known").unwrap(),
        title: "Test".into(),
        topics: [us.clone()].into(),
        read: false,
        link: None,
    };
    let data = prices.reaction(&snap, &row).unwrap();
    assert_eq!((data.at, data.last, data.percent), (100., 99., -1.));
    assert_eq!(data.bars, &bars[..2]);
    assert_eq!(data.close_ms, first + 119_999);
    for time in [
        None,
        Some(first - 1),
        Some(first + 1),
        Some(first + 59_999),
        Some(first + 120_000),
        Some(through + 1),
    ] {
        row.cursor.published = time;
        assert!(prices.reaction(&snap, &row).is_none(), "{time:?}");
    }
    row.cursor.published = Some(first);
    for topic in [
        Topic::Contract(42, "ABC".into()),
        Topic::Us("ABCD".into()),
        Topic::Cik(41),
    ] {
        row.topics = [topic].into();
        assert!(prices.reaction(&snap, &row).is_none());
    }
    let mut symbol = Symbol::new(41, "ABC").unwrap();
    symbol.us_ticker = Some("ABC".into());
    symbol.cik = Some(41);
    snap.context.symbol = Some(symbol);
    assert!(prices.reaction(&snap, &row).is_some());
    row.topics = [Topic::Contract(42, "ABC".into())].into();
    assert!(prices.reaction(&snap, &row).is_none());
    let contract = Prices::new(
        InstrumentId::new(DataSource::Ibkr, "ABC@TSE.CAD.42"),
        Topic::Contract(42, "ABC".into()),
        &bars,
        Timeframe::MINUTE_1,
        through,
        through,
        true,
    )
    .unwrap();
    assert!(contract.reaction(&snap, &row).unwrap().prices.delayed);
    row.topics = [us.clone()].into();
    assert!(contract.reaction(&snap, &row).is_none());
    snap.settings.disabled.insert(source);
    assert!(prices.reaction(&snap, &row).is_none());
    snap.settings.disabled.clear();
    snap.state = State::Asleep;
    assert!(prices.reaction(&snap, &row).is_none());
    assert!(read(&bars, Timeframe::DAY_1, through).is_none());
    assert!(read(&bars, Timeframe::MINUTE_1, first + 59_999).is_none());
    for bad in [0., -1., f64::NAN, f64::INFINITY] {
        let broken = Arc::new(vec![candle(0, 100.), candle(1, bad), candle(2, 101.)]);
        assert!(read(&broken, Timeframe::MINUTE_1, through).is_none());
    }
    let mut invalid = candle(0, 100.);
    invalid.low = 101.;
    let malformed = Arc::new(vec![invalid, candle(1, 101.)]);
    assert!(read(&malformed, Timeframe::MINUTE_1, through).is_none());
    // No later trade exists. The timestamp of a malformed or empty
    // placeholder alone must not turn the previous close into a verified price.
    let placeholder = Arc::new(vec![candle(0, 100.), candle(1, f64::NAN)]);
    assert!(
        read(&placeholder, Timeframe::MINUTE_1, first + 90_000).is_none(),
        "a non-price must not confirm the preceding close"
    );
    let gap = Arc::new(vec![candle(0, 100.), candle(2, 101.)]);
    assert!(read(&gap, Timeframe::MINUTE_1, through).is_none());
}
