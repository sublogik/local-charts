use super::LocalChartsApp;
use super::panels;
use super::tabs::{TabContent, TabState};
use crate::i18n::{join_list, tr};
use crate::model::panel::record::{self, TabPanels};
use crate::model::tab::desktop::{self, Desktop};
use crate::store::revision::Revision;
use crate::store::{SharedStore, Store};
use crate::ui::account::Page;
use crate::workspace::{PersistedWorkspace, UnsavedLayout};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PersistedSpecialTabKind {
    Portfolio,
    Pine,
    Screener,
    Positions,
    Orders,
    Trades,
    Balances,
    News,
}

impl PersistedSpecialTabKind {
    const fn of(page: Page) -> Self {
        match page {
            Page::Positions => Self::Positions,
            Page::Orders => Self::Orders,
            Page::Trades => Self::Trades,
            Page::Balances => Self::Balances,
        }
    }

    /// The account page it is, for the kinds that are one.
    pub(super) const fn account_page(self) -> Option<Page> {
        match self {
            Self::Positions => Some(Page::Positions),
            Self::Orders => Some(Page::Orders),
            Self::Trades => Some(Page::Trades),
            Self::Balances => Some(Page::Balances),
            Self::Portfolio | Self::Pine | Self::Screener | Self::News => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct PersistedSpecialTab {
    pub(super) id: u64,
    pub(super) kind: PersistedSpecialTabKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) editor: Option<crate::pine_studio::Document>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) news: Option<crate::host::news::Saved>,
}

impl PersistedSpecialTab {
    const fn new(id: u64, kind: PersistedSpecialTabKind) -> Self {
        Self {
            id,
            kind,
            editor: None,
            news: None,
        }
    }
}

/// Untagged keeps every existing chart-tab row byte-compatible. Special tabs have a required
/// `kind`, so they cannot be mistaken for the older `PersistedWorkspace` shape.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(super) enum PersistedTab {
    Chart(Box<PersistedWorkspace>),
    Special(PersistedSpecialTab),
    /// A tab with panels, stacked contents or linked slots. Versions without them read it as
    /// `Unknown`, and so keep it.
    Panels(PanelTab),
    /// Last, so a row this version reads never lands here.
    Unknown(UnknownTab),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum PanelTabKind {
    #[serde(rename = "panels")]
    Panels,
}

/// The charts are under `workspace`, not beside the id: a row with `charts` of its own would be
/// read, and written back without its panels, by versions that know charts alone.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct PanelTab {
    id: u64,
    kind: PanelTabKind,
    #[serde(deserialize_with = "known_version")]
    version: u32,
    workspace: Box<PersistedWorkspace>,
    #[serde(flatten)]
    panels: TabPanels,
}

/// A row of a newer version is not half read: it stays as it is.
fn known_version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version > record::VERSION {
        return Err(serde::de::Error::custom("written by a newer version"));
    }
    Ok(version)
}

/// A row as it goes to the table: as this version writes it, or with what a newer version of the
/// app said in it that this one does not know.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Row {
    Known(PersistedTab),
    // Only an output representation. Stored rows must decode as real tabs.
    #[serde(skip_deserializing)]
    Carried(serde_json::Value),
}

impl crate::store::Document for Row {
    fn document_id(&self) -> String {
        match self {
            Self::Known(tab) => tab.document_id(),
            Self::Carried(row) => row["id"].to_string(),
        }
    }
}

/// Check under the write lock, even when the last panel has just closed. An
/// unreadable tab is safe to write back only if we kept exactly that row.
fn check_stored_tabs(store: &Store, kept: &[PersistedTab]) -> rusqlite::Result<()> {
    for (key, old) in store.stored_tabs::<PersistedTab>()? {
        let retained = kept.iter().find(|tab| tab.id() == old.id());
        if key != old.id().to_string()
            || ((matches!(old, PersistedTab::Unknown(_)) || retained.is_some())
                && retained != Some(&old))
        {
            return Err(rusqlite::Error::ToSqlConversionFailure(
                tr!("{name} changed outside the app", name = tr!("Tabs")).into(),
            ));
        }
    }
    Ok(())
}

