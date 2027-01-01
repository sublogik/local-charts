use super::*;

fn body(row: &Row) -> serde_json::Value {
    let bytes = policy::unpack(row.value.as_ref().unwrap()).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn stars() -> Change {
    Change {
        name: "watchlist.favorites".into(),
        expected: None,
        value: Some(value(json!({
            "name":"Stars","id":0,"is_favorites":true,"desktop":"private",
            "entries":[
                {"Section":{"id":10,"title":"private"}},
                {"Instrument":{"id":11,"instrument":{"source":"yahoo","symbol":"AAA"},"card":{"portfolio_id":42},"name":"private"}},
                {"Instrument":{"id":12,"instrument":{"source":"yahoo","symbol":"BBB"},"name":"private"}},
            ]
        }))),
    }
}

fn edit(expected: Option<Tag>) -> Change {
    Change {
        name: "watchlist.favorites".into(),
        expected,
        value: Some(value(json!({
            "add":[{"source":"binance","symbol":"ETHUSDT"}],"remove":[12]
        }))),
    }
}

#[test]
fn a_phone_gets_only_chart_and_list_previews_even_in_a_conflict() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let phone = hub.pair("paired", Device::Phone).unwrap();
    let layout = Change {
        name: "layout.2".into(),
        expected: None,
        value: Some(value(json!({
            "id":2,"name":"Two","timeframe":"Hour","charts":[
            {"id":1,"symbol":"AAA","source":"yahoo","timeframe":"15m","session":"Extended",
                "pine_instances":[{"source":"private"}],"balance":"private"},
            {"id":2,"card":{"portfolio_id":99},"symbol":"private","source":"yahoo"},
            {"id":3,"symbol":"portfolio:private:99","source":"coin_market_cap"},
            {"id":4,"symbol":"BBB","source":"yahoo","session":"private"}],
            "columns":[
                {"id":5,"chart_ids":[2,1],"heights":[2,3],"width":4,"horizontal":true,"orders":["private"]},
                {"id":6,"chart_ids":[3,4],"balance":"private"}
            ],"orders":["private"]
        }))),
    };
    let template = Change {
        name: "chart_template.3000".into(),
        expected: None,
        value: Some(value(json!({"name":"private","id":3000}))),
    };
    save(&pc, vec![stars(), layout, template]);
    let listing = fetch(&phone, None);
    assert_eq!(listing.rows.len(), 2);
    for row in &listing.rows {
        assert!(!body(row).to_string().contains("private"));
    }
    assert_eq!(
        body(&listing.rows[0])["entries"].as_array().unwrap().len(),
        1
    );
    let layout = body(&listing.rows[1]);
    assert_eq!(layout["charts"].as_array().unwrap().len(), 1);
    assert_eq!(layout["charts"][0]["symbol"], "AAA");
    assert_eq!(layout["timeframe"], "Hour");
    assert_eq!(layout["charts"][0]["session"], "Extended");
    assert_eq!(layout["charts"][0]["timeframe"], "15m");
    assert_eq!(
        layout["columns"],
        json!([{
            "id":5,"chart_ids":[1],"heights":[3],"width":4,"horizontal":true,
        }])
    );
    let stale = Push::new(listing.turn, vec![edit(None)]).unwrap();
    let reply = phone.push(&stale).unwrap();
    let Outcome::Conflict(c) = reply.outcome else {
        panic!("stale stars accepted")
    };
    assert_eq!(c[0].current.as_ref(), Some(&listing.rows[0]));
    // A row that no longer exists on the newer list is a conflict, not a
    // malformed edit. The phone needs the new list so it can merge.
    let mut outdated = edit(None);
    outdated.value = Some(value(json!({"add":[], "remove":[999]})));
    let stale = Push::new(reply.turn, vec![outdated]).unwrap();
    assert_eq!(phone.push(&stale).unwrap().outcome, Outcome::Conflict(c));
    assert!(matches!(
        hub.pair("paired", Device::Computer),
        Err(Fault::Unpaired)
    ));
}

#[test]
fn editing_stars_cannot_drop_hidden_rows_or_overwrite_desktop_fields() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let phone = hub.pair("paired", Device::Phone).unwrap();
    let first = save(&pc, vec![stars()]);
    let mut hidden = edit(Some(first));
    hidden.value = Some(value(json!({"add":[],"remove":[11]})));
    let mut replace = stars();
    replace.expected = Some(first);
    for wrong in [hidden, replace, list(3, "no", None), delete(1, first)] {
        let push = request(&phone, vec![wrong]);
        assert!(matches!(
            phone.push(&push),
            Err(Fault::Invalid | Fault::Forbidden)
        ));
    }
    let mut another = edit(None);
    another.name = "watchlist.99".into();
    let push = request(&phone, vec![another]);
    assert_eq!(phone.push(&push), Err(Fault::Forbidden));
    let push = request(&phone, vec![edit(Some(first))]);
    let reply = phone.push(&push).unwrap();
    assert_eq!(phone.push(&push), Ok(reply));
    let rows = fetch(&pc, None).rows;
    let after = body(&rows[0]);
    assert_eq!(after["desktop"], "private");
    assert_eq!(after["entries"][0]["Section"]["title"], "private");
    assert_eq!(
        after["entries"][1]["Instrument"]["card"]["portfolio_id"],
        42
    );
    assert_eq!(
        after["entries"][2]["Instrument"]["instrument"]["symbol"],
        "ETHUSDT"
    );
    assert_eq!(after["entries"].as_array().unwrap().len(), 3);
}

fn exchange(hub: &Hub, paired: &str, request: serde_json::Value) -> serde_json::Value {
    use crate::link::Workspace;
    let mut response = vec![];
    hub.exchange(
        paired,
        &serde_json::to_vec(&request).unwrap(),
        &mut response,
    )
    .unwrap();
    serde_json::from_slice(&response).unwrap()
}

#[test]
fn only_an_enrolled_phone_can_exchange_and_removing_it_releases_the_marks() {
    use crate::link::Workspace;
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let phone = hub.pair("one", Device::Phone).unwrap();
    hub.pair("two", Device::Phone).unwrap();
    let first = save(&pc, vec![stars(), list(1, "one", None)]);
    let request = json!({"fetch":{"since":null}});
    for wrong in ["unknown", "PC"] {
        assert_eq!(
            exchange(&hub, wrong, request.clone()),
            json!({"error":"unpaired"})
        );
    }
    for bad in [
        json!({"fetch":{"since":null,"device":"PC"}}),
        json!({"fetch":{}}),
        json!({"pair":{"kind":"computer"}}),
        json!({"forget":{"device":"PC"}}),
        json!({"ack":{"cursor":null}}),
        json!({"push":{"changes":[]}}),
    ] {
        assert_eq!(exchange(&hub, "one", bad), json!({"error":"invalid"}));
    }
    let response = exchange(&hub, "one", request.clone());
    let listing = &response["listing"];
    assert_eq!(listing["rows"].as_array().unwrap().len(), 2);
    let stars: Row = serde_json::from_value(listing["rows"][0].clone()).unwrap();
    assert!(!body(&stars).to_string().contains("private"));
    let cursor = &listing["cursor"];
    let ack = json!({"ack":{"cursor":cursor}});
    assert_eq!(
        exchange(&hub, "two", ack.clone()),
        json!({"error":"restored"})
    );
    assert_eq!(
        exchange(&hub, "one", ack),
        json!({"acknowledged":{"cursor":cursor}})
    );
    let turn = serde_json::from_value(listing["turn"].clone()).unwrap();
    let batch = Push::new(turn, vec![edit(Some(first))]).unwrap();
    let push = json!({"push":batch});
    // Disconnect after the server committed but before its answer is complete.
    let mut prefix = [0u8; 12];
    assert!(
        hub.exchange(
            "one",
            &serde_json::to_vec(&push).unwrap(),
            &mut prefix.as_mut_slice()
        )
        .is_err()
    );
    let accepted = fetch(&pc, None);
    assert_eq!(accepted.cursor.seq, 3);
    let answer = exchange(&hub, "one", push.clone());
    assert!(answer["answer"]["outcome"]["committed"].is_object());
    assert_eq!(exchange(&hub, "one", push.clone()), answer);
    assert_eq!(fetch(&pc, None).rows, accepted.rows);
    assert_eq!(
        fetch(&pc, None).rows[1].value.as_ref().unwrap().origin,
        "one"
    );
    save(&pc, vec![delete(1, first.offset(1))]);
    fetch(&pc, None);
    let delta = exchange(&hub, "one", json!({"fetch":{"since":cursor}}));
    assert_eq!(delta["listing"]["rows"].as_array().unwrap().len(), 2);
    hub.retain_phones(&["two".into()]).unwrap();
    assert!(matches!(phone.fetch(None), Err(Fault::Unpaired)));
    assert_eq!(exchange(&hub, "one", push), json!({"error":"unpaired"}));
    assert_eq!(
        exchange(&hub, "two", request)["listing"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    hub.retain_phones(&[]).unwrap();
    assert_eq!(fetch(&pc, None).rows.len(), 1);
}

#[test]
fn malformed_pushes_do_not_mean_create_or_delete() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let first = save(&pc, vec![list(1, "one", None)]);
    let batch = request(&pc, vec![delete(1, first)]);
    for field in ["value", "expected", "name"] {
        let mut bad = json!(batch);
        bad["changes"][0].as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<Push>(bad).is_err(), "{field}");
    }
    let save = request(&pc, vec![list(1, "next", Some(first))]);
    for path in ["", "/changes/0", "/changes/0/expected", "/changes/0/value"] {
        let mut bad = json!(save);
        bad.pointer_mut(path).unwrap()["unknown"] = json!(true);
        assert!(serde_json::from_value::<Push>(bad).is_err(), "{path}");
    }
    let delete: Push = serde_json::from_value(json!(batch)).unwrap();
    assert_eq!(committed(&pc.push(&delete).unwrap()).seq, 2);
}

