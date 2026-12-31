//! The app has one screener, whatever number of tabs and windows is open: [`Screener`] is a handle
//! every chart tab and the screener's own tab hold on it. It is shown in one place at a time
//! (`model::screener::place`), docked in a chart tab ([`dock`]) or in a tab of its own, and moving
//! it or hiding it changes nothing else: the scan goes on and its results are there when it is
//! shown again. Only Stop, a changed request or quitting ends a scan; a changed request drops its
//! worker, so results for another period or another account can never land in the table. Results
//! are never written down, and nothing starts a scan but the person.
use super::panel::view::benchmarks::benchmark_instrument;
use super::{ChartWorkspace, WorkspaceAction};
use crate::clock::now_ms;
use crate::host::benchmarks::BenchmarksHost;
use crate::i18n::{tr, tr_n};
use crate::model::panel::sleep::Kept;
use crate::model::screener::place::{self, Destination, Fit, Place, Placement, Target};
use crate::model::screener::{
    Preferences, Problem, SOURCES, Screen as SavedScreen, WatchlistPreview,
};
use crate::model::watchlist::quote::MISSING;
use crate::model::watchlist::{Watchlist, WatchlistInstrument};
use crate::service::provider_message;
use crate::service::screener::local;
use crate::service::screener::{Cache, Failure, Job, LIMIT, Progress, Screen, Universe};
use crate::service::system::file_dialog;
use crate::service::work_queue::{self, Pending};
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::panel::benchmarks::{BenchmarksEvent, BenchmarksView};
use crate::ui::theme;
use crate::ui::workspace::screener::{
    Action, Input, ScanDiff, ScanMembership, Spot, View, screens,
};
use eframe::egui;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod dock;
pub(super) use dock::Dock;

const KEY: &str = "equity_screener.v1";
const MAX_PREVIOUS_SCANS: usize = 32;

enum TemplateResult {
    Cancelled,
    Exported,
    Imported(Vec<(String, SavedScreen)>),
    Invalid,
    IoError,
}

/// Top-level Screener universe: Stocks/Equities are kept strictly separate from Commodities.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ScreenerUniverse {
    #[default]
    Stocks,
    Commodities,
}

#[derive(Default)]
struct Panel {
    /// Active top-level universe tab (`Stocks` vs dedicated `Commodities`).
    universe_tab: ScreenerUniverse,
    /// Lazy host backing the dedicated Commodities screener tab.
    commodities_host: Option<BenchmarksHost>,
    /// Pure view state for the dedicated Commodities screener tab.
    commodities_view: BenchmarksView,
    /// It belongs to a panel of a layout, which keeps its choices: the app's own are neither read
    /// nor written.
    own_choices: bool,
    /// What the layout kept, until it is first shown.
    kept_choices: Option<Preferences>,
    placement: Placement,
    /// The saved choices were read. Until then only the moving averages may have been, for the
    /// watchlist's card.
    loaded: bool,
    averages_read: bool,
    prefs: Preferences,
    progress: Progress,
    cache: Cache,
    error: Option<String>,
    notice: Option<String>,
    job: Option<Job>,
    file_job: Option<local::Job>,
    template_job: Option<Pending<TemplateResult>>,
    daily: Option<std::path::PathBuf>,
    previous_scans: HashMap<u64, (u64, ScanMembership)>,
    scan_clock: u64,
    active_scan_key: Option<u64>,
    last_diff: Option<ScanDiff>,
    watchlist: Option<WatchlistPreview>,
    view: View,
}

fn scan_key(prefs: &Preferences) -> u64 {
    let list =
        (prefs.using_list() && prefs.watchlist.is_none()).then(|| prefs.lists.get(&prefs.source));
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(&(
        prefs.source,
        prefs.custom,
        prefs.extended,
        prefs.preset,
        prefs.filters(),
        prefs.watchlist,
        prefs.watchlist_page,
        list,
    ))
    .unwrap_or_default()
    .hash(&mut hasher);
    hasher.finish()
}

impl Panel {
    fn reset(&mut self) {
        self.job = None;
        self.file_job = None;
        self.progress = Progress::default();
        self.error = None;
        self.notice = None;
        self.active_scan_key = None;
        self.last_diff = None;
        self.view.clear_filter();
    }

    fn run(&mut self, ctx: &egui::Context) {
        self.reset();
        if self.daily.is_some() {
            self.open_file(ctx, true, true);
            return;
        }
        let universe = match self.prefs.candidates(LIMIT, self.watchlist.as_ref()) {
            Ok(None) => Universe::UsStocks,
            Ok(Some(list)) => Universe::Symbols(self.prefs.source, list),
            Err(problem) => {
                self.error = Some(match problem {
                    Problem::Watchlist => tr!("No eligible US stocks on this feed.").to_owned(),
                    Problem::WatchlistCap => tr!("Watchlists have no market caps. Remove the market cap filter to continue.").to_owned(),
                    Problem::Hours=>tr!("Enable extended hours or remove the extended-hours filters.").to_owned(),
                    Problem::CapFloor=>tr!("IBKR reports a market cap minimum only. Use ≥ or remove this filter.").to_owned(),
                    Problem::Filters=>tr!("Check the filter values or reset the preset.").to_owned(),
                    Problem::Ticker(ticker) => format!("{} · {}", tr!("Symbol"), ticker.chars().take(25).collect::<String>()),
                    Problem::Count | Problem::Capitalization =>
                        tr!("Use up to 50 tickers. Add caps in millions (ABC:450) or set the cap filter to 0.").to_owned(),
                });
                return;
            }
        };
        let screen = Screen {
            universe,
            preset: self.prefs.preset,
            filters: self.prefs.filters(),
            extended: self.prefs.extended,
        };
        self.job = self.cache.start(screen, ctx.into());
        if self.job.is_some() {
            self.active_scan_key = Some(scan_key(&self.prefs));
        } else {
            self.error = Some(
                tr!(
                    "An IBKR scan is still running. Wait for it to finish before starting another."
                )
                .to_owned(),
            );
        }
    }

