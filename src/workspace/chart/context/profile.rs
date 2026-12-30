//! The settings of a built-in indicator, for the chart they were opened on and any others chosen in
//! them. An edit changes neither other built-ins nor the Pine scripts on a target.
use super::*;
use crate::i18n::tr_n;
use crate::model::indicators::{
    catalog::EntryKey,
    native::{NativeStyle, StudyParameters},
};
use crate::ui::chart::scope::Offer;
use crate::ui::chart::scope::strip::{Destination, Place, Strip};
use crate::ui::kit::dialog;
use crate::ui::workspace::studies::ProfilePanel;
use crate::workspace::pine::presets;
use local_charts_market_core::lock::lock;
use std::hash::Hash;

#[derive(Clone, Copy)]
pub(super) struct Wanted {
    origin: u64,
    key: IndicatorKey,
    anchor: Option<Rect>,
    visibility: bool,
}

pub(super) struct Editor {
    pub(super) origin: u64,
    pub(super) draft: IndicatorConfig,
    pub(super) strip: Strip,
    pub(super) panel: ProfilePanel,
    /// Whether the indicator is on its chart, or was when last looked at. Settings can also be
    /// opened for one that Apply then adds.
    on_chart: bool,
    /// What opened it, which it stands beside until it is dragged; `None` stands in the middle.
    anchor: Option<Rect>,
}

/// Which of the two settings windows.
#[derive(Clone, Copy)]
enum Edited {
    BuiltIn,
    Script,
}

impl Editor {
    fn kind(&self) -> BuiltIn {
        self.panel.original.kind()
    }

    /// Whether closing it would lose something.
    pub(super) fn edited(&self) -> bool {
        self.panel.edited(&self.draft) || self.strip.changing_link
    }

    /// The indicators of `chart` once this is applied: the settings changed here or, where they
    /// were all asked for or the indicator is new there, every setting. `None` for a chart it
    /// does not go to.
    fn applied_to(&self, chart: u64, config: &IndicatorConfig) -> Option<IndicatorConfig> {
        let change = Destination::Change { chart, instance: 0 };
        let targets = self.strip.targets();
        if !targets.contains(&change) && !targets.contains(&Destination::Add { chart }) {
            return None;
        }
        let kind = self.kind();
        let mut config = config.clone();
        let new = !kind.applied(&config);
        if new {
            kind.set_applied(&mut config, true);
        }
        let partly = !new && self.strip.only_changes && !self.strip.changing_link;
        NativeStyle::of(kind, &self.draft)
            .apply(&mut config, partly.then_some(self.panel.original));
        let rule = kind.rule(&self.draft);
        if !partly || rule != self.panel.original_rule {
            kind.set_rule(&mut config, rule);
        }
        Some(config)
    }
}

impl ContextState {
    /// The indicators of a chart with the settings being edited put in, which is how it is drawn
    /// until they are applied or let go. `None` when they change nothing there.
    pub(in crate::workspace) fn previewed(
        &self,
        chart: u64,
        config: &IndicatorConfig,
    ) -> Option<IndicatorConfig> {
        self.profile_editor
            .as_ref()?
            .applied_to(chart, config)
            .filter(|preview| preview != config)
    }

    /// What the settings of a built-in hold now, and where they go, for the tests of other parts
    /// of the tab.
    #[cfg(test)]
    pub(in crate::workspace) fn native_settings_for_test(
        &mut self,
    ) -> Option<(&mut IndicatorConfig, &mut Strip)> {
        let editor = self.profile_editor.as_mut()?;
        Some((&mut editor.draft, &mut editor.strip))
    }
}

/// Names the indicator across charts, for what a tab remembers of the charts chosen for it.
fn subject(kind: BuiltIn) -> String {
    format!("native:{}", kind.id())
}