#[test]
fn phones_create_stars_with_a_name_but_cannot_rename_replace_or_inject_cards() {
    let (hub, _) = desk();
    let phone = hub.pair("enrolled", Device::Phone).unwrap();
    let pc = computer(&hub, "PC");
    let mut change = edit(None);
    let add = json!([{"source":"yahoo","symbol":"AAA"},{"source":"binance","symbol":"BTCUSDT"}]);
    change.value = Some(value(json!({"name":"My stars","add":add,"remove":[]})));
    let tag = save(&phone, vec![change.clone()]);
    let list = fetch(&pc, None).rows.pop().unwrap();
    assert_eq!(body(&list)["name"], "My stars");
    let one = body(&list)["entries"][0]["Instrument"]["id"]
        .as_u64()
        .unwrap();
    let two = body(&list)["entries"][1]["Instrument"]["id"]
        .as_u64()
        .unwrap();
    assert_ne!(one, two);
    for invalid in [
        json!({"add":add,"remove":[]}),
        json!({"add":[{"source":"binance","symbol":"BTC/USDT"}],"remove":[]}),
        json!({"add":[],"remove":[]}),
        json!({"name":"replacement","add":[],"remove":[one]}),
        json!({"replace":true,"add":[],"remove":[one]}),
        json!({"add":[{"source":"yahoo","symbol":"portfolio:balance:1"}],"remove":[]}),
        json!({"add":[{"source":"yahoo","symbol":"BBB","card":{"portfolio_id":1}}],"remove":[]}),
        json!({"add":[{"source":"yahoo","symbol":"  "}],"remove":[]}),
        json!({"add":[],"remove":[one,one]}),
        json!({"add":[],"remove":[one,0]}),
    ] {
        change.expected = Some(tag);
        change.value = Some(value(invalid));
        let batch = request(&phone, vec![change.clone()]);
        assert_eq!(phone.push(&batch), Err(Fault::Invalid));
    }
    assert_eq!(fetch(&pc, None).rows[0], list);
}

#[tokio::test(flavor = "current_thread")]
async fn an_enrolled_phone_can_edit_over_the_pinned_link_and_loses_access_on_removal() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let client = hub.pair("paired", Device::Phone).unwrap();
    let first = save(&pc, vec![stars()]);
    let mut phone = crate::link::TestConnection::start(Arc::new(hub.clone())).await;
    let start = phone.request(json!({"fetch":{"since":null}})).await;
    let cursor = &start["listing"]["cursor"];
    let turn = serde_json::from_value(start["listing"]["turn"].clone()).unwrap();
    let ack = phone.request(json!({"ack":{"cursor":cursor}})).await;
    assert_eq!(ack["acknowledged"]["cursor"], *cursor);
    let mut change = edit(Some(first));
    let add = (0..160)
        .map(|n| json!({"source":"yahoo","symbol":format!("MARKET-{n}")}))
        .collect::<Vec<_>>();
    change.value = Some(value(json!({"add":add,"remove":[12]})));
    let push = json!({"push":Push::new(turn, vec![change]).unwrap()});
    assert!(push.to_string().len() > 4096);
    let reply = phone.request(push.clone()).await;
    assert!(reply["answer"]["outcome"]["committed"].is_object());
    assert_eq!(phone.request(push).await, reply);
    let listing = phone.request(json!({"fetch":{"since":cursor}})).await;
    assert!(listing.to_string().len() > 4096);
    let item: Row = serde_json::from_value(listing["listing"]["rows"][0].clone()).unwrap();
    assert_eq!(body(&item)["entries"].as_array().unwrap().len(), 160);
    assert!(!body(&item).to_string().contains("private"));
    let all = fetch(&pc, None);
    assert_eq!(all.cursor.seq, first.seq + 1);
    assert_eq!(body(&all.rows[0])["entries"].as_array().unwrap().len(), 162);
    phone.remove().await;
    assert!(matches!(client.fetch(None), Err(Fault::Unpaired)));
}

#[test]
fn workspace_list_edits_are_atomic_and_preserve_the_desktop_rows_the_phone_never_saw() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let phone = hub.pair("p", Device::Phone).unwrap();
    let mut existing = stars();
    existing.name = "watchlist.33".into();
    let mut initial = body(&Row {
        name: existing.name.clone(),
        tag: Tag {
            seq: 1,
            nonce: [1; 16],
        },
        value: existing.value.clone(),
    });
    initial["id"] = json!(33);
    initial["is_favorites"] = json!(false);
    initial["entries"][2]["Instrument"]["display_name"] = json!("Company B");
    existing.value = Some(value(initial.clone()));
    let first = save(&pc, vec![existing]);
    let page = exchange(
        &hub,
        "p",
        json!({"fetch":{"since":null,"format":"workspace"}}),
    );
    let page = &page["listing"];
    assert_eq!(page["format"], "workspace");
    let row: Row = serde_json::from_value(page["rows"][0].clone()).unwrap();
    assert_eq!(body(&row)["entries"][0]["label"], "Company B");
    assert!(!body(&row).to_string().contains("private"));
    let mut change = edit(Some(first));
    change.name = "watchlist.33".into();
    let mut add = change.clone();
    add.name = "watchlist.44".into();
    add.expected = None;
    add.value = Some(value(json!({"name":"Second","add":[],"remove":[]})));
    let submit = |batch: &Push| exchange(&hub, "p", json!({"edit":batch}));
    for wrong in [
        json!({"name":"Replace","add":[],"remove":[12]}),
        json!({"rename":"  ","add":[],"remove":[]}),
        json!({"add":[],"remove":[11]}),
        json!({"add":[],"remove":[10]}),
        json!({"add":[],"remove":[12],"entries":[]}),
    ] {
        let mut bad = change.clone();
        bad.value = Some(value(wrong));
        let batch = request(&phone, vec![add.clone(), bad]);
        assert_eq!(submit(&batch)["error"], "invalid");
        assert_eq!(fetch(&pc, None).rows.len(), 1);
    }
    let batch = request(&phone, vec![change.clone(), add.clone()]);
    let result = submit(&batch);
    assert_eq!(submit(&batch), result);
    assert_eq!(result["answer"]["outcome"]["committed"]["seq"], 2);
    assert_eq!(phone.push(&batch), Err(Fault::Forbidden));
    let now = fetch(&pc, None);
    assert_eq!(now.rows.len(), 2);
    let doc = body(&now.rows[0]);
    assert_eq!(doc["entries"][0], initial["entries"][0]);
    assert_eq!(doc["entries"][1], initial["entries"][1]);
    assert_eq!(doc["desktop"], "private");
    assert_eq!(
        doc["entries"][2]["Instrument"]["instrument"]["symbol"],
        "ETHUSDT"
    );
    assert_eq!(body(&now.rows[1])["id"], 44);
    assert_eq!(body(&now.rows[1])["is_favorites"], false);
    let mut rename = add;
    rename.expected = Some(now.rows[1].tag);
    rename.value = Some(value(json!({"rename":"New title","add":[],"remove":[]})));
    let old = request(&phone, vec![rename.clone(), change]);
    let stale = submit(&old);
    let conflict = &stale["answer"]["outcome"]["conflict"][0];
    assert_eq!(conflict["index"], 1);
    let current: Row = serde_json::from_value(conflict["current"].clone()).unwrap();
    assert!(!body(&current).to_string().contains("private"));
    assert_eq!(body(&fetch(&pc, None).rows[1])["name"], "Second");
    let batch = request(&phone, vec![rename]);
    assert_eq!(submit(&batch)["answer"]["outcome"]["committed"]["seq"], 4);
    assert_eq!(body(&fetch(&pc, None).rows[1])["name"], "New title");
}