    fn open_file(&mut self, ctx: &egui::Context, daily: bool, again: bool) {
        self.job = None;
        self.error = None;
        self.file_job = Some(local::start(
            if daily {
                tr!("Daily history")
            } else {
                tr!("Screener export")
            },
            if again { self.daily.clone() } else { None },
            daily.then(|| (self.prefs.preset, self.prefs.filters())),
            ctx.into(),
        ));
    }
    fn sync_watchlist(&mut self, lists: &[Watchlist]) {
        if self.daily.is_some() || self.file_job.is_some() {
            return;
        }
        let selected = self
            .prefs
            .watchlist
            .and_then(|id| lists.iter().find(|list| list.id == id));
        match (selected, &self.watchlist) {
            (Some(list), Some(current)) if current.current(list, self.prefs.source) => return,
            (None, None) => return,
            _ => {}
        }
        let preview = selected.map(|list| WatchlistPreview::new(list, self.prefs.source));
        if let Some(old) = &self.watchlist
            && preview.as_ref().is_none_or(|new| {
                new.id != old.id || new.source != old.source || new.eligible != old.eligible
            })
        {
            self.reset();
        }
        self.watchlist = preview;
    }

    fn frame(
        &mut self,
        ui: &mut egui::Ui,
        flags: &crate::model::watchlist::layout::Flags,
        lists: &[Watchlist],
        seat: Seat<'_>,
    ) -> Option<Action> {
        let ctx = &ui.ctx().clone();
        self.sync_watchlist(lists);
        if let Some(result) = self.file_job.as_mut().and_then(local::Job::poll) {
            self.file_job = None;
            // Retain the local source even if a required column is missing.
            // Editing a filter and pressing Run must never switch to a broker.
            let problem = match result {
                Ok(Some(local::Loaded::Daily(path, progress))) => {
                    self.reset();
                    self.daily = Some(path);
                    progress.map(|data| self.progress = data).err()
                }
                Ok(Some(local::Loaded::Snapshot(table))) => {
                    self.reset();
                    self.daily = None;
                    self.view.snapshot(table);
                    None
                }
                Ok(None) => None,
                Err(problem) => Some(problem),
            };
            if let Some(problem) = problem {
                use local::Problem::*;
                self.error=Some(match problem{
                        Read=>tr!("Could not read the CSV file."),
                        Shape=>tr!("Use a comma-separated CSV with a Symbol or Ticker column, unique headings and consistent rows."),
                        Daily=>tr!("Check daily rows and headings. Required columns are symbol, date, open, high, low, close and volume."),
                        Date=>tr!("Group daily bars by symbol. Use one row per date, oldest first, in YYYY-MM-DD format."),
                        Limit=>tr!("File too large. Use up to 50,000 symbols and 2 million snapshot cells."),
                        NoCap=>tr!("Add a market_cap column in USD or remove the market cap filter."),
                        Unsupported=>tr!("Daily files cannot supply intraday or SEC filters. Remove those filters or open a screener export."),
                        Invalid=>tr!("Check the filter values or reset the preset."),
                    }.to_owned());
            }
        }
        if let Some(job) = &mut self.job
            && job.poll(&mut self.progress)
        {
            self.job = None;
            if let Some(key) = self.active_scan_key.take()
                && self.progress.completed
            {
                let current = ScanMembership {
                    matched: self
                        .progress
                        .rows
                        .iter()
                        .map(|row| row.stock.ticker.clone())
                        .collect(),
                    rejected: std::mem::take(&mut self.progress.rejected),
                };
                self.last_diff = self
                    .previous_scans
                    .get(&key)
                    .map(|(_, previous)| ScanDiff::compute(previous, &current));
                self.scan_clock = self.scan_clock.saturating_add(1);
                if !self.previous_scans.contains_key(&key)
                    && self.previous_scans.len() >= MAX_PREVIOUS_SCANS
                    && let Some(oldest) = self
                        .previous_scans
                        .iter()
                        .min_by_key(|(_, (tick, _))| *tick)
                        .map(|(k, _)| *k)
                {
                    self.previous_scans.remove(&oldest);
                }
                self.previous_scans.insert(key, (self.scan_clock, current));
                if self.prefs.flash_changes {
                    self.view.completed_scan(ctx, key, &self.progress.rows);
                }
            }
        }
        let previous = self.prefs.clone();
        let p = &self.progress;
        let missing_sec_contact =
            self.error.is_none() && matches!(p.error, Some(Failure::MissingContact));
        let error = self.error.clone().or_else(|| {
            p.error.as_ref().map(|err| match err {
                Failure::MissingContact=>tr!("Uses SEC filings. Set an SEC contact in Market Data before running this filter. Some valuations also need Alpaca corporate actions.").to_owned(),
                Failure::Gateway(text) => format!("IBKR · {text}"),
                Failure::Provider(error) => provider_message::message(error),
                Failure::Interrupted => tr!("Unavailable").to_owned(),
            })
        });
        let error = error.or_else(|| {
            (p.missing_financials > 0)
                .then(|| format!("SEC  ·  {}  {}", tr!("Unavailable"), p.missing_financials,))
        });
        let result = self.view.show(
            ui,
            &mut self.prefs,
            Input {
                flags: Some(flags),
                watchlists: lists,
                preferred_watchlist: seat.preferred_watchlist,
                watchlist: self.watchlist.as_ref(),
                daily: self.daily.is_some(),
                busy: self.job.is_some() || self.file_job.is_some(),
                rows: &p.rows,
                checked: p.checked,
                total: p.total,
                unavailable: p.unavailable,
                unresolved: &p.unresolved,
                missing_extended: p.missing_extended,
                pending_averages: p.pending_averages,
                stamp: p.stamp,
                problem: error.as_deref(),
                missing_sec_contact,
                notice: self.notice.as_deref(),
                scan_diff: self.last_diff.as_ref(),
                spot: seat.spot,
                quiet: seat.quiet,
                escape: seat.escape,
                follow: seat.follow,
            },
        );
        if !self.prefs.same_request(&previous) {
            self.reset();
        } else if !previous.flash_changes
            && self.prefs.flash_changes
            && self.daily.is_none()
            && self.progress.completed
        {
            self.view
                .completed_scan(ctx, scan_key(&self.prefs), &self.progress.rows);
        }
        result
    }

    /// Reads the saved choices the first time. `hint` is the feed a first screen starts on. From
    /// then on the ones here are the app's, written down or not, and only the library of saved
    /// screens is read again.
    fn load(&mut self, store: &SharedStore, hint: Option<DataSource>) {
        if !self.loaded {
            let stored = if self.own_choices {
                self.kept_choices.take()
            } else {
                lock(store).setting::<Preferences>(KEY)
            };
            self.prefs = stored
                .filter(|p| SOURCES.contains(&p.source))
                .unwrap_or_else(|| {
                    let first = Preferences::default();
                    Preferences {
                        source: hint.unwrap_or(first.source),
                        ..first
                    }
                });
            self.loaded = true;
        }
        match lock(store).stock_screens() {
            Ok(library) => self.prefs.saved = library,
            Err(e) => self.error = Some(tr!("Could not read saved screens. {error}", error = e)),
        }
    }

