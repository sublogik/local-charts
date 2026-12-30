use super::*;
use crate::model::news::Symbol;

fn raw(code: &str, time: Option<i64>) -> NewsHeadline {
    NewsHeadline {
        provider_code: code.into(),
        article_id: "EX$1".into(),
        headline: "{A:123}A <b>story</b>".into(),
        time: time.map(|t| OffsetDateTime::from_unix_timestamp(t).unwrap()),
        extra_data: None,
    }
}

#[test]
fn use_only_codes_reported_by_this_login() {
    let sources = providers(
        ["EX", "DJ-N", "EX", "EX+OTHER", ""]
            .map(|s| NewsProvider {
                code: s.into(),
                name: "<b>Provider</b>".into(),
            })
            .into(),
    );
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[1].source.label(), "DJ-N");
    assert_eq!(&*sources[1].name, "Provider");
    let codes = [Code::new("EX").unwrap()];
    assert!(headline(raw("BZ", Some(10)), &codes).is_none());
    assert!(matches!(
        tape_headline(raw("BZ", Some(10)), &codes[0]),
        Err(Failure::Incomplete)
    ));
    assert!(tape_headline(raw("EX", Some(11)), &codes[0]).is_ok());
    let row = headline(raw("EX", None), &codes).unwrap();
    assert_eq!(row.published, None);
    assert_eq!(row.title, "A story");
    assert!(row.topics.is_empty());
}

#[test]
fn history_overlaps_the_last_second_and_cannot_loop_forever() {
    let symbol = Symbol::new(123, "ABC").unwrap();
    let codes = [Code::new("EX").unwrap()];
    let page = |before, times: &[i64], more| {
        history(
            HistoricalNewsPage {
                headlines: times.iter().map(|&t| raw("EX", Some(t))).collect(),
                has_more: more,
            },
            History {
                symbol: &symbol,
                codes: &codes,
                before,
                wanted: &|| true,
            },
        )
    };
    let first = page(None, &[20, 12, 11, 11], true);
    assert_eq!(first.next, Some(12_000));
    assert!(!first.incomplete);
    assert_eq!(
        first.stories[0].topics,
        [Topic::Contract(123, "ABC".into())]
    );
    let next = page(first.next, &[11, 11, 9], false);
    assert_eq!(next.next, None);
    assert_eq!(next.stories[2].published, Some(9000));
    let tied = page(first.next, &[11; 300], true);
    assert!(tied.incomplete);
    assert_eq!(tied.next, Some(11_000));
    let repeated = page(first.next, &[20, 13, 12], true);
    assert!(repeated.incomplete && repeated.stories.is_empty() && repeated.next.is_none());
}

#[test]
fn unsupported_article_types_never_show_binary_as_a_story() {
    let body = |article_type| {
        article(NewsArticleBody {
            article_type,
            article_text: "<p>Text</p>".into(),
        })
    };
    assert_eq!(&*body(ArticleType::Text).text, "Text");
    for kind in [ArticleType::Binary, ArticleType::Unknown(7)] {
        assert_eq!(body(kind), Article::default());
    }
}