#[test]
fn every_desktop_tool_and_one_picture_round_trip_without_other_desktop_fields() {
    let (hub, _) = desk();
    let pc = computer(&hub, "desktop");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let (examples, picture) = super::sample::drawings();
    let mut changes = Vec::new();
    for item in &examples {
        changes.push(Change {
            name: format!("syncdrawing.{}", item.id),
            expected: None,
            value: Some(value(json!(item))),
        });
    }
    changes.push(Change {
        name: format!("drawingasset.{}", picture.id),
        expected: None,
        value: Some(value(json!(picture))),
    });
    let initial = save(&pc, changes);
    // The older preview has no implementation for these records.
    assert!(fetch(&phone, None).rows.is_empty());
    let page = exchange(
        &hub,
        "phone",
        json!({"fetch":{"format":"workspace","since":null}}),
    );
    let listing = &page["listing"];
    let rows: Vec<Row> = serde_json::from_value(listing["rows"].clone()).unwrap();
    assert_eq!(rows.len(), examples.len() + 1);
    let mut edits = vec![];
    for (i, sample) in examples.iter().enumerate() {
        let doc = body(&rows[i]);
        assert_eq!(doc, json!(sample), "{:?}", sample.drawing.tool());
        assert_eq!(rows[i].value.as_ref().unwrap().origin, "desktop");
        let mut updated = doc;
        updated["z"] = json!(i + 10);
        edits.push(Change {
            name: rows[i].name.clone(),
            expected: Some(initial.offset(i)),
            value: Some(value(json!({"record":updated}))),
        });
    }
    assert_eq!(body(rows.last().unwrap()), json!(picture));
    let batch = request(&phone, edits.clone());
    let result = exchange(&hub, "phone", json!({"edit":batch}));
    assert!(
        result["answer"]["outcome"]["committed"].is_object(),
        "{result}"
    );
    assert_eq!(result, exchange(&hub, "phone", json!({"edit":batch})));
    let arrived = fetch(&pc, None);
    assert_eq!(arrived.rows.len(), examples.len() + 1);
    assert_eq!(body(&arrived.rows[0]), json!(picture));
    for (i, row) in arrived.rows[1..].iter().enumerate() {
        let mut expected = json!(examples[i]);
        expected["z"] = json!(i + 10);
        assert_eq!(body(row), expected);
    }
    let mut drop_picture = edits[0].clone();
    drop_picture.name = arrived.rows[0].name.clone();
    drop_picture.expected = Some(arrived.rows[0].tag);
    drop_picture.value = Some(value(json!({"record":null})));
    let remove = request(&phone, vec![drop_picture]);
    assert_eq!(
        exchange(&hub, "phone", json!({"edit":remove}))["error"],
        "forbidden"
    );
}

#[test]
fn a_chart_drawing_requires_both_observed_versions_and_hidden_fields_remain_private() {
    let (hub, _) = desk();
    let pc = computer(&hub, "desktop");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let mut layout = list(12, "Desk", None);
    layout.name = "layout.12".into();
    layout.value = Some(value(json!({"id":12,"name":"Desk","charts":[
        {"id":3, "source":"yahoo", "symbol":"MSFT"},
        {"id":4, "source":"yahoo", "symbol":"private", "card":{"portfolio_id":45}}
    ]})));
    let first = save(&pc, vec![layout.clone()]);
    let (rows, _) = super::sample::drawings();
    let mut saved = crate::model::drawings::market::MarketDrawings::default();
    let item = rows
        .iter()
        .find(|d| d.drawing.tool() == Some(crate::model::Tool::Note))
        .unwrap();
    saved.put(&item.market, vec![item.drawing.clone()]);
    let drawing = json!(saved)[0].clone();
    let doc = json!({"drawing":drawing});
    let mut change = Change {
        name: format!("layoutdrawing.12.3.{}", item.id),
        expected: None,
        value: Some(value(json!({"record":doc,"parent":first}))),
    };
    let submit = |c: Change| exchange(&hub, "phone", json!({"edit":request(&phone,vec![c])}));
    let mut hidden = change.clone();
    hidden.name = format!("layoutdrawing.12.4.{}", item.id);
    assert_eq!(submit(hidden)["error"], "forbidden");
    let add = submit(change.clone());
    let added: Tag = serde_json::from_value(add["answer"]["outcome"]["committed"].clone()).unwrap();
    assert_eq!(body(&fetch(&pc, None).rows[1]), doc);
    layout.expected = Some(first);
    let next_parent = save(&pc, vec![layout]);
    change.expected = Some(added);
    change.value = Some(value(json!({"record":null,"parent":first})));
    assert_eq!(submit(change.clone())["error"], "out_of_order");
    change.value = Some(value(json!({"record":null,"parent":next_parent})));
    let removed = submit(change.clone());
    assert!(removed["answer"]["outcome"]["committed"].is_object());
    assert!(
        fetch(&pc, None)
            .rows
            .iter()
            .all(|r| r.name != change.name || r.value.is_none())
    );

    let mut extended = json!(item);
    extended["desktop"] = json!({"orders":"private"});
    extended["drawing"]["Shape"]["accounts"] = json!("private");
    let shared = Change {
        name: format!("syncdrawing.{}", item.id),
        expected: None,
        value: Some(value(extended.clone())),
    };
    let tag = save(&pc, vec![shared.clone()]);
    let view = exchange(
        &hub,
        "phone",
        json!({"fetch":{"since":null,"format":"workspace"}}),
    );
    for row in serde_json::from_value::<Vec<Row>>(view["listing"]["rows"].clone()).unwrap() {
        if row.value.is_some() {
            assert!(!body(&row).to_string().contains("private"));
        }
    }
    let replacing = Change {
        expected: Some(tag),
        value: Some(value(json!({"record":item}))),
        ..shared
    };
    assert_eq!(submit(replacing)["error"], "newer");
    assert_eq!(body(fetch(&pc, None).rows.last().unwrap()), extended);
}