    /// Writes the choices down, and the library of saved screens where `named` says it was edited.
    /// `before` is what it was at the start of the frame.
    fn keep(&mut self, store: &SharedStore, before: Preferences, named: bool) {
        if named {
            match lock(store).edit_stock_screens(&before.saved, &self.prefs.saved) {
                Ok((latest, ok)) => {
                    self.prefs.saved = latest;
                    if !ok {
                        self.prefs.pinned_screens = before.pinned_screens.clone();
                        self.error = Some(tr!("Another window changed this screen. Save your edits under a new name.").to_owned());
                    }
                }
                Err(e) => {
                    self.prefs.saved = before.saved.clone();
                    self.prefs.pinned_screens = before.pinned_screens.clone();
                    self.error = Some(tr!("Could not save it: {error}", error = e));
                }
            }
        }
        if self.prefs != before
            && let Err(err) = self.write_choices(store)
        {
            self.error = Some(err.to_string());
        }
    }

    fn write_choices(&self, store: &SharedStore) -> rusqlite::Result<()> {
        if self.own_choices {
            return Ok(());
        }
        lock(store).set_setting(KEY, &self.prefs)
    }

    fn poll_template(&mut self, store: &SharedStore) {
        let Some(outcome) = self
            .template_job
            .as_mut()
            .and_then(|p| p.poll_or(|| TemplateResult::IoError))
        else {
            return;
        };
        self.template_job = None;
        match outcome {
            TemplateResult::Cancelled => {}
            TemplateResult::Exported => {
                self.error = None;
                self.notice = Some(tr!("Screen exported.").to_owned());
            }
            TemplateResult::Invalid => {
                self.notice = None;
                self.error = Some(tr!("Invalid screen template file.").to_owned());
            }
            TemplateResult::IoError => {
                self.notice = None;
                self.error = Some(tr!("Could not read or write the template file.").to_owned());
            }
            TemplateResult::Imported(imported) => self.import_screens(store, imported),
        }
    }

    /// Carries out what concerns the screen alone and hands back the rest.
    fn act(&mut self, action: Action, ctx: &egui::Context) -> Option<Action> {
        match action {
            Action::Run => self.run(ctx),
            Action::Stop => {
                self.job = None;
                self.file_job = None;
            }
            Action::Daily => self.open_file(ctx, true, false),
            Action::Snapshot => self.open_file(ctx, false, false),
            Action::Unload => {
                self.reset();
                self.daily = None;
                self.view.unload();
            }
            Action::Save => {}
            Action::ExportTemplate => {
                let name = self
                    .view
                    .current_screen_name()
                    .unwrap_or("Screen")
                    .to_owned();
                let screen = SavedScreen::capture(&self.prefs, self.view.current_section());
                let title = tr!("Export screen");
                self.template_job =
                    Some(work_queue::SNAPSHOTS.start(Some(ctx.into()), move || {
                        let Ok(json) = screens::export_json(&name, &screen) else {
                            return TemplateResult::IoError;
                        };
                        let default_name = format!(
                            "{}.json",
                            name.chars()
                                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                                    c
                                } else {
                                    '-'
                                })
                                .collect::<String>()
                                .trim_matches('-')
                        );
                        let default_name = if default_name == ".json" {
                            "screen-template.json".to_owned()
                        } else {
                            default_name
                        };
                        match file_dialog::choose_save_path(title, &default_name) {
                            Ok(Some(path)) => {
                                if file_dialog::write_text(&path, &json).is_ok() {
                                    TemplateResult::Exported
                                } else {
                                    TemplateResult::IoError
                                }
                            }
                            Ok(None) => TemplateResult::Cancelled,
                            Err(_) => TemplateResult::IoError,
                        }
                    }));
            }
            Action::ImportTemplate => {
                let title = tr!("Import screens");
                self.template_job =
                    Some(work_queue::SNAPSHOTS.start(Some(ctx.into()), move || {
                        match file_dialog::choose_json(title) {
                            Ok(Some(path)) => {
                                let Ok(text) = file_dialog::read_text_up_to(
                                    &path,
                                    screens::MAX_TEMPLATE_BYTES,
                                ) else {
                                    return TemplateResult::IoError;
                                };
                                match screens::parse_import_json(&text) {
                                    Ok(list) => TemplateResult::Imported(list),
                                    Err(_) => TemplateResult::Invalid,
                                }
                            }
                            Ok(None) => TemplateResult::Cancelled,
                            Err(_) => TemplateResult::IoError,
                        }
                    }));
            }
            other => return Some(other),
        }
        None
    }

    fn import_screens(&mut self, store: &SharedStore, imported: Vec<(String, SavedScreen)>) {
        let count = imported.len() as u64;
        let mut single = None;
        // Merge with the current library, including edits made while the file
        // chooser was open. Release the guard before saving the active screen.
        let result = {
            let store = lock(store);
            store.stock_screens().and_then(|before| {
                let mut next = before.clone();
                let map = std::sync::Arc::make_mut(&mut next);
                for (name, screen) in imported {
                    let mut candidate = name.clone();
                    let mut n = 2;
                    while map.get(&candidate).is_some_and(|saved| saved != &screen) {
                        let suffix = format!(" ({n})");
                        let prefix = name.chars().take(64 - suffix.len()).collect::<String>();
                        candidate = format!("{}{suffix}", prefix.trim_end());
                        n += 1;
                    }
                    if count == 1 {
                        single = Some((candidate.clone(), screen.clone()));
                    }
                    map.insert(candidate, screen);
                }
                store.edit_stock_screens(&before, &next)
            })
        };
        self.notice = None;
        match result {
            Ok((latest, true)) => {
                self.prefs.saved = latest;
                self.error = None;
                if let Some((name, screen)) = single {
                    self.reset();
                    self.view
                        .open_imported_screen(&mut self.prefs, &name, &screen);
                    if let Err(error) = self.write_choices(store) {
                        self.error = Some(tr!("Could not save it: {error}", error = error));
                        return;
                    }
                }
                self.notice = Some(tr_n!(
                    count,
                    "Imported {count} screen.",
                    "Imported {count} screens."
                ));
            }
            Ok((latest, false)) => {
                self.prefs.saved = latest;
                self.error = Some(
                    tr!("Another window changed this screen. Save your edits under a new name.")
                        .to_owned(),
                );
            }
            Err(error) => self.error = Some(tr!("Could not save it: {error}", error = error)),
        }
    }
}

