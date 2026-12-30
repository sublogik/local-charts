use super::*;

#[test]
fn public_requests_use_only_their_own_header_and_fixed_market_endpoint() {
    let edgar = |address| request(PublicFeed::Sec, address, || panic!("unexpected key read"));
    assert!(edgar(None).is_err());
    assert!(edgar(Some("missing contact")).is_err());
    let (url, name, agent) = edgar(Some(" project@example.test ")).unwrap();
    assert_eq!(
        url,
        "https://www.sec.gov/cgi-bin/browse-edgar?action=getcurrent&owner=include&count=100&output=atom"
    );
    assert_eq!(name, "User-Agent");
    assert_eq!(agent, "Local Charts project@example.test");

    assert!(request(PublicFeed::Finnhub, None, || None).is_err());
    let (url, name, token) = request(PublicFeed::Finnhub, Some("project@example.test"), || {
        Some("sample-only".to_owned())
    })
    .unwrap();
    assert_eq!(url, "https://finnhub.io/api/v1/news?category=general");
    assert_eq!(name, "X-Finnhub-Token");
    assert!(token == "sample-only" && token.is_sensitive());
    assert!(!format!("{token:?}").contains("sample-only"));
}

#[test]
fn market_items_use_only_reported_tickers_and_explicit_links() {
    let stories = market(
        br#"[{"id":3,"datetime":1700000000,"headline":"<b>Results</b>",
        "image":"https://media.test", "related":"SYM, xyz","url":"javascript:run"},
        {"id":4,"datetime":1700000001,"headline":"Market","url":"https://news.test/a"},
        {"headline":"bad"}]"#,
    )
    .unwrap();
    assert_eq!(stories.len(), 2);
    assert_eq!(stories[0].published, Some(1_700_000_000_000));
    assert_eq!(stories[0].title, "Results");
    assert_eq!(
        stories[0].topics,
        [Topic::Us("SYM".into()), Topic::Us("XYZ".into())]
    );
    assert_eq!(stories[0].article, Some(Article::default()));
    assert!(stories[1].topics.is_empty());
    assert!(stories[1].article.as_ref().unwrap().link.is_some());
    assert!(market(br#"{"error":"bad key"}"#).is_err());
}

#[test]
fn edgar_uses_acceptance_offset_and_checks_the_destination() {
    let input = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
    <title>8-K - Fictional &amp; Co</title>
    <link rel="alternate" href="https://www.sec.gov/Archives/edgar/data/123/000012/000-012-index.htm"/>
    <updated>2026-12-23T10:45:00-05:00</updated></entry></feed>"#;
    let mixed = input.replace("<entry>", "<entry>broken</entry><entry>");
    let rows = edgar(&mixed).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "8-K - Fictional & Co");
    assert_eq!(rows[0].topics, [Topic::Cik(123)]);
    assert_eq!(
        rows[0].published,
        Some(
            "2026-12-23T15:45:00Z"
                .parse::<jiff::Timestamp>()
                .unwrap()
                .as_millisecond()
        )
    );
    assert!(edgar(&input.replace("www.sec.gov", "elsewhere.test")).is_err());
    for invalid in [
        "123/../000-012",
        "123/000011/000-012",
        "0/000012/000-012",
        "99999999999/000012/000-012",
    ] {
        assert!(edgar(&input.replace("123/000012/000-012", invalid)).is_err());
    }
    assert!(edgar("not a feed").is_err());
}