#[test]
fn an_installed_batch_skips_only_identical_versions_in_a_delta() {
    let (hub, _) = desk();
    let pc = computer(&hub, "desktop");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let base = fetch(&phone, None).cursor;
    let first = save(&pc, vec![list(11, "A", None), list(12, "B", None)]);
    let read = |since: Option<Tag>, first: Tag, count: usize| {
        exchange(
            &hub,
            "phone",
            json!({"fetch":{"format":"workspace","since":since,
            "installed":{"first":first,"count":count}}}),
        )
    };
    assert!(
        read(Some(base), first, 2)["listing"]["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        read(Some(base), first, 1)["listing"]["rows"][0]["name"],
        "watchlist.12"
    );
    let different = Tag {
        nonce: random().unwrap(),
        ..first
    };
    assert_eq!(
        read(Some(base), different, 2)["listing"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        read(None, first, 2)["listing"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(read(Some(base), first, 0)["error"], "invalid");
    assert_eq!(read(Some(base), first, PUSH_ITEMS + 1)["error"], "invalid");
    // A newer edit to a row in the range must cross unchanged filters.
    let last = save(&pc, vec![list(12, "Revised", Some(first.offset(1)))]);
    let listing = read(Some(base), first, 2);
    let rows: Vec<Row> = serde_json::from_value(listing["listing"]["rows"].clone()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].tag, last);
    assert_eq!(body(&rows[0])["name"], "Revised");
    // An old checkpoint may only be recognized as a delta until the
    // corresponding offer has been acknowledged.
    let cursor: Tag = serde_json::from_value(listing["listing"]["cursor"].clone()).unwrap();
    phone.acknowledge(cursor).unwrap();
    let stale = read(Some(base), first, 2);
    assert_eq!(stale["listing"]["full"], true);
    assert_eq!(stale["listing"]["rows"].as_array().unwrap().len(), 2);
}

#[test]
fn compressed_listings_require_opt_in_and_decode_to_the_same_document() {
    use crate::link::Workspace;
    use std::io::Read;
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("paired", Device::Phone).unwrap();
    let changes = (0..200)
        .map(|i| list(i + 1, &format!("list number {i}"), None))
        .collect();
    save(&pc, changes);
    let request = |since: Option<Tag>, pack: bool| {
        let mut answer = vec![];
        let bytes =
            serde_json::to_vec(&json!({"fetch":{"format":"workspace","pack":pack,"since":since}}))
                .unwrap();
        hub.exchange("paired", &bytes, &mut answer).unwrap();
        answer
    };
    let raw = request(None, false);
    let compressed = request(None, true);
    assert!(compressed.starts_with(b"DVZ1"));
    assert!(compressed.len() < raw.len());
    let mut plain = Vec::new();
    let mut inflater = flate2::read::ZlibDecoder::new(&compressed[4..]);
    inflater.read_to_end(&mut plain).unwrap();
    assert_eq!(inflater.total_in() as usize, compressed.len() - 4);
    assert_eq!(raw, plain);
    let cursor: Tag = serde_json::from_value(
        serde_json::from_slice::<serde_json::Value>(&raw).unwrap()["listing"]["cursor"].clone(),
    )
    .unwrap();
    phone.acknowledge(cursor).unwrap();
    let quiet = request(Some(cursor), true);
    assert!(quiet.starts_with(b"{"));
    assert_eq!(quiet, request(Some(cursor), false));
}

#[test]
fn exact_templates_round_trip_and_opaque_theme_extensions_never_leave_the_pc() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let samples = super::sample::templates();
    let mut changes: Vec<_> = samples
        .iter()
        .map(|(kind, doc)| Change {
            name: format!("{kind}.{}", doc["id"]),
            expected: None,
            value: Some(value(doc.clone())),
        })
        .collect();
    let mut hidden = samples[2].1.clone();
    hidden["id"] = json!(5001);
    hidden["future"] = json!({"account":"private"});
    hidden["overrides"]["future-color"] = json!("private");
    changes.push(Change {
        name: "app_theme.5001".into(),
        expected: None,
        value: Some(value(hidden.clone())),
    });
    let start = save(&pc, changes);
    assert!(fetch(&phone, None).rows.is_empty());
    let page = exchange(
        &hub,
        "phone",
        json!({"fetch":{"format":"workspace","since":null}}),
    );
    let rows: Vec<Row> = serde_json::from_value(page["listing"]["rows"].clone()).unwrap();
    assert_eq!(rows.len(), 5);
    assert!(!body(&rows[4]).to_string().contains("private"));
    let mut edits = vec![];
    for (i, (_, expected)) in samples.iter().enumerate() {
        let mut doc = body(&rows[i]);
        assert_eq!(&doc, expected);
        doc["name"] = json!("Renamed");
        edits.push(Change {
            name: rows[i].name.clone(),
            expected: Some(start.offset(i)),
            value: Some(value(json!({"record":doc}))),
        });
    }
    let update = exchange(&hub, "phone", json!({"edit":request(&phone,edits)}));
    assert!(
        update["answer"]["outcome"]["committed"].is_object(),
        "{update}"
    );
    let records = fetch(&pc, None).rows;
    assert!(
        records[1..]
            .iter()
            .all(|row| body(row)["name"] == "Renamed")
    );
    let mut remove = Change {
        name: rows[4].name.clone(),
        expected: Some(rows[4].tag),
        value: Some(value(json!({"record":null}))),
    };
    let denied = exchange(
        &hub,
        "phone",
        json!({"edit":request(&phone,vec![remove.clone()])}),
    );
    assert_eq!(denied["error"], "newer");
    assert_eq!(body(&fetch(&pc, None).rows[0]), hidden);
    remove.name = records[1].name.clone();
    remove.expected = Some(records[1].tag);
    let removed = exchange(&hub, "phone", json!({"edit":request(&phone,vec![remove])}));
    assert!(removed["answer"]["outcome"]["committed"].is_object());
}

#[test]
fn layout_edits_keep_unseen_desktop_fields_and_require_the_grid_the_phone_saw() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let mut desktop = super::sample::layout();
    desktop["charts"][0]["future"] = json!({"broker":"private"});
    desktop["future"] = json!("private");
    let name = format!("layout.{}", desktop["id"]);
    let tag = save(
        &pc,
        vec![Change {
            name: name.clone(),
            expected: None,
            value: Some(value(desktop)),
        }],
    );
    let page = exchange(
        &hub,
        "phone",
        json!({"fetch":{"format":"workspace","since":null}}),
    );
    let rows: Vec<Row> = serde_json::from_value(page["listing"]["rows"].clone()).unwrap();
    let shown = body(&rows[0]);
    assert!(!shown.to_string().contains("private"));
    assert_eq!(shown["charts"][0]["extended_days"], true);
    assert_eq!(shown["charts"][0]["indicators"]["ema_period"], 41);
    let submit = |doc: serde_json::Value, expected| {
        let change = Change {
            name: name.clone(),
            expected: Some(expected),
            value: Some(value(json!({"record":doc}))),
        };
        exchange(&hub, "phone", json!({"edit":request(&phone,vec![change])}))
    };
    let mut invalid = shown.clone();
    invalid["columns"][0]["chart_ids"] = json!([58]);
    assert_eq!(submit(invalid, tag)["error"], "invalid");
    let mut invalid = shown.clone();
    invalid["charts"][0]["future"] = json!("changed");
    assert_eq!(submit(invalid, tag)["error"], "invalid");
    let mut edited = shown.clone();
    edited["name"] = json!("Phone");
    edited["charts"][1]["timeframe"] = json!("15m");
    edited["columns"].as_array_mut().unwrap().reverse();
    let result = submit(edited.clone(), tag);
    let fresh = serde_json::from_value(result["answer"]["outcome"]["committed"].clone()).unwrap();
    assert_eq!(submit(json!(null), fresh)["error"], "forbidden");
    let received = body(&fetch(&pc, None).rows[0]);
    assert_eq!(received["charts"][0]["title"], "Desktop title");
    assert_eq!(received["charts"][0]["future"]["broker"], "private");
    assert_eq!(received["future"], "private");
    assert_eq!(received["charts"][1]["timeframe"], "15m");
    assert_eq!(received["name"], "Phone");
    let conflict = submit(shown, tag);
    assert!(!conflict.to_string().contains("private"));
    let latest: Row =
        serde_json::from_value(conflict["answer"]["outcome"]["conflict"][0]["current"].clone())
            .unwrap();
    assert_eq!(body(&latest), edited);
}

#[test]
fn a_new_phone_layout_opens_on_desktop_and_cannot_orphan_a_drawing() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let layout = json!({"id":56, "name":"One", "timeframe":"Hour",
        "charts":[{"id":3,"source":"yahoo","symbol":"SPY","timeframe":null,"session":null}]});
    let edit = |doc: serde_json::Value, expected| Change {
        name: "layout.56".to_owned(),
        expected,
        value: Some(value(json!({"record":doc}))),
    };
    let submit = |items| exchange(&hub, "phone", json!({"edit":request(&phone,items)}));
    let result = submit(vec![edit(layout, None)]);
    let fresh: Tag =
        serde_json::from_value(result["answer"]["outcome"]["committed"].clone()).unwrap();
    let received = body(&fetch(&pc, None).rows[0]);
    let view: crate::model::SavedView = serde_json::from_value(received).unwrap();
    assert_eq!(view.charts[0].symbol, "SPY");
    let mut item = super::sample::drawings().0.remove(0);
    item.scope = crate::model::drawings::synced::Scope::Layout(56);
    let add = Change {
        name: format!("syncdrawing.{}", item.id),
        expected: None,
        value: Some(value(json!({"record":item,"parent":fresh}))),
    };
    let remove = edit(json!(null), Some(fresh));
    assert_eq!(
        submit(vec![add.clone(), remove.clone()])["error"],
        "out_of_order"
    );
    let result = submit(vec![add.clone()]);
    let drawn: Tag =
        serde_json::from_value(result["answer"]["outcome"]["committed"].clone()).unwrap();
    assert_eq!(submit(vec![remove.clone()])["error"], "forbidden");
    let retire = Change {
        name: add.name,
        expected: Some(drawn),
        value: Some(value(json!({"record":null,"parent":fresh}))),
    };
    assert!(submit(vec![retire])["answer"]["outcome"]["committed"].is_object());
    let result = submit(vec![remove]);
    assert!(
        result["answer"]["outcome"]["committed"].is_object(),
        "{result}"
    );
}