/// A row of the results that was asked for, and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub item: WatchlistInstrument,
    pub how: How,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum How {
    /// On the chart its place opens rows in, and go there.
    Show,
    /// The same without leaving the results: the arrows of a docked screener went over it.
    Browse,
    /// In a chart tab of its own.
    NewTab,
    /// As one more chart of that layout.
    Add,
}

/// What the screener asks of the app, wherever it is shown.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// The toolbar, Quick Access and the keyboard shortcut share the last placement.
    /// `keys` says the keyboard asked, and gets it.
    Toggle {
        keys: bool,
    },
    /// The toolbar Screener button beside Templates: open or focus a Screener tab from `source`
    /// without mutating docked placement mid-frame.
    OpenTab {
        source: u64,
    },
    Move(Destination),
    Connect(Target),
    Open(Pick),
    SecSettings,
}

/// What a drawn frame came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ask(Request),
    Close,
    /// Esc with nothing of its own left to put away.
    Release,
}

/// What the place a screener is drawn in says about this frame.
#[derive(Clone, Copy, Default)]
pub struct Seat<'a> {
    pub spot: Spot<'a>,
    /// The list a screen of a watchlist starts with.
    pub preferred_watchlist: Option<crate::model::watchlist::EntryId>,
    pub quiet: bool,
    pub escape: bool,
    pub follow: bool,
    /// The feed a first screen starts on.
    pub feed: Option<DataSource>,
}

/// The app's screener. A clone is the same one.
///
/// Its lock is taken after a tab's content and before the watchlist's and the store's, and no tab
/// is locked while it is held.
#[derive(Clone)]
pub struct Screener {
    panel: Arc<Mutex<Panel>>,
    store: SharedStore,
    watchlist: Arc<Mutex<WatchlistStore>>,
}

impl Screener {
    /// Borrow a completed scan. Status items cannot start a job or present
    /// a partial, cancelled or failed result as the whole table.
    pub(in crate::workspace) fn completed_rows<T>(
        &self,
        read: impl FnOnce(DataSource, i64, &[local_charts_market_core::screener::Row]) -> T,
    ) -> Option<T> {
        let panel = self.panel.try_lock().ok()?;
        let progress = &panel.progress;
        (panel.job.is_none()
            && panel.file_job.is_none()
            && progress.completed
            && progress.error.is_none()
            && progress.stamp > 0)
            .then(|| read(panel.prefs.source, progress.stamp, &progress.rows))
    }

    /// One that has not been opened.
    pub fn new(store: SharedStore, watchlist: Arc<Mutex<WatchlistStore>>) -> Self {
        Self {
            panel: Arc::default(),
            store,
            watchlist,
        }
    }

    /// One of a panel's own: `choices` are what its layout kept of it. A first screen starts on the
    /// feed of what it is linked to.
    pub(super) fn for_panel(
        store: SharedStore,
        watchlist: Arc<Mutex<WatchlistStore>>,
        choices: Option<Preferences>,
    ) -> Self {
        let screener = Self::new(store, watchlist);
        {
            let mut panel = lock(&screener.panel);
            panel.own_choices = true;
            panel.kept_choices = choices.filter(|choices| SOURCES.contains(&choices.source));
        }
        screener
    }

    /// What the person chose in it. The library of saved screens is not part of it.
    pub(super) fn choices(&self) -> Preferences {
        let mut choices = lock(&self.panel).prefs.clone();
        choices.saved = Default::default();
        choices
    }

    #[cfg(test)]
    pub(crate) fn test_edit_prefs(&self, edit: impl FnOnce(&mut Preferences)) {
        let mut panel = lock(&self.panel);
        panel.loaded = true;
        edit(&mut panel.prefs);
    }

    #[cfg(test)]
    pub(crate) fn test_prefs(&self) -> Preferences {
        lock(&self.panel).prefs.clone()
    }

    #[cfg(test)]
    pub(crate) fn test_seed_rows(&self, rows: Vec<local_charts_market_core::screener::Row>) {
        let mut panel = lock(&self.panel);
        panel.loaded = true;
        panel.progress.checked = rows.len();
        panel.progress.total = rows.len();
        panel.progress.rows = rows;
        panel.progress.completed = true;
        panel.progress.stamp = 1_797_987_600_000;
    }

    #[cfg(test)]
    pub(crate) fn test_row_tickers(&self) -> Vec<String> {
        lock(&self.panel)
            .progress
            .rows
            .iter()
            .map(|r| r.stock.ticker.clone())
            .collect()
    }

    /// Ends whatever it is fetching.
    pub(super) fn stop(&self) {
        let mut panel = lock(&self.panel);
        panel.job = None;
        panel.active_scan_key = None;
    }

    pub(super) fn run(&self, ctx: &egui::Context) {
        lock(&self.panel).run(ctx);
    }

    /// Lets go of its results, and says what was in view of them.
    pub(super) fn give_up_results(&self) -> Kept {
        let mut panel = lock(&self.panel);
        let panel = &mut *panel;
        let seen = panel.view.give_up_rows();
        let places: HashMap<&str, usize> = seen
            .iter()
            .enumerate()
            .map(|(place, ticker)| (ticker.as_str(), place))
            .collect();
        let mut rows = vec![Vec::new(); seen.len()];
        for row in &panel.progress.rows {
            if let Some(&place) = places.get(row.stock.ticker.as_str()) {
                rows[place] = vec![
                    row.stock.ticker.clone(),
                    crate::model::PriceFormat::default().format(row.data.price),
                    row.data
                        .change
                        .map_or_else(|| MISSING.to_owned(), |change| format!("{change:+.2}%")),
                ];
            }
        }
        // A list on show from a file is not among the results.
        rows.retain(|row| !row.is_empty());
        let kept = Kept {
            at_ms: panel.progress.stamp,
            columns: vec![
                tr!("Symbol").to_owned(),
                tr!("Last").to_owned(),
                tr!("Change").to_owned(),
            ],
            rows,
            ..Kept::default()
        };
        panel.progress = Progress::default();
        panel.previous_scans.clear();
        panel.last_diff = None;
        panel.cache = Cache::default();
        kept
    }

