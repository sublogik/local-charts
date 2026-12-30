//! The other charts a script's settings go to, from the strip in its settings: which copies there
//! are, which one on each chart goes with the one being edited, and changing them all as one
//! step.
use super::*;
use crate::host::pine::declaration::ScriptDeclaration;
use crate::i18n::{tr, tr_n};
use crate::model::chart::legend::inputs_text;
use crate::model::pine::counterpart::counterpart;
use crate::model::pine::instance::PineInstance;
use crate::model::pine::presets::{
    copy_changes, copy_settings, has_own_inputs, reusable_inputs, same_indicator,
};
use crate::model::pine::setup::InputSetup;
use crate::ui::chart::scope::Offer;
use crate::ui::chart::scope::strip::{Destination, Place, Strip};
use crate::ui::pine::settings_popover::Outcome;
use local_charts_pine::compiler::program::InputSchema;
use std::hash::Hash;
use std::sync::Arc;

/// Names the script across charts, for what a tab remembers of the charts chosen for it.
fn subject(script: &PineInstance) -> String {
    match &script.script_id {
        Some(id) => format!("script:{id}"),
        None => {
            let mut source = std::hash::DefaultHasher::new();
            script.source.hash(&mut source);
            format!("source:{:x}", std::hash::Hasher::finish(&source))
        }
    }
}

/// A script like `applied`, with its settings but nothing of its chart's, to put on another.
pub(in crate::workspace) fn copy_for_another_chart(
    applied: &PineInstance,
    schema: &InputSchema,
) -> PineInstance {
    let mut copy = PineInstance::new(0, applied.script_id.clone(), &applied.name, &applied.source);
    copy_settings(applied, &mut copy, schema);
    copy.study_rule.clone_from(&applied.study_rule);
    if applied.link().is_some() {
        copy.visual_order = applied.visual_order;
    }
    copy
}

impl ChartWorkspace {
    /// Keeps the strip's list of charts up to date with the layout. The list is only made again
    /// when a chart, its market or its scripts changed: a docked panel can stay up all day.
    pub(super) fn prepare_strip(&self, editor: &mut PineSettingsPopover, current: &PineInstance) {
        let read_from = self.places_key(|chart, key| {
            for script in chart.chart.pine_instances() {
                (
                    script.id,
                    &script.script_id,
                    script.source.as_ptr(),
                    script.link(),
                )
                    .hash(key);
            }
        });
        // The chooser says what each copy is set to, which edits elsewhere may have changed.
        let choosing = editor.strip().is_some_and(Strip::is_choosing);
        if !choosing
            && editor
                .strip()
                .is_some_and(|strip| strip.read_from() == read_from)
        {
            return;
        }
        let places = self.script_places(editor, current);
        let layout = self
            .charts_in_grid()
            .filter(|(_, c)| c.takes_indicators())
            .map(|(_, c)| {
                if c.id == editor.chart_id() {
                    Destination::Change {
                        chart: c.id,
                        instance: current.id,
                    }
                } else {
                    Destination::Add { chart: c.id }
                }
            })
            .collect();
        if let Some(strip) = editor.strip_mut() {
            strip.set_layout(current.link().is_some(), layout);
            strip.refresh(places, read_from);
        } else {
            let here = Destination::Change {
                chart: editor.chart_id(),
                instance: current.id,
            };
            let mut strip = Strip::new(here, places, read_from);
            strip.keeps_own = has_own_inputs(editor.input_schema());
            strip.set_layout(current.link().is_some(), layout);
            editor.set_strip(strip, &self.scope_memory, &subject(current));
        }
    }

