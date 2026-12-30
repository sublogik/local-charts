//! Per-user indicator templates. Opening the editor takes a snapshot. Edits are
//! local to the editor until the user explicitly saves or applies them.
use super::pine::presets;
use super::screener::stock_ticker;
use super::undo::Snapshot;
use super::{Chart, ChartColumn, ChartWorkspace, WorkspaceAction};
use crate::i18n::tr;
use crate::model::chart::ib_desk::{self, CandlePreset};
use crate::model::pine::presets::IndicatorPresets;
use crate::model::study_templates::{Book, Choice, Studies};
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

const CANDLE_KEY: &str = "stock.candles.v1";

pub(in crate::workspace) fn stock_candles(store: &Store) -> CandlePreset {
    store
        .setting(CANDLE_KEY)
        .unwrap_or_else(|| CandlePreset::for_profile(crate::paths::IBKR_START))
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) start: stock_start::Start,
    /// Only a typed launch from the stock page takes its one- or three-pane layout.
    pub(super) pick_desk: bool,
    caption: Option<String>,
    candles: Option<CandlePreset>,
    pub(super) editor: Option<Box<Editor>>,
}

fn read(store: &Store) -> Result<Book, String> {
    store
        .study_templates()
        .map(Option::unwrap_or_default)
        .map_err(|err| err.to_string())
}

fn write(store: &Store, expected: &Book, next: &Book) -> Result<(), String> {
    if read(store)? != *expected {
        return Err(
            tr!("Templates changed in another tab. Reopen the editor to load them.").into(),
        );
    }
    store
        .set_study_templates(next)
        .map_err(|err| err.to_string())
}

/// Apply only to newly created studies. Reopening an existing layout is intentionally
/// separate. Saved templates opt in per indicator and only for a matching revision.
fn configure_new(
    presets: &IndicatorPresets,
    native: &mut crate::model::IndicatorConfig,
    scripts: &mut [crate::model::pine::instance::PineInstance],
    saved: bool,
) {
    presets.apply_native(native, saved);
    if saved {
        for instance in scripts {
            if let Some(id) = presets.template_default(instance) {
                let schema =
                    crate::host::pine::declaration::ScriptDeclaration::of(&instance.source).schema;
                presets.apply(id, instance, &schema);
            }
        }
    } else {
        presets.apply_to_new(scripts);
    }
}