    /// The one the last session left, in the place it was. `own_tab` says a tab of its own is
    /// among the restored ones.
    pub fn restore(
        store: SharedStore,
        watchlist: Arc<Mutex<WatchlistStore>>,
        own_tab: bool,
    ) -> Self {
        let screener = Self::new(store, watchlist);
        let mut placement: Placement = lock(&screener.store)
            .setting(place::KEY)
            .unwrap_or_default();
        placement.reconcile(own_tab);
        lock(&screener.panel).placement = placement;
        screener
    }

    pub fn placement(&self) -> Placement {
        lock(&self.panel).placement.clone()
    }

    /// Changes the place and writes it down. A failed write costs the place after a restart.
    fn place(&self, change: impl FnOnce(&mut Placement)) {
        let mut panel = lock(&self.panel);
        let before = panel.placement.clone();
        change(&mut panel.placement);
        if panel.placement != before {
            let _ = lock(&self.store).set_setting(place::KEY, &panel.placement);
        }
    }

    /// Takes up what was saved when it is shown again after being away.
    fn arrive(&self, feed: Option<DataSource>) {
        let mut panel = lock(&self.panel);
        if !panel.placement.open {
            panel.load(&self.store, feed);
        }
    }

    pub fn docked_in(&self, tab: u64) -> bool {
        lock(&self.panel).placement.docked_in(tab)
    }

    /// Docks it in this chart tab, from wherever it is.
    pub fn dock_in(&self, tab: u64, feed: Option<DataSource>) {
        self.arrive(feed);
        self.place(|place| {
            place.open = true;
            place.last = Place::Docked;
            place.dock_tab = Some(tab);
        });
    }

    /// Notes that a tab of its own has it, sharing a window with other tabs or not.
    #[cfg(test)]
    pub fn undock(&self, place: Place) {
        self.undock_from(place, None);
    }

    /// Like [`Self::undock`], supplying a source chart's feed if choices have not loaded yet.
    pub fn undock_from(&self, place: Place, feed: Option<DataSource>) {
        self.arrive(feed);
        self.place(|now| {
            now.open = true;
            now.last = place;
        });
    }

    /// Its own tab is drawn in this place. Nothing while it is docked: that tab is on its way out.
    pub fn note_place(&self, place: Place) {
        self.place(|now| {
            if now.last != Place::Docked {
                now.last = place;
            }
        });
    }

    /// Puts it away. The scan goes on, and everything is as it was when it is shown again.
    pub fn hide(&self) {
        self.place(|place| place.open = false);
    }

    /// Its own tab closed: put away, unless it went to a dock.
    pub fn tab_closed(&self) {
        if self.placement().last != Place::Docked {
            self.hide();
        }
    }

    pub fn set_fit(&self, fit: Fit) {
        self.place(|place| place.fit = fit);
    }

    pub fn set_width(&self, width: f32) {
        self.place(|place| place.width = width);
    }

    /// The chart tab its rows open in; `None` for the one used last.
    pub fn connect(&self, tab: Option<u64>) {
        self.place(|place| place.chart_tab = tab);
    }

    /// It covers all the charts of its tab for now.
    fn expanded(&self) -> bool {
        lock(&self.panel).view.expanded()
    }

    fn leave_expanded(&self) {
        lock(&self.panel).view.leave_expanded();
    }

    /// The chart tab used last while the screener is not in one.
    pub fn note_last_chart(&self, tab: Option<u64>) {
        if tab.is_some() {
            self.place(|place| place.last_chart = tab);
        }
    }

    /// Whether a dialog of its own is up.
    pub fn prompting(&self) -> bool {
        lock(&self.panel).view.prompting()
    }

    /// Asks for a name to save the screen under.
    pub fn save_screen(&self) {
        lock(&self.panel).view.name_screen();
    }

    /// The moving averages picked in it, which the watchlist's stock card shows too, and whether
    /// their distances are in dollars.
    pub fn averages(&self) -> (u16, bool) {
        let mut panel = lock(&self.panel);
        if !panel.loaded && !panel.averages_read {
            panel.averages_read = true;
            let saved = lock(&self.store).setting::<Preferences>(KEY);
            if let Some(saved) = saved {
                panel.prefs.selected_mas = saved.selected_mas;
                panel.prefs.ma_dollars = saved.ma_dollars;
            }
        }
        (panel.prefs.selected_mas, panel.prefs.ma_dollars)
    }

    /// The watchlist's stock card switched between dollars and percent.
    pub fn set_ma_dollars(&self, dollars: bool) {
        let mut panel = lock(&self.panel);
        let mut prefs = if panel.loaded {
            panel.prefs.clone()
        } else {
            lock(&self.store).setting(KEY).unwrap_or_default()
        };
        prefs.ma_dollars = dollars;
        let _ = lock(&self.store).set_setting(KEY, &prefs);
        panel.prefs.ma_dollars = dollars;
    }

    /// Active Screener universe (`Stocks` vs dedicated `Commodities`).
    #[cfg(test)]
    pub fn universe(&self) -> ScreenerUniverse {
        lock(&self.panel).universe_tab
    }

    /// Switches Screener between `Stocks` and dedicated `Commodities` without mixing universes.
    #[cfg(test)]
    pub fn set_universe(&self, tab: ScreenerUniverse) {
        let mut panel = lock(&self.panel);
        panel.universe_tab = tab;
        if tab == ScreenerUniverse::Commodities {
            panel.commodities_view.section =
                crate::model::panel::benchmarks::SectionTab::Commodities;
        }
    }

    #[cfg(test)]
    pub(crate) fn seed_commodities(
        &self,
        histories: std::collections::BTreeMap<
            &'static str,
            crate::model::panel::benchmarks::SeriesHistory,
        >,
        now_ms: i64,
    ) {
        let mut panel = lock(&self.panel);
        let host = panel
            .commodities_host
            .get_or_insert_with(|| BenchmarksHost::new(self.store.clone()));
        host.seed_histories(histories, now_ms);
        panel.commodities_view = BenchmarksView::commodities_default();
    }

