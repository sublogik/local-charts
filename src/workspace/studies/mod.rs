//! Per-user indicator templates. Opening the editor takes a snapshot. Edits are
//! local to the editor until the user explicitly saves or applies them.
use super::screener::stock_ticker;
use super::undo::Snapshot;
use super::{Chart, ChartColumn, ChartWorkspace, WorkspaceAction};
use crate::i18n::tr;
use crate::model::chart::ib_desk::{self, CandlePreset};
use crate::model::study_templates::{Book, Studies};
use crate::model::{ChartSyncSettings, PersistedChart};
use crate::store::Store;
use crate::ui::workspace::{
    stock_start,
    studies::{Action, Editor, Target},
};
use eframe::egui;
use local_charts_market_core::{DataSource, Timeframe, lock::lock};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

const KEY: &str = "stock.studyTemplates.v1";
const CANDLE_KEY: &str = "stock.candles.v1";

pub(in crate::workspace) fn stock_candles(store: &Store) -> CandlePreset {
    store
        .setting(CANDLE_KEY)
        .unwrap_or_else(|| CandlePreset::for_profile(crate::paths::IBKR_START))
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) start: stock_start::Start,
    caption: Option<String>,
    candles: Option<CandlePreset>,
    pub(super) editor: Option<Box<Editor>>,
}

fn read(store: &Store) -> Result<Book, String> {
    store
        .setting_strict::<Book>(KEY)
        .map(Option::unwrap_or_default)
        .map_err(|err| err.to_string())
}

fn write(store: &Store, expected: &Book, next: &Book) -> Result<(), String> {
    if read(store)? != *expected {
        return Err(
            tr!("Templates changed in another tab. Reopen the editor to load them.").into(),
        );
    }
    store.set_setting(KEY, next).map_err(|err| err.to_string())
}

fn default_set(book: &Book, tf: Timeframe) -> Studies {
    book.studies(book.choice(crate::paths::IBKR_START), tf)
        .unwrap_or_default()
}