    fn script_places(&self, editor: &PineSettingsPopover, current: &PineInstance) -> Vec<Place> {
        let schema = editor.input_schema();
        let settings = |script: &PineInstance| reusable_inputs(script, schema);
        let copies = |chart: &Chart| -> Vec<PineInstance> {
            chart
                .chart
                .pine_instances()
                .iter()
                .filter(|other| same_indicator(current, other) && current.link() == other.link())
                .cloned()
                .collect()
        };
        // The copies here as they were before the edits, which is what the others still are.
        let here: Vec<_> = self
            .charts
            .iter()
            .find(|chart| chart.id == editor.chart_id())
            .map(copies)
            .unwrap_or_default();
        let at = here.iter().position(|copy| copy.id == current.id);
        let here: Vec<_> = here
            .iter()
            .map(|copy| match editor.as_opened() {
                Some(opened) if copy.id == current.id => settings(opened),
                _ => settings(copy),
            })
            .collect();
        let needs_setup = InputSetup::adding(schema).is_some();
        let mut places = Vec::new();
        for (index, chart) in self.charts_in_grid().filter(|(_, chart)| chart.is_market()) {
            let mut list = |id, detail: String, offer| {
                places.push(Place {
                    choice: self.chart_choice(index, chart, id, detail),
                    offer,
                });
            };
            if !chart.takes_indicators() {
                let reason = tr!("Takes no indicators").to_owned();
                list(Destination::Add { chart: chart.id }, reason, Offer::Blocked);
                continue;
            }
            let own = chart.id == editor.chart_id();
            let same = copies(chart);
            let chosen = if current.link().is_some() {
                // The link, not the position or current input values, identifies a copy.
                if own {
                    at
                } else {
                    (same.len() == 1).then_some(0)
                }
            } else if own {
                at
            } else {
                let there: Vec<_> = same.iter().map(settings).collect();
                at.and_then(|at| counterpart(&here, at, &there))
            };
            let mut known = false;
            // By name and inputs, as the legend. Ones that read alike are numbered.
            let named: Vec<String> = same
                .iter()
                .map(|script| {
                    let inputs = inputs_text(schema, &script.input_values());
                    format!("{} {}", shortened(&script.name), inputs.trim())
                        .trim_end()
                        .to_owned()
                })
                .collect();
            for script in chart.chart.pine_instances() {
                let id = Destination::Change {
                    chart: chart.id,
                    instance: script.id,
                };
                if let Some(nth) = same.iter().position(|copy| copy.id == script.id) {
                    known = true;
                    let alike = |other: &&String| **other == named[nth];
                    let mut detail = named[nth].clone();
                    if named.iter().filter(alike).count() > 1 {
                        let number = named[..=nth].iter().filter(alike).count();
                        detail = tr!("{name}, copy {number}", name = detail, number = number);
                    }
                    if chosen.is_none() {
                        // Last, as a long row is cut there and the copies must stay apart.
                        detail = format!("{detail} · {}", tr!("Choose which copy"));
                    }
                    let offer = if chosen == Some(nth) {
                        Offer::Free
                    } else {
                        Offer::Extra
                    };
                    list(id, detail, offer);
                } else if same_indicator(current, script) && script.link() != current.link() {
                    known = true;
                    list(id, tr!("Whole layout").to_owned(), Offer::Blocked);
                } else if script.script_id.is_some() && script.script_id == current.script_id {
                    known = true;
                    let reason = tr!("Uses a different version of this script").to_owned();
                    list(id, reason, Offer::Blocked);
                }
            }
            if !known {
                let (detail, offer) = if needs_setup {
                    (tr!("Needs its points set on that chart"), Offer::Blocked)
                } else {
                    (tr!("Not on this chart, adds it"), Offer::Free)
                };
                let id = Destination::Add { chart: chart.id };
                list(id, detail.to_owned(), offer);
            }
        }
        places
    }

    /// Never commit the chart half of a manual Apply if the preset half would
    /// overwrite another editor. Keep the draft open and let the user reload.
    pub(super) fn commit_presets(
        &self,
        editor: &mut PineSettingsPopover,
        outcome: &Outcome,
    ) -> bool {
        if *outcome == Outcome::Cancel {
            return true;
        }
        if editor.reload_requested() {
            editor.reloaded_presets(presets::read(&lock(&self.store)));
        }
        if *outcome == Outcome::Open && !editor.is_live() {
            return true;
        }
        if editor.preset_conflict() && !matches!(outcome, Outcome::Apply { .. }) {
            return false;
        }
        if let Some((before, book)) = editor.pending_presets() {
            let result = presets::write(&lock(&self.store), before, book);
            return editor.presets_written(result);
        }
        true
    }