impl ChartWorkspace {
    fn native_places(&self, origin: u64, kind: BuiltIn) -> Vec<Place> {
        let group = self
            .charts
            .iter()
            .find(|chart| chart.id == origin)
            .and_then(|chart| kind.link(&chart.indicators));
        self.charts_in_grid()
            .filter(|(_, chart)| chart.is_market())
            .map(|(index, chart)| {
                let copy = Destination::Change {
                    chart: chart.id,
                    instance: 0,
                };
                let add = Destination::Add { chart: chart.id };
                let (id, detail, offer) = if !chart.takes_indicators() {
                    let reason = tr!("Takes no indicators").to_owned();
                    (add, reason, Offer::Blocked)
                } else if kind.link(&chart.indicators) != group {
                    (copy, tr!("Whole layout").to_owned(), Offer::Blocked)
                } else if chart.id == origin || kind.applied(&chart.indicators) {
                    // One already there stays editable while volume is temporarily unavailable.
                    (copy, set_to(chart, kind), Offer::Free)
                } else if !takes(chart, kind) {
                    (add, tr!("No volume data").to_owned(), Offer::Blocked)
                } else {
                    let lacking = tr!("Not on this chart, adds it").to_owned();
                    (add, lacking, Offer::Free)
                };
                Place {
                    choice: self.chart_choice(index, chart, id, detail),
                    offer,
                }
            })
            .collect()
    }

    fn layout_native_targets(&self, origin: u64, kind: BuiltIn) -> Vec<Destination> {
        self.charts_in_grid()
            .filter_map(|(_, chart)| {
                if !chart.takes_indicators() {
                    None
                } else if chart.id == origin || kind.applied(&chart.indicators) {
                    Some(Destination::Change {
                        chart: chart.id,
                        instance: 0,
                    })
                } else {
                    (kind.supports_line_charts() || chart.has_layout_volume())
                        .then_some(Destination::Add { chart: chart.id })
                }
            })
            .collect()
    }

    fn native_places_key(&self, kind: BuiltIn) -> u64 {
        self.places_key(|chart, key| {
            (
                kind.applied(&chart.indicators),
                takes(chart, kind),
                kind.link(&chart.indicators),
            )
                .hash(key);
        })
    }

    pub(in crate::workspace) fn open_profile_settings(&mut self, origin: u64) {
        self.open_native_settings(origin, BuiltIn::Vrvp, None);
    }

    /// Opens the settings of `kind` beside `anchor`, and selects it. Ones already up for it stay
    /// as they are; ones with changes not applied yet ask first.
    pub(in crate::workspace) fn open_native_settings(
        &mut self,
        origin: u64,
        kind: BuiltIn,
        anchor: Option<Rect>,
    ) {
        let Some(index) = self.chart_index(origin) else {
            return;
        };
        let chart = &self.charts[index];
        let applied = kind.applied(&chart.indicators);
        if !chart.takes_indicators() || !(applied || takes(chart, kind)) {
            self.say(tr!("No volume data"), true);
            return;
        }
        let draft = chart.indicators.clone();
        let candles = crate::ui::theme::candle_colors(&chart.chart.appearance());
        if applied {
            self.select_indicator(origin, IndicatorKey::BuiltIn(kind));
        }
        if let Some(editor) = &self.context.profile_editor
            && editor.origin == origin
            && editor.kind() == kind
        {
            return;
        }
        if self.asks_before_settings(origin, IndicatorKey::BuiltIn(kind), anchor) {
            return;
        }
        self.dismiss_script_popover();
        let here = Destination::Change {
            chart: origin,
            instance: 0,
        };
        let mut strip = Strip::new(
            here,
            self.native_places(origin, kind),
            self.native_places_key(kind),
        );
        strip.set_layout(
            kind.link(&draft).is_some(),
            self.layout_native_targets(origin, kind),
        );
        strip.recall(&self.scope_memory, &subject(kind));
        let mut panel = ProfilePanel::new(
            NativeStyle::of(kind, &draft),
            kind.rule(&draft),
            candles,
            presets::read(&lock(&self.store)),
        );
        panel.docked = self
            .context
            .profile_editor
            .as_ref()
            .is_some_and(|e| e.panel.docked);
        self.context.profile_editor = Some(Editor {
            origin,
            draft,
            strip,
            panel,
            on_chart: applied,
            anchor,
        });
    }

    /// [`Self::open_native_settings`] on the visibility page.
    /// Carry the requested page through "Discard changes?" as well as a
    /// direct switch, including when the right settings are already open.
    pub(super) fn open_visibility(&mut self, origin: u64, key: IndicatorKey, anchor: Option<Rect>) {
        match key {
            IndicatorKey::BuiltIn(kind) => {
                self.open_native_settings(origin, kind, anchor);
                if let Some(editor) = &mut self.context.profile_editor
                    && editor.origin == origin
                    && editor.kind() == kind
                {
                    editor.panel.page = crate::ui::workspace::studies::ProfilePage::Visibility;
                }
            }
            IndicatorKey::Script(id) => {
                self.open_script_popover(origin, id, anchor.unwrap_or(Rect::ZERO));
                if let Some(editor) = &mut self.script_popover
                    && editor.is_for(origin, id)
                {
                    editor.show_visibility();
                }
            }
        }
        if let Some(request) = &mut self.context.settings_wanted
            && (request.origin, request.key) == (origin, key)
        {
            request.visibility = true;
        }
    }

