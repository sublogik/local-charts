//! The workspace owns one screen. Closing or changing parameters drops the old
//! worker so results for another period or another account can never land in the table.
use super::{ChartWorkspace, WorkspaceAction};
use crate::i18n::{tr, tr_n};
use crate::model::screener::{
    Preferences, Problem, SOURCES, Screen as SavedScreen, WatchlistPreview,
};
use crate::model::watchlist::{Watchlist, WatchlistInstrument};
use crate::service::provider_message;
use crate::service::screener::local;
use crate::service::screener::{Cache, Failure, Job, LIMIT, Progress, Screen, Universe};
use crate::service::system::file_dialog;
use crate::service::work_queue::{self, Pending};
use crate::ui::workspace::screener::{Action, Input, ScanDiff, ScanMembership, View, screens};
use eframe::egui;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub(super) const KEY: &str = "equity_screener.v1";
const MAX_PREVIOUS_SCANS: usize = 32;

enum TemplateResult {
    Cancelled,
    Exported,
    Imported(Vec<(String, SavedScreen)>),
    Invalid,
    IoError,
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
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
    pub(super) fn set_ma_dollars(&mut self, dollars: bool) {
        self.prefs.ma_dollars = dollars;
    }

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
        ctx: &egui::Context,
        flags: &crate::model::watchlist::layout::Flags,
        lists: &[Watchlist],
        preferred_watchlist: Option<crate::model::watchlist::EntryId>,
    ) -> Option<Action> {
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
            ctx,
            &mut self.prefs,
            Input {
                flags: Some(flags),
                watchlists: lists,
                preferred_watchlist,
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

    pub(super) fn open_screener(&mut self) {
        let defaults = || {
            let mut prefs = Preferences::default();
            if let Some(chart) = self.focused_market_chart()
                && SOURCES.contains(&chart.source)
            {
                prefs.source = chart.source;
            }
            prefs
        };
        let mut prefs = lock(&self.store)
            .setting::<Preferences>(KEY)
            .filter(|p| SOURCES.contains(&p.source))
            .unwrap_or_else(defaults);
        if !prefs.same_request(&self.screener.prefs) {
            self.screener.reset();
        }
        match lock(&self.store).stock_screens() {
            Ok(library) => prefs.saved = library,
            Err(e) => {
                self.screener.error = Some(tr!("Could not read saved screens. {error}", error = e))
            }
        }
        self.watchlist_pane
            .sync_ma_selection(prefs.selected_mas, prefs.ma_dollars);
        self.screener.prefs = prefs;
        self.screener.open = true;
    }

    fn import_screens(&mut self, imported: Vec<(String, SavedScreen)>) {
        let count = imported.len() as u64;
        let mut single = None;
        // Merge with the current library, including edits made while the file
        // chooser was open. Release the guard before saving the active screen.
        let result = {
            let store = lock(&self.store);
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
        self.screener.notice = None;
        match result {
            Ok((latest, true)) => {
                self.screener.prefs.saved = latest;
                self.screener.error = None;
                if let Some((name, screen)) = single {
                    self.screener.reset();
                    self.screener.view.open_imported_screen(
                        &mut self.screener.prefs,
                        &name,
                        &screen,
                    );
                    let prefs = &self.screener.prefs;
                    self.watchlist_pane
                        .sync_ma_selection(prefs.selected_mas, prefs.ma_dollars);
                    if let Err(error) = lock(&self.store).set_setting(KEY, prefs) {
                        self.screener.error =
                            Some(tr!("Could not save it: {error}", error = error));
                        return;
                    }
                }
                self.screener.notice = Some(tr_n!(
                    count,
                    "Imported {count} screen.",
                    "Imported {count} screens."
                ));
            }
            Ok((latest, false)) => {
                self.screener.prefs.saved = latest;
                self.screener.error = Some(
                    tr!("Another window changed this screen. Save your edits under a new name.")
                        .to_owned(),
                );
            }
            Err(error) => {
                self.screener.error = Some(tr!("Could not save it: {error}", error = error))
            }
        }
    }

    pub(super) fn show_screener(&mut self, ctx: &egui::Context) {
        if !self.screener.open {
            return;
        }
        if let Some(outcome) = self
            .screener
            .template_job
            .as_mut()
            .and_then(|p| p.poll_or(|| TemplateResult::IoError))
        {
            self.screener.template_job = None;
            match outcome {
                TemplateResult::Cancelled => {}
                TemplateResult::Exported => {
                    self.screener.error = None;
                    self.screener.notice = Some(tr!("Screen exported.").to_owned());
                }
                TemplateResult::Invalid => {
                    self.screener.notice = None;
                    self.screener.error = Some(tr!("Invalid screen template file.").to_owned());
                }
                TemplateResult::IoError => {
                    self.screener.notice = None;
                    self.screener.error =
                        Some(tr!("Could not read or write the template file.").to_owned());
                }
                TemplateResult::Imported(imported) => self.import_screens(imported),
            }
        }
        let before_prefs = self.screener.prefs.clone();
        let before = before_prefs.saved.clone();
        let action = {
            let store = lock(&self.watchlist);
            self.screener.frame(
                ctx,
                store.flags(),
                store.lists(),
                self.watchlist_pane.selected_list_id(),
            )
        };
        let Some(action) = action else {
            if self.screener.prefs != before_prefs {
                let prefs = &self.screener.prefs;
                self.watchlist_pane
                    .sync_ma_selection(prefs.selected_mas, prefs.ma_dollars);
                if let Err(err) = lock(&self.store).set_setting(KEY, prefs) {
                    self.screener.error = Some(err.to_string());
                }
            }
            return;
        };
        if matches!(&action, Action::Save) {
            match lock(&self.store).edit_stock_screens(&before, &self.screener.prefs.saved) {
                Ok((latest, ok)) => {
                    self.screener.prefs.saved = latest;
                    if !ok {
                        self.screener.prefs.pinned_screens = before_prefs.pinned_screens;
                        self.screener.error=Some(tr!("Another window changed this screen. Save your edits under a new name.").to_owned());
                    }
                }
                Err(e) => {
                    self.screener.prefs.saved = before;
                    self.screener.prefs.pinned_screens = before_prefs.pinned_screens;
                    self.screener.error = Some(tr!("Could not save it: {error}", error = e));
                }
            }
        }
        let prefs = &self.screener.prefs;
        self.watchlist_pane
            .sync_ma_selection(prefs.selected_mas, prefs.ma_dollars);
        if let Err(err) = lock(&self.store).set_setting(KEY, prefs) {
            self.screener.error = Some(err.to_string());
        }
        match action {
            Action::Save => {}
            Action::SecSettings => {
                self.error_outbox.push(WorkspaceAction::OpenSecSettings);
            }
            Action::ExportTemplate => {
                let name = self
                    .screener
                    .view
                    .current_screen_name()
                    .unwrap_or("Screen")
                    .to_owned();
                let screen = SavedScreen::capture(
                    &self.screener.prefs,
                    self.screener.view.current_section(),
                );
                let title = tr!("Export screen");
                self.screener.template_job =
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
                self.screener.template_job =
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
            Action::Flag(tickers) => {
                let items: Vec<_> = tickers
                    .iter()
                    .map(|ticker| InstrumentId::new(prefs.source, ticker))
                    .collect();
                lock(&self.watchlist).toggle_flags(&items);
            }
            Action::Run => self.screener.run(ctx),
            Action::Daily => self.screener.open_file(ctx, true, false),
            Action::Snapshot => self.screener.open_file(ctx, false, false),
            Action::Unload => {
                self.screener.reset();
                self.screener.daily = None;
                self.screener.view.unload();
            }
            Action::Stop => {
                self.screener.job = None;
                self.screener.file_job = None;
            }
            Action::Close => {
                self.screener.job = None;
                self.screener.file_job = None;
                self.screener.open = false;
            }
            Action::Chart(ticker) => {
                self.screener.job = None;
                self.screener.file_job = None;
                self.screener.open = false;
                self.open_screened_chart(&ticker, ctx);
            }
        }
    }

    fn open_screened_chart(&mut self, ticker: &str, ctx: &egui::Context) {
        let source = self.screener.prefs.source;
        let symbol = if source == DataSource::Yahoo {
            stock_ticker(ticker, DataSource::Ibkr, source)
        } else {
            stock_ticker(ticker, DataSource::Yahoo, source)
        };
        let item = WatchlistInstrument::from_market(source, &symbol, &symbol);
        if let Some(id) = self.symbol_leader() {
            self.replace_chart_market(id, &item, None, ctx);
        } else {
            self.add_chart_for(&InstrumentId::new(source, &symbol), ctx);
        }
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

    #[test]
    fn stock_feeds_switch_the_linked_grid_in_one_undo_and_keep_the_preferred_session() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        let second = chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        tab.focus_chart(second);
        tab.open_screened_chart("NVDA", &ctx);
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
        tab.open_screened_chart("NVDA", &ctx);
        tab.select_stock_feed(DataSource::Yahoo, &ctx);
        tab.open_screener();
        assert_eq!(tab.screener.prefs.source, DataSource::Yahoo);
        tab.screener.prefs.source = DataSource::Ibkr;
        lock(&tab.store)
            .set_setting(KEY, &tab.screener.prefs)
            .unwrap();
        tab.screener.open = false;
        tab.select_stock_feed(DataSource::Ibkr, &ctx);
        tab.select_stock_feed(DataSource::Yahoo, &ctx);
        tab.open_screener();
        assert_eq!(tab.screener.prefs.source, DataSource::Ibkr);
        assert_eq!(tab.charts[0].source, DataSource::Yahoo);
    }

    #[test]
    fn clicking_a_result_respects_the_link_switch_and_the_active_pane() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        chart_with_drawings(&mut tab, "BTCUSDT", &[]);
        let second = chart_with_drawings(&mut tab, "ETHUSDT", &[]);
        tab.focus_chart(second);
        tab.open_screened_chart("AMD", &ctx);
        assert_eq!(tab.charts[0].symbol, "BTCUSDT");
        assert_eq!(tab.charts[1].symbol, "AMD");
        tab.set_sync(
            crate::model::ChartSyncSettings {
                symbol: true,
                ..tab.sync
            },
            &ctx,
        );
        tab.open_screened_chart("NVDA", &ctx);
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
        tab.screener.prefs.source = DataSource::Yahoo;
        tab.open_screened_chart("BRK.B", &ctx);
        assert_eq!(tab.charts[0].source, DataSource::Yahoo);
        assert_eq!(tab.charts[0].symbol, "BRK-B");

        tab.screener.prefs.source = DataSource::Ibkr;
        tab.open_screened_chart("BRK-B", &ctx);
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
        let mut tab = empty_workspace(1);
        let original = SavedScreen::capture(&tab.screener.prefs, Section::Overview);
        let name = "A".repeat(64);
        tab.import_screens(vec![(name.clone(), original.clone())]);
        tab.screener.prefs.source = DataSource::Schwab;
        let mut incoming = original.clone();
        incoming.section = Section::Averages;
        incoming.sort_column = Some(Column::Dollars);
        incoming.sort_ascending = Some(true);
        incoming.ma_dollars = true;
        let json = screens::export_json(&name, &incoming).unwrap();
        for _ in 0..2 {
            tab.import_screens(screens::parse_import_json(&json).unwrap());
            assert!(tab.screener.error.is_none());
            assert_eq!(tab.screener.view.current_section(), Section::Averages);
            let active = tab.screener.view.current_screen_name().unwrap();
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