    /// Puts the settings of `draft`, the script as edited, on `targets`: only what was edited
    /// unless all settings were asked for, and never what belongs to a chart. One undo step,
    /// charts it is added to included. Returns those, with their new copies.
    pub(super) fn apply_script_settings(
        &mut self,
        editor: &PineSettingsPopover,
        targets: &[Destination],
        draft: &PineInstance,
    ) -> Vec<(u64, u64)> {
        let schema = editor.input_schema();
        let previous_group = draft.link();
        let mut relinked;
        let draft = if editor.changing_link() {
            relinked = draft.clone();
            let mut rule = draft.rule().cloned().unwrap_or_default();
            rule.link = previous_group.is_none().then(|| self.fresh_study_link());
            relinked.set_rule(rule);
            &relinked
        } else {
            draft
        };
        let mut parts = vec![];
        let mut added = vec![];
        let mut pending = vec![];
        let interactive = targets
            .iter()
            .any(|id| matches!(id, Destination::Add { .. }))
            && InputSetup::adding(schema).is_some();
        for chart in &mut self.charts {
            if !chart.takes_indicators() {
                continue;
            }
            let before = Snapshot::scripts_of(chart);
            let mut changed = false;
            let changes = chart
                .chart
                .pine_instances()
                .iter()
                .filter_map(|instance| {
                    let id = Destination::Change {
                        chart: chart.id,
                        instance: instance.id,
                    };
                    if !targets.contains(&id)
                        || !same_indicator(draft, instance)
                        || previous_group != instance.link()
                    {
                        return None;
                    }
                    let current = editor.is_for(chart.id, instance.id);
                    let change =
                        change_for(draft, instance, current, editor.baseline_for(id), schema)?;
                    Some(ScriptCommand::Change(instance.id, change))
                })
                .collect::<Vec<_>>();
            for command in changes {
                changed |= chart.chart.apply_script_command(&command);
            }
            if targets.contains(&Destination::Add { chart: chart.id }) {
                if interactive {
                    pending.push(chart.id);
                    continue;
                }
                let mut copy = copy_for_another_chart(draft, schema);
                copy.id = chart.chart.reserve_instance_id();
                added.push((chart.id, copy.id));
                chart.chart.insert_pine_instance(copy);
                changed = true;
            }
            if changed {
                parts.push((chart.id, before));
            }
        }
        let changed = parts.len();
        let others = parts.iter().any(|(chart, _)| *chart != editor.chart_id());
        if editor.is_live() {
            let edited = (editor.chart_id(), editor.instance_id());
            self.history.record_live_settings(edited, parts);
        } else {
            self.history.record_change(editor.chart_id(), parts);
        }
        if !pending.is_empty() {
            let declaration = Arc::new(ScriptDeclaration::of(&draft.source));
            self.place_copies(&pending, copy_for_another_chart(draft, schema), declaration);
        }
        if others {
            self.say_changed(changed);
        }
        if !added.is_empty()
            && let Some(id) = draft.script_id.as_deref()
        {
            self.used_indicator(&EntryKey::of_script_id(id));
        }
        added
    }

    /// Says how far a change to several charts went; Undo takes it back on all of them.
    pub(in crate::workspace) fn say_changed(&mut self, charts: usize) {
        self.say(
            tr_n!(
                charts,
                "Changed on {count} chart",
                "Changed on {count} charts"
            ),
            false,
        );
    }

    /// The charts chosen take what `outcome` asks for, and this tab remembers the choice.
    pub(super) fn apply_from_popover(
        &mut self,
        editor: &PineSettingsPopover,
        applied: &PineInstance,
        outcome: &Outcome,
    ) {
        let mut draft = drafted(applied, outcome);
        editor.apply_intervals(&mut draft);
        self.apply_script_settings(editor, &editor.targets(), &draft);
        if let Some(strip) = editor.strip()
            && !strip.linked
            && !strip.changing_link
        {
            self.scope_memory = strip.remember(&subject(applied));
        }
    }

    /// An edit that applies at once reaches the script itself; the others follow.
    pub(super) fn apply_live(
        &mut self,
        editor: &mut PineSettingsPopover,
        applied: &PineInstance,
        outcome: &Outcome,
    ) {
        let here = Destination::Change {
            chart: editor.chart_id(),
            instance: editor.instance_id(),
        };
        let mut draft = drafted(applied, outcome);
        editor.apply_intervals(&mut draft);
        if applied.link().is_some() || editor.changing_link() {
            let _ = editor.take_follow(true);
            let targets = editor.targets();
            self.apply_script_settings(editor, &targets, &draft);
            editor.note_sent(&targets, &draft);
        } else {
            self.apply_script_settings(editor, &[here], &draft);
            editor.follow_soon();
        }
    }

    /// The other charts take the edits already on this one, once they have waited long enough.
    pub(super) fn follow_live(
        &mut self,
        ctx: Option<&egui::Context>,
        editor: &mut PineSettingsPopover,
    ) {
        match editor.take_follow(ctx.is_none()) {
            Ok(()) => {}
            Err(left) => {
                if let (Some(ctx), Some(left)) = (ctx, left) {
                    ctx.request_repaint_after(left);
                }
                return;
            }
        }
        let current = self
            .charts
            .iter()
            .find(|chart| chart.id == editor.chart_id())
            .and_then(|chart| {
                let mut scripts = chart.chart.pine_instances().iter();
                scripts.find(|script| script.id == editor.instance_id())
            })
            .cloned();
        let Some(current) = current.filter(|current| editor.still_editing(current)) else {
            return;
        };
        let targets = editor.targets();
        let added = self.apply_script_settings(editor, &targets, &current);
        let new = added
            .iter()
            .map(|&(chart, instance)| Destination::Change { chart, instance });
        let sent: Vec<_> = targets.into_iter().chain(new).collect();
        editor.note_sent(&sent, &current);
        if let Some(strip) = editor.strip_mut() {
            strip.adopt(&added);
        }
    }