    /// Draws it over all the room `ui` has left.
    pub fn show(&self, ui: &mut egui::Ui, seat: Seat<'_>) -> Option<Outcome> {
        let mut guard = lock(&self.panel);
        let panel = &mut *guard;
        if !panel.loaded {
            panel.load(&self.store, seat.feed);
        }

        // Top-level universe switcher (`Stocks` | `Commodities`): cleanly separates commodities
        // from equities in both docked and tabbed/window screener views.
        let mut commodity_bar_outcome: Option<Outcome> = None;
        let prev_tab = panel.universe_tab;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::Frame::new()
            .fill(theme::background())
            .inner_margin(egui::Margin::symmetric(12, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    kit::segmented(
                        ui,
                        ui.scope_id().with("screener-universe-tab"),
                        &[
                            (ScreenerUniverse::Stocks, tr!("Stocks")),
                            (ScreenerUniverse::Commodities, tr!("Commodities")),
                        ],
                        &mut panel.universe_tab,
                    );
                    if panel.universe_tab == ScreenerUniverse::Commodities {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if seat.spot.place == Place::Docked && !seat.spot.in_panel {
                                if icons::button(
                                    ui,
                                    Icon::Xmark,
                                    24.0,
                                    theme::text_secondary(),
                                    tr!("Close"),
                                )
                                .clicked()
                                {
                                    commodity_bar_outcome = Some(Outcome::Close);
                                }
                                if icons::button(
                                    ui,
                                    Icon::ArrowUpRightSquare,
                                    24.0,
                                    theme::text_secondary(),
                                    tr!("Open in a window"),
                                )
                                .clicked()
                                {
                                    commodity_bar_outcome =
                                        Some(Outcome::Ask(Request::Move(Destination::Window)));
                                }
                            }
                        });
                    }
                });
            });
        kit::divider(ui);

        if panel.universe_tab != prev_tab && panel.universe_tab == ScreenerUniverse::Commodities {
            panel.commodities_view.section =
                crate::model::panel::benchmarks::SectionTab::Commodities;
        }
        if let Some(outcome) = commodity_bar_outcome {
            return Some(outcome);
        }

        if panel.universe_tab == ScreenerUniverse::Commodities {
            let host = panel
                .commodities_host
                .get_or_insert_with(|| BenchmarksHost::new(self.store.clone()));
            host.wake();
            host.sync_prefs();
            let ids = panel.commodities_view.active_fetch_ids(host.snapshot(), true);
            host.poll(ui.ctx(), &ids, now_ms());
            let events = panel.commodities_view.show(ui, host.snapshot(), true);
            let mut outcome = None;
            let mut add_favorites: Vec<WatchlistInstrument> = Vec::new();
            for event in events {
                match event {
                    BenchmarksEvent::HideSeries(id) => host.hide_series(id),
                    BenchmarksEvent::ShowSeries(id) => host.show_series(id),
                    BenchmarksEvent::HideCategory(ind, cat) => host.hide_category(ind, cat),
                    BenchmarksEvent::ShowCategory(ind, cat) => host.show_category(ind, cat),
                    BenchmarksEvent::HideIndustry(ind) => host.hide_industry(ind),
                    BenchmarksEvent::ShowIndustry(ind) => host.show_industry(ind),
                    BenchmarksEvent::RestoreAllHidden => host.restore_all_hidden(),
                    BenchmarksEvent::SaveOptionalKey(provider, key) => {
                        match host.set_optional_key(provider, &key) {
                            Ok(true) => panel.commodities_view.set_key_feedback(
                                provider,
                                tr!("Saved locally.").to_owned(),
                                false,
                            ),
                            Ok(false) => panel.commodities_view.set_key_feedback(
                                provider,
                                tr!("Removed local key.").to_owned(),
                                false,
                            ),
                            Err(err) => panel.commodities_view.set_key_feedback(provider, err, true),
                        }
                        ui.ctx().request_repaint();
                    }
                    BenchmarksEvent::Refresh(refresh_ids) => {
                        host.force_refresh(&refresh_ids);
                        ui.ctx().request_repaint();
                    }
                    BenchmarksEvent::OpenChart { symbol, name } => {
                        outcome = Some(Outcome::Ask(Request::Open(Pick {
                            item: benchmark_instrument(symbol, name),
                            how: How::Show,
                        })));
                    }
                    BenchmarksEvent::OpenInNewTab { symbol, name } => {
                        outcome = Some(Outcome::Ask(Request::Open(Pick {
                            item: benchmark_instrument(symbol, name),
                            how: How::NewTab,
                        })));
                    }
                    BenchmarksEvent::AddChart { symbol, name } => {
                        outcome = Some(Outcome::Ask(Request::Open(Pick {
                            item: benchmark_instrument(symbol, name),
                            how: How::Add,
                        })));
                    }
                    BenchmarksEvent::AddToWatchlist { symbol, name } => {
                        add_favorites.push(benchmark_instrument(symbol, name));
                    }
                }
            }
            drop(guard);
            if !add_favorites.is_empty() {
                let mut wl = lock(&self.watchlist);
                let fav = wl.favorites();
                for item in add_favorites {
                    let _ = wl.add_to_list(fav, item);
                }
            }
            return outcome;
        }

        panel.poll_template(&self.store);
        let before = panel.prefs.clone();
        let action = {
            let watchlist = lock(&self.watchlist);
            panel.frame(ui, watchlist.flags(), watchlist.lists(), seat)
        };
        panel.keep(&self.store, before, matches!(action, Some(Action::Save)));
        let left = action.and_then(|action| panel.act(action, ui.ctx()));
        if panel.job.is_some() || panel.file_job.is_some() || panel.template_job.is_some() {
            // The worker wakes the app's first window, which need not be this one.
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let source = panel.prefs.source;
        let pick = |ticker: &str, how| {
            Some(Outcome::Ask(Request::Open(Pick {
                item: instrument(source, ticker),
                how,
            })))
        };
        drop(guard);
        match left? {
            Action::Chart(ticker) => pick(&ticker, How::Show),
            Action::Browse(ticker) => pick(&ticker, How::Browse),
            Action::NewTab(ticker) => pick(&ticker, How::NewTab),
            Action::AddChart(ticker) => pick(&ticker, How::Add),
            Action::Move(destination) => Some(Outcome::Ask(Request::Move(destination))),
            Action::Connect(target) => Some(Outcome::Ask(Request::Connect(target))),
            Action::SecSettings => Some(Outcome::Ask(Request::SecSettings)),
            Action::Close => Some(Outcome::Close),
            Action::Release => Some(Outcome::Release),
            Action::Fit(fit) => {
                self.set_fit(fit);
                None
            }
            Action::Flag(tickers) => {
                let items: Vec<_> = tickers
                    .iter()
                    .map(|ticker| InstrumentId::new(source, ticker))
                    .collect();
                lock(&self.watchlist).toggle_flags(&items);
                None
            }
            Action::Run
            | Action::Stop
            | Action::Daily
            | Action::Snapshot
            | Action::Unload
            | Action::Save
            | Action::ExportTemplate
            | Action::ImportTemplate => None,
        }
    }
}