/// The rows of `tabs`, with the unknown parts of those `stored` holds kept.
fn rows(tabs: &[PersistedTab], stored: &[serde_json::Value]) -> Vec<Row> {
    tabs.iter()
        .map(|tab| {
            let PersistedTab::Panels(panels) = tab else {
                return Row::Known(tab.clone());
            };
            let old = stored
                .iter()
                .find(|row| row.get("id").and_then(serde_json::Value::as_u64) == Some(panels.id));
            let known = old
                .and_then(|row| PanelTab::deserialize(row).ok())
                .and_then(|row| serde_json::to_value(row).ok());
            match (old, known, serde_json::to_value(tab)) {
                (Some(old), Some(known), Ok(mut new)) => {
                    record::carry_unknown(old, &known, &mut new);
                    Row::Carried(new)
                }
                _ => Row::Known(tab.clone()),
            }
        })
        .collect()
}

/// A row another (newer) DegenView version wrote that this one cannot read. Kept verbatim, so
/// that version still finds it, instead of failing every save.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct UnknownTab {
    pub(super) id: u64,
    #[serde(flatten)]
    pub(super) rest: serde_json::Map<String, serde_json::Value>,
}

impl PersistedTab {
    /// The row of a chart tab: the one there always was, unless there is more to it than charts.
    pub(super) fn of(mut workspace: PersistedWorkspace) -> Self {
        match workspace.panels.take() {
            None => Self::Chart(Box::new(workspace)),
            Some(panels) => Self::Panels(PanelTab {
                id: workspace.id,
                kind: PanelTabKind::Panels,
                version: record::VERSION,
                workspace: Box::new(workspace),
                panels,
            }),
        }
    }

    pub(super) fn id(&self) -> u64 {
        match self {
            Self::Chart(workspace) => workspace.id,
            Self::Special(tab) => tab.id,
            Self::Panels(tab) => tab.id,
            Self::Unknown(tab) => tab.id,
        }
    }

    fn is_screener(&self) -> bool {
        matches!(self, Self::Special(tab) if tab.kind == PersistedSpecialTabKind::Screener)
    }
}

/// Whether the screener's own tab is among the saved ones. The app has one screener, so a second
/// row of it, which only a damaged or merged profile holds, is dropped.
pub(super) fn keep_one_screener(tabs: &mut Vec<PersistedTab>) -> bool {
    let mut found = false;
    tabs.retain(|tab| !(tab.is_screener() && std::mem::replace(&mut found, true)));
    found
}

/// The id the next new tab gets: above the saved counter and above every kept row, so a new tab
/// never shares a document id with a row this version cannot read.
pub(super) fn next_tab_id(saved_next_id: u64, kept: &[PersistedTab]) -> u64 {
    kept.iter()
        .map(|tab| tab.id().saturating_add(1))
        .fold(saved_next_id.max(2), u64::max)
}

impl PanelTab {
    pub(super) fn into_workspace(self) -> PersistedWorkspace {
        PersistedWorkspace {
            id: self.id,
            panels: Some(self.panels),
            ..*self.workspace
        }
    }
}

impl crate::store::Document for PersistedTab {
    fn document_id(&self) -> String {
        self.id().to_string()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct PersistedSession {
    pub(super) next_id: u64,
    pub(super) tabs: Vec<PersistedTab>,
    #[serde(default)]
    pub(super) desktop: Desktop,
}

impl PersistedSession {
    fn has_panels(&self) -> bool {
        self.tabs
            .iter()
            .any(|tab| matches!(tab, PersistedTab::Panels(_)))
    }
}

#[derive(Default)]
struct SaveFailure {
    message: Option<String>,
    dismissed: bool,
    exit: Option<ExitQuestion>,
}

/// What a quit that could not save everything asks about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ExitQuestion {
    /// The session was not written: the open tabs come back as they were before.
    Tabs,
    /// The session was, but not these layouts with Autosave on. Their tabs keep the edits.
    Layouts(Vec<UnsavedLayout>),
}

impl ExitQuestion {
    /// The title and the message.
    pub(super) fn words(&self) -> (String, String) {
        match self {
            Self::Tabs => (
                tr!("Couldn\u{2019}t Save Open Tabs").to_owned(),
                tr!(
                    "Your latest changes may be missing when you reopen Local Charts. Cancel to keep working and retry the save."
                )
                .to_owned(),
            ),
            Self::Layouts(layouts) => {
                let mut names: Vec<&str> = Vec::new();
                for layout in layouts {
                    if !names.contains(&layout.name.as_str()) {
                        names.push(&layout.name);
                    }
                }
                let error = layouts.first().map_or("", |layout| &layout.error);
                (
                    tr!("Couldn’t save “{layout}”", layout = join_list(&names)),
                    tr!(
                        "The saved layout does not have your latest changes. The open tab keeps them for when you reopen Local Charts. Cancel to keep working.\n\n{error}",
                        error = error
                    ),
                )
            }
        }
    }
}

/// Why the session could not be saved last time, if it could not; the focused window shows it
/// until it is dismissed. A different failure shows again. Cheap to clone; each window callback
/// holds one.
#[derive(Clone, Default)]
pub(super) struct SessionSaveError(Arc<Mutex<SaveFailure>>);

impl SessionSaveError {
    pub(super) fn confirm_exit(&self, question: ExitQuestion) {
        if let Ok(mut failure) = self.0.lock() {
            failure.dismissed = false;
            failure.exit = Some(question);
        }
    }