#[test]
fn paired_settings_use_typed_values_and_preserve_device_only_fields() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let samples = super::sample::settings();
    assert_eq!(samples.len(), crate::sync::hub::phone::setting::KEYS.len());
    let changes = samples
        .iter()
        .map(|(key, raw)| Change {
            name: format!("setting.{key}"),
            expected: None,
            value: Some(value(raw.clone())),
        })
        .collect();
    save(&pc, changes);
    assert!(fetch(&phone, None).rows.is_empty());
    let page = exchange(
        &hub,
        "phone",
        json!({"fetch":{"format":"workspace","since":null}}),
    );
    let rows: Vec<Row> = serde_json::from_value(page["listing"]["rows"].clone()).expect("settings");
    assert_eq!(rows.len(), samples.len());
    let mut edits = vec![];
    for (row, (key, doc)) in rows.iter().zip(&samples) {
        let mut shown = body(row);
        assert_eq!(row.name, format!("setting.{key}"));
        if *key == "snapshot.prefs" {
            assert_eq!(shown, json!({"value":{"scale":"X1"}}));
            shown["value"]["scale"] = json!("X2");
        } else {
            assert_eq!(&shown["value"], doc, "{key}");
        }
        edits.push(Change {
            name: row.name.clone(),
            expected: Some(row.tag),
            value: Some(value(json!({"record":shown}))),
        });
    }
    let mut invalid = edits
        .iter()
        .find(|c| c.name == "setting.snapshot.prefs")
        .unwrap()
        .clone();
    for doc in [
        json!({"value":{"host":"elsewhere"}}),
        json!({"value":{"include_trading":true}}),
        json!(null),
    ] {
        invalid.value = Some(value(json!({"record":doc})));
        let reply = exchange(
            &hub,
            "phone",
            json!({"edit":request(&phone,vec![invalid.clone()])}),
        );
        assert!(
            matches!(reply["error"].as_str(), Some("invalid" | "forbidden")),
            "{reply}"
        );
    }
    let committed = exchange(&hub, "phone", json!({"edit":request(&phone,edits)}));
    assert!(
        committed["answer"]["outcome"]["committed"].is_object(),
        "{committed}"
    );
    let saved = fetch(&pc, None)
        .rows
        .into_iter()
        .find(|r| r.name == "setting.snapshot.prefs")
        .unwrap();
    assert_eq!(
        body(&saved),
        json!({"scale":"X2", "host":"private","include_trading":true})
    );
}

#[test]
fn paired_timeframe_favorites_preserve_custom_desktop_and_hidden_presets_atomically() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let first = save(
        &pc,
        vec![
            Change {
                name: "setting.timeframePicker.pinned".into(),
                expected: None,
                value: Some(value(json!(["22m", "5D"]))),
            },
            Change {
                name: "setting.timeframePicker.favorites".into(),
                expected: None,
                value: Some(value(json!([
                    "30s", "1m", "2m", "5m", "22m", "6h", "1D", "1Y"
                ]))),
            },
            Change {
                name: "setting.timeframePicker.hidden".into(),
                expected: None,
                value: Some(value(json!(["15m", "12h"]))),
            },
        ],
    );
    let fav_tag = first.offset(1);
    let hidden_tag = first.offset(2);
    // Atomic phone edit: star hidden 15m, unstar 5m, keep custom/desktop-only entries and 12h hidden.
    let batch = request(
        &phone,
        vec![
            Change {
                name: "setting.timeframePicker.favorites".into(),
                expected: Some(fav_tag),
                value: Some(value(json!({
                    "record": {"value": ["30s", "1m", "2m", "22m", "6h", "1D", "1Y", "15m"]},
                    "parent": null
                }))),
            },
            Change {
                name: "setting.timeframePicker.hidden".into(),
                expected: Some(hidden_tag),
                value: Some(value(json!({
                    "record": {"value": ["12h"]},
                    "parent": null
                }))),
            },
        ],
    );
    let reply = exchange(&hub, "phone", json!({"edit": batch}));
    assert!(reply["answer"]["outcome"]["committed"].is_object(), "{reply}");
    // Replaying the same request id returns the exact cached receipt.
    assert_eq!(exchange(&hub, "phone", json!({"edit": batch})), reply);
    let rows = fetch(&pc, None).rows;
    let by_name = |name: &str| {
        body(
            rows.iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("missing {name}")),
        )
    };
    assert_eq!(by_name("setting.timeframePicker.pinned"), json!(["22m", "5D"]));
    assert_eq!(
        by_name("setting.timeframePicker.favorites"),
        json!(["30s", "1m", "2m", "22m", "6h", "1D", "1Y", "15m"])
    );
    assert_eq!(by_name("setting.timeframePicker.hidden"), json!(["12h"]));
    // Invalid label is refused.
    let committed: Tag =
        serde_json::from_value(reply["answer"]["outcome"]["committed"].clone()).unwrap();
    let bad = request(
        &phone,
        vec![Change {
            name: "setting.timeframePicker.favorites".into(),
            expected: Some(committed),
            value: Some(value(json!({
                "record": {"value": ["not-a-tf"]},
                "parent": null
            }))),
        }],
    );
    assert_eq!(exchange(&hub, "phone", json!({"edit": bad}))["error"], "invalid");
}