/// A result as the watchlist's rows are written, for the feed it was found on.
pub(in crate::workspace) fn instrument(source: DataSource, ticker: &str) -> WatchlistInstrument {
    let written = if source == DataSource::Yahoo {
        DataSource::Ibkr
    } else {
        DataSource::Yahoo
    };
    let symbol = stock_ticker(ticker, written, source);
    WatchlistInstrument::from_market(source, &symbol, &symbol)
}

impl ChartWorkspace {
    /// A provider shortcut should stay on that provider, even when search text
    /// is replaced. Do not change the active chart until the user picks a row.
    pub(super) fn open_stock_picker(&mut self, feed: DataSource) {
        let ticker = self
            .focused_market_chart()
            .filter(|chart| {
                SOURCES.contains(&chart.source) && chart.source.is_us_stock(&chart.symbol)
            })
            .map(|chart| stock_ticker(&chart.symbol, chart.source, feed));
        self.symbol_picker
            .open_on_feed(ticker.as_deref().unwrap_or("NVDA"), feed);
    }

    /// Keep the focused ticker, its indicators and its session preference. A linked
    /// grid changes together through the existing undoable symbol-change command.
    pub(super) fn select_stock_feed(
        &mut self,
        source: DataSource,
        ctx: &egui::Context,
    ) -> Option<WorkspaceAction> {
        if !SOURCES.contains(&source) {
            return None;
        }
        let chart = self.focused_market_chart()?;
        let current = chart.source;
        if current == source || !SOURCES.contains(&current) || !current.is_us_stock(&chart.symbol) {
            return None;
        }
        if matches!(
            source,
            DataSource::Schwab | DataSource::Massive | DataSource::Alpaca
        ) && crate::service::equity_access::configured(source) == Some(false)
        {
            return Some(WorkspaceAction::OpenStockSettings(source));
        }
        let ticker = stock_ticker(&chart.symbol, current, source);
        let item = WatchlistInstrument::from_market(source, &ticker, &ticker);
        // Only the first screen takes its default from the chart. Later edits
        // to the chart must leave an independent scan and its cached rows alone.
        self.replace_chart_market(chart.id, &item, None, ctx);
        None
    }
}

