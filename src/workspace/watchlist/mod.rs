//! The watchlist sidebar: drawing it and acting on what it reports.

mod history;
mod positions;
mod sources;
use super::alerts::AlertRequest;
use super::panel::Snapshots;
use super::{ChartWorkspace, WorkspaceAction};
use crate::host::sidebar as preferences;
use crate::i18n::tr;
use crate::model::alert::AlertAsset;
use crate::model::chart::events::new_york;
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::model::watchlist::text::ImportReport;
use crate::model::watchlist::{EntryId, WatchlistError, WatchlistInstrument, WatchlistNotice};
use crate::service::ma_alerts::{self, MaAlertRule};
use crate::service::screener::levels;
use crate::service::system::file_dialog;
use crate::service::work_queue::{self, Pending};
use crate::ui::fundamentals::financials::Place;
use crate::ui::watchlist::sidebar::{
    self, WatchlistAction, WatchlistSidebarInput, WatchlistSidebarState,
};
use crate::ui::watchlist::{
    appearance::Preferences,
    values::{Extra, Revisions},
};
use degenview_fundamentals::{Part, Priority};
use eframe::egui;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::session;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Shows why a change was refused. A failed save already shows the store's own message.
fn report_watchlist(slot: &mut Option<WatchlistNotice>, result: Result<(), WatchlistError>) {
    match result {
        Ok(()) | Err(WatchlistError::SaveFailed) => {}
        Err(error) => *slot = Some(error.notice()),
    }
}

/// A watchlist keyboard shortcut deferred across a detached-Watchlist reclaim so it always runs
/// on the live reclaimed pane rather than a stale hidden shell.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WatchlistShortcut {
    ChangeList,
    ChooseList(Option<WatchlistInstrument>),
    AddFocused(Option<WatchlistInstrument>),
}

/// Minimum docked Watchlist sidebar width when the 2 `frame::controls` buttons (+42 pt) are
/// mounted beside the 4 Watchlist header icons, preventing any selector/button overlap.
pub(crate) const DOCKED_MIN_WIDTH: f32 = crate::ui::watchlist::style::MIN_WIDTH + 42.0;
/// A new list seeded from a continuous chart is created with its first dated contract.
/// Dismissing the picker can therefore leave both existing and new lists untouched.
pub(crate) enum PickerTarget {
    Existing(EntryId),
    New(String),
}

/// Host/workspace-level effects left over after `WatchlistPane::apply_store_actions` commits all
/// `WatchlistStore` mutations and local UI transitions.
pub(crate) enum WatchlistEffect {
    Open(WatchlistInstrument),
    AddChart(WatchlistInstrument),
    OpenInNewTab(WatchlistInstrument),
    OpenPicker {
        target: PickerTarget,
        contract: Option<String>,
    },
    CreateAlert(WatchlistInstrument),
    EditAlert(crate::model::alert::AlertId),
    SetAlertState {
        id: crate::model::alert::AlertId,
        state: crate::model::alert::AlertState,
    },
    OpenAlerts,
    OpenPortfolio,
    ReadNews(crate::model::news::StoryTarget),
    OpenFinancials {
        instrument: InstrumentId,
        place: Place,
    },
    OpenSecSettings,
}

/// Everything a detached Watchlist tab reads while drawing.
pub(crate) struct DetachedWatchlistInput<'a> {
    pub(crate) watchlist: &'a Arc<std::sync::Mutex<crate::store::watchlist::WatchlistStore>>,
    pub(crate) quotes: &'a crate::service::watchlist_quotes::WatchlistQuoteBook,
    pub(crate) coordinator: &'a crate::service::watchlist_quotes::WatchlistQuoteCoordinator,
    pub(crate) account: Option<&'a crate::host::account::AccountHost>,
    pub(crate) alerts: &'a Arc<[crate::model::alert::PriceAlert]>,
    pub(crate) rates: &'a crate::model::alert::FxRates,
    pub(crate) news: Option<&'a crate::host::news::NewsHost>,
    pub(crate) screener: &'a crate::workspace::screener::Screener,
    pub(crate) fundamentals: Option<&'a crate::host::fundamentals::FundamentalsHost>,
    pub(crate) cards: Option<&'a crate::host::portfolio::card::PortfolioCardEnv>,
    pub(crate) store: &'a crate::store::SharedStore,
    pub(crate) focused_market: Option<&'a InstrumentId>,
    pub(crate) replaying: bool,
}

fn continuous_symbol(item: &WatchlistInstrument) -> Option<&str> {
    let market = &item.instrument;
    market
        .source
        .is_continuous_future(&market.symbol)
        .then_some(market.symbol.as_str())
}

/// Asks for a file of watchlist symbols and reads it, on the workers that wait on the user. The
/// answer is `None` when the user cancels.
fn read_import_file(ctx: &egui::Context) -> Pending<Result<Option<String>, String>> {
    work_queue::SNAPSHOTS.start(Some(ctx.into()), || {
        file_dialog::choose_csv(tr!("Choose watchlist symbols")).and_then(|path| {
            path.map(|path| {
                file_dialog::read_text_up_to(&path, crate::model::watchlist::text::MAX_IMPORT_BYTES)
            })
            .transpose()
        })
    })
}

/// Asks where to save the watchlist `name` and writes `text` there, on the workers that wait on
/// the user.
fn export_to_file(ctx: &egui::Context, name: &str, text: String) -> Pending<Result<(), String>> {
    let file_name = crate::model::watchlist::text::export_file_name(name);
    work_queue::SNAPSHOTS.start(Some(ctx.into()), move || {
        file_dialog::choose_save_path(tr!("Export watchlist"), &file_name)
            .and_then(|path| {
                path.map(|path| file_dialog::write_text(&path, &text))
                    .transpose()
            })
            .map(|_| ())
    })
}

/// What a drawn frame of the lists came to.
pub(super) struct Drawn {
    pub(super) actions: Vec<WatchlistAction>,
    /// The row lit: the only stock a focused socket follows.
    pub(super) selected: Option<InstrumentId>,
    /// What to tell the person, and whether it is a failure.
    pub(super) messages: Vec<(String, bool)>,
}

/// The watchlist sidebar's side of a tab: whether it shows, its own view state, what it last had
/// to say, and the requests it hands to the rest of the tab (a list for the symbol picker to add
/// to, a market to open in a new tab).
#[derive(Default)]
pub(crate) struct WatchlistPane {
    /// Saved with the tab and its layouts.
    visible: bool,
    sidebar: WatchlistSidebarState,
    ledger: positions::Ledger,
    sources: sources::Sources,
    alert_source: std::sync::Arc<[crate::model::alert::PriceAlert]>,
    alert_rows: std::collections::HashMap<String, Vec<crate::model::alert::PriceAlert>>,
    alert_revision: u64,
    preferences: crate::store::frame_cache::ChangeCached<Preferences>,
    applied_width: Option<u16>,
    last_width: Option<u16>,
    width_drag: bool,
    sent: std::cell::Cell<Option<(u64, Instant)>>,
    levels: StockLevels,
    import_report: Option<ImportReport>,
    /// Why the last change was refused, until dismissed.
    notice: Option<WatchlistNotice>,
    /// The export being written.
    file_result: Option<Pending<Result<(), String>>>,
    /// Which list receives a picker result, independent of the visible sidebar or linked charts.
    picker_target: Option<PickerTarget>,
    /// A row asked to open in a new tab; the app opens it after the frame.
    open_in_new_tab: Option<WatchlistInstrument>,
    /// A button under the detail card asked for the Financials window.
    open_financials: Option<(InstrumentId, Place)>,
    /// The detail card asked for the SEC settings.
    open_sec_settings: bool,
}