    fn edited_settings(&self, key: IndicatorKey) -> Option<(Edited, String)> {
        let built_in = self.context.profile_editor.as_ref().filter(|editor| {
            let beside = editor.panel.docked && matches!(key, IndicatorKey::Script(_));
            editor.edited() && !beside
        });
        if let Some(editor) = built_in {
            return Some((Edited::BuiltIn, editor.kind().display_title().to_owned()));
        }
        let script = self.script_popover.as_ref()?;
        script
            .has_unapplied()
            .then(|| (Edited::Script, script.title().to_owned()))
    }

    /// Whether other settings have changes in them that have to be asked about before those of
    /// `key` open. They then open once the changes are let go.
    pub(in crate::workspace) fn asks_before_settings(
        &mut self,
        origin: u64,
        key: IndicatorKey,
        anchor: Option<Rect>,
    ) -> bool {
        let asks = self.edited_settings(key).is_some();
        if asks {
            self.context.settings_wanted = Some(Wanted {
                origin,
                key,
                anchor,
                visibility: false,
            });
        }
        asks
    }

    /// Puts the settings of a built-in away for a script's, unless they are docked.
    pub(in crate::workspace) fn dismiss_native_settings(&mut self) {
        self.context
            .profile_editor
            .take_if(|editor| !editor.panel.docked);
    }

    /// Asks before the settings of one indicator take the place of another's with changes in it.
    /// Drawn before either, so that its keys are its own.
    pub(in crate::workspace) fn confirm_settings_replace(&mut self, ctx: &Context) {
        let Some(Wanted {
            origin,
            key,
            anchor,
            visibility,
        }) = self.context.settings_wanted
        else {
            return;
        };
        let Some((edited, name)) = self.edited_settings(key) else {
            self.context.settings_wanted = None;
            return;
        };
        let message = tr!("The changes to {name} have not been applied.", name = name);
        let spec = dialog::Dialog::new(
            crate::ui::icons::Icon::Sliders,
            crate::ui::theme::text_secondary(),
            tr!("Discard changes?"),
            &message,
            tr!("Discard"),
        );
        let id = Id::unique(("native-settings-replace", self.id));
        let Some(answer) = dialog::show(ctx, id, &spec, |_| {}) else {
            return;
        };
        self.context.settings_wanted = None;
        if answer == dialog::Outcome::Accepted {
            match edited {
                Edited::BuiltIn => {
                    if let Some(editor) = &mut self.context.profile_editor {
                        editor.panel.forget_edits(&mut editor.draft);
                        editor.strip.changing_link = false;
                    }
                }
                Edited::Script => self.script_popover = None,
            }
            match key {
                _ if visibility => self.open_visibility(origin, key, anchor),
                IndicatorKey::BuiltIn(kind) => self.open_native_settings(origin, kind, anchor),
                IndicatorKey::Script(id) => {
                    self.open_script_popover(origin, id, anchor.unwrap_or(Rect::ZERO));
                }
            }
        }
        ctx.request_repaint();
    }

    /// Keeps the settings up to date with the layout and their chart, and puts them away when the
    /// chart is gone or the indicator was taken off it. Runs before the charts are drawn
    /// ([`Self::show_profile_dock`], whether they are docked or not), so none shows what is gone.
    fn refresh_profile_settings(&mut self) {
        let Some(editor) = &mut self.context.profile_editor else {
            return;
        };
        let (origin, kind) = (editor.origin, editor.kind());
        let chart = self.charts.iter().find(|chart| chart.id == origin);
        let now = chart.map(|chart| &chart.indicators);
        let on_chart = now.is_some_and(|now| kind.applied(now));
        let Some(now) = now.filter(|_| on_chart || !editor.on_chart) else {
            self.context.profile_editor = None;
            return;
        };
        if on_chart != editor.on_chart
            || NativeStyle::of(kind, now) != editor.panel.original
            || kind.rule(now) != editor.panel.original_rule
        {
            editor.on_chart = on_chart;
            editor.panel.follow(&mut editor.draft, now);
        }
        let read_from = editor.strip.read_from();
        let key = self.native_places_key(kind);
        if read_from == key {
            return;
        }
        let places = self.native_places(origin, kind);
        let targets = self.layout_native_targets(origin, kind);
        if let Some(editor) = &mut self.context.profile_editor {
            editor
                .strip
                .set_layout(editor.panel.original_rule.link.is_some(), targets);
            editor.strip.refresh(places, key);
        }
    }

