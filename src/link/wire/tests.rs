use super::pc::{Code, ToPhone};
use super::phone::{FromPhone, Unread, read};
use serde_json::{Value, json};

fn fixtures(of: &str) -> Vec<Value> {
    let all: Value = serde_json::from_str(include_str!("fixtures.json")).unwrap();
    all[of].as_array().unwrap().clone()
}

/// Whole numbers are written with and without a point; they are the same number.
fn plain(value: Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(items) => items.into_iter().map(plain).collect(),
        Value::Object(fields) => fields
            .into_iter()
            .map(|(name, value)| (name, plain(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        other => other,
    }
}

#[test]
fn every_message_of_this_computer_is_written_as_the_fixtures_have_it() {
    for fixture in fixtures("pc") {
        let message: ToPhone = serde_json::from_value(fixture.clone()).unwrap();
        let written: Value = serde_json::from_str(&message.to_text()).unwrap();
        assert_eq!(plain(written), plain(fixture));
    }
    for code in fixtures("codes") {
        let read: Code = serde_json::from_value(code.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), code);
    }
}

#[test]
fn every_message_of_a_phone_is_read_and_more_fields_change_nothing() {
    for mut fixture in fixtures("phone") {
        let message = read(&fixture.to_string()).unwrap();
        fixture["later"] = json!({"any": [1, null]});
        assert_eq!(read(&fixture.to_string()).unwrap(), message);
    }
}

/// The fields a message cannot do without, each missing and each of another type.
#[test]
fn a_field_that_is_missing_or_of_another_type_is_answered() {
    for fixture in fixtures("phone") {
        for field in fixture.as_object().unwrap().keys() {
            if field == "have" {
                continue;
            }
            let mut without = fixture.clone();
            without.as_object_mut().unwrap().remove(field);
            let mut wrong = fixture.clone();
            wrong[field] = json!({"not": "it"});
            for bad in [without, wrong] {
                assert!(
                    matches!(read(&bad.to_string()), Err(Unread::Answer(_))),
                    "{bad}"
                );
            }
        }
    }
}

#[test]
fn what_is_out_of_range_is_refused_with_its_code() {
    let code = |message: Value| match read(&message.to_string()) {
        Err(Unread::Answer(answer)) => match *answer {
            ToPhone::Error { code, .. } => (code, false),
            ToPhone::Feed {
                code: Some(code), ..
            } => (code, true),
            other => panic!("{other:?}"),
        },
        other => panic!("{message}: {other:?}"),
    };
    let subscribe = |field: &str, value: Value| {
        let mut message = json!({"type": "subscribe", "sub": 1, "feed": "IBKR", "symbol": "AAPL",
            "interval": "5m", "session": "regular"});
        message[field] = value;
        message
    };
    // A chart's refusal is said in its `feed`, unless it has no number to say it of.
    assert_eq!(code(subscribe("sub", json!(0))), (Code::BadRequest, false));
    assert_eq!(
        code(subscribe("sub", json!(2_147_483_648u64))),
        (Code::BadRequest, false)
    );
    assert_eq!(
        code(subscribe("feed", json!("YAHOO"))),
        (Code::UnsupportedFeed, true)
    );
    assert_eq!(
        code(subscribe("symbol", json!(" "))),
        (Code::UnknownSymbol, true)
    );
    assert_eq!(
        code(subscribe("symbol", json!("é"))),
        (Code::UnknownSymbol, true)
    );
    assert_eq!(
        code(subscribe("symbol", json!("A".repeat(129)))),
        (Code::BadRequest, true)
    );
    assert_eq!(
        code(subscribe("interval", json!("7m"))),
        (Code::UnsupportedInterval, true)
    );
    assert_eq!(
        code(subscribe("session", json!("night"))),
        (Code::BadRequest, true)
    );
    assert_eq!(
        code(subscribe("have", json!({"epoch": 1}))),
        (Code::BadRequest, true)
    );
    let search = |query: String| json!({"type": "search", "id": 1, "feed": "IBKR", "query": query});
    assert_eq!(code(search(String::new())), (Code::BadRequest, false));
    assert_eq!(code(search("é".repeat(65))), (Code::BadRequest, false));
    assert!(matches!(
        read(&search("é".repeat(64)).to_string()),
        Ok(FromPhone::Search { .. })
    ));
    assert_eq!(
        code(json!({"type": "hello", "v": [], "app": ""})),
        (Code::BadRequest, false)
    );
    for kind in [
        "orders",
        "account",
        "positions",
        "settings",
        "place_order",
        "modify_order",
        "replace_order",
        "cancel_order",
        "global_cancel",
        "",
    ] {
        assert_eq!(
            code(json!({"type": kind, "id": 4})),
            (Code::UnknownType, false)
        );
    }
}

#[test]
fn every_session_is_said_as_it_is_asked_for() {
    for name in ["regular", "extended", "all", "23h", "extended_days"] {
        assert_eq!(super::session(super::session_mode(name).unwrap()), name);
    }
}

#[test]
fn what_is_no_object_is_not_this_protocol() {
    for text in [
        "",
        "{",
        "[]",
        "1",
        "\"hello\"",
        "null",
        "{\"type\":\"ping\",\"id\":1}x",
    ] {
        assert_eq!(read(text), Err(Unread::Foreign), "{text}");
    }
    // Deep enough to be an attack on the reader rather than a message.
    assert_eq!(read(&"[".repeat(4_000)), Err(Unread::Foreign));
}

/// Any whole number is JSON, but not a time there are candles at.
#[test]
fn a_page_is_asked_for_at_a_time_that_can_be() {
    let ask = |before: i64| {
        read(&format!(
            r#"{{"type":"history","id":1,"sub":1,"before":{before}}}"#
        ))
    };
    for good in [-2_208_988_800_000, 0, 1_797_435_060_000, 4_102_444_800_000] {
        assert!(ask(good).is_ok(), "{good}");
    }
    for bad in [i64::MIN, -2_208_988_800_001, 4_102_444_800_001, i64::MAX] {
        assert_eq!(
            ask(bad),
            Err(Unread::Answer(Box::new(ToPhone::error(
                1,
                Code::BadRequest,
                None
            )))),
            "{bad}"
        );
    }
}