/// Respect an explicit user default when opening a fresh personal workspace
/// after the last tab was closed, without changing an existing saved layout.
pub(crate) fn preferred_studies(store: &Store, chart: &mut PersistedChart) {
    if let Some(candles) = store.setting::<CandlePreset>(CANDLE_KEY) {
        candles.apply(&mut chart.appearance);
    }
    let Ok(book) = read(store) else { return };
    if let Some(set) = book
        .preferred
        .and_then(|choice| book.studies(choice, chart.timeframe.unwrap_or(Timeframe::DAY_1)))
    {
        chart.indicators = set.native;
        chart.pine_instances = set.scripts;
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn use_preferred_studies(
        &self,
        saved: &mut PersistedChart,
        tf: Timeframe,
    ) {
        let set = default_set(&read(&lock(&self.store)).unwrap_or_default(), tf);
        saved.indicators = set.native;
        saved.pine_instances = set.scripts;
    }

    pub(super) fn show_stock_start(&mut self, ui: &mut egui::Ui) {
        if self.studies.caption.is_none() {
            let store = lock(&self.store);
            let book = read(&store).unwrap_or_default();
            // A user-selected full chart template owns the appearance instead.
            self.studies.candles = store
                .default_chart_template_cached()
                .look
                .is_none()
                .then(|| stock_candles(&store));
            self.studies.caption = book
                .name(book.choice(crate::paths::IBKR_START))
                .map(str::to_owned);
        }
        let action = self.studies.start.show(
            ui,
            self.studies.caption.as_deref().unwrap_or(""),
            self.studies.candles,
            crate::service::equity_access::configured,
        );
        match action {
            Some(stock_start::Action::Candles(preset)) => {
                match lock(&self.store).set_setting(CANDLE_KEY, &preset) {
                    Ok(()) => {
                        self.studies.candles = Some(preset);
                        self.studies.start.candle_error = None;
                    }
                    Err(error) => self.studies.start.candle_error = Some(error.to_string()),
                }
            }
            Some(stock_start::Action::Templates) => self.open_study_templates(),
            Some(stock_start::Action::Help) => self.help.open(),
            Some(stock_start::Action::Privacy) => self.help.privacy(),
            Some(stock_start::Action::Configure(feed)) => self
                .error_outbox
                .push(WorkspaceAction::OpenStockSettings(feed)),
            Some(stock_start::Action::SecEdgar) => {
                self.error_outbox.push(WorkspaceAction::OpenSecSettings);
            }
            Some(stock_start::Action::Calendar) => {
                if self.calendar_panel.is_none() {
                    self.toggle_calendar();
                }
            }
            Some(stock_start::Action::OpenScope(scope)) => self.symbol_picker.open_on_scope(scope),
            Some(stock_start::Action::Open(feed, ticker)) => {
                self.start_stock_desk(feed, &ticker, ui.ctx())
            }
            None => {}
        }
    }

    fn start_stock_desk(&mut self, feed: DataSource, ticker: &str, ctx: &egui::Context) {
        if !self.charts.is_empty() {
            return;
        }
        let from = if ticker.contains('-') {
            DataSource::Yahoo
        } else {
            DataSource::Ibkr
        };
        let ticker = stock_ticker(ticker, from, feed);
        let book = read(&lock(&self.store)).unwrap_or_default();
        let layout: &[(Timeframe, i64)] = if self.studies.start.single {
            &[(Timeframe::DAY_1, 260)]
        } else {
            &ib_desk::THREE_PANES
        };
        self.shared_timeframe = layout[0].0;
        self.sync = ChartSyncSettings {
            symbol: true,
            timeframe: false,
            horizontal_position: false,
            horizontal_zoom: false,
            ..Default::default()
        };
        let mut ids = vec![];
        let appearance = lock(&self.store).default_chart_template_cached();
        let candles = self
            .studies
            .candles
            .unwrap_or_else(|| stock_candles(&lock(&self.store)));
        for &(tf, count) in layout {
            let id = self.fresh_id();
            let mut saved = ib_desk::stock_chart(id, feed, &ticker, tf, count, candles);
            let selected = default_set(&book, tf);
            saved.pine_instances = selected.scripts;
            saved.indicators = selected.native;
            let mut chart = Chart::restored(saved, self.shared_timeframe, ctx);
            if let Some(look) = &appearance.look {
                let scope = crate::model::chart::template::scope_for_new_chart(
                    look,
                    feed,
                    chart.chart.has_volume(feed),
                );
                chart.chart.apply_template(look, scope);
            }
            self.charts.push(chart);
            ids.push(id);
        }
        let split = ids.len().min(2);
        self.columns = ids
            .chunks(split)
            .map(|ids| ChartColumn::new(self.fresh_id(), ids.to_vec()))
            .collect();
        self.focused = ids.first().copied();
        self.watchlist_pane.set_visible(false);
        self.studies.caption = None;
        self.set_baseline();
        ctx.request_repaint();
    }

    pub(super) fn open_study_templates(&mut self) {
        let book = read(&lock(&self.store));
        let chart = self.focused_market_chart().filter(|c| c.takes_indicators());
        let current = chart.map(|c| Studies::from_chart(c.indicators, c.chart.pine_instances()));
        let multiple = self
            .charts
            .iter()
            .filter(|c| c.takes_indicators())
            .take(2)
            .count()
            > 1;
        let tf = if self.charts.is_empty() && !self.studies.start.single {
            Timeframe::MINUTE_1
        } else {
            self.timeframe()
        };
        let mut editor = Editor::new(book, crate::paths::IBKR_START, tf, current, multiple);
        if let Some(chart) = chart {
            editor.existing_styles = chart
                .chart
                .pine_instances()
                .iter()
                .filter_map(|s| {
                    let rows = chart.chart.pine_style_rows(s.id)?;
                    (!rows.is_empty()).then(|| (s.source.clone(), rows))
                })
                .collect();
        }
        self.studies.editor = Some(Box::new(editor));
    }

    pub(super) fn show_study_templates(&mut self, ctx: &egui::Context) {
        let Some(editor) = self.studies.editor.as_deref_mut() else {
            return;
        };
        let Some(action) = editor.show(ctx) else {
            return;
        };
        match action {
            Action::Cancel => self.studies.editor = None,
            Action::Write {
                book,
                select,
                close,
            } => {
                let result = write(&lock(&self.store), &editor.book, &book);
                match result {
                    Err(message) => editor.error = Some(message),
                    Ok(()) => {
                        self.studies.caption = None;
                        if close {
                            self.studies.editor = None
                        } else {
                            editor.committed(*book, select)
                        }
                    }
                }
            }
            Action::Apply(target, all) => {
                self.studies.editor = None;
                self.apply_studies(target, all);
            }
        }
    }

    fn apply_studies(&mut self, target: Target, all: bool) {
        let Some(focused) = self.focused_market_chart_id() else {
            return;
        };
        let mut previous = vec![];
        for chart in &mut self.charts {
            if !chart.takes_indicators() || (!all && chart.id != focused) {
                continue;
            }
            let tf = chart.timeframe_in(self.shared_timeframe);
            let set = match &target {
                Target::Starter(starter) => starter.studies(tf),
                Target::Custom(studies) => (**studies).clone(),
            };
            let existing = chart.chart.pine_instances();
            if set == Studies::from_chart(chart.indicators, existing) {
                continue;
            }
            let before = Snapshot::All(vec![
                Snapshot::built_ins_of(chart),
                Snapshot::scripts_of(chart),
            ]);
            let mut taken = HashSet::new();
            let mut scripts = set.scripts;
            // Matched studies retain their pane and alert identity. A removed id
            // never becomes an unrelated study, even if it used the same list slot.
            for next in &mut scripts {
                let old = chart
                    .chart
                    .pine_instances()
                    .iter()
                    .find(|old| !taken.contains(&old.id) && Studies::same_study(old, next))
                    .map(|s| s.id);
                next.id = old.unwrap_or_else(|| chart.chart.reserve_instance_id());
                taken.insert(next.id);
            }
            self.script_setups.forget_chart(chart.id);
            chart.indicators = set.native;
            chart.chart.restore_panes();
            chart.chart.set_pine_instances(scripts);
            previous.push((chart.id, before));
        }
        if !previous.is_empty() {
            self.script_popover = None;
            self.history.record_change(focused, previous);
        }
    }
}