    pub(super) fn show_profile_settings(&mut self, ctx: &Context) {
        self.refresh_profile_settings();
        let Some(editor) = &mut self.context.profile_editor else {
            return;
        };
        if editor.panel.docked {
            return;
        }
        let id = Id::unique(("vrvp-settings", self.id, editor.origin));
        let accepted =
            editor
                .panel
                .popover(ctx, id, editor.anchor, &mut editor.draft, &mut editor.strip);
        if let Some(accepted) = accepted {
            self.finish_profile_settings(accepted);
            ctx.request_repaint();
        }
    }

    pub(in crate::workspace) fn show_profile_dock(&mut self, ui: &mut eframe::egui::Ui) {
        use eframe::egui;
        self.refresh_profile_settings();
        let Some(editor) = self
            .context
            .profile_editor
            .as_mut()
            .filter(|editor| editor.panel.docked)
        else {
            return;
        };
        let id = Id::unique(("vrvp-dock", self.id));
        let result = egui::Panel::right(id)
            .resizable(true)
            .default_size(390.)
            .min_size(320.)
            .max_size(520.)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::theme::chrome())
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                editor.panel.body(
                    ui,
                    id,
                    ui.available_height(),
                    &mut editor.draft,
                    &mut editor.strip,
                )
            })
            .inner;
        if let Some(accepted) = result {
            self.finish_profile_settings(accepted);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn finish_profile_settings(&mut self, accepted: bool) {
        let Some(editor) = &self.context.profile_editor else {
            return;
        };
        if !accepted {
            self.context.profile_editor = None;
            return;
        }
        // A background layout replacement or symbol change must not retarget a draft. The button
        // named a number of charts; if that is no longer what it would do, it does nothing.
        let chosen = editor.strip.targets();
        self.refresh_profile_settings();
        let Some(now) = self.context.profile_editor.take() else {
            return;
        };
        let (origin, kind) = (now.origin, now.kind());
        if now.strip.targets() != chosen {
            self.context.profile_editor = Some(now);
            self.say(
                tr!("The chart list changed. Choose the charts again."),
                true,
            );
            return;
        }
        if chosen.is_empty() {
            self.context.profile_editor = Some(now);
            return;
        }
        if let Some((before, after)) = now.panel.library.pending() {
            let result = presets::write(&lock(&self.store), before, after);
            if let Err(error) = result {
                self.context.profile_editor = Some(now);
                self.say(&error, true);
                return;
            }
        }
        let mut before = Vec::new();
        let mut added = false;
        let new_group =
            (now.strip.changing_link && !now.strip.linked).then(|| self.fresh_study_link());
        for chart in &mut self.charts {
            let Some(mut config) = now.applied_to(chart.id, &chart.indicators) else {
                continue;
            };
            if now.strip.changing_link {
                let mut rule = kind.rule(&config);
                rule.link = new_group;
                kind.set_rule(&mut config, rule);
            }
            added |= !kind.applied(&chart.indicators);
            if config != chart.indicators {
                before.push((chart.id, Snapshot::built_ins_of(chart)));
                chart.indicators = config;
            }
        }
        let changed = before.len();
        let others = before.iter().any(|(chart, _)| *chart != origin);
        self.history.record_change(origin, before);
        if !now.strip.linked && !now.strip.changing_link {
            self.scope_memory = now.strip.remember(&subject(kind));
        }
        if others {
            self.say_changed(changed);
        }
        if added {
            self.used_indicator(&EntryKey::Native(kind));
        }
    }

    /// The charts of this layout that could take `kind` and do not have it.
    pub(super) fn charts_without_native(&self, kind: BuiltIn) -> Vec<u64> {
        self.charts_in_grid()
            .map(|(_, chart)| chart)
            .filter(|chart| {
                chart.is_market()
                    && chart.takes_indicators()
                    && takes(chart, kind)
                    && !kind.applied(&chart.indicators)
            })
            .map(|chart| chart.id)
            .collect()
    }

    /// Puts `kind` on other charts with the settings it has on `origin`, as one undo step.
    fn add_native_copies(&mut self, origin: u64, kind: BuiltIn, ids: &[u64]) {
        let Some(index) = self.chart_index(origin) else {
            return;
        };
        let style = NativeStyle::of(kind, &self.charts[index].indicators);
        let rule = kind.rule(&self.charts[index].indicators);
        let mut before = Vec::new();
        for chart in self
            .charts
            .iter_mut()
            .filter(|chart| ids.contains(&chart.id))
        {
            before.push((chart.id, Snapshot::built_ins_of(chart)));
            kind.set_applied(&mut chart.indicators, true);
            style.apply(&mut chart.indicators, None);
            kind.set_rule(&mut chart.indicators, rule.clone());
        }
        let count = before.len();
        self.history.record_change(origin, before);
        self.used_indicator(&EntryKey::Native(kind));
        self.say_added(count);
    }

    fn charts_without(&self, origin: u64, key: IndicatorKey) -> Vec<u64> {
        match key {
            IndicatorKey::BuiltIn(kind) => self.charts_without_native(kind),
            IndicatorKey::Script(id) => self.charts_without_script(origin, id),
        }
    }

    /// Asks which of the charts without the indicator `key` of `origin` get it.
    pub(super) fn start_adding_to_charts(&mut self, origin: u64, key: IndicatorKey) {
        let lacking = self.charts_without(origin, key);
        let mut charts = self.chart_selection(origin, |chart| lacking.contains(&chart.id));
        charts.select_all();
        self.context.add_to_charts = (!lacking.is_empty()).then_some((origin, key, charts));
    }

    pub(super) fn show_adding_to_charts(&mut self, ctx: &Context) {
        let Some((_, _, charts)) = &mut self.context.add_to_charts else {
            return;
        };
        let count = charts.len();
        let action = if count == 0 {
            tr!("Add").to_owned()
        } else {
            tr_n!(count, "Add to {count} chart", "Add to {count} charts")
        };
        let answer = charts.dialog(
            ctx,
            Id::unique(("add-to-charts", self.id)),
            tr!("Add to other charts"),
            tr!(
                "The charts without it get the indicator with its current settings. Each keeps its symbol and points."
            ),
            &action,
            false,
        );
        if let Some(confirmed) = answer {
            self.finish_adding_to_charts(confirmed);
            ctx.request_repaint();
        }
    }

    pub(super) fn finish_adding_to_charts(&mut self, confirmed: bool) {
        let Some((origin, key, charts)) = self.context.add_to_charts.take() else {
            return;
        };
        if !confirmed || charts.is_empty() {
            return;
        }
        let lacking = self.charts_without(origin, key);
        let now = self.chart_selection(origin, |chart| lacking.contains(&chart.id));
        if now.choices() != charts.choices() {
            self.say(
                tr!("The chart list changed. Choose the charts again."),
                true,
            );
            return;
        }
        match key {
            IndicatorKey::BuiltIn(kind) => {
                self.add_native_copies(origin, kind, &charts.selected());
            }
            IndicatorKey::Script(id) => self.add_script_copies(origin, id, &charts.selected()),
        }
    }
}

/// What tells the indicator on `chart` from the ones on the others: what it is set to, or the
/// feed for the volume bars, which have only colours.
fn set_to(chart: &Chart, kind: BuiltIn) -> String {
    let config = &chart.indicators;
    let params = |params: StudyParameters| {
        tr!(
            "Length {length}, multiplier {multiplier}",
            length = params.length(),
            multiplier = params.factor()
        )
    };
    match kind {
        BuiltIn::Ema => tr!("Length {length}", length = config.ema_period),
        BuiltIn::Bollinger => params(config.bands),
        BuiltIn::TrendFlips => params(config.trend),
        BuiltIn::Vrvp => kind.legend_inputs(config),
        BuiltIn::Volume => chart.source.name_beside(&chart.symbol).to_owned(),
    }
}

/// Whether `chart` has the data `kind` draws.
fn takes(chart: &Chart, kind: BuiltIn) -> bool {
    kind.supports_line_charts() || chart.chart.has_volume(chart.source)
}
