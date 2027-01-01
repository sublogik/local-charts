//! Exercise the installed host, the real sync worker and the phone protocol together.

use super::*;
use crate::link::Workspace;
use crate::model::link::{PHONES_KEY, Phone};
use crate::sync::hub::{Change, Push, Value as Document};
use crate::sync::hub::{ENVIRONMENT, LEGACY_SETTING};

fn phone() -> Phone {
    Phone {
        id: "phone".into(),
        name: "Phone".into(),
        key: "4".repeat(64),
        added_ms: 1,
        last_connected_ms: None,
    }
}

fn pc(prepare: impl FnOnce(&Store)) -> Rig {
    let store = Store::open_in_memory().unwrap();
    store.set_setting(PHONES_KEY, &[phone()]).unwrap();
    prepare(&store);
    let store = Arc::new(Mutex::new(store));
    let root = scratch("direct");
    std::fs::create_dir_all(&root).unwrap();
    let host = SyncHost::for_app(
        store.clone(),
        None,
        None,
        root.join("Backups"),
        Arc::new(|| {}),
    );
    Rig {
        host,
        store,
        scripts_dir: root,
    }
}

impl Rig {
    fn send(&self, request: Value) -> Value {
        let mut bytes = Vec::new();
        self.host
            .exchange("phone", request.to_string().as_bytes(), &mut bytes)
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn fetch(&self) -> Value {
        self.send(json!({"fetch":{"since":null}}))
    }

    fn approve(&self) {
        // Settings still owns this lock while the button handler runs.
        let settings = lock(&self.store);
        self.host.share_phone("phone".into(), true);
        drop(settings);
        self.wait("review or failure", |v| {
            matches!(v.prompt, Some(SyncPrompt::Join(_))) || self.host.device_job().1.is_some()
        });
        assert_eq!(self.host.device_job().1, None);
        assert_eq!(self.host.sharing_with(), ["phone"]);
        assert_eq!(self.fetch(), json!({"error":"paused"}));
        self.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
        self.wait("first upload", |v| {
            v.joined && v.pending == 0 && v.phase == Phase::UpToDate
        });
    }
}

#[test]
fn charts_alone_cannot_sync_and_a_reviewed_workspace_exchanges_both_ways() {
    let a = pc(|_| {});
    a.put_watchlist(1, "On PC");
    assert_eq!(a.fetch(), json!({"error":"unpaired"}));
    assert_eq!(std::fs::read_dir(&a.scripts_dir).unwrap().count(), 0);
    a.approve();
    let reply = a.fetch();
    let listing = &reply["listing"];
    let rows = listing["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{reply}");
    assert!(rows[0]["name"].as_str().unwrap().starts_with("watchlist."));
    let cursor = &listing["cursor"];
    assert_eq!(
        a.send(json!({"ack":{"cursor":cursor}}))["acknowledged"]["cursor"],
        *cursor
    );
    let turn = serde_json::from_value(listing["turn"].clone()).unwrap();
    let change = Change {
        name: "watchlist.favorites".to_owned(),
        expected: None,
        value: Some(Document {
            schema: 1,
            revision: 1,
            origin: "mobile".into(),
            modified: now_ms(),
            payload: serde_json::to_vec(&json!({
                "add":[{"source":"yahoo","symbol":"SPY"}],"remove":[],"name":"Stars"
            }))
            .unwrap(),
        }),
    };
    let push = json!({"push":Push::new(turn, vec![change]).unwrap()});
    let commit = a.send(push.clone());
    assert!(
        commit["answer"]["outcome"]["committed"].is_object(),
        "{commit}"
    );
    assert_eq!(a.send(push.clone()), commit);
    a.wait("phone edit", |_| a.rows("watchlist").len() == 2);
    let lists = a.rows("watchlist");
    assert!(lists.iter().any(|list| list["name"] == "On PC"));
    let favorite = lists.iter().find(|r| r["is_favorites"] == true).unwrap();
    assert_eq!(
        favorite["entries"][0]["Instrument"]["instrument"]["symbol"],
        "SPY"
    );
    let before = a.fetch();
    a.host
        .act(SyncAction::SetCategory(Category::Watchlists, false));
    a.host.tick();
    let restricted = a.send(json!({"fetch":{
        "since":before["listing"]["cursor"],"sharing":before["listing"]["sharing"]
    }}));
    assert_eq!(restricted["listing"]["full"], true);
    assert_eq!(restricted["listing"]["rows"], json!([]));
    assert_eq!(a.send(push), json!({"error":"forbidden"}));
    a.host
        .act(SyncAction::SetCategory(Category::Watchlists, true));
    a.host.tick();
    let restored = a.send(json!({"fetch":{
        "since":restricted["listing"]["cursor"],"sharing":restricted["listing"]["sharing"]
    }}));
    assert_eq!(restored["listing"]["full"], true);
    assert_eq!(restored["listing"]["rows"].as_array().unwrap().len(), 2);
    a.host.act(SyncAction::Disable);
    a.wait("pause", |v| !v.enabled);
    assert_eq!(a.fetch(), json!({"error":"paused"}));
    a.host.act(SyncAction::Enable);
    a.wait("resume", |v| v.enabled && v.joined);
    let shares = || a.fetch()["listing"]["sharing"].clone();
    assert_eq!(
        shares(),
        json!(["watchlists", "layouts", "templates", "preferences"])
    );
    a.host
        .act(SyncAction::SetCategory(Category::Preferences, false));
    a.host.tick();
    assert_eq!(shares(), json!(["watchlists", "layouts", "templates"]));
    a.host.act(SyncAction::Disable);
    a.wait("second pause", |v| !v.enabled);
    a.host.act(SyncAction::Enable);
    a.wait("second resume", |v| v.enabled && v.joined);
    assert_eq!(shares(), json!(["watchlists", "layouts", "templates"]));
    a.host.share_phone("phone".into(), false);
    a.wait("revocation", |_| !a.host.device_job().0);
    assert!(a.host.sharing_with().is_empty());
    assert_eq!(a.fetch(), json!({"error":"unpaired"}));
    assert_eq!(
        lock(&a.store).setting::<Vec<Phone>>(PHONES_KEY),
        Some(vec![phone()])
    );
}

#[test]
fn a_restart_resumes_an_explicit_grant_but_never_adopts_an_unbound_database() {
    let mut a = pc(|_| {});
    a.put_watchlist(7, "Keep this");
    a.approve();
    let old = a.fetch();
    a.host.shutdown();
    // Release the workspace connection and create a new host with the saved profile.
    a.host = SyncHost::for_app(
        a.store.clone(),
        None,
        None,
        a.scripts_dir.join("Backups"),
        Arc::new(|| {}),
    );
    a.wait("restart", |v| {
        !a.host.device_job().0 && v.enabled && v.joined
    });
    assert_eq!(a.fetch()["listing"]["rows"], old["listing"]["rows"]);
    a.host.shutdown();
    let fresh = Store::open_in_memory().unwrap();
    fresh.set_setting(PHONES_KEY, &[phone()]).unwrap();
    a.store = Arc::new(Mutex::new(fresh));
    a.host = SyncHost::for_app(
        a.store.clone(),
        None,
        None,
        a.scripts_dir.join("Backups"),
        Arc::new(|| {}),
    );
    a.host.share_phone("phone".into(), true);
    a.wait("missing binding", |_| !a.host.device_job().0);
    assert_eq!(a.host.device_job().1, Some(DeviceIssue::Occupied));
    assert_eq!(a.fetch(), json!({"error":"unpaired"}));
    assert!(lock(&a.store).sync_state().unwrap().is_none());
}

#[test]
fn a_missing_or_different_pairing_loses_workspace_access_immediately() {
    let a = pc(|_| {});
    a.approve();
    assert!(a.fetch()["listing"].is_object());
    let mut replacement = phone();
    replacement.key = "5".repeat(64);
    lock(&a.store)
        .set_setting(PHONES_KEY, &[replacement])
        .unwrap();
    assert_eq!(a.fetch(), json!({"error":"unpaired"}));
    lock(&a.store)
        .set_setting(PHONES_KEY, &Vec::<Phone>::new())
        .unwrap();
    a.host.retain_phones(&[]).unwrap();
    assert!(a.host.sharing_with().is_empty());
    assert_eq!(a.fetch(), json!({"error":"unpaired"}));
}

#[test]
fn no_profile_means_no_workspace_even_after_a_share_or_resume_request() {
    for backups in [None, Some(PathBuf::from("Backups"))] {
        let db = Store::open_in_memory().unwrap();
        db.set_setting(PHONES_KEY, &[phone()]).unwrap();
        let store = Arc::new(Mutex::new(db));
        let host = SyncHost::for_app(store.clone(), None, None, backups, Arc::new(|| {}));
        host.share_phone("phone".into(), true);
        host.act(SyncAction::Enable);
        host.tick();
        assert!(host.direct().is_none());
        assert!(host.view().unavailable.is_some());
        assert!(!host.view().enabled);
        assert!(host.active_factory().is_none());
        assert!(lock(&host.worker).is_none());
        assert!(lock(&store).sync_state().unwrap().is_none());
        assert!(
            lock(&store)
                .setting::<Value>("localCharts.pairedWorkspace")
                .is_none()
        );
    }
}

#[test]
fn upgrading_an_enabled_older_profile_keeps_it_intact_and_starts_no_transport() {
    let previous = json!({"location":"Folder","address":"unused","vault":"old"});
    let a = pc(|db| {
        account::enable(db, "old", "device", ENVIRONMENT).unwrap();
        account::bind(db, "old", 1).unwrap();
        db.set_setting(LEGACY_SETTING, &previous).unwrap();
    });
    a.put_watchlist(1, "Unsent");
    let before = lock(&a.store).outbox_counts().unwrap();
    a.host.share_phone("phone".into(), true);
    a.host.act(SyncAction::Enable);
    a.host.tick();
    assert!(a.host.view().unavailable.is_some());
    assert!(!a.host.view().enabled);
    assert!(lock(&a.host.shared).actions.is_empty());
    assert!(lock(&a.host.worker).is_none());
    assert!(a.host.active_factory().is_none());
    assert_eq!(a.fetch(), json!({"error":"unpaired"}));
    assert_eq!(std::fs::read_dir(&a.scripts_dir).unwrap().count(), 0);
    let db = lock(&a.store);
    assert_eq!(db.setting::<Value>(LEGACY_SETTING), Some(previous));
    assert_eq!(
        db.sync_state().unwrap().unwrap().account_hash.as_deref(),
        Some("old")
    );
    assert_eq!(db.outbox_counts().unwrap(), before);
}

#[test]
fn device_pairing_actions_return_while_settings_still_holds_the_store() {
    let rig = pc(|_| {});
    for (id, on, expected) in [
        ("missing", true, Some(DeviceIssue::Unpaired)),
        ("phone", true, None),
        ("phone", false, None),
    ] {
        // Simulate the Settings handler while another thread holds its lock.
        // Release on timeout so a regression fails without hanging the suite.
        std::thread::scope(|scope| {
            let (ready, started) = mpsc::sync_channel(0);
            let (done, returned) = mpsc::channel();
            let store = rig.store.clone();
            let settings = scope.spawn(move || {
                let _guard = lock(&store);
                ready.send(()).unwrap();
                returned.recv_timeout(Duration::from_secs(2)).is_ok()
            });
            started.recv_timeout(JOB_DEADLINE).unwrap();
            rig.host.share_phone(id.to_owned(), on);
            let _ = done.send(());
            assert!(settings.join().unwrap());
        });
        rig.wait("pairing result", |_| !rig.host.device_job().0);
        assert_eq!(rig.host.device_job().1, expected);
        assert_eq!(
            rig.host.sharing_with().contains(&phone().id),
            on && expected.is_none()
        );
    }
}

#[test]
fn two_phones_through_sync_host_offline_edit_vs_delete_and_full_convergence_both_orders() {
    let phone_a = Phone {
        id: "phone-a".into(),
        name: "Phone A".into(),
        key: "a".repeat(64),
        added_ms: 1,
        last_connected_ms: None,
    };
    let phone_b = Phone {
        id: "phone-b".into(),
        name: "Phone B".into(),
        key: "b".repeat(64),
        added_ms: 2,
        last_connected_ms: None,
    };
    for order in [["phone-a", "phone-b"], ["phone-b", "phone-a"]] {
        let store = Store::open_in_memory().unwrap();
        store
            .set_setting(PHONES_KEY, &[phone_a.clone(), phone_b.clone()])
            .unwrap();
        // Private credentials / broker / account data must never leave the PC over sync.
        store
            .set_setting("ai.apiKey", &"sk-secret-local-only")
            .unwrap();
        store
            .set_setting("broker.ibkr.account", &"U1234567")
            .unwrap();
        let (mut samples, picture) = crate::sync::hub::sample::drawings();
        let d1 = samples.remove(0);
        let d1_name = format!("syncdrawing.{}", d1.id);
        store.put_asset(&picture).unwrap();
        store.put_synced_drawings(&[d1.clone()]).unwrap();
        let spy = crate::model::watchlist::WatchlistEntry::Instrument(
            crate::model::watchlist::WatchlistInstrument::from_market(
                local_charts_market_core::DataSource::Yahoo,
                "SPY",
                "SPY",
            ),
        );
        let amd = crate::model::watchlist::WatchlistEntry::Instrument(
            crate::model::watchlist::WatchlistInstrument::from_market(
                local_charts_market_core::DataSource::Yahoo,
                "AMD",
                "AMD",
            ),
        );
        store
            .replace_documents(
                "watchlist",
                &[
                    crate::store::sync::RawDoc(json!({
                        "id": 0, "name": "Favorites", "is_favorites": true,
                        "entries": [spy], "display": {},
                        "created_at_ms": 1, "updated_at_ms": 2
                    })),
                    crate::store::sync::RawDoc(json!({
                        "id": 844, "name": "Research", "is_favorites": false,
                        "entries": [amd], "display": {},
                        "created_at_ms": 1, "updated_at_ms": 2
                    })),
                ],
            )
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let root = scratch("two-phones");
        std::fs::create_dir_all(&root).unwrap();
        let host = SyncHost::for_app(
            store.clone(),
            None,
            None,
            root.join("Backups"),
            Arc::new(|| {}),
        );
        let rig = Rig {
            host,
            store,
            scripts_dir: root,
        };
        let send = |who: &str, req: Value| -> Value {
            let mut bytes = Vec::new();
            rig.host
                .exchange(who, req.to_string().as_bytes(), &mut bytes)
                .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        };
        for who in ["phone-a", "phone-b"] {
            rig.host.share_phone(who.into(), true);
            rig.wait("approve phone", |_| !rig.host.device_job().0);
            assert_eq!(rig.host.device_job().1, None);
        }
        rig.wait("join prompt", |v| matches!(v.prompt, Some(SyncPrompt::Join(_))));
        rig.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
        rig.wait("initial upload", |v| {
            v.joined && v.pending == 0 && v.phase == Phase::UpToDate
        });
        assert_eq!(rig.host.sharing_with().len(), 2);

        // Both phones fetch workspace baseline and verify zero private broker/AI keys leaked.
        let fetch_ack = |who: &str| {
            let page = send(who, json!({"fetch":{"format":"workspace","since":null}}));
            assert!(!page.to_string().contains("sk-secret-local-only"));
            assert!(!page.to_string().contains("U1234567"));
            let cursor = page["listing"]["cursor"].clone();
            assert!(send(who, json!({"ack":{"cursor":cursor}}))["acknowledged"].is_object());
            page
        };
        let page_a = fetch_ack("phone-a");
        let page_b = fetch_ack("phone-b");
        let find_tag = |page: &Value, name: &str| {
            let row = page["listing"]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["name"] == name)
                .unwrap();
            serde_json::from_value(row["tag"].clone()).unwrap()
        };
        let fav_a_tag = find_tag(&page_a, "watchlist.favorites");
        let fav_b_tag = find_tag(&page_b, "watchlist.favorites");
        let d1_tag = find_tag(&page_a, &d1_name);

        // Offline: Phone A adds QQQ to Favorites + edits D1 text; Phone B adds NVDA to Favorites + DELETES D1.
        let mut d1_doc = json!(d1);
        d1_doc["drawing"]["Shape"]["text"] = json!("Edited on A");

        let push_fav = |who: &str, turn: &Value, expected, symbol: &str| {
            let turn = serde_json::from_value(turn.clone()).unwrap();
            let change = Change {
                name: "watchlist.favorites".into(),
                expected: Some(expected),
                value: Some(Document {
                    schema: 1,
                    revision: 1,
                    origin: who.into(),
                    modified: now_ms(),
                    payload: serde_json::to_vec(&json!({"add":[{"source":"yahoo","symbol":symbol}],"remove":[]})).unwrap(),
                }),
            };
            send(who, json!({"push": Push::new(turn, vec![change]).unwrap()}))
        };
        let edit_d1 = |who: &str, turn: &Value, expected, record: Value| {
            let turn = serde_json::from_value(turn.clone()).unwrap();
            let change = Change {
                name: d1_name.clone(),
                expected: Some(expected),
                value: Some(Document {
                    schema: 1,
                    revision: 1,
                    origin: who.into(),
                    modified: now_ms(),
                    payload: serde_json::to_vec(&json!({"record": record, "parent": null})).unwrap(),
                }),
            };
            send(who, json!({"edit": Push::new(turn, vec![change]).unwrap()}))
        };

        if order[0] == "phone-a" {
            let ans_fav_a = push_fav("phone-a", &page_a["listing"]["turn"], fav_a_tag, "QQQ");
            assert!(ans_fav_a["answer"]["outcome"]["committed"].is_object());
            let ans_d1_a = edit_d1("phone-a", &ans_fav_a["answer"]["turn"], d1_tag, d1_doc.clone());
            assert!(ans_d1_a["answer"]["outcome"]["committed"].is_object());

            // Phone B hits conflicts, refreshes, merges NVDA onto latest Favorites, and deletes D1 against fresh tag.
            let conf_b = push_fav("phone-b", &page_b["listing"]["turn"], fav_b_tag, "NVDA");
            assert!(conf_b["answer"]["outcome"]["conflict"].is_array());
            let fresh_b = fetch_ack("phone-b");
            let fresh_fav_b = find_tag(&fresh_b, "watchlist.favorites");
            let fresh_d1_b = find_tag(&fresh_b, &d1_name);
            let ans_fav_b = push_fav("phone-b", &fresh_b["listing"]["turn"], fresh_fav_b, "NVDA");
            assert!(ans_fav_b["answer"]["outcome"]["committed"].is_object());
            let ans_d1_b = edit_d1("phone-b", &ans_fav_b["answer"]["turn"], fresh_d1_b, json!(null));
            assert!(ans_d1_b["answer"]["outcome"]["committed"].is_object());
        } else {
            let ans_fav_b = push_fav("phone-b", &page_b["listing"]["turn"], fav_b_tag, "NVDA");
            assert!(ans_fav_b["answer"]["outcome"]["committed"].is_object());
            let ans_d1_b = edit_d1("phone-b", &ans_fav_b["answer"]["turn"], d1_tag, json!(null));
            assert!(ans_d1_b["answer"]["outcome"]["committed"].is_object());

            // Phone A hits conflict on D1 (sees tombstone) -> never resurrects D1; refreshes & merges QQQ cleanly.
            let conf_d1_a = edit_d1("phone-a", &page_a["listing"]["turn"], d1_tag, d1_doc.clone());
            assert!(conf_d1_a["answer"]["outcome"]["conflict"][0]["current"]["value"].is_null());
            let fresh_a = fetch_ack("phone-a");
            let fresh_fav_a = find_tag(&fresh_a, "watchlist.favorites");
            let ans_fav_a = push_fav("phone-a", &fresh_a["listing"]["turn"], fresh_fav_a, "QQQ");
            assert!(ans_fav_a["answer"]["outcome"]["committed"].is_object());
        }

        // Wait for PC host to apply both phones' edits and confirm queue clears.
        rig.wait("pc converged", |v| {
            let favs = rig.rows("watchlist");
            let stars = favs.iter().find(|r| r["is_favorites"] == true);
            let syms: Vec<&str> = stars
                .and_then(|s| s["entries"].as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e["Instrument"]["instrument"]["symbol"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            let drawings = lock(&rig.store).synced_drawings().unwrap();
            syms.contains(&"SPY")
                && syms.contains(&"QQQ")
                && syms.contains(&"NVDA")
                && drawings.is_empty()
                && v.pending == 0
                && v.phase == Phase::UpToDate
        });

        // Mid-session revocation of phone-a immediately blocks phone-a while phone-b keeps working.
        rig.host.share_phone("phone-a".into(), false);
        rig.wait("revoke phone-a", |_| !rig.host.device_job().0);
        assert_eq!(
            send("phone-a", json!({"fetch":{"format":"workspace","since":null}})),
            json!({"error":"unpaired"})
        );
        assert!(send("phone-b", json!({"fetch":{"format":"workspace","since":null}}))["listing"].is_object());
        rig.host.shutdown();
    }
}

#[test]
fn upgrading_2_0_0_profile_with_previous_folder_preserves_charts_lists_drawings_backups_and_phones() {
    let root = scratch("upgrade-200");
    let legacy_folder = root.join("OldSyncFolder");
    let backups_dir = root.join("Backups");
    std::fs::create_dir_all(&legacy_folder).unwrap();
    std::fs::create_dir_all(&backups_dir).unwrap();
    let backup_file = backups_dir.join("backup-200.sqlite");
    std::fs::write(&backup_file, b"existing-backup-bytes").unwrap();

    let profile_path = root.join("local-charts.sqlite");
    let previous = json!({
        "location": "Folder",
        "address": legacy_folder.to_string_lossy(),
        "vault": "legacy-vault"
    });
    let (mut samples, picture) = crate::sync::hub::sample::drawings();
    let drawing = samples.remove(0);
    {
        let db = Store::open(&profile_path).unwrap();
        account::enable(&db, "old-pc", "hw-old", ENVIRONMENT).unwrap();
        account::bind(&db, "old-dataset", 100).unwrap();
        db.set_setting(LEGACY_SETTING, &previous).unwrap();
        db.set_setting(PHONES_KEY, &[phone()]).unwrap();
        db.set_setting("appTheme", &"Light").unwrap();
        db.replace_documents(
            "saved_view",
            &[crate::store::sync::RawDoc(crate::sync::hub::sample::layout())],
        )
        .unwrap();
        db.replace_documents(
            "watchlist",
            &[crate::store::sync::RawDoc(json!({
                "id": 1, "name": "KeepList", "is_favorites": false,
                "entries": [{"Instrument":{"id":10,"instrument":{"source":"yahoo","symbol":"AAPL"}}}],
                "created_at_ms": 1, "updated_at_ms": 2
            }))],
        )
        .unwrap();
        db.put_asset(&picture).unwrap();
        db.put_synced_drawings(&[drawing.clone()]).unwrap();
        for (table, doc) in crate::sync::hub::sample::templates() {
            db.replace_documents(table, &[crate::store::sync::RawDoc(doc)])
                .unwrap();
        }
    }

    let store = Arc::new(Mutex::new(Store::open(&profile_path).unwrap()));
    let before_outbox = lock(&store).outbox_counts().unwrap();
    let host = SyncHost::for_app(
        store.clone(),
        None,
        None,
        backups_dir.clone(),
        Arc::new(|| {}),
    );
    host.share_phone("phone".into(), true);
    host.act(SyncAction::Enable);
    host.act(SyncAction::SyncNow);
    host.tick();

    // Zero legacy transport starts, zero storage picker prompts, zero writes to old folder.
    assert!(host.view().unavailable.is_some());
    assert!(host.view().prompt.is_none());
    assert!(!host.view().enabled);
    assert!(host.active_factory().is_none());
    assert!(lock(&host.worker).is_none());
    assert_eq!(std::fs::read_dir(&legacy_folder).unwrap().count(), 0);
    assert_eq!(std::fs::read(&backup_file).unwrap(), b"existing-backup-bytes");
    assert!(!root.join("LocalCharts-Workspace.sqlite").exists());

    let mut reply = Vec::new();
    host.exchange("phone", br#"{"fetch":{"since":null}}"#, &mut reply)
        .unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&reply).unwrap(), json!({"error":"unpaired"}));

    // 100% of existing charts, lists, drawings, assets, templates, settings, backups, outbox, and phone pairings preserved.
    {
        let db = lock(&store);
        assert_eq!(db.saved_views().len(), 1);
        assert_eq!(db.saved_views()[0].name, "Desk");
        assert_eq!(db.raw_rows("watchlist").unwrap().len(), 1);
        assert_eq!(db.synced_drawings().unwrap().len(), 1);
        assert_eq!(db.asset_ids().unwrap().len(), 1);
        assert_eq!(db.raw_rows("chart_template").unwrap().len(), 1);
        assert_eq!(db.raw_rows("drawing_template").unwrap().len(), 1);
        assert_eq!(db.setting::<String>("appTheme").as_deref(), Some("Light"));
        assert_eq!(db.setting::<Vec<Phone>>(PHONES_KEY), Some(vec![phone()]));
        assert_eq!(db.setting::<Value>(LEGACY_SETTING), Some(previous));
        assert_eq!(db.outbox_counts().unwrap(), before_outbox);
    }
    host.shutdown();
}
