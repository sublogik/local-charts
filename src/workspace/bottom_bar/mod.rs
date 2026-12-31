//! Collect only what a visible footer uses. A bar never owns a clock, a
//! background task or a market connection. The workspace already ticks.
mod account;
mod alerts;
mod calendar;
mod company;
mod navigation;
mod portfolio;
mod quotes;
mod scan;
mod settings;
#[cfg(test)]
mod tests;
mod tray;

use super::{ChartWorkspace, WorkspaceAction};
use crate::{
    i18n::tr,
    model::{
        bottom_bar::{Bar, Kind, Settings, range::Range},
        timezone::effective_offset_secs,
        watchlist::WatchlistInstrument,
    },
    store::{frame_cache::ChangeCachedMap, portfolio::PRIVACY_KEY},
    ui::{
        calendar::panel::REMINDERS_KEY,
        chart::{session_menu::SessionButton, settings::Tab},
        kit, shortcut, theme,
        workspace::{
            bottom_bar::{self as bar_ui, Action, Feed, Focus, Snapshot},
            layout_prompts::NamePrompt,
        },
    },
};
use egui::{self, Ui};
use local_charts_calendar::week;
use local_charts_market_core::{lock::lock, market::session::clock::Hours};

#[derive(Default)]
pub(super) struct State {
    settings: settings::Cache,
    range: Option<navigation::Request>,
    ui: bar_ui::State,
    alerts: alerts::Cache,
    calendar: calendar::Cache,
    timeline: Option<(
        Hours,
        i64,
        std::sync::Arc<local_charts_market_core::market::session::clock::Timeline>,
    )>,
    account: account::Cache,
    notes: ChangeCachedMap<String, Option<String>>,
    quotes: quotes::State,
    portfolio: portfolio::Cache,
    inactive: bool,
    pub(super) layout_dirty: bool,
    pub(super) autosave: bool,
}

pub(super) fn owner(workspace: u64) -> u64 {
    (1 << 56) + workspace
}

impl ChartWorkspace {
    pub(crate) fn set_news(&mut self, host: &crate::host::news::NewsHost) {
        self.news.get_or_insert_with(|| host.clone());
    }

    pub(super) fn reserve_status_keys(&mut self, ui: &Ui) {
        if !self.covered_for_keys(ui.ctx())
            && kit::focus::keys_reach(ui)
            && !self.bottom.ui.editing()
            && ui.input_mut(|i| shortcut::STATUS_BAR.consume_once(i))
        {
            self.toggle_status_bar(ui.ctx());
        }
        if !self.bottom.inactive {
            if !self.covered_for_keys(ui.ctx())
                && kit::focus::chords_reach(ui)
                && !self.bottom.ui.editing()
            {
                self.bottom.ui.tray.reserve(ui);
            }
            self.bottom.ui.reserve_keys(ui);
        }
    }

    /// The launcher follows the saved choice, even when a feed warning forces a row on screen.
    pub(super) fn status_bar_visible(&self, ctx: &egui::Context) -> bool {
        let (_, bar) = self
            .bottom
            .settings
            .current()
            .active(ctx.viewport_id().0.value(), self.layout.active_view_id());
        !bar.hidden
    }

    pub(super) fn toggle_status_bar(&mut self, ctx: &egui::Context) {
        let window = ctx.viewport_id().0.value();
        let layout = self.layout.active_view_id();
        let original = self.bottom.settings.refresh(&self.store);
        let (scope, _) = original.active(window, layout);
        let mut next = (*original).clone();
        bar_ui::apply(&mut next, scope, Action::Hide);
        self.save_bar(&original, next, window, layout);
    }