    pub(super) fn exit_pending(&self) -> Option<ExitQuestion> {
        self.0.lock().ok()?.exit.clone()
    }

    /// The failure to show: none once dismissed.
    pub(super) fn visible_message(&self) -> Option<String> {
        let failure = self.0.lock().ok()?;
        failure.message.clone().filter(|_| !failure.dismissed)
    }

    pub(super) fn dismiss(&self) {
        if let Ok(mut failure) = self.0.lock() {
            failure.dismissed = true;
            failure.exit = None;
        }
    }

    fn set(&self, message: Option<String>) {
        if let Ok(mut failure) = self.0.lock() {
            if message != failure.message {
                failure.dismissed = false;
            }
            failure.message = message;
        }
    }
}

/// The saved session: when it was last written, what was written (so an unchanged one is not
/// written again), and why the last write failed.
pub(super) struct SessionState {
    error: SessionSaveError,
    last_saved_at: Instant,
    last_saved: Option<PersistedSession>,
    tab_revision: Option<Revision>,
    /// The rows found at launch that this version cannot read, written back after the open tabs.
    kept: Vec<PersistedTab>,
}

impl SessionState {
    pub(super) fn new(kept: Vec<PersistedTab>) -> Self {
        Self {
            error: SessionSaveError::default(),
            last_saved_at: Instant::now(),
            last_saved: None,
            tab_revision: None,
            kept,
        }
    }

    pub(super) fn error(&self) -> &SessionSaveError {
        &self.error
    }

    /// Ten seconds have passed since the last save.
    pub(super) fn is_due(&self) -> bool {
        self.last_saved_at.elapsed() >= Duration::from_secs(10)
            && self.error.exit_pending().is_none()
    }