#[derive(Default)]
struct StockLevels {
    key: Option<InstrumentId>,
    since: Option<Instant>,
    base: Option<levels::Snapshot>,
    pending: Option<Pending<Result<levels::Snapshot, String>>>,
    alerts: crate::store::frame_cache::ChangeCached<ma_alerts::Thresholds>,
}

/// Read and edit under one store lock so two tabs cannot overwrite one another. A rule set
/// from a newer build that this version cannot decode must survive an attempted edit intact.
fn save_ma_alert(
    store: &crate::store::Store,
    id: &InstrumentId,
    edit: ma_alerts::Edit,
) -> rusqlite::Result<bool> {
    let mut rules: Vec<MaAlertRule> = store
        .setting_strict(ma_alerts::SETTING_KEY)?
        .unwrap_or_default();
    ma_alerts::apply(&mut rules, id, edit);
    store.set_setting(ma_alerts::SETTING_KEY, &rules)?;
    Ok(edit.within_pct.is_some())
}

/// Reprices same-day regular-session moving averages using a fresher same-source regular mark.
/// Extended-hours trades are never mixed into regular-session SMAs (`quote.shown().last` uses
/// `regular_close` and `regular_close_ms` whenever extended hours is active).
fn reprice_regular_session(
    base: levels::Snapshot,
    quote: &WatchlistQuote,
) -> Option<levels::Snapshot> {
    if !matches!(quote.freshness, Freshness::Live | Freshness::MarketClosed)
        || quote.delayed
        || quote.previous_close_only
    {
        return None;
    }
    let mark = quote.shown().last.filter(|p| p.is_finite() && *p > 0.0)?;
    let priced_ms = quote.extended.map_or(quote.timestamp_ms, |extended| {
        Some(extended.regular_close_ms)
    })?;
    if priced_ms < base.fetched_ms {
        return None;
    }
    // A provider can publish the last extended trade without a separate
    // extended-hours block. "Market closed" alone does not make it the close.
    let day = session::local_day(priced_ms);
    if day != base.levels.day
        || !session::is_trading_day(day)
        || !(session::open_ms(day)..=session::close_ms(day)).contains(&priced_ms)
    {
        return None;
    }
    let levels = base.levels.marked(base.levels.day, mark)?;
    Some(levels::Snapshot {
        fetched_ms: priced_ms,
        levels,
    })
}

/// Reuse a same-day snapshot beyond its normal lifetime only when a newer
/// regular quote can bring it up to date. Always retain the original base so
/// another tick is measured against the same history, without compounding.
fn warm_sidebar_levels(
    base: levels::Snapshot,
    quote: Option<&WatchlistQuote>,
    now_ms: i64,
) -> Option<levels::Snapshot> {
    if levels::day_rolled(base, now_ms) {
        return None;
    }
    quote
        .and_then(|q| reprice_regular_session(base, q))
        .or_else(|| levels::is_fresh(base, now_ms).then_some(base))
}

/// Worker only. The first lookup can read disk. A warm mark on cached history
/// saves a provider request even when that history is over a minute old.
fn initial_sidebar_levels(
    stock: &InstrumentId,
    quote: Option<&WatchlistQuote>,
    now_ms: i64,
) -> Result<levels::Snapshot, String> {
    if quote.is_some()
        && let Some(base) = levels::cached(stock.source, &stock.symbol)
        && warm_sidebar_levels(base, quote, now_ms).is_some()
    {
        return Ok(base);
    }
    levels::fetch(stock.source, &stock.symbol, now_ms)
        .map_err(|e| crate::service::provider_message::message(&e))
}

impl WatchlistPane {
    /// Something else has the keyboard now.
    pub(super) fn release_keys(&mut self) {
        self.sidebar.disarm();
    }

    pub(super) fn sync_ma_selection(&mut self, mask: u16, dollars: bool) {
        self.sidebar.stock.selected = Some(mask);
        self.sidebar.stock.dollars = dollars;
    }

    /// Let the user scroll through symbols without launching one request per row.
    /// A closed panel, hidden tab or a replaced stock cannot consume an old reply.
    fn sync_levels(&mut self, ctx: &egui::Context, quote: Option<&WatchlistQuote>, now_ms: i64) {
        let card = &mut self.sidebar.stock;
        let job = &mut self.levels;
        if job.key != card.request {
            *job = StockLevels {
                key: card.request.clone(),
                since: Some(Instant::now()),
                base: None,
                pending: None,
                alerts: Default::default(),
            };
            card.data = None;
            card.alerts = Default::default();
        }
        let Some(id) = &job.key else { return };
        if card.retry {
            card.retry = false;
            job.base = None;
            let stock = id.clone();
            job.pending = Some(work_queue::start_for(
                stock.source,
                Some(ctx.into()),
                move || {
                    levels::refresh(stock.source, &stock.symbol, crate::clock::now_ms())
                        .map_err(|e| crate::service::provider_message::message(&e))
                },
            ));
            return;
        }
        if let Some(pending) = &mut job.pending {
            if let Some(reply) = pending.poll_or(|| Err(tr!("Unavailable").to_owned())) {
                match reply {
                    Ok(snapshot) => {
                        job.base = Some(snapshot);
                        let shown = quote
                            .and_then(|q| reprice_regular_session(snapshot, q))
                            .unwrap_or(snapshot);
                        card.data = Some(Ok(shown));
                    }
                    Err(err) => {
                        job.base = None;
                        card.data = Some(Err(err));
                    }
                }
                job.pending = None;
                card.retry = false;
            }
            return;
        }
        if let Some(mut base) = job.base {
            if let Some(cached) = levels::in_memory(id.source, &id.symbol)
                && cached.fetched_ms > base.fetched_ms
            {
                base = cached;
                job.base = Some(base);
            }
            let shown = quote
                .and_then(|q| reprice_regular_session(base, q))
                .unwrap_or(base);
            card.data = Some(Ok(shown));
            if !levels::needs_sidebar_refresh(base, now_ms) {
                return;
            }
            let stock = id.clone();
            job.pending = Some(work_queue::start_for(
                stock.source,
                Some(ctx.into()),
                move || {
                    levels::fetch(stock.source, &stock.symbol, crate::clock::now_ms())
                        .map_err(|e| crate::service::provider_message::message(&e))
                },
            ));
            return;
        }
        if card.data.is_some() {
            return;
        }
        if let Some(held) = levels::in_memory(id.source, &id.symbol)
            && let Some(shown) = warm_sidebar_levels(held, quote, now_ms)
        {
            job.base = Some(held);
            card.data = Some(Ok(shown));
            ctx.request_repaint();
            return;
        }
        let delay = Duration::from_millis(500);
        let elapsed = job.since.get_or_insert_with(Instant::now).elapsed();
        if elapsed < delay {
            ctx.request_repaint_after(delay - elapsed);
            return;
        }
        let stock = id.clone();
        let quote = quote.cloned();
        job.pending = Some(work_queue::start_for(
            stock.source,
            Some(ctx.into()),
            move || initial_sidebar_levels(&stock, quote.as_ref(), crate::clock::now_ms()),
        ));
    }

    fn load_preferences(&mut self, store: &crate::store::SharedStore) -> Arc<Preferences> {
        let before = {
            let db = lock(store);
            self.preferences.get(db.change_stamp(), || {
                preferences::load(&db).unwrap_or_default()
            })
        };
        self.sidebar.preferences = Arc::clone(&before);
        if self.sidebar.stock.list_folded != before.folded {
            self.sidebar.stock.list_folded = before.folded;
        }
        before
    }

    fn save_preferences(
        &mut self,
        store: &crate::store::SharedStore,
        ctx: &egui::Context,
        before: Arc<Preferences>,
    ) {
        if before.folded != self.sidebar.stock.list_folded {
            Arc::make_mut(&mut self.sidebar.preferences).folded = self.sidebar.stock.list_folded;
        }
        let after = &self.sidebar.preferences;
        if !Arc::ptr_eq(&before, after) && before != *after {
            if preferences::save(&lock(store), &before, after).is_err() {
                self.notice = Some(WatchlistNotice::new(tr!("Couldn’t Save"),
                    tr!("The sidebar settings changed or could not be read. Your saved choices were kept.").to_string()));
                self.applied_width = None;
                ctx.request_repaint();
            } else {
                preferences::repaint(ctx);
            }
        }
    }

