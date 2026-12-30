//! When a chart joins a layout after an indicator was added, Undo must
//! reach its new copy too. Walk the bounded history once, at join time.
//! Keep only steps where a shared setting or membership actually changed.
use super::{Chart, IndicatorConfig, Snapshot};
use crate::model::BuiltIn;
use crate::model::indicators::native::NativeStyle;
use crate::model::pine::instance::PineInstance;
use crate::model::pine::presets::copy_settings;
use crate::workspace::undo::UndoEntry;
use std::collections::{BTreeMap, VecDeque};

/// The first chart can leave a group and join it again. Follow the link
/// across every member at the time of the edit. Borrow the existing history
/// until we know which steps need a copy for the new chart.
struct Held<'a> {
    config: &'a IndicatorConfig,
    scripts: &'a [PineInstance],
}

impl<'a> Held<'a> {
    fn restore(&mut self, part: &'a Snapshot) -> bool {
        match part {
            Snapshot::BuiltIns(was) => self.config = was,
            Snapshot::Scripts(was) => self.scripts = was,
            Snapshot::All(parts) => {
                let mut changed = false;
                for part in parts {
                    changed |= self.restore(part);
                }
                return changed;
            }
            _ => return false,
        }
        true
    }
}

pub(in crate::workspace) fn include(
    stacks: [&mut VecDeque<UndoEntry>; 2],
    chart: &Chart,
    sources: &[Chart],
    defaults: &IndicatorConfig,
) {
    let instances = chart.chart.pine_instances();
    if !BuiltIn::ALL
        .into_iter()
        .any(|k| k.link(&chart.indicators).is_some())
        && !instances.iter().any(|s| s.link().is_some())
    {
        return;
    }
    let [undo, redo] = stacks;
    for (history, undoing) in [(undo, true), (redo, false)] {
        let mut config = chart.indicators.clone();
        let mut scripts = instances.to_vec();
        let mut held: BTreeMap<_, _> = sources
            .iter()
            .map(|from| {
                (
                    from.id,
                    Held {
                        config: &from.indicators,
                        scripts: from.chart.pine_instances(),
                    },
                )
            })
            .collect();
        let mut changes = Vec::new();
        for (index, step) in history.iter().enumerate().rev() {
            let mut changed = false;
            for (id, snapshot) in &step.parts {
                if let Some(source) = held.get_mut(id) {
                    changed |= source.restore(snapshot);
                }
            }
            if !changed {
                continue;
            }
            let mut native_changed = false;
            for kind in BuiltIn::ALL {
                let Some(link) = kind.link(&config) else {
                    continue;
                };
                if let Some(was) = held
                    .values()
                    .map(|source| source.config)
                    .find(|was| kind.link(was) == Some(link) && kind.applied(was))
                {
                    let style = NativeStyle::of(kind, was);
                    let rule = kind.rule(was);
                    if style == NativeStyle::of(kind, &config) && kind.rule(&config) == rule {
                        continue;
                    }
                    style.apply(&mut config, None);
                    kind.set_rule(&mut config, rule);
                } else {
                    // Redo of a local removal belongs to the original
                    // chart. Only undo of the addition ends the link.
                    if !undoing {
                        continue;
                    }
                    // Before this link existed the chart had its own defaults.
                    kind.set_applied(&mut config, kind.applied(defaults));
                    if kind.hidden(&config) != kind.hidden(defaults) {
                        kind.toggle_visible(&mut config);
                    }
                    kind.forget_rule(&mut config);
                    NativeStyle::of(kind, defaults).apply(&mut config, None);
                    kind.set_rule(&mut config, kind.rule(defaults));
                }
                native_changed = true;
            }

            let mut scripts_changed = false;
            scripts.retain_mut(|script| {
                let Some(link) = script.link() else {
                    return true;
                };
                let Some(then) = held
                    .values()
                    .flat_map(|source| source.scripts)
                    .find(|s| s.link() == Some(link) && s.script_id == script.script_id)
                else {
                    scripts_changed |= undoing;
                    return !undoing;
                };
                // Applying a revision in Studio changes the source
                // while the group and saved script id stay the same.
                if then.source != script.source || then.name != script.name {
                    script.source.clone_from(&then.source);
                    script.name.clone_from(&then.name);
                    scripts_changed = true;
                }
                if then.inputs != script.inputs || then.style_overrides != script.style_overrides {
                    let declared = chart.chart.declaration(script);
                    scripts_changed |= copy_settings(then, script, &declared.schema);
                }
                if then.study_rule != script.study_rule || then.visual_order != script.visual_order
                {
                    script.study_rule.clone_from(&then.study_rule);
                    script.visual_order = then.visual_order;
                    scripts_changed = true;
                }
                true
            });
            if native_changed {
                changes.push((index, Snapshot::BuiltIns(config.clone())));
            }
            if scripts_changed {
                changes.push((index, Snapshot::Scripts(scripts.clone())));
            }
        }
        for (index, snapshot) in changes {
            history[index].parts.push((chart.id, snapshot));
        }
    }
}