    /// Puts the script settings away. What the other charts were still to take reaches them, and
    /// the edits made until now are one undo step.
    pub(in crate::workspace) fn close_script_popover(&mut self) {
        self.settle_live_settings();
        self.script_popover = None;
    }

    /// Ends the run of live edits, which is one undo step: what the other charts were still to
    /// take reaches them now. Before something else changes the charts (their scripts, market or
    /// hours, an undo), so that the older edits do not land on top of it as a step of their own.
    pub(in crate::workspace) fn settle_live_settings(&mut self) {
        if let Some(mut popover) = self.script_popover.take() {
            self.follow_live(None, &mut popover);
            self.script_popover = Some(popover);
        }
        self.history.end_live_settings();
    }

    /// The charts of this layout without the script `instance` of `chart_id`, to add it to.
    pub(in crate::workspace) fn charts_without_script(
        &self,
        chart_id: u64,
        instance: u64,
    ) -> Vec<u64> {
        let applied = |id: u64| {
            self.charts
                .iter()
                .find(|chart| chart.id == id)
                .map(|chart| chart.chart.pine_instances())
        };
        let Some(script) = applied(chart_id)
            .into_iter()
            .flatten()
            .find(|script| script.id == instance)
        else {
            return Vec::new();
        };
        let known = |other: &PineInstance| {
            same_indicator(script, other)
                || (script.script_id.is_some() && script.script_id == other.script_id)
        };
        self.charts_in_grid()
            .map(|(_, chart)| chart)
            .filter(|chart| {
                chart.takes_indicators() && !chart.chart.pine_instances().iter().any(known)
            })
            .map(|chart| chart.id)
            .collect()
    }

    /// Puts a copy of a script on other charts, with its settings but nothing of its chart's. One
    /// that asks for points or inputs asks for them on each.
    pub(in crate::workspace) fn add_script_copies(
        &mut self,
        chart_id: u64,
        instance: u64,
        ids: &[u64],
    ) {
        let Some(script) = self
            .charts
            .iter()
            .find(|chart| chart.id == chart_id)
            .and_then(|chart| {
                let mut scripts = chart.chart.pine_instances().iter();
                scripts.find(|script| script.id == instance)
            })
        else {
            return;
        };
        let declaration = Arc::new(ScriptDeclaration::of(&script.source));
        let copy = copy_for_another_chart(script, &declaration.schema);
        // One that asks for its points is on no chart yet, and may never be.
        if let AddOutcome::Added(_) = self.place_copies(ids, copy, declaration) {
            self.say_added(ids.len());
        }
    }

    pub(in crate::workspace) fn say_added(&mut self, charts: usize) {
        self.say(
            tr_n!(charts, "Added to {count} chart", "Added to {count} charts"),
            false,
        );
    }
}

/// A script's name cut where it would push what tells its copies apart out of a row.
fn shortened(name: &str) -> String {
    const LONGEST: usize = 24;
    if name.chars().count() <= LONGEST {
        return name.to_owned();
    }
    let kept: String = name.chars().take(LONGEST - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The script as `outcome` leaves it.
fn drafted(applied: &PineInstance, outcome: &Outcome) -> PineInstance {
    let mut draft = applied.clone();
    if let Outcome::Apply { inputs, style } | Outcome::Live { inputs, style } = outcome {
        if let Some(inputs) = inputs {
            draft.set_input_values(inputs);
        }
        if let Some(style) = style {
            draft.style_overrides.clone_from(style);
        }
    }
    draft
}

fn change_for(
    draft: &PineInstance,
    instance: &PineInstance,
    current: bool,
    baseline: Option<&PineInstance>,
    schema: &InputSchema,
) -> Option<ScriptChange> {
    // Only the script edited directly can receive its own chart-specific inputs.
    let mut next;
    let next = if current {
        draft
    } else {
        next = instance.clone();
        let changed = match baseline {
            Some(start) => copy_changes(start, draft, &mut next, schema),
            None => copy_settings(draft, &mut next, schema),
        };
        let intervals = baseline.is_none_or(|start| start.study_rule != draft.study_rule);
        if intervals {
            next.set_rule(draft.rule().cloned().unwrap_or_default());
        } else if !changed {
            return None;
        }
        &next
    };
    let inputs = (instance.inputs != next.inputs).then(|| next.input_values());
    let style =
        (instance.style_overrides != next.style_overrides).then(|| next.style_overrides.clone());
    let rule =
        (instance.study_rule != next.study_rule).then(|| next.rule().cloned().unwrap_or_default());
    (inputs.is_some() || style.is_some() || rule.is_some()).then_some(ScriptChange {
        rule,
        inputs,
        style,
        ..ScriptChange::default()
    })
}

#[cfg(test)]
mod tests;