#[test]
fn phone_created_drawings_and_annotations_match_desktop_projection_and_round_trip() {
    use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};

    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let layout_doc = crate::sync::hub::sample::layout();
    let layout_id = layout_doc["id"].as_u64().unwrap();
    let layout_tag = save(
        &pc,
        vec![Change {
            name: format!("layout.{layout_id}"),
            expected: None,
            value: Some(value(layout_doc)),
        }],
    );

    let style = |stroke: [u8; 4],
                 width: f64,
                 fill_on: bool,
                 fill: [u8; 4],
                 text_color: [u8; 4],
                 valign: &str,
                 price_labels: bool,
                 middle_color: [u8; 4],
                 border: Option<serde_json::Value>| {
        let mut obj = json!({
            "stroke": {"color": stroke, "width": width, "dash": "solid"},
            "fill": {"enabled": fill_on, "color": fill},
            "text": {"color": text_color, "size": 14.0, "bold": false, "italic": false, "align": "center", "valign": valign},
            "extend_left": false,
            "extend_right": false,
            "middle_line": {"enabled": false, "color": middle_color, "width": 1.0, "dash": "dashed"},
            "head_start": "plain",
            "head_end": "plain",
            "middle_point": false,
            "price_labels": price_labels,
            "stats": {
                "price_range": false, "percent": false, "bars": false, "time": false,
                "distance": false, "angle": false, "position": "center", "always_show": false
            }
        });
        if let Some(border) = border {
            obj["border"] = border;
        }
        obj
    };

    let blue = [41, 98, 255, 255];
    let trend_blue = [10, 132, 255, 255];
    let purple = [156, 39, 176, 255];
    let white = [255, 255, 255, 255];
    let note_fill = [34, 43, 58, 235];
    let note_border = [96, 114, 140, 255];
    let a0 = json!({"time_ms": 1_700_000_000_000_i64, "price": 225.5});
    let a1 = json!({"time_ms": 1_700_000_300_000_i64, "price": 238.25});

    let specs = vec![
        (
            FIRST_ID + 500,
            json!("global"),
            None,
            json!({"horizontal_line": {"at": a0}}),
            style(blue, 2.0, false, [41, 98, 255, 51], blue, "bottom", true, blue, None),
            "",
        ),
        (
            FIRST_ID + 501,
            json!({"layout": layout_id}),
            Some(layout_tag),
            json!({"trend_line": {"a": a0, "b": a1}}),
            style(trend_blue, 1.5, false, [41, 98, 255, 51], trend_blue, "bottom", false, blue, None),
            "",
        ),
        (
            FIRST_ID + 502,
            json!("global"),
            None,
            json!({"rectangle": {"a": a0, "b": a1}}),
            style(purple, 2.0, true, [156, 39, 176, 51], purple, "middle", false, purple, None),
            "",
        ),
        (
            FIRST_ID + 503,
            json!({"layout": layout_id}),
            Some(layout_tag),
            json!({"leader": {"kind": "note", "at": a0, "label": a1}}),
            style(
                note_fill,
                2.0,
                true,
                note_fill,
                white,
                "middle",
                false,
                note_fill,
                Some(json!({"enabled": true, "color": note_border, "width": 1.0, "dash": "solid"})),
            ),
            "Phone breakout note",
        ),
        (
            FIRST_ID + 504,
            json!("global"),
            None,
            json!({"annotation": {"kind": "text", "at": a0}}),
            style(blue, 2.0, false, [41, 98, 255, 51], white, "middle", false, blue, None),
            "Support level",
        ),
        (
            FIRST_ID + 505,
            json!("global"),
            None,
            json!({"annotation": {"kind": "price_label", "at": a0}}),
            style(blue, 2.0, true, blue, white, "middle", false, blue, None),
            "",
        ),
    ];

    let changes: Vec<Change> = specs
        .iter()
        .enumerate()
        .map(|(i, (id, scope, parent, geom, style, text))| {
            let record = json!({
                "id": id,
                "scope": scope,
                "market": "YAHOO:SPY",
                "z": (i as i64 + 1) * 10,
                "drawing": {
                    "Shape": {
                        "id": id,
                        "geometry": geom,
                        "style": style,
                        "text": text,
                        "locked": false,
                        "hidden": false,
                        "visibility": {"mask": 255},
                        "since": 2
                    }
                }
            });
            Change {
                name: format!("syncdrawing.{id}"),
                expected: None,
                value: Some(value(json!({"record": record, "parent": parent}))),
            }
        })
        .collect();

    let batch = request(&phone, changes);
    let reply = exchange(&hub, "phone", json!({"edit": batch}));
    assert!(reply["answer"]["outcome"]["committed"].is_object(), "{reply}");

    let rows = fetch(&pc, None).rows;
    let drawings: Vec<SyncedDrawing> = rows
        .iter()
        .filter(|row| row.name.starts_with("syncdrawing."))
        .map(|row| serde_json::from_value(body(row)).expect("valid desktop SyncedDrawing"))
        .collect();
    assert_eq!(drawings.len(), 6);
    assert!(drawings.iter().all(SyncedDrawing::is_sound));
    assert_eq!(
        drawings.iter().filter(|d| d.scope == Scope::Layout(layout_id)).count(),
        2
    );
    assert_eq!(
        drawings.iter().find(|d| d.id == FIRST_ID + 503).unwrap().drawing.text(),
        "Phone breakout note"
    );
}

#[test]
fn phone_created_chart_and_drawing_templates_match_desktop_projection_and_round_trip() {
    use crate::model::chart::template::ChartAppearanceTemplate;
    use crate::model::drawings::template::DrawingTemplate;

    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();

    // Exact canonical JSON produced by Android's WorkspaceTemplate.defaultChartAppearance()
    // patched with line chart, grid off, countdown off, scale_chart_only on, events off.
    let line = |dash: &str, visible: bool| {
        json!({"visible": visible, "color": null, "dash": dash, "width": 1})
    };
    let candle = || {
        json!({
            "body": true, "border": true, "wick": true,
            "up_body": null, "down_body": null,
            "up_border": null, "down_border": null,
            "up_wick": null, "down_wick": null,
            "color_by_previous_close": false
        })
    };
    let bar = || {
        json!({
            "thin": false, "ticks": true,
            "up": null, "down": null,
            "color_by_previous_close": false, "labels": false
        })
    };
    let line_settings = || {
        json!({"source": "close", "color": null, "width": 2, "dash": "solid", "marker_size": 3})
    };
    let size_rule = |method: &str, percent: f64| {
        json!({"method": method, "amount": 1.0, "atr_length": 14, "percent": percent})
    };
    let chart_tpl = json!({
        "id": 5_000_000_001_u64,
        "name": "Phone Clean",
        "description": null,
        "appearance": {
            "axis_decimals": null,
            "axis_small_prices": "zero_count",
            "style": {
                "chart_type": "line",
                "candles": candle(),
                "hollow": candle(),
                "bars": bar(),
                "high_low": bar(),
                "volume_candles": candle(),
                "heikin_ashi": candle(),
                "line": line_settings(),
                "line_markers": line_settings(),
                "step_line": line_settings(),
                "area": {"source": "close", "line": null, "width": 2, "top": null, "bottom": null},
                "hlc_area": {"high_line": null, "low_line": null, "close_line": null, "high_fill": null, "low_fill": null, "width": 2},
                "baseline": {"source": "close", "level_percent": 50.0, "top_line": null, "bottom_line": null, "top_fill": null, "bottom_fill": null, "width": 2},
                "columns": {"source": "close", "up": null, "down": null, "color_by_previous_close": true},
                "renko": {"size": size_rule("atr", 1.0), "source": "close", "wicks": false, "candle": candle()},
                "kagi": {"size": size_rule("atr", 1.0), "source": "close", "up": null, "down": null, "width": 3},
                "line_break": {"lines": 3, "candle": candle()},
                "point_figure": {"size": size_rule("atr", 1.0), "reversal": 3, "source": "close", "up": null, "down": null, "outlines": false},
                "range": {"size": size_rule("percent", 0.5), "look": "candles", "candle": candle(), "bars": bar()}
            },
            "canvas": {
                "background": {"mode": "solid", "solid": null, "top": null, "bottom": null},
                "vertical_grid": line("solid", false),
                "horizontal_grid": line("solid", false),
                "pane_separator": line("solid", true),
                "crosshair": line("dashed", true),
                "watermark": {"mode": "hidden", "color": null},
                "scales": {"text_color": null, "text_size": "pt12", "line_color": null},
                "buttons": {"navigation": "on_hover", "pane": "on_hover"},
                "margins": {"top": 10, "bottom": 8, "right": 10},
                "ohlc_readout": true,
                "bar_countdown": false,
                "scale_chart_only": true,
                "events": {
                    "dividends": false, "splits": false, "earnings": false,
                    "economic": true, "economic_on_stocks": false, "economic_only_future": true,
                    "economic_breaks": line("dashed", false)
                }
            }
        },
        "created_at": 100,
        "updated_at": 100
    });
    let drawing_tpl = json!({
        "id": 5_000_000_002_u64,
        "name": "Phone Note Style",
        "tool": "Note",
        "style": crate::model::Tool::Note.default_style(),
        "text": "Alert",
        "created_at": 100,
        "updated_at": 100
    });
    let changes = vec![
        Change {
            name: "chart_template.5000000001".into(),
            expected: None,
            value: Some(value(json!({"record": chart_tpl, "parent": null}))),
        },
        Change {
            name: "drawing_template.5000000002".into(),
            expected: None,
            value: Some(value(json!({"record": drawing_tpl, "parent": null}))),
        },
        Change {
            name: "setting.chart.defaultTemplate".into(),
            expected: None,
            value: Some(value(json!({"record": {"value": 5_000_000_001_u64}, "parent": null}))),
        },
        Change {
            name: "setting.drawing.favorites".into(),
            expected: None,
            value: Some(value(json!({"record": {"value": ["cursor:Cross", "HorizontalLine", "Note"]}, "parent": null}))),
        },
        Change {
            name: "setting.indicatorPicker.favorites".into(),
            expected: None,
            value: Some(value(json!({"record": {"value": ["bundled:rsi", "native:ema", "native:volume"]}, "parent": null}))),
        },
    ];
    let reply = exchange(&hub, "phone", json!({"edit": request(&phone, changes)}));
    assert!(reply["answer"]["outcome"]["committed"].is_object(), "{reply}");

    let rows = fetch(&pc, None).rows;
    let saved_chart: ChartAppearanceTemplate = serde_json::from_value(
        body(rows.iter().find(|r| r.name == "chart_template.5000000001").unwrap()),
    )
    .expect("valid ChartAppearanceTemplate");
    assert_eq!(saved_chart.name, "Phone Clean");
    assert!(!saved_chart.appearance.canvas.bar_countdown);
    assert!(saved_chart.appearance.canvas.scale_chart_only);
    assert!(!saved_chart.appearance.canvas.horizontal_grid.visible);
    assert!(!saved_chart.appearance.canvas.events.dividends);
    let saved_drawing: DrawingTemplate = serde_json::from_value(
        body(rows.iter().find(|r| r.name == "drawing_template.5000000002").unwrap()),
    )
    .expect("valid DrawingTemplate");
    assert_eq!(saved_drawing.name, "Phone Note Style");
    assert_eq!(saved_drawing.text.as_deref(), Some("Alert"));
}