    pub(super) fn show_chart_status(&mut self, ui: &mut Ui, actions: &mut Vec<WorkspaceAction>) {
        let ctx = ui.ctx().clone();
        let window = ctx.viewport_id().0.value();
        let layout = self.layout.active_view_id();
        let mut original = self.bottom.settings.refresh(&self.store);
        let saved = original.trays.get(&window).copied().unwrap_or_default();
        let tray = self
            .bottom
            .ui
            .tray_input(ui, original.active(window, layout).1, saved);
        if tray != saved {
            let mut next = (*original).clone();
            next.trays.insert(window, tray);
            self.save_bar(&original, next, window, layout);
            original = self.bottom.settings.refresh(&self.store);
        }
        let (scope, bar) = original.active(window, layout);
        let editing = self.bottom.ui.editing();
        if bar.hidden {
            self.suspend_bar_quotes();
            self.bottom.range = None;
        }
        let trouble = self
            .charts
            .iter()
            .any(|chart| chart.is_market() && Self::feed_problem(chart));
        self.bottom.inactive = bar.hidden && !trouble && !editing;
        if self.bottom.inactive {
            self.bottom.ui.dismiss(&ctx);
            self.floating_launcher(ui, actions);
            return;
        }
        let range = self.fit_period(&ctx);
        let mut data = Snapshot {
            now: crate::clock::now_ms(),
            tray: original
                .trays
                .get(&window)
                .copied()
                .filter(|_| !bar.hidden)
                .unwrap_or_default(),
            ..Default::default()
        };
        if trouble
            || editing
            || bar
                .blocks
                .iter()
                .any(|b| b.shown(data.tray.open) && b.kind == Kind::Feeds)
        {
            self.bar_feeds(&mut data);
        }
        if !bar.hidden || editing {
            self.fill_bar(&ctx, bar, range, &mut data);
        }
        let mut action = None;
        if !bar.hidden || trouble {
            action = egui::Panel::bottom(egui::Id::unique(("chart_status", self.id)))
                .exact_size(if data.tray.overlay {
                    bar.height as f32
                } else {
                    bar_ui::tray::height(&ctx, bar.height as f32, data.tray)
                })
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::chrome()))
                .show(ui, |ui| {
                    let mut area = ui.max_rect();
                    area.min.y = area.bottom() - bar.height as f32;
                    ui.painter().hline(
                        area.x_range(),
                        area.top(),
                        egui::Stroke::new(1., theme::separator()),
                    );
                    let area = self.quick_launcher(ui, actions, area);
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    bar_ui::show(&mut child, &mut self.bottom.ui, bar, &data)
                })
                .inner;
        }
        let changed = action.is_some() || editing;
        if let Some(action) = action {
            match action {
                Action::Move(..)
                | Action::HideBlock(_)
                | Action::ExpandedOnly(_)
                | Action::Hide
                | Action::Seconds(_)
                | Action::Unpin(..) => {
                    let mut next = (*original).clone();
                    bar_ui::apply(&mut next, scope, action);
                    self.save_bar(&original, next, window, layout);
                }
                _ => self.status_action(action, actions, &ctx),
            }
        }
        let id = egui::Id::unique(("bar_editor", self.id));
        if let Some(next) = self
            .bottom
            .ui
            .editor(&ctx, id, window, layout, &original, &data)
        {
            self.save_bar(&original, next, window, layout);
        }
        if changed {
            original = self.bottom.settings.refresh(&self.store);
        }
        self.update_bar_demand(&ctx, original.active(window, layout).1, &data);
        self.bottom.quotes.keep_editor_lists(data);
    }

    fn save_bar(&mut self, original: &Settings, next: Settings, window: u64, layout: Option<u64>) {
        let hidden = next.active(window, layout).1.hidden;
        if !self.bottom.settings.save(&self.store, original, next) {
            self.say(
                tr!("Could not save your status bar. Check the latest settings and try again."),
                true,
            );
        } else if hidden {
            self.suspend_bar_quotes();
            self.bottom.range = None;
        }
    }

    fn fill_bar(
        &mut self,
        ctx: &egui::Context,
        bar: &Bar,
        range: Option<Range>,
        data: &mut Snapshot,
    ) {
        let editing = self.bottom.ui.editing();
        let expanded = data.tray.open;
        let wants = |kind| {
            editing
                || bar
                    .blocks
                    .iter()
                    .any(|b| b.shown(expanded) && b.kind == kind)
        };
        let replay = self.replay.is_engaged();
        if self.replay.is_bar_visible() {
            data.replay = Some(self.replay_view());
        }
        if let Some(chart) = self.focused_market_chart() {
            let instrument = Self::chart_instrument(chart);
            let tf = chart.timeframe_in(self.shared_timeframe);
            let cut = self.replay.cut_for(chart, self.shared_timeframe);
            let bars = chart.adjustment.display(&chart.candles, cut);
            // Volume-weighted bar widths may scan all of history. The
            // reference appears only inside the scale popover.
            let reference = self
                .bottom
                .ui
                .popup_open(ctx)
                .then(|| chart.chart.visible_open_range(bars))
                .flatten()
                .and_then(|(start, _)| bars.get(bars.partition_point(|k| k.open_time < start)))
                .and_then(|k| crate::model::chart::price_scale::reference_from(k.close));
            let timeline = Hours::for_market(chart.source, &chart.symbol).map(|hours| {
                let hours = match hours {
                    Hours::UsStock if chart.shown_session.is_regular() => {
                        Hours::Regular(chart.shown_session.grid())
                    }
                    other => other,
                };
                let minute = data.now.div_euclid(60_000);
                let line = self
                    .bottom
                    .timeline
                    .as_ref()
                    .filter(|(market, when, _)| *market == hours && *when == minute)
                    .map(|(_, _, t)| t.clone())
                    .unwrap_or_else(|| std::sync::Arc::new(hours.timeline(data.now)));
                (hours, line)
            });
            let countdown = if wants(Kind::Countdown) {
                chart
                    .market_countdown(tf, replay, data.now)
                    .map(|c| c.text())
            } else {
                None
            };
            data.focus = Some(Focus {
                grid: chart.grid(),
                instrument,
                session: SessionButton {
                    shown: chart.shown_session,
                    offered: chart.sessions_offered(self.shared_timeframe),
                    own: chart.own_sessions(self.shared_timeframe),
                    multiple: self.has_multiple_session_charts(tf),
                    dividends: chart.adjustment.requested,
                    source: chart.source,
                },
                adjustment: self.dividend_adjustment(chart.id),
                continuous_adjustment: chart.continuous_adjustment_offered(),
                close_basis: chart.close_basis_offered(tf),
                timeline,
                events: Tab::for_market(chart.source, &chart.symbol).contains(&Tab::Events),
                mode: chart.scale_mode,
                auto: chart.chart.prices_are_autoscaled(),
                inverted: chart.scale_inverted,
                chart_only: chart.chart.appearance().canvas.scale_chart_only,
                reference,
                countdown,
                range,
                newest: bars.last().map(|k| k.open_time),
            });
        }
        if let Some((hours, line)) = data.focus.as_ref().and_then(|f| f.timeline.as_ref()) {
            self.bottom.timeline = Some((*hours, data.now.div_euclid(60_000), line.clone()));
        }
        data.layout = self.layout.active_view_name().map(str::to_owned);
        data.layout_dirty = self.bottom.layout_dirty;
        data.layout_error = self.layout.autosave_failed();
        data.layout_auto = data.layout.as_ref().map(|_| self.bottom.autosave);
        if wants(Kind::Alerts) && !replay {
            data.alerts = self.bottom.alerts.read();
        }
        data.private = true;
        if let Ok(db) = self.store.try_lock() {
            let stamp = db.change_stamp();
            data.private = db.privacy_mode();

            if wants(Kind::Note)
                && let Some(focus) = &data.focus
            {
                data.note = self.bottom.notes.get(stamp, focus.instrument.key(), |key| {
                    db.setting::<String>(&format!("localCharts.symbolNote.{key}"))
                        .and_then(|s| s.lines().next().map(|line| line.chars().take(32).collect()))
                });
            }
            if wants(Kind::Calendar)
                && !replay
                && let Some(host) = &self.calendar
            {
                let filters = db.calendar_filters();
                data.reminders = (*self
                    .calendar_reminders
                    .get(stamp, || db.setting(REMINDERS_KEY).unwrap_or_default()))
                .clone();
                let monday = week::monday_of(week::local_day(data.now, effective_offset_secs));
                self.bottom
                    .calendar
                    .read(data, &filters, monday, |first| host.week(ctx, first));
            }
        }
        if !replay {
            if wants(Kind::Headlines)
                && let Some(focus) = &data.focus
            {
                data.headlines = self
                    .news
                    .as_ref()
                    .and_then(|host| host.headlines(&focus.instrument));
            }
            if wants(Kind::Company)
                && let Some(f) = &data.focus
            {
                data.companies = self.bar_events(&f.instrument, data.now);
            }
            if wants(Kind::Profit) || wants(Kind::Positions) {
                let table = data.tray.is_full()
                    && bar
                        .blocks
                        .iter()
                        .any(|b| b.visible && b.kind == Kind::Positions);
                data.account =
                    self.status_account(data.now, data.private, wants(Kind::Positions), table);
            }
            if wants(Kind::Portfolio) || wants(Kind::Holdings) || wants(Kind::Dividend) {
                self.bar_portfolio(data, wants(Kind::Dividend));
            }
            self.bar_quotes(bar, data);
            data.apply_privacy();
        } else {
            self.suspend_bar_quotes();
        }
    }

    fn feed_problem(chart: &super::chart::Chart) -> bool {
        chart.error.is_some() || chart.chart.shows_taken() || chart.chart.shown_stale()
    }

    fn bar_feeds(&self, data: &mut Snapshot) {
        use local_charts_market::error::ErrorKind;
        for chart in self.charts.iter().filter(|c| c.is_market()) {
            let instrument = Self::chart_instrument(chart);
            let delayed = chart
                .chart
                .shown_delay(&chart.symbol, chart.source)
                .is_some()
                || chart
                    .source
                    .bars_delay(&chart.symbol, chart.shown_session)
                    .is_some()
                || self
                    .quote_book
                    .get(&instrument)
                    .is_some_and(|q| q.delayed || q.delivery.is_some_and(|d| d.kind.is_delayed()));
            let (label, state) = if chart.chart.shows_taken() {
                (tr!("Live data in use elsewhere"),tr!("Interactive Brokers gives its live data to another app signed in with your login, such as TWS, IBKR Desktop or the phone app. Prices and the candles missed meanwhile come back by themselves.").to_owned())
            } else if let Some(e) = &chart.error {
                let label = match &e.kind {
                    ErrorKind::NotListening
                    | ErrorKind::SignedOut
                    | ErrorKind::Transport(_)
                    | ErrorKind::TerminalClosed => tr!("Disconnected"),
                    _ => tr!("Error"),
                };
                (label, crate::service::provider_message::message(e))
            } else if chart.chart.shown_stale() {
                (
                    tr!("Stale"),
                    tr!("No new data for longer than expected").to_owned(),
                )
            } else {
                let label = if delayed {
                    tr!("Delayed")
                } else if chart.provided_ms.is_none() {
                    tr!("Waiting for data")
                } else {
                    tr!("Connected")
                };
                (label, label.to_owned())
            };
            data.feeds.push(Feed {
                instrument,
                label,
                state,
                trouble: Self::feed_problem(chart),
                delayed,
                at: chart.provided_ms.filter(|at| *at <= data.now),
            });
        }
    }

    fn status_action(
        &mut self,
        action: Action,
        actions: &mut Vec<WorkspaceAction>,
        ctx: &egui::Context,
    ) {
        use Action::*;
        match action {
            Edit(id) => self.bottom.ui.edit(id),
            Height(size) => self.bottom.ui.tray.select(size, None),
            Reveal(id) => self
                .bottom
                .ui
                .tray
                .select(Some(crate::model::bottom_bar::tray::Size::Full), Some(id)),
            Range(range) => self.choose_period(range, ctx),
            Zone(zone) => crate::host::settings::apply_chart_timezone(&lock(&self.store), zone),
            Calendar => self.toggle_calendar(),
            Remind(next) => {
                let result = lock(&self.store).set_setting(REMINDERS_KEY, &next);
                if let Err(error) = result {
                    self.announce(
                        tr!("Could not save that choice: {error}", error = error),
                        true,
                    );
                }
            }
            Alerts => actions.push(WorkspaceAction::OpenAlerts),
            NewAlert => self.create_alert_for_focused_chart(),
            ReadNews(target) => actions.push(WorkspaceAction::ReadNews(target)),
            ReadAlerts => {
                if !self.bottom.alerts.mark_read(&self.store) {
                    self.say(tr!("Could not mark alerts as read. Try again."), true);
                }
            }
            Trading => self.trade.open_panel(),
            IbkrAccount => actions.push(WorkspaceAction::OpenAccount(
                crate::ui::account::Page::Positions,
            )),
            Portfolio => actions.push(WorkspaceAction::OpenPortfolio),
            Financials(instrument) => {
                actions.push(WorkspaceAction::OpenFinancials(instrument, None))
            }
            OpenChart(instrument) => {
                let mut item = WatchlistInstrument::from_market(
                    instrument.source,
                    &instrument.symbol,
                    &instrument.symbol,
                );
                item.instrument = instrument;
                actions.push(WorkspaceAction::OpenWatchlistInNewTab(item));
            }
            SetPrivacy(hidden) => {
                let result = {
                    let db = lock(&self.store);
                    db.in_transaction(|| {
                        let previous = db.setting_strict::<bool>(PRIVACY_KEY)?.unwrap_or(false);
                        // Another window may have made the same choice since this eye was drawn.
                        if previous == hidden {
                            Ok(())
                        } else {
                            db.set_setting(PRIVACY_KEY, &hidden)
                        }
                    })
                };
                if let Err(error) = result {
                    self.announce(
                        tr!("Could not save that choice: {error}", error = error),
                        true,
                    );
                }
            }
            Settings(source) => actions.push(WorkspaceAction::OpenStockSettings(source)),
            Retry => self.reload_charts(ctx),
            Replay(cmd) => {
                if self.replay_command(cmd).is_err() {
                    self.say(tr!("Replay is unavailable."), true);
                }
            }
            ToggleReplay => self.toggle_replay(),
            StartDate => self.open_replay_start(),
            Save => self.request_save(ctx),
            Copy => self.open_name_prompt(NamePrompt::Copy, ctx),
            Autosave(enabled) => self.set_autosave(enabled),
            Layouts => self.layout_key = true,
            About => actions.push(WorkspaceAction::OpenDesktopUpdates),
            _ => {
                let Some(id) = self.focused_market_chart_id() else {
                    return;
                };
                let Some(chart) = self.charts.iter_mut().find(|c| c.id == id) else {
                    return;
                };
                match action {
                    Jump(ms) => self.go_to_time(ms, ctx),
                    Scale(mode) => self.set_scale_mode(id, mode),
                    Auto => chart.chart.toggle_price_autoscale(),
                    ChartOnly => {
                        let canvas = &mut chart.chart.appearance_mut().canvas;
                        canvas.scale_chart_only = !canvas.scale_chart_only;
                    }
                    Invert => {
                        let inverted = chart.scale_inverted;
                        self.set_scale_inverted(id, !inverted);
                    }
                    Note => self.open_symbol_note(id),
                    Session(mode) => actions.extend(self.set_session(id, mode, ctx)),
                    ChooseCharts => self.open_session_targets(id),
                    Adjustment(enabled) => {
                        self.set_dividend_adjustment(id, enabled, ctx);
                    }
                    ContinuousAdjustment(mode) => {
                        self.set_continuous_adjustment(id, mode, ctx);
                    }
                    CloseBasis(basis) => {
                        self.set_close_basis(id, basis, ctx);
                    }
                    Events => {
                        self.open_focused_chart_settings();
                        self.settings_state.tab = Tab::Events;
                    }
                    _ => unreachable!("preference sent to workspace"),
                }
            }
        }
    }
}
