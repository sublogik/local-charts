//! The workspace owns one screen. Closing or changing parameters drops the old
//! worker so results for another period or another account can never land in the table.
use super::{ChartWorkspace, WorkspaceAction};
use crate::i18n::tr;
use crate::model::screener::{Preferences, Problem, SOURCES};
use crate::model::watchlist::WatchlistInstrument;
use crate::service::provider_message;
use crate::service::screener::local;
use crate::service::screener::{Cache, Failure, Job, LIMIT, Progress, Screen, Universe};
use crate::ui::workspace::screener::{Action, Input, View};
use degenview_market_core::lock::lock;
use degenview_market_core::{DataSource, InstrumentId};
use eframe::egui;

pub(super) const KEY: &str = "equity_screener.v1";

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    prefs: Preferences,
    progress: Progress,
    cache: Cache,
    error: Option<String>,
    job: Option<Job>,
    file_job: Option<local::Job>,
    daily: Option<std::path::PathBuf>,
    view: View,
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
        self.view.clear_filter();
    }

    fn run(&mut self, ctx: &egui::Context) {
        self.reset();
        if self.daily.is_some() {
            self.open_file(ctx, true, true);
            return;
        }
        let universe = match self.prefs.candidates(LIMIT) {
            Ok(None) => Universe::UsStocks,
            Ok(Some(list)) => Universe::Symbols(self.prefs.source, list),
            Err(problem) => {
                self.error = Some(match problem {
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
        if self.job.is_none() {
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
    fn frame(
        &mut self,
        ctx: &egui::Context,
        flags: &crate::model::watchlist::layout::Flags,
    ) -> Option<Action> {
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
        }
        let previous = self.prefs.clone();
        let p = &self.progress;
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
                daily: self.daily.is_some(),
                busy: self.job.is_some() || self.file_job.is_some(),
                rows: &p.rows,
                checked: p.checked,
                total: p.total,
                unavailable: p.unavailable,
                missing_extended: p.missing_extended,
                pending_averages: p.pending_averages,
                stamp: p.stamp,
                problem: error.as_deref(),
            },
        );
        if !self.prefs.same_request(&previous) {
            self.reset();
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

    pub(super) fn show_screener(&mut self, ctx: &egui::Context) {
        if !self.screener.open {
            return;
        }
        let before_prefs = self.screener.prefs.clone();
        let before = before_prefs.saved.clone();
        let action = self.screener.frame(ctx, lock(&self.watchlist).flags());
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
                        self.screener.error=Some(tr!("Another window changed this screen. Save your edits under a new name.").to_owned());
                    }
                }
                Err(e) => {
                    self.screener.prefs.saved = before;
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
                .all(|c| c.symbol == "NVDA" && c.source == degenview_market_core::DataSource::Ibkr)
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
}