#[test]
fn old_v1_phone_client_stays_compatible_without_seeing_or_corrupting_v2_records() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let v1 = hub.pair("v1-phone", Device::Phone).unwrap();
    let _v2 = hub.pair("v2-phone", Device::Phone).unwrap();
    let mut changes = vec![stars(), Change {
        name: "layout.9007199254742103".into(),
        expected: None,
        value: Some(value(super::sample::layout())),
    }];
    for (kind, doc) in super::sample::templates() {
        changes.push(Change {
            name: format!("{kind}.{}", doc["id"]),
            expected: None,
            value: Some(value(doc)),
        });
    }
    for (key, raw) in super::sample::settings() {
        changes.push(Change {
            name: format!("setting.{key}"),
            expected: None,
            value: Some(value(raw)),
        });
    }
    let first = save(&pc, changes);

    // v1 client omits `"format": "workspace"`: sees ONLY watchlists & layout preview,
    // zero templates, zero settings, zero private fields.
    let v1_page = exchange(&hub, "v1-phone", json!({"fetch":{"since":null}}));
    let v1_rows: Vec<Row> = serde_json::from_value(v1_page["listing"]["rows"].clone()).unwrap();
    assert_eq!(v1_rows.len(), 2);
    assert!(v1_rows.iter().all(|r| r.name.starts_with("watchlist.") || r.name.starts_with("layout.")));
    for row in &v1_rows {
        assert!(!body(row).to_string().contains("private"));
        assert!(!body(row).to_string().contains("Desktop title"));
    }

    // v1 client can still edit Favorites via v1 `push` cleanly.
    let v1_push = request(&v1, vec![edit(Some(first))]);
    let v1_commit = exchange(&hub, "v1-phone", json!({"push": v1_push}));
    assert!(v1_commit["answer"]["outcome"]["committed"].is_object(), "{v1_commit}");

    // v1 client cannot use v1 `push` to overwrite or delete v2 templates or settings.
    let corrupt = request(&v1, vec![Change {
        name: "setting.appTheme".into(),
        expected: None,
        value: Some(value(json!({"value":"Dark"}))),
    }]);
    assert_eq!(exchange(&hub, "v1-phone", json!({"push": corrupt}))["error"], "forbidden");

    // v2 phone still sees all templates, settings, layout, and the v1 Favorites edit intact.
    let v2_page = exchange(&hub, "v2-phone", json!({"fetch":{"format":"workspace","since":null}}));
    let v2_rows: Vec<Row> = serde_json::from_value(v2_page["listing"]["rows"].clone()).unwrap();
    assert!(v2_rows.iter().any(|r| r.name == "chart_template.9007199254741999"));
    assert!(v2_rows.iter().any(|r| r.name == "setting.appTheme"));
    let v2_stars = v2_rows.iter().find(|r| r.name == "watchlist.favorites").unwrap();
    assert!(body(v2_stars).to_string().contains("ETHUSDT"));
}

