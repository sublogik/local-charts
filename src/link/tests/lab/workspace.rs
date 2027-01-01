//! Only the opt-in Android loopback fixture. Use the application host with
//! an in-memory profile. Never open the installed profile or a real provider.

use super::*;
use crate::host::sync::{SyncAction, SyncHost, SyncPrompt, SyncView};
use crate::model::link::PHONES_KEY;
use crate::model::watchlist::{WatchlistEntry, WatchlistInstrument};
use crate::store::{SharedStore, Store, sync::RawDoc};
use crate::sync::engine::{core::Phase, initial::JoinMode};
use serde_json::json;
use std::path::PathBuf;

pub(super) struct Lab {
    pub host: SyncHost,
    store: SharedStore,
    root: PathBuf,
}

impl Lab {
    pub fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lc-phone-lab-{}",
            crate::store::sync::new_device_id()
        ));
        std::fs::create_dir(&root).unwrap();
        let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let host = SyncHost::for_app(
            store.clone(),
            None,
            None,
            root.join("Backups"),
            Arc::new(|| {}),
        );
        Self { host, store, root }
    }

    fn wait(&self, ready: impl FnMut(&SyncView) -> bool) -> String {
        self.wait_for(Duration::from_secs(6), ready)
    }

    fn wait_for(&self, timeout: Duration, mut ready: impl FnMut(&SyncView) -> bool) -> String {
        let start = Instant::now();
        loop {
            self.host.tick();
            let view = self.host.view();
            if ready(&view) {
                return "ok".to_owned();
            }
            if start.elapsed() > timeout || self.host.device_job().1.is_some() {
                return format!("failed in {:?}, {:?}", view.phase, self.host.device_job());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn update(&self, symbols: &[&str]) {
        let store = lock(&self.store);
        let mut lists = store.raw_rows("watchlist").unwrap();
        if !lists.iter().any(|list| list["is_favorites"] == true) {
            lists.push(json!({
                "id":0,"name":"Stars","is_favorites":true,"entries":[],"display":{},
                "created_at_ms":1,"updated_at_ms":2
            }));
        }
        let list = lists
            .iter_mut()
            .find(|list| list["is_favorites"] == true)
            .unwrap();
        let entries = list["entries"].as_array_mut().unwrap();
        entries.retain(|e| {
            symbols
                .iter()
                .any(|s| e["Instrument"]["instrument"]["symbol"] == *s)
        });
        for symbol in symbols {
            if !entries
                .iter()
                .any(|e| e["Instrument"]["instrument"]["symbol"] == *symbol)
            {
                let row = WatchlistInstrument::from_market(DataSource::Yahoo, symbol, symbol);
                entries.push(json!(WatchlistEntry::Instrument(row)));
            }
        }
        list["updated_at_ms"] = json!(crate::clock::now_ms());
        store
            .replace_documents(
                "watchlist",
                &lists.into_iter().map(RawDoc).collect::<Vec<_>>(),
            )
            .unwrap();
    }

    pub fn run(&self, command: &str, phones: &[Phone]) -> String {
        self.host.tick();
        match command {
            "allow" if !phones.is_empty() => {
                lock(&self.store).set_setting(PHONES_KEY, &phones).unwrap();
                self.update(&["SPY"]);
                for phone in phones {
                    self.host.share_phone(phone.id.clone(), true);
                    let wait = self.wait(|_| !self.host.device_job().0);
                    if wait != "ok" {
                        return wait;
                    }
                }
                let review =
                    self.wait(|v| matches!(v.prompt, Some(SyncPrompt::Join(_))) || v.joined);
                if review != "ok" {
                    return review;
                }
                if !self.host.view().joined {
                    self.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
                }
                self.wait(|v| v.phase == Phase::UpToDate && v.joined && v.pending == 0)
            }
            "edit" => {
                self.update(&["QQQ", "MSFT"]);
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "layouts" => {
                let doc = crate::sync::hub::sample::layout();
                lock(&self.store)
                    .replace_documents("saved_view", &[RawDoc(doc)])
                    .unwrap();
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "read-layouts" => {
                let store = lock(&self.store);
                let views = store.saved_views();
                let Some(view) = views.iter().find(|v| v.name == "Revised") else {
                    return "pending".into();
                };
                if view.charts.len() == 2
                    && view.charts[0].title.as_deref() == Some("Desktop title")
                    && view.charts[0].indicators.ema_period == 41
                    && view.charts[0].extended_days
                    && view.charts[1].symbol == "MSFT"
                    && view.charts[1].timeframe
                        == Some(local_charts_market_core::Timeframe::MINUTE_15)
                    && view
                        .columns
                        .as_ref()
                        .is_some_and(|groups| groups[0].chart_ids() == [58])
                {
                    format!(
                        "{}|{}",
                        views.len(),
                        views.iter().any(|v| v.name == "Phone layout")
                    )
                } else {
                    "pending".into()
                }
            }
            "read-layouts-summary" => {
                let store = lock(&self.store);
                let mut views = store.saved_views();
                views.sort_by_key(|v| v.id);
                views
                    .into_iter()
                    .map(|v| {
                        let charts = v
                            .charts
                            .iter()
                            .map(|c| {
                                format!(
                                    "{}:{}:{}:{}:{}",
                                    c.id,
                                    c.symbol,
                                    c.timeframe.map(|t| t.to_string()).unwrap_or_default(),
                                    c.title.as_deref().unwrap_or(""),
                                    c.indicators.ema_period
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(",");
                        format!("{}={}[{}]", v.id, v.name, charts)
                    })
                    .collect::<Vec<_>>()
                    .join(";")
            }
            "settings" => {
                {
                    let store = lock(&self.store);
                    for (name, doc) in crate::sync::hub::sample::settings() {
                        store.set_setting(name, &doc).unwrap();
                    }
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "read-settings" => {
                let store = lock(&self.store);
                let current = |key| store.setting::<serde_json::Value>(key).unwrap_or_default();
                let picture = current("snapshot.prefs");
                if current("drawing.favorites") == json!(["Note"])
                    && current("appTheme") == "Dark"
                    && current("timeframePicker.favorites") == json!(["5m", "15m"])
                    && current("watchlist.flags") == json!({"YAHOO:SPY":"Green"})
                    && picture["scale"] == "X2"
                    && picture["host"] == "private"
                    && picture["include_trading"] == true
                {
                    "ok".into()
                } else {
                    "pending".into()
                }
            }
            "timeframes" => {
                {
                    let store = lock(&self.store);
                    store
                        .set_setting(
                            crate::store::timeframe_picker::PINNED_KEY,
                            &["22m", "5D"].map(str::to_owned),
                        )
                        .unwrap();
                    store
                        .set_setting(
                            crate::store::timeframe_picker::FAVORITES_KEY,
                            &[
                                "30s", "1m", "2m", "3m", "5m", "10m", "22m", "30m", "1h", "4h",
                                "6h", "1D", "1Y",
                            ]
                            .map(str::to_owned),
                        )
                        .unwrap();
                    store
                        .set_setting(
                            crate::store::timeframe_picker::HIDDEN_KEY,
                            &["15m", "12h"].map(str::to_owned),
                        )
                        .unwrap();
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "edit-timeframes" => {
                {
                    use crate::store::timeframe_picker::TimeframeEdit;
                    use local_charts_market_core::{TimeUnit, Timeframe};
                    let store = lock(&self.store);
                    store
                        .edit_timeframes(TimeframeEdit::ToggleFavorite(Timeframe::WEEK_1))
                        .unwrap();
                    store
                        .edit_timeframes(TimeframeEdit::ToggleFavorite(
                            Timeframe::new(45, TimeUnit::Minute).unwrap(),
                        ))
                        .unwrap();
                    store
                        .edit_timeframes(TimeframeEdit::ToggleFavorite(Timeframe::MINUTE_1))
                        .unwrap();
                    store
                        .edit_timeframes(TimeframeEdit::Remove(Timeframe::HOUR_2))
                        .unwrap();
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "read-timeframes" => {
                let store = lock(&self.store);
                let list = |key| {
                    store
                        .setting::<Vec<String>>(key)
                        .unwrap_or_default()
                        .join(",")
                };
                format!(
                    "{}|{}|{}",
                    list(crate::store::timeframe_picker::PINNED_KEY),
                    list(crate::store::timeframe_picker::FAVORITES_KEY),
                    list(crate::store::timeframe_picker::HIDDEN_KEY)
                )
            }
            "templates" => {
                {
                    let store = lock(&self.store);
                    for (table, value) in crate::sync::hub::sample::templates() {
                        store.replace_documents(table, &[RawDoc(value)]).unwrap();
                    }
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "read-templates" => {
                let store = lock(&self.store);
                [
                    "chart_template",
                    "drawing_template",
                    "app_theme",
                    "editor_theme",
                ]
                .into_iter()
                .filter_map(|table| {
                    store
                        .raw_rows(table)
                        .unwrap()
                        .first()
                        .and_then(|row| row["name"].as_str())
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>()
                .join(",")
            }
            "read-templates-all" => {
                let store = lock(&self.store);
                let mut out = Vec::new();
                for table in [
                    "chart_template",
                    "drawing_template",
                    "app_theme",
                    "editor_theme",
                ] {
                    let mut rows = store.raw_rows(table).unwrap();
                    rows.sort_by_key(|row| row["id"].as_u64().unwrap_or(0));
                    for row in rows {
                        let id = row["id"].as_u64().unwrap_or(0);
                        let name = row["name"].as_str().unwrap_or("");
                        let extra = match table {
                            "chart_template" => format!(
                                "{}:{}:{}",
                                row["description"].as_str().unwrap_or(""),
                                row["appearance"]["style"]["chart_type"]
                                    .as_str()
                                    .unwrap_or(""),
                                row["appearance"]["canvas"]["horizontal_grid"]["visible"]
                                    .as_bool()
                                    .unwrap_or(true)
                            ),
                            "drawing_template" => format!(
                                "{}:{}",
                                row["tool"].as_str().unwrap_or(""),
                                row["text"].as_str().unwrap_or("")
                            ),
                            _ => row["base"].as_str().unwrap_or("").to_owned(),
                        };
                        out.push(format!("{table}:{id}:{name}:{extra}"));
                    }
                }
                out.join(";")
            }
            "read-prefs-all" => {
                let store = lock(&self.store);
                let app_theme = store
                    .setting::<String>("appTheme")
                    .unwrap_or_default();
                let default_tpl = store
                    .setting::<u64>("chart.defaultTemplate")
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let draw_favs = store
                    .setting::<Vec<String>>("drawing.favorites")
                    .unwrap_or_default()
                    .join(",");
                let ind_favs = store
                    .setting::<Vec<String>>("indicatorPicker.favorites")
                    .unwrap_or_default()
                    .join(",");
                let snap = store
                    .setting::<serde_json::Value>("snapshot.prefs")
                    .unwrap_or_default();
                format!(
                    "{app_theme}|{default_tpl}|{draw_favs}|{ind_favs}|{}|{}",
                    snap["host"].as_str().unwrap_or(""),
                    snap["include_trading"].as_bool().unwrap_or(false)
                )
            }
            "edit-favs-pc" => {
                {
                    let store = lock(&self.store);
                    let mut tools = store
                        .setting::<Vec<String>>("drawing.favorites")
                        .unwrap_or_default();
                    if !tools.iter().any(|t| t == "FibRetracement") {
                        tools.push("FibRetracement".into());
                    }
                    store.set_setting("drawing.favorites", &tools).unwrap();
                    let mut inds = store
                        .setting::<Vec<String>>("indicatorPicker.favorites")
                        .unwrap_or_default();
                    if !inds.iter().any(|i| i == "native:bollinger") {
                        inds.push("native:bollinger".into());
                    }
                    store
                        .set_setting("indicatorPicker.favorites", &inds)
                        .unwrap();
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "theme-dark" | "theme-light" => {
                let value = if command == "theme-dark" { "Dark" } else { "Light" };
                lock(&self.store).set_setting("appTheme", &value).unwrap();
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "clear-default-template" => {
                lock(&self.store)
                    .remove_setting("chart.defaultTemplate")
                    .unwrap();
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "private-indicator-fav" => {
                lock(&self.store)
                    .set_setting(
                        "indicatorPicker.favorites",
                        &["bundled:rsi", "script:private"].map(str::to_owned),
                    )
                    .unwrap();
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "cat-prefs-off" | "cat-prefs-on" | "cat-templates-off" | "cat-templates-on" => {
                use crate::sync::record::policy::Category;
                let (cat, on) = match command {
                    "cat-prefs-off" => (Category::Preferences, false),
                    "cat-prefs-on" => (Category::Preferences, true),
                    "cat-templates-off" => (Category::Templates, false),
                    _ => (Category::Templates, true),
                };
                self.host.act(SyncAction::SetCategory(cat, on));
                self.host.tick();
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "large" | "shrink" => {
                use crate::model::drawings::synced::FIRST_ID;
                const N: usize = 12 * 86;
                let ids = (0..N).map(|i| FIRST_ID + 2000 + i as u64);
                if command == "large" {
                    let (samples, picture) = crate::sync::hub::sample::drawings();
                    assert_eq!(samples.len(), 86);
                    let rows = ids
                        .enumerate()
                        .map(|(i, id)| {
                            let mut row = samples[i % samples.len()].clone().with_id(id);
                            row.market = format!("YAHOO:LAB{}", i / samples.len());
                            row
                        })
                        .collect::<Vec<_>>();
                    let store = lock(&self.store);
                    store.put_asset(&picture).unwrap();
                    store.put_synced_drawings(&rows).unwrap();
                } else {
                    lock(&self.store)
                        .remove_synced_drawings(&ids.skip(86).collect::<Vec<_>>())
                        .unwrap();
                }
                self.host.act(SyncAction::SyncNow);
                let timeout = Duration::from_secs(25);
                let done = self.wait_for(timeout, |v| {
                    v.held > 0 || (v.phase == Phase::UpToDate && v.pending == 0)
                });
                if done == "ok" && self.host.view().held > 0 {
                    assert_eq!(command, "shrink");
                    self.host.act(SyncAction::ConfirmHeldDeletes);
                    return self.wait_for(timeout, |v| {
                        v.held == 0 && v.phase == Phase::UpToDate && v.pending == 0
                    });
                }
                done
            }
            // An offer is not an acknowledgement. Drive ordinary desktop
            // refreshes until the engine has applied the last change, saved
            // its checkpoint and reported that checkpoint on the next poll.
            "settle" => {
                let db = rusqlite::Connection::open_with_flags(
                    self.root.join("LocalCharts-Workspace.sqlite"),
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )
                .unwrap();
                // A checkpoint-only poll need not change the timestamp in
                // the UI. Observe both durable cursors and reclamation itself.
                let mut last = None::<Instant>;
                self.wait(|v| {
                    let settled: bool = db
                        .query_row(
                            "SELECT (SELECT count(*) FROM hub_peer) >= 2
                                AND (SELECT min(ack) FROM hub_peer) = head
                                AND NOT EXISTS (SELECT 1 FROM hub_record WHERE deleted IS NOT NULL)
                             FROM hub_state",
                            [],
                            |r| r.get(0),
                        )
                        .unwrap();
                    if !settled && last.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
                        self.host.act(SyncAction::SyncNow);
                        last = Some(Instant::now());
                    }
                    settled && v.phase == Phase::UpToDate && v.pending == 0
                })
            }
            "bytes" => {
                let bytes = |suffix: &str| {
                    std::fs::metadata(
                        self.root
                            .join(format!("LocalCharts-Workspace.sqlite{suffix}")),
                    )
                    .map_or(0, |f| f.len())
                };
                let side: u64 = [
                    "-wal",
                    "-shm",
                    "-journal",
                    ".hub-receipt",
                    ".hub-receipt-wal",
                    ".hub-receipt-shm",
                    ".hub-receipt-journal",
                ]
                .into_iter()
                .map(bytes)
                .sum();
                format!("{} {}", bytes(""), side)
            }
            "bytes-full" => {
                fn dir_bytes(path: &std::path::Path) -> u64 {
                    std::fs::read_dir(path)
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| {
                            let p = entry.path();
                            if p.is_dir() {
                                dir_bytes(&p)
                            } else {
                                entry.metadata().map_or(0, |m| m.len())
                            }
                        })
                        .sum()
                }
                let bytes = |suffix: &str| {
                    std::fs::metadata(
                        self.root
                            .join(format!("LocalCharts-Workspace.sqlite{suffix}")),
                    )
                    .map_or(0, |f| f.len())
                };
                let main = bytes("");
                let side: u64 = [
                    "-wal",
                    "-shm",
                    "-journal",
                    ".hub-receipt",
                    ".hub-receipt-wal",
                    ".hub-receipt-shm",
                    ".hub-receipt-journal",
                ]
                .into_iter()
                .map(bytes)
                .sum();
                let backups = dir_bytes(&self.root.join("Backups"));
                let total = dir_bytes(&self.root);
                let temp = total.saturating_sub(main + side + backups);
                format!("{main} {side} {backups} {temp}")
            }
            "drawings" => {
                let (examples, picture) = crate::sync::hub::sample::drawings();
                {
                    let store = lock(&self.store);
                    store.put_asset(&picture).unwrap();
                    store.put_synced_drawings(&examples).unwrap();
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "read-drawings" => {
                let store = lock(&self.store);
                let mut rows = store.synced_drawings().unwrap();
                rows.sort_by_key(|row| row.z);
                let notes = rows
                    .iter()
                    .filter(|row| row.drawing.tool() == Some(crate::model::Tool::Note))
                    .map(|row| row.drawing.text())
                    .collect::<Vec<_>>();
                format!(
                    "{}|{}|{}",
                    rows.len(),
                    store.asset_ids().unwrap().len(),
                    notes.join(",")
                )
            }
            "read-drawings-market" => {
                let store = lock(&self.store);
                let mut rows = store.synced_drawings().unwrap();
                rows.sort_by_key(|row| (row.z, row.id));
                rows.into_iter()
                    .map(|row| {
                        let scope = match row.scope {
                            crate::model::drawings::synced::Scope::Global => "global".to_owned(),
                            crate::model::drawings::synced::Scope::Layout(id) => format!("layout:{id}"),
                        };
                        let tool = row
                            .drawing
                            .tool()
                            .map(|t| format!("{t:?}"))
                            .unwrap_or_else(|| "Unknown".to_owned());
                        let price = match &row.drawing {
                            crate::model::Drawing::Shape { geometry, .. } => {
                                serde_json::to_value(geometry)
                                    .ok()
                                    .and_then(|v| {
                                        v.as_object()
                                            .and_then(|m| m.values().next())
                                            .and_then(|b| b.get("at").or_else(|| b.get("a")))
                                            .and_then(|a| a.get("price"))
                                            .and_then(|p| p.as_f64())
                                    })
                                    .map(|p| format!("{p:.2}"))
                                    .unwrap_or_default()
                            }
                            _ => String::new(),
                        };
                        format!(
                            "{}|{}|{}|{}|{}|{}|{}|{}",
                            row.id,
                            row.market,
                            scope,
                            tool,
                            if row.drawing.locked() { 1 } else { 0 },
                            if row.drawing.hidden() { 1 } else { 0 },
                            price,
                            row.drawing.text().replace('\n', "\\n").replace('|', "/")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(";")
            }
            "list" | "extend" | "drop-list" => {
                {
                    let store = lock(&self.store);
                    let mut lists = store.raw_rows("watchlist").unwrap();
                    if command == "drop-list" {
                        lists.retain(|list| list["id"] != 844);
                    } else {
                        if command == "list" {
                            lists.push(json!({"id":844, "name":"Research", "is_favorites":false,
                                "entries":[{"Section":{"id":901,"title":"Stocks"}}],
                                "display":{}, "created_at_ms":1, "updated_at_ms":2}));
                        }
                        let item = lists.iter_mut().find(|row| row["id"] == 844).unwrap();
                        let symbol = if command == "list" { "AMD" } else { "NVDA" };
                        let row =
                            WatchlistInstrument::from_market(DataSource::Yahoo, symbol, symbol);
                        item["entries"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(WatchlistEntry::Instrument(row)));
                        item["updated_at_ms"] = json!(crate::clock::now_ms());
                    }
                    store
                        .replace_documents(
                            "watchlist",
                            &lists.into_iter().map(RawDoc).collect::<Vec<_>>(),
                        )
                        .unwrap();
                }
                self.host.act(SyncAction::SyncNow);
                self.wait(|v| v.phase == Phase::UpToDate && v.pending == 0)
            }
            "read-list" => {
                let lists = lock(&self.store).raw_rows("watchlist").unwrap();
                let Some(item) = lists.iter().find(|row| row["id"] == 844) else {
                    return "absent".into();
                };
                let mut summary = vec![item["name"].as_str().unwrap()];
                for entry in item["entries"].as_array().unwrap() {
                    summary.push(
                        entry["Section"]["title"]
                            .as_str()
                            .or_else(|| entry["Instrument"]["instrument"]["symbol"].as_str())
                            .unwrap(),
                    );
                }
                summary.join(",")
            }
            "pause" | "resume" => {
                let on = command == "resume";
                self.host.act(if on {
                    SyncAction::Enable
                } else {
                    SyncAction::Disable
                });
                self.wait(|v| v.enabled == on)
            }
            "revoke" if !phones.is_empty() => {
                self.host.share_phone(phones[0].id.clone(), false);
                self.wait(|_| !self.host.device_job().0)
            }
            "revoke-last" if !phones.is_empty() => {
                self.host.share_phone(phones.last().unwrap().id.clone(), false);
                self.wait(|_| !self.host.device_job().0)
            }
            "stars" => {
                let lists = lock(&self.store).raw_rows("watchlist").unwrap();
                let mut symbols = Vec::new();
                for item in lists.iter().filter(|list| list["is_favorites"] == true) {
                    for entry in item["entries"].as_array().unwrap() {
                        if let Some(symbol) = entry["Instrument"]["instrument"]["symbol"].as_str() {
                            symbols.push(symbol);
                        }
                    }
                }
                symbols.sort_unstable();
                symbols.join(",")
            }
            _ => "unknown".into(),
        }
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.host.shutdown();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