    /// Writes `session` unless it is the one written last, and remembers why that failed if it
    /// did. A session that could not be read from the tabs is such a failure too.
    fn save(&mut self, store: &SharedStore, session: Result<PersistedSession, String>) -> bool {
        let kept = &self.kept;
        let session = session.map(|mut session| {
            session.tabs.extend(kept.iter().cloned());
            session
        });
        let result = session.and_then(|session| {
            if self.last_saved.as_ref() == Some(&session) {
                return Ok(session);
            }
            let revision = self.tab_revision;
            self.tab_revision =
                store
                    .lock()
                    .map_err(|error| error.to_string())
                    .and_then(|store| {
                        // A failed write must leave the previous tabs, order and
                        // positions together. Focus changes need no chart rewrites.
                        let previous = self.last_saved.as_ref();
                        store
                            .in_transaction(|| -> rusqlite::Result<Option<Revision>> {
                                if revision.is_none() || revision != store.tab_revision() {
                                    check_stored_tabs(&store, kept)?;
                                }
                                if previous.is_none_or(|last| last.tabs != session.tabs) {
                                    if session.has_panels() {
                                        let stored = store.documents_strict("tab")?;
                                        let rows = rows(&session.tabs, &stored);
                                        store.replace_documents("tab", &rows)?;
                                    } else {
                                        store.replace_documents("tab", &session.tabs)?;
                                    }
                                }
                                if previous.is_none_or(|last| last.next_id != session.next_id) {
                                    store.set_setting("session.next_id", &session.next_id)?;
                                }
                                let moved =
                                    previous.is_none_or(|last| last.desktop != session.desktop);
                                if moved {
                                    store.set_setting(desktop::KEY, &session.desktop)?;
                                }
                                // Whenever a tab may have become one with panels.
                                if session.has_panels()
                                    && (moved
                                        || previous.is_none_or(|last| last.tabs != session.tabs))
                                {
                                    panels::save_desktop(&store, &session.desktop, kept)?;
                                }
                                Ok(store.tab_revision())
                            })
                            .map_err(|error| error.to_string())
                    })?;
            Ok(session)
        });
        self.error.set(result.as_ref().err().cloned());
        let success = result.is_ok();
        if let Ok(session) = result {
            self.last_saved = Some(session);
        }
        self.last_saved_at = Instant::now();
        success
    }
}

/// What the open tabs save as: each tab's content in window order, then strip order, so a restore
/// lays them out in the order they were in.
fn persisted_session(tabs: &TabState) -> Result<PersistedSession, String> {
    let mut tabs_in_order = Vec::new();
    for tab in tabs.in_window_order() {
        let content = tab.content.lock().map_err(|error| error.to_string())?;
        let persisted = match &*content {
            TabContent::Chart(workspace) => Some(PersistedTab::of(workspace.persisted())),
            TabContent::Portfolio(portfolio) => Some(PersistedTab::Special(
                PersistedSpecialTab::new(portfolio.id(), PersistedSpecialTabKind::Portfolio),
            )),
            TabContent::Screener(tab) => Some(PersistedTab::Special(PersistedSpecialTab::new(
                tab.id(),
                PersistedSpecialTabKind::Screener,
            ))),
            TabContent::Account(tab) => Some(PersistedTab::Special(PersistedSpecialTab::new(
                tab.id(),
                PersistedSpecialTabKind::of(tab.page()),
            ))),
            TabContent::News(tab) => Some(PersistedTab::Special(PersistedSpecialTab {
                news: Some(tab.saved()),
                ..PersistedSpecialTab::new(tab.id(), PersistedSpecialTabKind::News)
            })),
            TabContent::Pine(pine) => Some(PersistedTab::Special(PersistedSpecialTab {
                editor: Some(pine.document()),
                ..PersistedSpecialTab::new(pine.id(), PersistedSpecialTabKind::Pine)
            })),
            // Detached side panels are transient like their docked sidebar state.
            TabContent::SidePanel(_) => None,
        };
        if let Some(persisted) = persisted {
            tabs_in_order.push(persisted);
        }
    }
    let mut desktop = tabs.windows().desktop();
    desktop.reconcile(tabs_in_order.iter().map(PersistedTab::id));
    Ok(PersistedSession {
        next_id: tabs.next_id(),
        tabs: tabs_in_order,
        desktop,
    })
}

impl LocalChartsApp {
    pub(super) fn save_session(&mut self) -> bool {
        self.session
            .save(&self.store, persisted_session(&self.tabs))
    }
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod desktop_tests;

#[cfg(test)]
#[path = "panel_tests.rs"]
mod panel_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use serde_json::json;

    fn decode(row: serde_json::Value) -> PersistedTab {
        serde_json::from_value(row).expect("a tab row")
    }

    fn unknown(row: serde_json::Value) -> PersistedTab {
        let tab = decode(row);
        assert!(matches!(tab, PersistedTab::Unknown(_)), "{tab:?}");
        tab
    }

    fn portfolio(id: u64) -> PersistedTab {
        PersistedTab::Special(PersistedSpecialTab::new(
            id,
            PersistedSpecialTabKind::Portfolio,
        ))
    }

    #[test]
    fn a_row_from_a_newer_version_is_kept_verbatim() {
        for row in [
            json!({ "id": 4, "kind": "journal" }),
            json!({ "id": 5, "kind": "journal", "page": "stats", "filters": { "tags": ["a"] } }),
        ] {
            let tab = unknown(row.clone());
            assert_eq!(serde_json::to_value(&tab).unwrap(), row);
        }
    }

    #[test]
    fn each_account_page_comes_back_as_itself() {
        for page in Page::ALL {
            let kind = PersistedSpecialTabKind::of(page);
            let row = serde_json::to_value(kind).unwrap();
            let read: PersistedSpecialTabKind = serde_json::from_value(row).unwrap();
            assert_eq!(read.account_page(), Some(page));
        }
        assert_eq!(PersistedSpecialTabKind::Portfolio.account_page(), None);
    }

    #[test]
    fn rows_this_version_reads_are_never_unknown() {
        let chart = decode(json!({
            "id": 2, "timeframe": "Hour", "watchlist_visible": true,
            "charts": [], "columns": [], "focused": null
        }));
        assert!(matches!(chart, PersistedTab::Chart(_)));
        assert_eq!(
            decode(json!({ "id": 9, "kind": "portfolio" })),
            portfolio(9)
        );
        assert_eq!(
            decode(json!({ "id": 3, "kind": "pine" })),
            PersistedTab::Special(PersistedSpecialTab::new(3, PersistedSpecialTabKind::Pine))
        );
    }