    /// A slot shares the sidebar's presentation settings, but its width belongs to the grid.
    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        shots: &Snapshots<'_>,
        owner: u64,
    ) -> Drawn {
        let before = self.load_preferences(shots.store);
        let drawn = self.draw_lists(ui, ctx, shots, owner);
        self.save_preferences(shots.store, ctx, before);
        drawn
    }

    fn draw_lists(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        shots: &Snapshots<'_>,
        owner: u64,
    ) -> Drawn {
        let mut messages = Vec::new();
        let (averages, dollars) = shots.screener.averages();
        self.sync_ma_selection(averages, dollars);
        let dollars_before = self.sidebar.stock.dollars;
        if let Some(export) = &mut self.file_result {
            if let Some(Err(error)) = export.poll() {
                self.notice = Some(WatchlistNotice::new(tr!("File Error"), error));
            }
            if !export.is_pending() {
                self.file_result = None;
            }
        }
        let viewport = ctx.viewport_id();
        let wake = ctx.clone();
        let notify = crate::service::notify::Notify::new(move || wake.request_repaint_of(viewport));
        let account = shots.account.map(|host| host.view());
        self.ledger
            .update(shots.store, notify.clone(), account.as_ref());
        self.sources.poll(crate::clock::now_ms());
        if !Arc::ptr_eq(&self.alert_source, shots.alerts) {
            self.alert_source.clone_from(shots.alerts);
            self.alert_rows.clear();
            for alert in self.alert_source.iter() {
                self.alert_rows
                    .entry(alert.asset.key())
                    .or_default()
                    .push(alert.clone());
            }
            self.alert_revision = self.alert_revision.wrapping_add(1);
        }
        let (actions, selected) = {
            let store = lock(shots.watchlist);
            let lists = store.lists();
            let flags = store.flags();
            let (book, now_ms) = (shots.quotes, crate::clock::now_ms());
            let quote = |id: &InstrumentId| book.get_at_chart(id, now_ms);
            let (trends, month) = crate::service::month_trends().snapshot_with_revision();
            let (intraday, day) = self.sources.day.snapshot_with_revision();
            let store_notice = store
                .last_error()
                .map(|message| WatchlistNotice::new(tr!("Couldn\u{2019}t Save"), message));
            let host = shots.fundamentals;
            let fundamentals = |id: &InstrumentId| {
                let parts = [Part::Actions, Part::Filings, Part::Facts];
                host.and_then(|host| host.view(ctx, id, &parts, Priority::Interactive))
            };
            let volume = |id: &InstrumentId| crate::service::month_trends().volume(&id.key());
            let known = |id: &InstrumentId| host.and_then(|h| h.peek(id));
            let headlines = |id: &InstrumentId| shots.news?.headlines(id);
            let position = |key: &str| self.ledger.get(key);
            let charts: Vec<_> = if lists.iter().any(|l| l.entries.is_empty()) {
                shots
                    .charts
                    .iter()
                    .filter(|c| c.is_market())
                    .map(|c| WatchlistInstrument::from_market(c.source, &c.symbol, &c.symbol))
                    .collect()
            } else {
                Vec::new()
            };
            let input = WatchlistSidebarInput {
                extra: Extra {
                    revision: Some(Revisions {
                        quotes: book.revision(),
                        positions: self.ledger.revision,
                        alerts: self.alert_revision,
                        daily: self.sources.daily.revision,
                        intraday: day,
                        month,
                        company: crate::service::fundamentals::revision(),
                    }),
                    now_ms: Some(now_ms),
                    charted: Some(&|id| book.has_chart(id)),
                    positions: Some(&position),
                    intraday: Some(&intraday),
                    history: Some(&self.sources.daily.bars),
                    alerts: Some(&self.alert_rows),
                    rates: Some(shots.rates),
                    known: Some(&known),
                    headlines: if shots.replaying {
                        None
                    } else {
                        Some(&headlines)
                    },
                    charts: &charts,
                    ..Default::default()
                },
                volume: &volume,
                fundamentals: &fundamentals,
                today: new_york(now_ms).0,
                lists,
                flags,
                quote: &quote,
                trends: &trends,
                focused_market: shots.market,
                load_failed: store.load_failed(),
                error: self.notice.as_ref().or(store_notice.as_ref()),
                import_report: self.import_report.as_ref(),
            };
            let actions = sidebar::show(ui, &mut self.sidebar, &input);
            // The row the sidebar just drew lit: the only stock a focused socket follows.
            let selected = self
                .sidebar
                .shown_list(lists)
                .and_then(|list| self.sidebar.selected_instrument(list));
            let sidebar = &self.sidebar;
            let followed = sidebar
                .pinned
                .as_ref()
                .map(|i| i.instrument.clone())
                .or(selected);
            (
                actions,
                followed.filter(|selected| sidebar.quote_demand().contains(selected)),
            )
        };
        let dollars_after = self.sidebar.stock.dollars;
        if dollars_after != dollars_before {
            shots.screener.set_ma_dollars(dollars_after);
        }
        let now_ms = crate::clock::now_ms();
        let level_quote = self
            .sidebar
            .stock
            .request
            .as_ref()
            .and_then(|id| shots.quotes.get_at_chart(id, now_ms));
        self.sync_levels(ctx, level_quote.as_ref(), now_ms);
        if let Some(id) = self.sidebar.stock.request.as_ref() {
            let alerts = &mut self.sidebar.stock.alerts;
            let change = alerts.edit.take();
            let saved = {
                let store = lock(shots.store);
                let saved = change.map(|edit| save_ma_alert(&store, id, edit));
                alerts.active = *self.levels.alerts.get(store.change_stamp(), || {
                    let rules: Vec<MaAlertRule> =
                        store.setting(ma_alerts::SETTING_KEY).unwrap_or_default();
                    ma_alerts::thresholds(&rules, id)
                });
                saved
            };
            // The chart can show an estimated last price. Only a real quote can arm the monitor.
            alerts.has_regular_trade = alerts.active.iter().any(Option::is_some)
                && shots
                    .quotes
                    .get(id)
                    .is_some_and(|q| ma_alerts::regular_trade(id.source, &q, now_ms).is_some());
            if let Some(result) = saved {
                match result {
                    Ok(true) => messages.push((tr!("MA alert added.").to_owned(), false)),
                    Ok(false) => messages.push((tr!("MA alert removed.").to_owned(), false)),
                    Err(error) => messages.push((
                        tr!("Could not save that choice: {error}", error = error),
                        true,
                    )),
                }
                ctx.request_repaint();
            }
        }
        // Only the rows on screen ask for prices, not every list in the library.
        let sidebar = &self.sidebar;
        if self.sent.get().is_none_or(|(generation, sent)| {
            sidebar.demand_generation != generation || sent.elapsed() >= Duration::from_secs(1)
        }) {
            shots.coordinator.set_sidebar_pages(
                owner,
                sidebar.quote_demand(),
                sidebar.ranked_elsewhere(),
                sidebar.kept_elsewhere(),
            );
            self.sent
                .set(Some((sidebar.demand_generation, Instant::now())));
        }
        shots.coordinator.set_sidebar_focus(owner, selected.clone());
        self.sources
            .request(ctx, sidebar, shots.fundamentals, now_ms, notify);
        Drawn {
            actions,
            selected,
            messages,
        }
    }

    /// The previous owner has released its lease. A warm wake must send even unchanged rows.
    pub(crate) fn forget_demand(&self) {
        self.sent.set(None);
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn list_keys(&self) -> bool {
        self.visible && self.sidebar.owns_keys()
    }

    /// The same for one in a panel, which is there whenever it is drawn.
    pub(super) fn panel_keys(&self) -> bool {
        self.sidebar.owns_keys()
    }

    /// The rows on screen, for their prices.
    pub(super) fn wanted_quotes(&self) -> &[InstrumentId] {
        self.sidebar.quote_demand()
    }

    /// The entry the person selected.
    pub(crate) fn selected_entry(&self) -> Option<EntryId> {
        self.sidebar.selected_entry
    }

    pub(super) fn select_entry(&mut self, entry: Option<EntryId>) {
        self.sidebar.selected_entry = entry;
    }

    /// Hands what a panel's lists asked of the tab to the tab's own pane, which the rest of the
    /// tab reads.
    pub(super) fn pass_requests_to(&mut self, tab: &mut Self) {
        if let Some(target) = self.picker_target.take() {
            tab.picker_target = Some(target);
        }
        tab.open_in_new_tab = self.open_in_new_tab.take().or(tab.open_in_new_tab.take());
        tab.open_financials = self.open_financials.take().or(tab.open_financials.take());
        tab.open_sec_settings |= std::mem::take(&mut self.open_sec_settings);
    }

    pub(crate) fn allow_browsing(&mut self, browse: bool) {
        self.sidebar.browse = browse;
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        if !visible {
            self.sidebar.disarm();
            self.sidebar.show_lists = false;
            self.sidebar.add_to = None;
        }
        self.visible = visible;
    }

    pub(crate) fn selected_list_id(&self) -> Option<EntryId> {
        self.sidebar.selected_list_id()
    }

    pub(crate) fn restore_selected_list(&mut self, id: Option<EntryId>) {
        self.sidebar.restore_selected_list(id);
    }

    /// Moves the live pane out for a detached `TabWindow` while keeping `selected_list` and
    /// `shows_detail` on the hidden shell left behind in `ChartWorkspace` for session persistence.
    pub(crate) fn take_for_detach(&mut self) -> Self {
        let selected_list = self.selected_list_id();
        let shows_detail = self.shows_detail();
        let mut detached = std::mem::take(self);
        detached.visible = false;
        detached.applied_width = None;
        detached.last_width = None;
        detached.width_drag = false;
        detached.picker_target = None;
        detached.forget_demand();
        self.sidebar.restore_selected_list(selected_list);
        self.sidebar.set_shows_detail(shows_detail);
        self.visible = false;
        detached
    }

    /// The list the open symbol picker adds to, if it was opened for an existing list.
    pub(crate) fn picker_target(&self) -> Option<EntryId> {
        match &self.picker_target {
            Some(PickerTarget::Existing(id)) => Some(*id),
            _ => None,
        }
    }

    /// Resolves the target name and pins `target` on this pane for an in-flight symbol picker.
    pub(crate) fn begin_picker_target(
        &mut self,
        store: &Arc<std::sync::Mutex<crate::store::watchlist::WatchlistStore>>,
        target: PickerTarget,
    ) -> Option<String> {
        let name = match &target {
            PickerTarget::Existing(id) => lock(store)
                .lists()
                .iter()
                .find(|list| list.id == *id)
                .map(|list| list.name.clone()),
            PickerTarget::New(name) => Some(name.clone()),
        };
        if name.is_some() {
            self.picker_target = Some(target);
        }
        name
    }

    /// Adds a picked symbol to the exact list pinned in `picker_target` (never silently retargeted).
    pub(crate) fn add_to_picker_target(
        &mut self,
        store: &Arc<std::sync::Mutex<crate::store::watchlist::WatchlistStore>>,
        item: WatchlistInstrument,
    ) -> Option<Result<(), WatchlistError>> {
        let mut store = lock(store);
        let result = match &self.picker_target {
            Some(PickerTarget::Existing(id)) => store.add_to_list(*id, item).map(|_| ()),
            Some(PickerTarget::New(name)) => store.create_list(name, Some(item)).map(|id| {
                self.picker_target = Some(PickerTarget::Existing(id));
            }),
            None => return None,
        };
        self.report(result.clone());
        Some(result)
    }

    /// The picker closed: a list is only its target while it is open.
    pub(crate) fn clear_picker_target(&mut self) {
        self.picker_target = None;
    }

    /// Applies every `WatchlistStore` mutation and local UI action in one place, returning only
    /// host/workspace-level effects (opening charts, symbol picker, alerts, navigation).
    pub(crate) fn apply_store_actions(
        &mut self,
        watchlist: &Arc<std::sync::Mutex<crate::store::watchlist::WatchlistStore>>,
        actions: Vec<WatchlistAction>,
        ctx: &egui::Context,
    ) -> Vec<WatchlistEffect> {
        let mut effects = Vec::new();
        let mut store = lock(watchlist);
        for action in actions {
            match action {
                WatchlistAction::Open(item) => effects.push(WatchlistEffect::Open(item)),
                WatchlistAction::AddChart(item) => effects.push(WatchlistEffect::AddChart(item)),
                WatchlistAction::OpenInNewTab(item) => {
                    effects.push(WatchlistEffect::OpenInNewTab(item))
                }
                WatchlistAction::AddSymbol { list } => {
                    if let Some(list_id) = list {
                        effects.push(WatchlistEffect::OpenPicker {
                            target: PickerTarget::Existing(list_id),
                            contract: None,
                        });
                    }
                }
                WatchlistAction::OpenFinancials { instrument, place } => {
                    effects.push(WatchlistEffect::OpenFinancials { instrument, place });
                }
                WatchlistAction::OpenSecSettings => effects.push(WatchlistEffect::OpenSecSettings),
                WatchlistAction::OpenAlerts => effects.push(WatchlistEffect::OpenAlerts),
                WatchlistAction::OpenPortfolio => effects.push(WatchlistEffect::OpenPortfolio),
                WatchlistAction::ReadNews(target) => effects.push(WatchlistEffect::ReadNews(target)),
                WatchlistAction::SetAlertState { id, state } => {
                    effects.push(WatchlistEffect::SetAlertState { id, state })
                }
                WatchlistAction::EditAlert(id) => effects.push(WatchlistEffect::EditAlert(id)),
                WatchlistAction::CreateAlert(item) => {
                    effects.push(WatchlistEffect::CreateAlert(item))
                }
                WatchlistAction::CreateList { name, with } => {
                    if let Some(root) = with.as_ref().and_then(continuous_symbol) {
                        effects.push(WatchlistEffect::OpenPicker {
                            target: PickerTarget::New(name),
                            contract: Some(root.to_owned()),
                        });
                        continue;
                    }
                    let result = store.create_list(&name, with).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::RenameList { id, name } => {
                    let result = store.rename_list(id, &name).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::DuplicateList { id, name } => {
                    let result = store.duplicate_list(id, &name).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::DeleteList(id) => {
                    let result = store.delete_list(id).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::AddToList { list, item } => {
                    if let Some(root) = continuous_symbol(&item) {
                        effects.push(WatchlistEffect::OpenPicker {
                            target: PickerTarget::Existing(list),
                            contract: Some(root.to_owned()),
                        });
                        continue;
                    }
                    let result = store.add_to_list(list, item).map(|_| ());
                    if !matches!(result, Err(WatchlistError::Duplicate(_))) {
                        report_watchlist(&mut self.notice, result);
                    }
                }
                WatchlistAction::RemoveFromList { list, instrument } => {
                    let result = store.remove_from_list(list, &instrument).map(|_| ());
                    if !matches!(result, Err(WatchlistError::NotFound)) {
                        report_watchlist(&mut self.notice, result);
                    }
                }
                WatchlistAction::RemoveEntry { list, entry } => {
                    let result = store.remove_entry(list, entry).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::MoveToSection {
                    list,
                    entry,
                    section,
                } => {
                    let result = store.move_instruments(list, &[entry], section).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::Move { list, mv } => {
                    let result = store.move_entries(list, &mv.ids, mv.before).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::MoveToSectionByDrop { list, mv } => {
                    let result = store
                        .move_instruments(list, &mv.ids, mv.section)
                        .map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::AddSection { list, title } => {
                    let result = store.add_section(list, &title).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::RenameSection {
                    list,
                    section,
                    title,
                } => {
                    let result = store.rename_section(list, section, &title).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::DeleteSection { list, section } => {
                    let result = store.delete_section(list, section).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::SetSectionCollapsed {
                    list,
                    section,
                    collapsed,
                } => {
                    let result = store
                        .set_section_collapsed(list, section, collapsed)
                        .map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::SetPages { list, pages } => {
                    let result = store.set_pages(list, pages).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                    ctx.request_repaint();
                }
                WatchlistAction::SetSort { list, sort } => {
                    let result = store.set_sort(list, sort).map(|_| ());
                    report_watchlist(&mut self.notice, result);
                }
                WatchlistAction::ToggleFlags(items) => store.toggle_flags(&items),
                WatchlistAction::SetFlag { instrument, flag } => {
                    store.set_flag(&instrument, flag);
                }
                WatchlistAction::Import { list, text } => {
                    let stocks = crate::service::keychain::api_keys::stock_source();
                    match store.import_into(list, &text, stocks) {
                        Ok(report) => {
                            self.import_report = Some(report);
                            self.notice = None;
                        }
                        Err(error) => report_watchlist(&mut self.notice, Err(error)),
                    }
                }
                WatchlistAction::BeginImport => self.import_report = None,
                WatchlistAction::ChooseImportFile => {
                    self.sidebar.read_import_file(read_import_file(ctx));
                }
                WatchlistAction::Export { list } => {
                    if let Some(text) = store.export(list) {
                        let name = store
                            .lists()
                            .iter()
                            .find(|candidate| candidate.id == list)
                            .map(|candidate| candidate.name.clone())
                            .unwrap_or_else(|| tr!("Watchlist").to_owned());
                        self.file_result = Some(export_to_file(ctx, &name, text));
                    }
                }
                WatchlistAction::CopyText(text) => ctx.copy_text(text),
                WatchlistAction::DismissError => {
                    self.notice = None;
                    store.clear_error();
                }
            }
        }
        effects
    }

    #[cfg(test)]
    pub(super) fn shown_list<'a>(
        &self,
        lists: &'a [crate::model::watchlist::Watchlist],
    ) -> Option<&'a crate::model::watchlist::Watchlist> {
        self.sidebar.shown_list(lists)
    }

    #[cfg(test)]
    pub(super) fn select_list(&mut self, id: EntryId) {
        self.sidebar.select_list(id);
    }

    pub(super) fn toggle(&mut self) {
        self.set_visible(!self.visible);
    }

    /// Shows why a change was refused (a failed save shows the store's own message).
    pub(super) fn report(&mut self, result: Result<(), WatchlistError>) {
        report_watchlist(&mut self.notice, result);
    }

    #[cfg(test)]
    pub(super) fn set_picker_target(&mut self, list: Option<EntryId>) {
        self.picker_target = list.map(PickerTarget::Existing);
    }

    /// The stock and place the detail card asked the Financials window for, once.
    pub(super) fn take_financials_request(&mut self) -> Option<(InstrumentId, Place)> {
        self.open_financials.take()
    }

    /// Whether the detail card asked for the SEC settings, once.
    pub(super) fn take_sec_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.open_sec_settings)
    }

    /// The market a row asked to open in a new tab, once.
    pub(super) fn take_new_tab_request(&mut self) -> Option<WatchlistInstrument> {
        self.open_in_new_tab.take()
    }

    /// Whether the detail card under the watchlist rows is shown.
    pub(crate) fn shows_detail(&self) -> bool {
        self.sidebar.shows_detail()
    }

    /// Sets whether the detail card under the watchlist rows is shown.
    pub(crate) fn set_shows_detail(&mut self, shows: bool) {
        self.sidebar.set_shows_detail(shows);
    }
}

/// Renders a detached `WatchlistPane` inside its own `TabWindow` tab, reusing the exact same
/// `WatchlistPane::draw` and `WatchlistPane::apply_store_actions` path as the docked sidebar.
pub(crate) fn show_detached_watchlist_panel(
    ui: &mut egui::Ui,
    pane: &mut WatchlistPane,
    owner: u64,
    input: &DetachedWatchlistInput<'_>,
) -> Vec<WatchlistEffect> {
    let ctx = ui.ctx().clone();
    let shots = Snapshots {
        watchlist: input.watchlist,
        quotes: input.quotes,
        coordinator: input.coordinator,
        account: input.account,
        paper: None,
        alerts: input.alerts,
        rates: input.rates,
        news: input.news,
        news_prices: None,
        depth: None,
        replaying: input.replaying,
        charts: &[],
        shared_timeframe: local_charts_market_core::Timeframe::DAY_1,
        screener: input.screener,
        fundamentals: input.fundamentals,
        cards: input.cards,
        store: input.store,
        market: input.focused_market,
        linked: true,
        keys: true,
    };
    let drawn = pane.draw(ui, &ctx, &shots, owner);
    for (text, is_error) in drawn.messages {
        if is_error {
            pane.notice = Some(WatchlistNotice::new(tr!("Couldn\u{2019}t Save"), text));
        }
    }
    pane.apply_store_actions(input.watchlist, drawn.actions, &ctx)
}

impl ChartWorkspace {
    /// Installs a detached or reclaimed live `WatchlistPane` into this tab's sidebar.
    pub(crate) fn dock_watchlist(&mut self, mut pane: WatchlistPane) {
        pane.applied_width = None;
        pane.last_width = None;
        pane.width_drag = false;
        pane.picker_target = None;
        pane.forget_demand();
        pane.visible = true;
        self.watchlist_pane = pane;
        self.watchlist_detached = false;
    }

    pub(crate) fn set_watchlist_detached(&mut self, detached: bool) {
        self.watchlist_detached = detached;
    }

    /// Applies a watchlist keyboard shortcut to this tab's live `WatchlistPane`.
    pub(crate) fn apply_watchlist_shortcut(
        &mut self,
        shortcut: WatchlistShortcut,
        ctx: &egui::Context,
    ) {
        self.watchlist_pane.set_visible(true);
        let sidebar = &mut self.watchlist_pane.sidebar;
        sidebar.stock.list_folded = false;
        match shortcut {
            WatchlistShortcut::ChangeList => {
                sidebar.show_lists = true;
                sidebar.add_to = None;
            }
            WatchlistShortcut::ChooseList(item) => {
                sidebar.show_lists = true;
                sidebar.add_to = item;
            }
            WatchlistShortcut::AddFocused(Some(item)) => {
                let list = sidebar
                    .shown_list(lock(&self.watchlist).lists())
                    .map(|list| list.id);
                if let Some(list) = list {
                    self.apply_watchlist_actions(
                        vec![WatchlistAction::AddToList { list, item }],
                        ctx,
                    );
                } else {
                    sidebar.prompt_new_list_with(item);
                }
            }
            WatchlistShortcut::AddFocused(None) => {}
        }
    }

    /// Syncs the last selected list and detail-card state back onto an idle (hidden) sidebar when
    /// a detached Watchlist window closes, so reopening on this tab resumes where the user left off.
    pub(crate) fn note_closed_detached_watchlist(
        &mut self,
        selected_list: Option<EntryId>,
        shows_detail: bool,
    ) {
        if !self.watchlist_pane.is_visible() {
            self.watchlist_pane.restore_selected_list(selected_list);
            self.watchlist_pane.set_shows_detail(shows_detail);
        }
    }

    /// Opens the price-alert creator sheet for `item` on this tab.
    pub(crate) fn request_price_alert(&mut self, item: &WatchlistInstrument) {
        self.alerts.request(AlertRequest::market(AlertAsset::new(
            item.instrument.clone(),
            item.instrument
                .short_name(&crate::ui::watchlist::rows::icon_base_symbol(item)),
            item.shown_name().to_owned(),
        )));
    }

    /// The sidebar at the right while it is shown; hidden, its quote demand stops.
    pub(super) fn handle_watchlist_keys(&mut self, ui: &egui::Ui) -> bool {
        use crate::ui::shortcut::*;
        let change = ui.input_mut(|i| CHANGE_WATCHLIST.consume_once(i));
        let choose = ui.input_mut(|i| CHOOSE_WATCHLIST.consume_once(i));
        if !change && !choose && !ui.input_mut(|i| ADD_TO_WATCHLIST.consume_once(i)) {
            return false;
        }
        let item = self
            .resolved_focused_id()
            .and_then(|id| self.charts.iter().find(|c| c.id == id))
            .map(|chart| self.favorite_item(chart));
        let shortcut = if change {
            WatchlistShortcut::ChangeList
        } else if choose {
            WatchlistShortcut::ChooseList(item)
        } else {
            WatchlistShortcut::AddFocused(item)
        };
        if !self.watchlist_pane.is_visible() && self.watchlist_detached {
            // Reclaim the live detached Watchlist first so `ADD_TO_WATCHLIST`, continuous-future
            // picker targeting, new-list prompts, and `list_folded = false` apply to the reclaimed
            // pane rather than this tab's stale hidden shell.
            self.reclaim_panels
                .push(crate::workspace::ReclaimPanel::Watchlist {
                    shortcut: Some(shortcut),
                });
        } else {
            self.apply_watchlist_shortcut(shortcut, ui.ctx());
            if self.watchlist_detached {
                self.reclaim_panels
                    .push(crate::workspace::ReclaimPanel::Watchlist { shortcut: None });
            }
        }
        true
    }

    pub(super) fn show_watchlist_panel(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
    ) -> Vec<WorkspaceAction> {
        if !self.watchlist_pane.visible {
            self.suspend_watchlist_demand();
            return Vec::new();
        }
        let pane = &mut self.watchlist_pane;
        let before = pane.load_preferences(&self.store);
        let list = pane
            .sidebar
            .shown_list(lock(&self.watchlist).lists())
            .map(|list| list.id);
        let width = before.panel_width(list);
        let apply = pane.applied_width != Some(width);
        if apply {
            pane.applied_width = Some(width);
        }
        let preferred = f32::from(width).max(DOCKED_MIN_WIDTH);
        let (outcome, measured_width) = crate::ui::watchlist::frame::panel_with_width(
            ui,
            ui.scope_id().with(("watchlist", self.id)),
            [preferred, DOCKED_MIN_WIDTH, 640.0],
            apply.then_some(preferred),
            |ui| self.show_watchlist(ui, ctx),
        );
        let pane = &mut self.watchlist_pane;
        if let Some(measured_width) = measured_width {
            let measured =
                (measured_width.round() as u16).clamp(DOCKED_MIN_WIDTH as u16, 640);
            if !apply
                && pane.last_width != Some(measured)
                && ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_released())
            {
                pane.width_drag = true;
            }
            pane.last_width = Some(measured);
            if pane.width_drag && !ctx.input(|i| i.pointer.primary_down()) {
                pane.width_drag = false;
                Arc::make_mut(&mut pane.sidebar.preferences).set_width(list, measured);
                pane.applied_width = Some(measured);
            }
        }
        pane.save_preferences(&self.store, ctx, before);
        match outcome {
            crate::ui::watchlist::frame::Outcome::Shown(actions) => actions,
            crate::ui::watchlist::frame::Outcome::Closed => {
                self.watchlist_pane.set_visible(false);
                self.suspend_watchlist_demand();
                Vec::new()
            }
            crate::ui::watchlist::frame::Outcome::Detach(actions) => {
                self.suspend_watchlist_demand();
                let detached = self.watchlist_pane.take_for_detach();
                self.detached_panels
                    .push(super::DetachedPanel::Watchlist(Box::new(detached)));
                ctx.request_repaint();
                ctx.request_repaint_of(egui::ViewportId::ROOT);
                actions
            }
        }
    }

    fn show_watchlist(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Vec<WorkspaceAction> {
        let focused_market = self
            .resolved_focused_id()
            .and_then(|id| self.charts.iter().find(|chart| chart.id == id))
            .map(|chart| InstrumentId::new(chart.source, &chart.symbol));
        let shots = Snapshots {
            watchlist: &self.watchlist,
            quotes: &self.quote_book,
            coordinator: &self.quote_coordinator,
            account: self.ibkr.as_ref(),
            paper: None,
            alerts: &self.context.alerts,
            rates: self.alerts.fx_rates(),
            news: self.news.as_ref(),
            news_prices: None,
            depth: self.market_flow.depth_host(),
            replaying: self.replay.is_engaged(),
            charts: &self.charts,
            shared_timeframe: self.shared_timeframe,
            screener: &self.screener,
            fundamentals: self.fundamentals.as_ref(),
            cards: self.card_env.as_ref(),
            store: &self.store,
            market: focused_market.as_ref(),
            linked: true,
            keys: false,
        };
        let drawn = self.watchlist_pane.draw_lists(ui, ctx, &shots, self.id);
        for (text, error) in drawn.messages {
            self.announce(text, error);
        }
        self.apply_watchlist_actions(drawn.actions, ctx)
    }

    /// Closing the sidebar stops its quote demand at once; a background tab or a covered
    /// window never reaches here and is covered by the demand's lease.
    pub(super) fn suspend_watchlist_demand(&self) {
        self.watchlist_pane.forget_demand();
        self.quote_coordinator
            .set_sidebar_demand(self.id, Vec::new(), false);
        self.quote_coordinator.set_sidebar_focus(self.id, None);
    }

    /// The chart star, its list menu, the keyboard and the sidebar all use the same add path.
    pub(super) fn apply_watchlist_actions(
        &mut self,
        actions: Vec<WatchlistAction>,
        ctx: &egui::Context,
    ) -> Vec<WorkspaceAction> {
        let effects = self
            .watchlist_pane
            .apply_store_actions(&self.watchlist, actions, ctx);
        let mut requests = Vec::new();
        let mut opens: Vec<(bool, WatchlistInstrument)> = Vec::new();
        let mut picker = None;
        for effect in effects {
            match effect {
                WatchlistEffect::Open(item) => opens.push((true, item)),
                WatchlistEffect::AddChart(item) => opens.push((false, item)),
                WatchlistEffect::OpenInNewTab(item) => {
                    self.watchlist_pane.open_in_new_tab = Some(item);
                }
                WatchlistEffect::OpenPicker { target, contract } => {
                    picker = Some((target, contract));
                }
                WatchlistEffect::OpenFinancials { instrument, place } => {
                    self.watchlist_pane.open_financials = Some((instrument, place));
                }
                WatchlistEffect::OpenSecSettings => {
                    self.watchlist_pane.open_sec_settings = true;
                }
                WatchlistEffect::OpenAlerts => requests.push(WorkspaceAction::OpenAlerts),
                WatchlistEffect::OpenPortfolio => requests.push(WorkspaceAction::OpenPortfolio),
                WatchlistEffect::ReadNews(target) => {
                    requests.push(WorkspaceAction::ReadNews(target))
                }
                WatchlistEffect::SetAlertState { id, state } => {
                    requests.push(WorkspaceAction::SetAlertState { id, state })
                }
                WatchlistEffect::EditAlert(id) => {
                    if let Some(alert) = self.context.alerts.iter().find(|a| a.id == id) {
                        self.alerts.edit(alert);
                    }
                }
                WatchlistEffect::CreateAlert(item) => self.request_price_alert(&item),
            }
        }
        // Opening the picker reads settings. Release the watchlist lock first.
        if let Some((target, contract)) = picker
            && let Some(name) = self
                .watchlist_pane
                .begin_picker_target(&self.watchlist, target)
        {
            if let Some(contract) = contract {
                self.symbol_picker
                    .open_watchlist_contracts(ctx, &name, &contract);
            } else {
                self.symbol_picker.open_for_watchlist(&name);
            }
        }
        for (open, item) in opens {
            if open {
                self.open_watchlist_instrument(&item, ctx);
            } else {
                self.add_chart_from_instrument(&item, ctx);
            }
        }
        requests
    }

    pub(super) fn add_to_picker_watchlist(&mut self, item: WatchlistInstrument) {
        let Some(result) = self
            .watchlist_pane
            .add_to_picker_target(&self.watchlist, item)
        else {
            return;
        };
        if result.is_err() {
            // Do not leave an "Added" acknowledgement over a refused write.
            self.symbol_picker.close();
            self.watchlist_pane.set_visible(true);
        }
    }

    pub(super) fn open_watchlist_instrument(
        &mut self,
        item: &WatchlistInstrument,
        ctx: &egui::Context,
    ) {
        // A card is not a market: show the one already here, else add it beside the others
        // (never replace the focused chart's market with it).
        if let Some(card) = item.card {
            self.add_card(card);
            return;
        }
        let instrument = &item.instrument;
        // With symbols linked the charts here move to the row's market, whether or not one of
        // them shows it already.
        let linked = self.linked_target(instrument.source);
        if linked.is_none()
            && let Some(existing) = self.charts.iter().position(|chart| {
                InstrumentId::new(chart.source, &chart.symbol).is_same_market(instrument)
            })
        {
            let chart_id = self.charts[existing].id;
            self.charts[existing].apply_watchlist_metadata(item);
            self.focus_chart(chart_id);
            // The focused market is the tab's leader: this is a change of it like any other.
            self.announce_market(item);
            return;
        }
        // Only a market chart is given the market: a focused portfolio card keeps its own.
        let focused = self.focused_market_chart().map(|chart| chart.id);
        if let Some(target) = linked.or(focused) {
            self.replace_chart_market(target, item, None, ctx);
            self.announce_market(item);
        } else {
            self.add_chart_from_instrument(item, ctx);
        }
    }

    pub(crate) fn add_chart_from_instrument(
        &mut self,
        item: &WatchlistInstrument,
        ctx: &egui::Context,
    ) {
        if let Some(card) = item.card {
            self.add_card(card);
            return;
        }
        let was_empty = self.charts.is_empty();
        let outcome = self.add_chart_for(&item.instrument, ctx);
        if let Some(chart) = self
            .charts
            .iter_mut()
            .find(|chart| chart.id == outcome.chart_id)
        {
            chart.apply_watchlist_metadata(item);
        }
        if was_empty && self.layout.active_view_id().is_some() && self.sync.symbol {
            self.follow_symbol(outcome.chart_id, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::host::paper::PaperHost;
    use crate::host::tradingview::{Providers, Start, Targets, TradingViewImport};
    use crate::model::watchlist::WatchlistInstrument;
    use crate::service::tradingview::cache::testing::Scratch;
    use crate::store::{SharedStore, Store};
    use crate::workspace::ChartWorkspace;
    use crate::workspace::test_support::empty_workspace;
    use eframe::egui;
    use local_charts_market_core::{DataSource, InstrumentId};
    use std::sync::{Arc, Mutex};

    #[test]
    fn changing_another_lists_preset_keeps_the_open_sidebar_width() {
        use crate::host::sidebar;
        use crate::ui::watchlist::appearance::{Density, Look};
        use local_charts_market_core::lock::lock;

        let mut workspace = empty_workspace(1);
        let (first, second) = {
            let mut lists = lock(&workspace.watchlist);
            (
                lists.lists()[0].id,
                lists.create_list("Second", None).unwrap(),
            )
        };
        let store = Arc::clone(&workspace.store);
        let apply = |list, density| {
            let db = lock(&store);
            let before = sidebar::load(&db).unwrap();
            sidebar::apply(&db, &before, list, Look::preset(density)).unwrap();
        };
        let ctx = egui::Context::default();
        workspace.watchlist_pane.set_visible(true);
        let mut open = |list| {
            workspace.watchlist_pane.select_list(list);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                workspace.show_watchlist_panel(ui, &ctx);
            });
            output.textures_delta.clear();
            workspace.watchlist_pane.applied_width
        };
        apply(first, Density::Detailed);
        assert_eq!(open(first), Some(Density::Detailed.width()));
        apply(second, Density::Slim);
        assert_eq!(
            open(first),
            Some(Density::Detailed.width()),
            "another list resized the first"
        );
        assert_eq!(open(second), Some(Density::Slim.width()));
        assert_eq!(open(first), Some(Density::Detailed.width()));
    }

    #[test]
    fn ma_alert_changes_preserve_other_tabs_and_refuse_unreadable_rules() {
        use crate::service::ma_alerts::{self, Edit, MaAlertRule};
        let store = Store::open_in_memory().unwrap();
        let apple = InstrumentId::new(DataSource::Yahoo, "AAPL");
        let other = InstrumentId::new(DataSource::Ibkr, "AAPL");
        let edit = Edit {
            ma_index: 5,
            within_pct: Some(0.25),
        };
        super::save_ma_alert(&store, &apple, edit).unwrap();
        super::save_ma_alert(&store, &other, edit).unwrap();
        super::save_ma_alert(
            &store,
            &apple,
            Edit {
                within_pct: Some(0.0),
                ..edit
            },
        )
        .unwrap();
        let rules: Vec<MaAlertRule> = store.setting(ma_alerts::SETTING_KEY).unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(ma_alerts::thresholds(&rules, &apple)[5], Some(0.0));
        assert_eq!(ma_alerts::thresholds(&rules, &other)[5], Some(0.25));
        store
            .set_setting(ma_alerts::SETTING_KEY, &"future rules")
            .unwrap();
        assert!(super::save_ma_alert(&store, &other, edit).is_err());
        assert_eq!(
            store.setting::<String>(ma_alerts::SETTING_KEY).unwrap(),
            "future rules"
        );
    }

    fn frame(
        ctx: &egui::Context,
        workspace: &mut ChartWorkspace,
        paper: &Arc<Mutex<PaperHost>>,
        events: Vec<egui::Event>,
    ) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            workspace.ui(ui, paper);
        });
        output.textures_delta.clear();
    }

    fn delete() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    /// The watchlist is drawn before the import's sheet, and must still not act under it.
    #[test]
    fn delete_does_not_reach_the_watchlist_under_the_import() {
        let ctx = egui::Context::default();
        let mut workspace = empty_workspace(1);
        let paper_store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let paper = Arc::new(Mutex::new(PaperHost::load(paper_store)));
        let item = WatchlistInstrument::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTCUSDT",
            "BTCUSDT",
        );
        let (entry, list) = (
            item.id,
            local_charts_market_core::lock::lock(&workspace.watchlist).lists()[0].id,
        );
        let add = |workspace: &ChartWorkspace| {
            local_charts_market_core::lock::lock(&workspace.watchlist)
                .add_to_list(list, item.clone())
                .unwrap();
        };
        let entries = |workspace: &ChartWorkspace| {
            local_charts_market_core::lock::lock(&workspace.watchlist).lists()[0]
                .instruments()
                .count()
        };
        workspace.watchlist_pane.set_visible(true);
        add(&workspace);
        let select = |ctx: &egui::Context, workspace: &mut ChartWorkspace| {
            frame(ctx, workspace, &paper, Vec::new());
            workspace.watchlist_pane.sidebar.select_entry(entry);
            frame(ctx, workspace, &paper, Vec::new());
        };

        // With nothing over it, the key removes the row: the harness does reach the list.
        select(&ctx, &mut workspace);
        frame(&ctx, &mut workspace, &paper, delete());
        assert_eq!(entries(&workspace), 0);

        add(&workspace);
        select(&ctx, &mut workspace);
        let folder = Scratch::new();
        let targets = Targets {
            store: workspace.store.clone(),
            watchlist: Arc::clone(&workspace.watchlist),
            scripts: Arc::new(|| None),
        };
        let providers = Providers {
            search: Arc::new(|_, _| Ok(Vec::new())),
            candles: Arc::new(|_| None),
        };
        workspace.tradingview = Some(TradingViewImport::with_providers(
            targets,
            providers,
            Some(folder.path().to_owned()),
            Start::Choose,
            &ctx,
        ));
        for _ in 0..2 {
            frame(&ctx, &mut workspace, &paper, Vec::new());
        }
        frame(&ctx, &mut workspace, &paper, delete());
        assert_eq!(entries(&workspace), 1);
    }

    #[test]
    fn regular_session_repricing_updates_same_day_levels_and_excludes_extended_hours() {
        use super::{reprice_regular_session, warm_sidebar_levels};
        use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
        use crate::service::screener::levels::Snapshot;
        use local_charts_market_core::calendar::days_from_civil;
        use local_charts_market_core::market::quote::{ExtendedQuote, ExtendedSession};
        use local_charts_market_core::market::session;
        use local_charts_market_core::screener::MovingAverages;

        let day = days_from_civil(2026, 6, 17);
        let fetched_ms = session::open_ms(day) + 3_600_000; // 10:30 ET
        let base = Snapshot {
            fetched_ms,
            levels: MovingAverages {
                day,
                close: 100.0,
                levels: [Some(90.0); 12],
            },
        };

        // Live same-day regular-session quote reprices all SMAs and updates the mark time.
        let live = WatchlistQuote {
            last: Some(120.0),
            timestamp_ms: Some(fetched_ms + 30_000),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        };
        let repriced = reprice_regular_session(base, &live).unwrap();
        assert_eq!(repriced.fetched_ms, fetched_ms + 30_000);
        assert_eq!(repriced.levels.close, 120.0);
        assert_eq!(repriced.levels.levels[0], Some(91.0));

        // Both the frame-safe in-memory probe and the deferred disk probe
        // can reuse a warm same-session base without asking for more history.
        let warm = Snapshot {
            fetched_ms: fetched_ms - 300_000,
            ..base
        };
        let now = fetched_ms + 30_000;
        assert_eq!(warm_sidebar_levels(base, None, now), Some(base));
        assert_eq!(warm_sidebar_levels(warm, None, now), None);
        assert_eq!(warm_sidebar_levels(warm, Some(&live), now), Some(repriced));
        assert_eq!(warm.levels.close, 100.0);
        assert_eq!(
            warm_sidebar_levels(warm, Some(&live), session::open_ms(day + 1)),
            None
        );

        // Extended-hours quote uses regular_close and regular_close_ms, NEVER ext.price.
        let close_ms = session::close_ms(day);
        let post_market = WatchlistQuote {
            last: Some(150.0),
            timestamp_ms: Some(close_ms + 3_600_000),
            freshness: Freshness::MarketClosed,
            extended: Some(ExtendedQuote {
                session: ExtendedSession::Post,
                price: 150.0,
                timestamp_ms: close_ms + 3_600_000,
                regular_close: 105.0,
                previous_close: Some(100.0),
                regular_close_ms: close_ms,
            }),
            ..WatchlistQuote::default()
        };
        let regular_close = reprice_regular_session(base, &post_market).unwrap();
        assert_eq!(regular_close.fetched_ms, close_ms);
        assert_eq!(regular_close.levels.close, 105.0);
        let after_hours_only = WatchlistQuote {
            extended: None,
            ..post_market
        };
        assert_eq!(reprice_regular_session(base, &after_hours_only), None);

        // Stale, delayed, close-only, and next-day quotes never reprice the snapshot.
        let stale = WatchlistQuote {
            freshness: Freshness::Stale,
            ..live.clone()
        };
        assert_eq!(reprice_regular_session(base, &stale), None);

        let delayed = WatchlistQuote {
            freshness: Freshness::Delayed,
            delayed: true,
            ..live.clone()
        };
        assert_eq!(reprice_regular_session(base, &delayed), None);

        let close_only = WatchlistQuote {
            freshness: Freshness::PreviousClose,
            previous_close_only: true,
            ..live.clone()
        };
        assert_eq!(reprice_regular_session(base, &close_only), None);

        let next_day = WatchlistQuote {
            timestamp_ms: Some(session::open_ms(day + 1) + 60_000),
            ..live
        };
        assert_eq!(reprice_regular_session(base, &next_day), None);
    }

    #[test]
    fn watchlist_overlay_and_per_list_width_survive_frame_panel_integration() {
        use crate::host::sidebar;
        use crate::ui::render_tests::Clicker;
        use crate::ui::watchlist::appearance::{Density, Look};
        use local_charts_market_core::lock::lock;

        let mut workspace = empty_workspace(1);
        let list = lock(&workspace.watchlist).lists()[0].id;
        let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
        lock(&workspace.watchlist)
            .add_to_list(
                list,
                WatchlistInstrument::from_market(DataSource::Binance, "BTCUSDT", "BTCUSDT"),
            )
            .unwrap();
        {
            let db = lock(&workspace.store);
            let before = sidebar::load(&db).unwrap();
            sidebar::apply(&db, &before, list, Look::preset(Density::Comfortable)).unwrap();
        }
        workspace.watchlist_pane.set_visible(true);
        let mut screen = Clicker::new(egui::vec2(1200., 760.));
        screen.frame(vec![], &mut |_| {});
        let draw = |workspace: &mut ChartWorkspace, ui: &mut egui::Ui| {
            let ctx = ui.ctx().clone();
            workspace.show_watchlist_panel(ui, &ctx);
        };
        for _ in 0..2 {
            screen.frame(vec![], &mut |ui| draw(&mut workspace, ui));
        }
        assert_eq!(
            workspace.watchlist_pane.applied_width,
            Some(Density::Comfortable.width())
        );
        assert!(workspace.quote_coordinator.has_subscriptions());
        assert_eq!(workspace.quote_coordinator.subscriber_count(&btc), 1);

        // Switch to Show over chart (overlay), then Escape closes and stops quote demand.
        screen.click("Show over chart", &mut |ui| draw(&mut workspace, ui));
        screen.frame(vec![], &mut |ui| draw(&mut workspace, ui));
        screen.press_key(egui::Key::Escape, &mut |ui| draw(&mut workspace, ui));
        assert!(!workspace.watchlist_pane.is_visible());
        assert!(!workspace.quote_coordinator.has_subscriptions());

        // Reopen (must start docked with preserved Comfortable width), overlay, then Open in a window.
        workspace.watchlist_pane.set_visible(true);
        for _ in 0..2 {
            screen.frame(vec![], &mut |ui| draw(&mut workspace, ui));
        }
        assert_eq!(
            sidebar::load(&lock(&workspace.store))
                .unwrap()
                .panel_width(Some(list)),
            Density::Comfortable.width()
        );
        screen.click("Show over chart", &mut |ui| draw(&mut workspace, ui));
        screen.frame(vec![], &mut |ui| draw(&mut workspace, ui));
        screen.click("Open in a window", &mut |ui| draw(&mut workspace, ui));
        assert!(!workspace.watchlist_pane.is_visible());
        assert!(!workspace.quote_coordinator.has_subscriptions());
        assert_eq!(workspace.take_detached_panels().len(), 1);
    }
}