pub(super) fn stock_ticker(symbol: &str, current: DataSource, next: DataSource) -> String {
    let (from, to) = match (current, next) {
        (DataSource::Yahoo, _) => ('-', '.'),
        (_, DataSource::Yahoo) => ('.', '-'),
        _ => return symbol.to_owned(),
    };
    match symbol.split_once(from) {
        Some((root, class)) if class.len() == 1 => format!("{root}{to}{class}"),
        _ => symbol.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::test_support::{chart_with_drawings, empty_workspace};

    fn open(tab: &mut ChartWorkspace, ticker: &str, ctx: &egui::Context) {
        let source = lock(&tab.screener.panel).prefs.source;
        let item = instrument(source, ticker);
        tab.open_screened(
            Pick {
                item,
                how: How::Show,
            },
            ctx,
        );
    }

    #[test]
    fn stock_feeds_switch_the_linked_grid_in_one_undo_and_keep_the_preferred_session() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        let second = chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        tab.focus_chart(second);
        open(&mut tab, "NVDA", &ctx);
        let session = tab.charts[1].session;
        tab.select_stock_feed(DataSource::Yahoo, &ctx);
        assert_eq!(tab.charts[0].source, DataSource::Binance);
        assert_eq!(tab.charts[1].source, DataSource::Yahoo);
        assert_eq!(tab.charts[1].session, session);
        tab.set_sync(
            crate::model::ChartSyncSettings {
                symbol: true,
                ..tab.sync
            },
            &ctx,
        );
        tab.select_stock_feed(DataSource::Ibkr, &ctx);
        assert!(
            tab.charts
                .iter()
                .all(|c| c.source == DataSource::Ibkr && c.symbol == "NVDA")
        );
        tab.undo(&ctx);
        assert!(
            tab.charts
                .iter()
                .all(|c| c.source == DataSource::Yahoo && c.symbol == "NVDA")
        );
        assert_eq!(
            stock_ticker("BRK-B", DataSource::Yahoo, DataSource::Schwab),
            "BRK.B"
        );
        assert_eq!(
            stock_ticker("BRK.B", DataSource::Massive, DataSource::Yahoo),
            "BRK-B"
        );
    }

    #[test]
    fn the_first_screen_uses_the_chart_then_keeps_its_own_provider() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        let id = chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        tab.focus_chart(id);
        open(&mut tab, "NVDA", &ctx);
        tab.select_stock_feed(DataSource::Yahoo, &ctx);
        tab.open_screener();
        assert_eq!(lock(&tab.screener.panel).prefs.source, DataSource::Yahoo);
        // Nothing was edited, so nothing is written down yet, and a scan is running.
        let (scan, job) = crate::service::screener::FakeScan::start();
        lock(&tab.screener.panel).job = Some(job);
        tab.toggle_screener(false);
        assert!(!tab.screener.docked_in(1));
        tab.select_stock_feed(DataSource::Ibkr, &ctx);
        assert_eq!(tab.charts[0].source, DataSource::Ibkr);
        tab.open_screener();
        let panel = lock(&tab.screener.panel);
        assert_eq!(panel.prefs.source, DataSource::Yahoo);
        assert!(panel.job.is_some() && !scan.is_stopped());
        drop(panel);
        scan.finish();
    }

    #[test]
    fn clicking_a_result_respects_the_link_switch_and_the_active_pane() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        let second = chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        tab.focus_chart(second);
        open(&mut tab, "AMD", &ctx);
        assert_eq!(tab.charts[0].symbol, "BTCUSDT");
        assert_eq!(tab.charts[1].symbol, "AMD");
        tab.set_sync(
            crate::model::ChartSyncSettings {
                symbol: true,
                ..tab.sync
            },
            &ctx,
        );
        open(&mut tab, "NVDA", &ctx);
        assert!(
            tab.charts
                .iter()
                .all(|c| c.symbol == "NVDA"
                    && c.source == local_charts_market_core::DataSource::Ibkr)
        );
    }

    #[test]
    fn opening_a_screened_chart_normalizes_share_class_tickers_for_the_active_feed() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        lock(&tab.screener.panel).prefs.source = DataSource::Yahoo;
        open(&mut tab, "BRK.B", &ctx);
        assert_eq!(tab.charts[0].source, DataSource::Yahoo);
        assert_eq!(tab.charts[0].symbol, "BRK-B");

        lock(&tab.screener.panel).prefs.source = DataSource::Ibkr;
        open(&mut tab, "BRK-B", &ctx);
        assert_eq!(tab.charts[0].source, DataSource::Ibkr);
        assert_eq!(tab.charts[0].symbol, "BRK.B");
    }

    #[test]
    fn watchlist_page_and_feed_have_independent_results_and_stale_rows_clear_on_edit() {
        use crate::model::watchlist::Watchlist;
        let mut list = Watchlist::new("Stocks");
        list.push_unchecked(WatchlistInstrument::from_market(
            DataSource::Ibkr,
            "AAPL",
            "AAPL",
        ));
        let mut panel = Panel::default();
        panel.prefs.watchlist = Some(list.id);
        panel.sync_watchlist(std::slice::from_ref(&list));
        let key = scan_key(&panel.prefs);
        panel.prefs.watchlist_page = 1;
        assert_ne!(scan_key(&panel.prefs), key);
        panel.prefs.watchlist_page = 0;
        panel.prefs.source = DataSource::Schwab;
        assert_ne!(scan_key(&panel.prefs), key);
        panel.prefs.source = DataSource::Ibkr;
        panel.progress.checked = 1;
        list.push_unchecked(WatchlistInstrument::from_market(
            DataSource::Ibkr,
            "MSFT",
            "MSFT",
        ));
        panel.sync_watchlist(std::slice::from_ref(&list));
        assert_eq!(panel.progress.checked, 0);
        assert_eq!(panel.watchlist.as_ref().unwrap().eligible, ["AAPL", "MSFT"]);
        assert!(panel.job.is_none());
        panel.sync_watchlist(&[]);
        assert!(panel.watchlist.is_none());
        assert_eq!(
            panel.prefs.candidates(LIMIT, None).unwrap_err(),
            Problem::Watchlist
        );
    }

    #[test]
    fn scan_diff_tracks_entered_and_exited_tickers_per_screen() {
        let membership = |matched: &[&str], rejected: &[&str]| ScanMembership {
            matched: matched.iter().map(|v| (*v).to_owned()).collect(),
            rejected: rejected.iter().map(|v| (*v).to_owned()).collect(),
        };
        let first = membership(&["AAPL", "MSFT", "NVDA"], &["AMD"]);
        // AAPL was rechecked and failed. NVDA lacked one required input or
        // left the shortlist. AVGO was never evaluated in the previous pass.
        let second = membership(&["MSFT", "AMD", "AVGO"], &["AAPL"]);
        let diff = ScanDiff::compute(&first, &second);
        assert_eq!(diff.entered, vec!["AMD"]);
        assert_eq!(diff.exited, vec!["AAPL"]);
        assert_eq!(diff.no_current, vec!["NVDA"]);
        assert_eq!(diff.no_previous, vec!["AVGO"]);
        assert_eq!(ScanDiff::compute(&second, &second), ScanDiff::default());
    }

    #[test]
    fn importing_a_single_export_preserves_existing_names_and_restores_the_view() {
        use crate::model::screener::{Column, Section};
        let tab = empty_workspace(1);
        let mut panel = lock(&tab.screener.panel);
        let original = SavedScreen::capture(&panel.prefs, Section::Overview);
        let name = "A".repeat(64);
        panel.import_screens(&tab.store, vec![(name.clone(), original.clone())]);
        panel.prefs.source = DataSource::Schwab;
        let mut incoming = original.clone();
        incoming.section = Section::Averages;
        incoming.sort_column = Some(Column::Dollars);
        incoming.sort_ascending = Some(true);
        incoming.ma_dollars = true;
        let json = screens::export_json(&name, &incoming).unwrap();
        for _ in 0..2 {
            panel.import_screens(&tab.store, screens::parse_import_json(&json).unwrap());
            assert!(panel.error.is_none());
            assert_eq!(panel.view.current_section(), Section::Averages);
            let active = panel.view.current_screen_name().unwrap();
            assert_eq!(active, format!("{} (2)", "A".repeat(60)));
            let store = lock(&tab.store);
            let library = store.stock_screens().unwrap();
            assert_eq!(library.len(), 2);
            assert_eq!(library[&name], original);
            assert_eq!(library[active], incoming);
            let saved = store.setting::<Preferences>(KEY).unwrap();
            assert_eq!(saved.source, DataSource::Schwab);
            assert_eq!(saved.sort_column, incoming.sort_column);
            assert!(saved.ma_dollars);
        }
    }

    #[test]
    fn portable_template_export_import_round_trips_and_strips_extra_fields() {
        let prefs = Preferences {
            source: DataSource::Schwab,
            custom: true,
            selected_mas: 0b0011_0101,
            ma_dollars: true,
            sort_column: Some(crate::model::screener::Column::Dollars),
            sort_ascending: Some(false),
            columns: vec![crate::model::screener::Column::Rsi],
            ..Preferences::default()
        };
        let screen = SavedScreen::capture(&prefs, crate::model::screener::Section::Averages);
        let json = screens::export_json("  Momentum\nBreakout  ", &screen).unwrap();
        assert!(!json.contains("Schwab"));
        assert!(!json.contains("lists"));
        // Inject untrusted fields to confirm import strictly ignores them.
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["api_key"] = "secret".into();
        value["screens"][0]["screen"]["lists"] = serde_json::json!({"Ibkr": "AAPL"});
        let imported = screens::parse_import_json(&value.to_string()).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].0, "MomentumBreakout");
        assert_eq!(imported[0].1, screen);

        // Invalid bundles are rejected cleanly.
        assert_eq!(
            screens::parse_import_json("{}"),
            Err(screens::ImportError::Invalid)
        );
        assert_eq!(
            screens::parse_import_json(&"x".repeat(screens::MAX_TEMPLATE_BYTES + 1)),
            Err(screens::ImportError::TooLarge)
        );
        let mut bad = value.clone();
        bad["version"] = 99.into();
        assert_eq!(
            screens::parse_import_json(&bad.to_string()),
            Err(screens::ImportError::Invalid)
        );
    }
}