#[test]
fn two_phones_concurrent_offline_edits_and_delete_vs_edit_in_both_orders() {
    for order in [["phone-a", "phone-b"], ["phone-b", "phone-a"]] {
        let (hub, _) = desk();
        let pc = computer(&hub, "pc");
        let phone_a = hub.pair("phone-a", Device::Phone).unwrap();
        let phone_b = hub.pair("phone-b", Device::Phone).unwrap();

        let (mut samples, _) = super::sample::drawings();
        let d1 = samples.remove(0); // HorizontalLine/TrendLine on YAHOO:MSFT
        let d1_name = format!("syncdrawing.{}", d1.id);
        let d2 = samples.remove(1);
        let d2_name = format!("syncdrawing.{}", d2.id);
        let chart_tpl = super::sample::templates().remove(0).1;
        let tpl_name = format!("chart_template.{}", chart_tpl["id"]);

        let base = save(
            &pc,
            vec![
                stars(),
                Change {
                    name: d1_name.clone(),
                    expected: None,
                    value: Some(value(json!(d1))),
                },
                Change {
                    name: tpl_name.clone(),
                    expected: None,
                    value: Some(value(chart_tpl.clone())),
                },
                Change {
                    name: "setting.drawing.favorites".into(),
                    expected: None,
                    value: Some(value(json!(["Note", "cursor:Cross"]))),
                },
            ],
        );

        // Both phones perform initial sync & acknowledge baseline.
        let fetch_ws = |id: &str| {
            let page = exchange(&hub, id, json!({"fetch":{"format":"workspace","since":null}}));
            let cursor = page["listing"]["cursor"].clone();
            assert!(exchange(&hub, id, json!({"ack":{"cursor":cursor}}))["acknowledged"].is_object());
            page
        };
        let page_a = fetch_ws("phone-a");
        let page_b = fetch_ws("phone-b");
        let rows_a: Vec<Row> = serde_json::from_value(page_a["listing"]["rows"].clone()).unwrap();
        let rows_b: Vec<Row> = serde_json::from_value(page_b["listing"]["rows"].clone()).unwrap();
        assert_eq!(rows_a.len(), 4);
        assert_eq!(rows_b.len(), 4);

        // Offline work:
        // - Phone A edits D1 text, renames chart template, stars HorizontalLine.
        // - Phone B DELETES D1 (edit vs delete!), adds D2, stars TrendLine.
        let mut d1_edited = body(rows_a.iter().find(|r| r.name == d1_name).unwrap());
        d1_edited["drawing"]["Shape"]["text"] = json!("Phone A text");
        let mut tpl_edited = body(rows_a.iter().find(|r| r.name == tpl_name).unwrap());
        tpl_edited["name"] = json!("Daily A");

        let push_a = |turn, d1_tag, tpl_tag, fav_tag, favs: Vec<&str>, include_d1: bool| {
            let mut changes = vec![
                Change {
                    name: tpl_name.clone(),
                    expected: Some(tpl_tag),
                    value: Some(value(json!({"record": tpl_edited, "parent": null}))),
                },
                Change {
                    name: "setting.drawing.favorites".into(),
                    expected: Some(fav_tag),
                    value: Some(value(json!({"record": {"value": favs}, "parent": null}))),
                },
            ];
            if include_d1 {
                changes.insert(
                    0,
                    Change {
                        name: d1_name.clone(),
                        expected: Some(d1_tag),
                        value: Some(value(json!({"record": d1_edited, "parent": null}))),
                    },
                );
            }
            exchange(&hub, "phone-a", json!({"edit": Push::new(turn, changes).unwrap()}))
        };
        let push_b = |turn, d1_tag, fav_tag, favs: Vec<&str>, include_d1_delete: bool| {
            let mut changes = vec![
                Change {
                    name: d2_name.clone(),
                    expected: None,
                    value: Some(value(json!({"record": json!(d2), "parent": null}))),
                },
                Change {
                    name: "setting.drawing.favorites".into(),
                    expected: Some(fav_tag),
                    value: Some(value(json!({"record": {"value": favs}, "parent": null}))),
                },
            ];
            if include_d1_delete {
                changes.insert(
                    0,
                    Change {
                        name: d1_name.clone(),
                        expected: Some(d1_tag),
                        value: Some(value(json!({"record": null, "parent": null}))),
                    },
                );
            }
            exchange(&hub, "phone-b", json!({"edit": Push::new(turn, changes).unwrap()}))
        };

        let d1_base = base.offset(1);
        let tpl_base = base.offset(2);
        let fav_base = base.offset(3);

        if order[0] == "phone-a" {
            // Order 1: A reconnects first and commits edit; B hits Conflict on D1 & favs,
            // refreshes, resolves conflict cleanly by applying its delete to latest D1 tag + merging favs.
            let turn_a = serde_json::from_value(page_a["listing"]["turn"].clone()).unwrap();
            let ans_a = push_a(turn_a, d1_base, tpl_base, fav_base, vec!["Note", "cursor:Cross", "HorizontalLine"], true);
            assert!(ans_a["answer"]["outcome"]["committed"].is_object(), "{ans_a}");

            let turn_b = serde_json::from_value(page_b["listing"]["turn"].clone()).unwrap();
            let conflict_b = push_b(turn_b, d1_base, fav_base, vec!["Note", "cursor:Cross", "TrendLine"], true);
            assert!(conflict_b["answer"]["outcome"]["conflict"].is_array(), "{conflict_b}");

            // B refreshes, merges favorite delta onto A's latest list, and commits delete against latest D1 tag.
            let fresh_b = fetch_ws("phone-b");
            let fresh_rows: Vec<Row> = serde_json::from_value(fresh_b["listing"]["rows"].clone()).unwrap();
            let d1_latest = fresh_rows.iter().find(|r| r.name == d1_name).unwrap().tag;
            let fav_latest = fresh_rows.iter().find(|r| r.name == "setting.drawing.favorites").unwrap().tag;
            let turn_b2 = serde_json::from_value(fresh_b["listing"]["turn"].clone()).unwrap();
            let ans_b = push_b(
                turn_b2,
                d1_latest,
                fav_latest,
                vec!["Note", "cursor:Cross", "HorizontalLine", "TrendLine"],
                true,
            );
            assert!(ans_b["answer"]["outcome"]["committed"].is_object(), "{ans_b}");
        } else {
            // Order 2: B reconnects first and DELETES D1; A hits Conflict with tombstone
            // (`current.value == None`), NEVER resurrects D1, and commits its independent
            // template rename + merged favorite delta cleanly!
            let turn_b = serde_json::from_value(page_b["listing"]["turn"].clone()).unwrap();
            let ans_b = push_b(turn_b, d1_base, fav_base, vec!["Note", "cursor:Cross", "TrendLine"], true);
            assert!(ans_b["answer"]["outcome"]["committed"].is_object(), "{ans_b}");

            let turn_a = serde_json::from_value(page_a["listing"]["turn"].clone()).unwrap();
            let conflict_a = push_a(turn_a, d1_base, tpl_base, fav_base, vec!["Note", "cursor:Cross", "HorizontalLine"], true);
            let conflicts = conflict_a["answer"]["outcome"]["conflict"].as_array().unwrap();
            let d1_conflict = conflicts
                .iter()
                .find(|c| c["current"]["name"] == d1_name)
                .unwrap();
            assert!(d1_conflict["current"]["value"].is_null(), "tombstone must surface deletion");

            // A refreshes, drops edit to deleted D1 (never resurrects!), merges favs, commits template rename.
            let fresh_a = fetch_ws("phone-a");
            let fresh_rows: Vec<Row> = serde_json::from_value(fresh_a["listing"]["rows"].clone()).unwrap();
            let fav_latest = fresh_rows.iter().find(|r| r.name == "setting.drawing.favorites").unwrap().tag;
            let turn_a2 = serde_json::from_value(fresh_a["listing"]["turn"].clone()).unwrap();
            let ans_a = push_a(
                turn_a2,
                d1_base,
                tpl_base,
                fav_latest,
                vec!["Note", "cursor:Cross", "TrendLine", "HorizontalLine"],
                false,
            );
            assert!(ans_a["answer"]["outcome"]["committed"].is_object(), "{ans_a}");
        }

        // All 3 peers acknowledge latest state -> tombstones reclaim cleanly and all 3 agree!
        let _ = fetch_ws("phone-a");
        let _ = fetch_ws("phone-b");
        let pc_ack = fetch(&pc, None);
        assert!(
            pc_ack
                .rows
                .iter()
                .all(|r| r.name != d1_name || r.value.is_none()),
            "D1 must never resurrect in order {order:?}"
        );
        let pc_final = fetch(&pc, None);
        assert!(
            pc_final.rows.iter().all(|r| r.name != d1_name),
            "D1 tombstone should collect after all 3 peers acknowledged in order {order:?}"
        );
        assert!(pc_final.rows.iter().any(|r| r.name == d2_name));
        let final_tpl = pc_final.rows.iter().find(|r| r.name == tpl_name).unwrap();
        assert_eq!(body(final_tpl)["name"], "Daily A");
        let final_favs: Vec<String> = serde_json::from_value(
            body(pc_final.rows.iter().find(|r| r.name == "setting.drawing.favorites").unwrap()),
        )
        .unwrap();
        assert!(final_favs.contains(&"cursor:Cross".to_owned()));
        assert!(final_favs.contains(&"Note".to_owned()));
        assert!(final_favs.contains(&"HorizontalLine".to_owned()));
        assert!(final_favs.contains(&"TrendLine".to_owned()));
        // Verify tombstones collected after all 3 peers acknowledged.
        assert!(pc_final.rows.iter().all(|r| r.value.is_some()));
        let _ = (&phone_a, &phone_b);
    }
}

#[test]
fn tombstoned_singleton_setting_can_be_recreated_with_tombstone_tag_but_not_deleted_again() {
    let (hub, _) = desk();
    let pc = computer(&hub, "pc");
    let phone = hub.pair("phone", Device::Phone).unwrap();
    let first = save(
        &pc,
        vec![Change {
            name: "setting.chart.defaultTemplate".into(),
            expected: None,
            value: Some(value(json!(9_007_199_254_741_999_u64))),
        }],
    );
    let tombstone = save(
        &pc,
        vec![Change {
            name: "setting.chart.defaultTemplate".into(),
            expected: Some(first),
            value: None,
        }],
    );
    // Phone missing the tombstone tag hits an explicit conflict carrying the tombstone.
    let stale = request(
        &phone,
        vec![Change {
            name: "setting.chart.defaultTemplate".into(),
            expected: None,
            value: Some(value(json!({"record": {"value": 5_000_000_001_u64}, "parent": null}))),
        }],
    );
    let conflict = exchange(&hub, "phone", json!({"edit": stale}));
    assert!(conflict["answer"]["outcome"]["conflict"].is_array(), "{conflict}");

    // Deleting an already-deleted setting stays forbidden.
    let double_del = request(
        &phone,
        vec![Change {
            name: "setting.chart.defaultTemplate".into(),
            expected: Some(tombstone),
            value: Some(value(json!({"record": null, "parent": null}))),
        }],
    );
    assert_eq!(
        exchange(&hub, "phone", json!({"edit": double_del}))["error"],
        "forbidden"
    );

    // Setting the singleton key again against the observed tombstone tag commits cleanly!
    let recreate = request(
        &phone,
        vec![Change {
            name: "setting.chart.defaultTemplate".into(),
            expected: Some(tombstone),
            value: Some(value(json!({"record": {"value": 5_000_000_001_u64}, "parent": null}))),
        }],
    );
    let ans = exchange(&hub, "phone", json!({"edit": recreate}));
    assert!(ans["answer"]["outcome"]["committed"].is_object(), "{ans}");
    let saved = fetch(&pc, None)
        .rows
        .into_iter()
        .find(|r| r.name == "setting.chart.defaultTemplate")
        .unwrap();
    assert_eq!(body(&saved), json!(5_000_000_001_u64));
}