fn default_set(book: &Book, presets: &IndicatorPresets, tf: Timeframe) -> Studies {
    let choice = book.choice(crate::paths::IBKR_START);
    let mut set = book.studies(choice, tf).unwrap_or_default();
    set.detach();
    configure_new(
        presets,
        &mut set.native,
        &mut set.scripts,
        matches!(choice, Choice::Saved(_)),
    );
    set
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
    if let Ok(presets) = presets::read(store) {
        configure_new(
            &presets,
            &mut chart.indicators,
            &mut chart.pine_instances,
            matches!(book.preferred, Some(Choice::Saved(_))),
        );
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn use_preferred_studies(
        &self,
        saved: &mut PersistedChart,
        tf: Timeframe,
    ) {
        let (book, presets) = self.study_defaults();
        let set = default_set(&book, &presets, tf);
        saved.indicators = set.native;
        saved.pine_instances = set.scripts;
    }

    fn study_defaults(&self) -> (Book, IndicatorPresets) {
        let store = lock(&self.store);
        (
            read(&store).unwrap_or_default(),
            presets::read(&store).unwrap_or_default(),
        )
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
            Some(stock_start::Action::Submit(query)) => {
                // The start field has already handled any paste or final character.
                // Do not feed the same characters to the modal's new TextEdit.
                ui.input_mut(|input| {
                    input.events.retain(|event| {
                        !matches!(
                            event,
                            egui::Event::Text(_)
                                | egui::Event::Paste(_)
                                | egui::Event::Ime(egui::ImeEvent::Commit(_))
                        )
                    });
                });
                self.open_typed_picker(&query, true);
            }
            Some(stock_start::Action::Open(feed, ticker)) => {
                self.start_stock_desk(feed, &ticker, ui.ctx())
            }
            None => {}
        }
    }

    fn start_stock_desk(&mut self, feed: DataSource, ticker: &str, ctx: &egui::Context) {
        let from = if ticker.contains('-') {
            DataSource::Yahoo
        } else {
            DataSource::Ibkr
        };
        let ticker = stock_ticker(ticker, from, feed);
        self.start_resolved_desk(feed, &ticker, ctx);
    }

    /// A search result already carries the provider's final listing identity. Never
    /// convert a broker contract ID, exchange suffix or share class a second time.
    pub(super) fn start_resolved_desk(
        &mut self,
        feed: DataSource,
        ticker: &str,
        ctx: &egui::Context,
    ) {
        if !self.charts.is_empty() {
            return;
        }
        let (book, presets) = self.study_defaults();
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
            let mut saved = ib_desk::stock_chart(id, feed, ticker, tf, count, candles);
            let selected = default_set(&book, &presets, tf);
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
        let current =
            chart.map(|c| Studies::from_chart(c.indicators.clone(), c.chart.pine_instances()));
        let selected = self.chart_selection(
            self.resolved_focused_id().unwrap_or_default(),
            Chart::takes_indicators,
        );
        let destinations = (!selected.choices().is_empty()).then_some(selected);
        let tf = if self.charts.is_empty() && !self.studies.start.single {
            Timeframe::MINUTE_1
        } else {
            self.timeframe()
        };
        let presets = presets::read(&lock(&self.store)).unwrap_or_default();
        let mut editor = Editor::new(
            book,
            presets,
            crate::paths::IBKR_START,
            tf,
            current,
            destinations,
        );
        editor.pending = self
            .charts
            .iter()
            .filter(|chart| self.script_setups.pending_on(chart.id))
            .map(|chart| chart.id)
            .collect();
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
            Action::Apply(target, ids) => {
                self.studies.editor = None;
                self.apply_studies(target, &ids);
            }
        }
    }

    pub(super) fn apply_studies(&mut self, target: Target, ids: &[u64]) {
        self.settle_live_settings();
        let presets = presets::read(&lock(&self.store)).unwrap_or_default();
        let mut previous = vec![];
        for chart in &mut self.charts {
            if !chart.takes_indicators() || !ids.contains(&chart.id) {
                continue;
            }
            let tf = chart.timeframe_in(self.shared_timeframe);
            let mut set = match &target {
                Target::Starter(starter) => {
                    let mut set = starter.studies(tf);
                    configure_new(&presets, &mut set.native, &mut set.scripts, false);
                    set
                }
                Target::Saved(studies) => {
                    let mut set = (**studies).clone();
                    configure_new(&presets, &mut set.native, &mut set.scripts, true);
                    set
                }
                Target::Custom(studies) => (**studies).clone(),
            };
            set.detach();
            if !chart.chart.has_volume(chart.source)
                && (set.native.show_volume || set.native.visible_volume_profile)
            {
                crate::model::BuiltIn::Volume.set_applied(&mut set.native, false);
                crate::model::BuiltIn::Vrvp.set_applied(&mut set.native, false);
                // An unavailable volume-only setup must not silently clear an
                // unrelated indicator set. Deliberately empty templates still clear.
                if set.count() == 0 {
                    continue;
                }
            }
            let existing = chart.chart.pine_instances();
            if set == Studies::from_chart(chart.indicators.clone(), existing) {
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
        if let Some((first, _)) = previous.first() {
            self.close_script_popover();
            let anchor = self
                .resolved_focused_id()
                .filter(|id| ids.contains(id))
                .unwrap_or(*first);
            self.history.record_change(anchor, previous);
        }
    }
}