    /// What version 1.10 meets in a session saved with News open. It has no name for the kind, so
    /// the row is one from a newer version: it needs a number in `id` and nothing else.
    #[test]
    fn a_news_tab_is_a_row_an_older_version_keeps() {
        let news = PersistedTab::Special(PersistedSpecialTab {
            news: Some(Default::default()),
            ..PersistedSpecialTab::new(12, PersistedSpecialTabKind::News)
        });
        let row = serde_json::to_value(&news).unwrap();
        assert_eq!(row["kind"], "news");
        let kept: UnknownTab = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(kept.id, 12);
        assert!(
            serde_json::from_value::<PersistedWorkspace>(row.clone()).is_err(),
            "never read as a chart tab"
        );
        let written = serde_json::to_value(&kept).unwrap();
        assert_eq!(written, row);
        assert_eq!(decode(written), news, "and this version finds it again");
        // Without its choices, or with one from a later version, it is still a News tab.
        for row in [
            json!({ "id": 3, "kind": "news" }),
            json!({ "id": 3, "kind": "news", "news": { "scope": "market", "later": 1 } }),
        ] {
            assert!(matches!(decode(row), PersistedTab::Special(tab)
                if tab.kind == PersistedSpecialTabKind::News));
        }
    }

    #[test]
    fn a_new_tab_never_takes_a_kept_rows_id() {
        let kept = [unknown(json!({ "id": 4, "kind": "journal" }))];
        assert_eq!(next_tab_id(3, &kept), 5);
        assert_eq!(next_tab_id(9, &kept), 9);
        assert_eq!(next_tab_id(0, &[]), 2);
    }

    #[test]
    fn an_unchanged_tab_keeps_its_unrestricted_studies_when_its_layout_gains_filters() {
        use crate::model::indicators::intervals::{Intervals, Rule};
        use crate::model::pine::instance::PineInstance;
        use crate::model::{BuiltIn, IndicatorConfig, SavedView};
        use local_charts_market_core::{DataSource, Timeframe};

        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let mut config = IndicatorConfig::default();
        BuiltIn::Ema.set_applied(&mut config, true);
        let copy = PineInstance::new(1, None, "Example", "plot(close)");
        let mut layout: SavedView = serde_json::from_value(json!({
            "id": 1, "name": "Base", "created_at_ms": 1, "timeframe": Timeframe::HOUR_1,
            "charts": [{"id": 3, "source": DataSource::Binance, "symbol": "BTCUSDT",
                "y_zoom": 1.0, "indicators": config, "pine_instances": [copy]}]
        }))
        .unwrap();
        let write = |view| store.lock().unwrap().replace_saved_views(&[view]).unwrap();
        write(layout.clone());
        let tab = decode(json!({
            "id": 2, "active_view": 1, "timeframe": Timeframe::HOUR_1,
            "watchlist_visible": false, "charts": layout.charts, "columns": []
        }));
        assert!(matches!(tab, PersistedTab::Chart(_)));
        let session = PersistedSession {
            next_id: 3,
            tabs: vec![tab],
            desktop: Desktop::default(),
        };
        let mut state = SessionState::new(Vec::new());
        assert!(state.save(&store, Ok(session.clone())));

        let rule = Rule {
            intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
            link: None,
        };
        let chart = &mut layout.charts[0];
        BuiltIn::Ema.set_rule(&mut chart.indicators, rule.clone());
        chart.pine_instances[0].set_rule(rule);
        write(layout);
        let stamp = store.lock().unwrap().change_stamp();
        assert!(state.save(&store, Ok(session)));
        let store = store.lock().unwrap();
        assert_eq!(store.change_stamp(), stamp, "an idle session stays idle");
        let rows = store.documents_strict::<PersistedTab>("tab").unwrap();
        let PersistedTab::Chart(tab) = &rows[0] else {
            panic!("missing chart tab");
        };
        let daily = Some(Timeframe::DAY_1);
        let original = &tab.charts[0];
        assert!(BuiltIn::Ema.shows(&original.indicators, daily));
        assert!(original.pine_instances[0].shows_on(daily));
        let named = store.saved_view(1).unwrap();
        assert!(!BuiltIn::Ema.shows(&named.charts[0].indicators, daily));
        assert!(!named.charts[0].pine_instances[0].shows_on(daily));
    }

    #[test]
    fn kept_rows_are_written_back_after_the_open_tabs() {
        let journal = json!({ "id": 4, "kind": "journal", "page": "stats" });
        let kept = vec![unknown(journal.clone())];
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        store
            .lock()
            .unwrap()
            .replace_documents("tab", &kept)
            .unwrap();

        let mut state = SessionState::new(kept);
        let session = PersistedSession {
            next_id: 6,
            tabs: vec![portfolio(2), portfolio(3)],
            desktop: Desktop::default(),
        };
        state.save(&store, Ok(session.clone()));
        assert_eq!(state.error().visible_message(), None);

        let rows = store
            .lock()
            .unwrap()
            .documents_strict::<serde_json::Value>("tab")
            .unwrap();
        assert_eq!(
            rows,
            vec![
                json!({ "id": 2, "kind": "portfolio" }),
                json!({ "id": 3, "kind": "portfolio" }),
                journal.clone(),
            ]
        );

        // An unchanged session is not written again, and still leaves the row in place.
        state.save(&store, Ok(session));
        assert_eq!(state.error().visible_message(), None);
        assert_eq!(
            store
                .lock()
                .unwrap()
                .documents_strict::<serde_json::Value>("tab")
                .unwrap()
                .last(),
            Some(&journal)
        );
    }

    /// Every kind of tab, in one session: a change to one leaves the rows of the others alone, and
    /// what is stored is always all of what is open.
    #[test]
    fn a_session_save_writes_the_tab_that_changed_and_no_other() {
        let journal = unknown(json!({ "id": 4, "kind": "journal", "page": "stats" }));
        let chart = |id: u64, watchlist: bool| {
            decode(json!({
                "id": id, "timeframe": "Hour", "watchlist_visible": watchlist,
                "charts": [], "columns": [], "focused": null
            }))
        };
        let screener = PersistedTab::Special(PersistedSpecialTab {
            id: 10,
            kind: PersistedSpecialTabKind::Screener,
            editor: None,
            news: None,
        });
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let mut state = SessionState::new(vec![journal.clone()]);
        let mut save = |tabs: &[PersistedTab]| {
            let changes = || -> i64 {
                let store = store.lock().unwrap();
                let count = "SELECT n FROM document_revision WHERE name = 'tab'";
                let connection = store.raw_connection();
                connection.query_row(count, [], |row| row.get(0)).unwrap()
            };
            let before = changes();
            let session = PersistedSession {
                next_id: 20,
                tabs: tabs.to_vec(),
                desktop: Desktop::default(),
            };
            assert!(state.save(&store, Ok(session)));
            let expected: Vec<_> = tabs.iter().chain([&journal]).cloned().collect();
            let stored = store.lock().unwrap().documents_strict("tab").unwrap();
            assert_eq!(expected, stored);
            changes() - before
        };
        let mut tabs = vec![
            chart(2, true),
            portfolio(3),
            screener.clone(),
            chart(5, true),
        ];
        assert_eq!(save(&tabs), 5);
        tabs[3] = chart(5, false);
        assert_eq!(save(&tabs), 1);
        // The screener closes: the tab behind it and the kept row move up.
        tabs.remove(2);
        assert_eq!(save(&tabs), 3);
        // It opens again in front of the others, all of which move.
        tabs.insert(0, screener);
        assert_eq!(save(&tabs), 5);
        assert_eq!(save(&tabs), 0);
    }

    #[test]
    fn a_save_error_shows_until_dismissed_and_again_when_it_changes() {
        let error = SessionSaveError::default();
        assert_eq!(error.visible_message(), None);

        error.set(Some("disk full".into()));
        assert_eq!(error.visible_message().as_deref(), Some("disk full"));

        error.dismiss();
        assert_eq!(error.visible_message(), None);
        // The retry fails the same way: still dismissed.
        error.set(Some("disk full".into()));
        assert_eq!(error.visible_message(), None);

        error.set(Some("locked".into()));
        assert_eq!(error.visible_message().as_deref(), Some("locked"));

        error.dismiss();
        error.set(None);
        assert_eq!(error.visible_message(), None);
        // Cleared means a later failure shows even if it matches the dismissed one.
        error.set(Some("locked".into()));
        assert_eq!(error.visible_message().as_deref(), Some("locked"));
    }
}
