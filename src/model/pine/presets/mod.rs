//! Reusable settings for one Pine script. The script is already on the chart or
//! in the installed catalog. A preset cannot supply code, change the chart layout,
//! bind an alert, change a symbol or supply answers to a confirmation prompt.
use super::instance::{PineInstance, StoredInput};
use crate::model::encoding::sha256_hex;
use crate::model::indicators::native::NativeStyle;
use crate::model::{BuiltIn, IndicatorConfig};
use local_charts_pine::compiler::program::{
    InputControl, InputDefinition, InputSchema, InputValue,
};
use local_charts_pine::syntax::token::ValueType;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

/// User library and bundled indicators have stable IDs. Source-only indicators
/// (including each timeframe of the stock desk) use their normalized code, never
/// the possibly translated display name or a chart-local instance number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Identity {
    Script(String),
    Source(String),
}

fn fingerprint(source: &str) -> String {
    if source.contains('\r') {
        sha256_hex(source.replace("\r\n", "\n").as_bytes())
    } else {
        sha256_hex(source.as_bytes())
    }
}

impl Identity {
    fn of(instance: &PineInstance) -> Self {
        match &instance.script_id {
            Some(id) => Self::Script(id.clone()),
            None => Self::Source(fingerprint(&instance.source)),
        }
    }
}

/// Bulk changes require the exact script revision. An unsaved editor draft must
/// not restyle another copy of the saved script running different code.
pub fn same_indicator(a: &PineInstance, b: &PineInstance) -> bool {
    a.script_id == b.script_id && a.source == b.source
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    inputs: HashMap<String, StoredInput>,
    style: HashMap<String, String>,
}

fn reusable(input: &InputDefinition) -> bool {
    !input.confirm
        && input.kind != ValueType::Time
        && !matches!(input.control, InputControl::Price | InputControl::Symbol)
}

/// Whether the script has inputs that belong to one chart (a symbol, a point, a confirmed one)
/// and are never copied to another.
pub fn has_own_inputs(schema: &InputSchema) -> bool {
    !schema.inputs.iter().all(reusable)
}

/// A saved script can acquire new inputs, options or limits between revisions.
/// Only carry an override whose destination still accepts it.
fn compatible(input: &InputDefinition, value: &StoredInput) -> Option<StoredInput> {
    let value = InputValue::from(value.clone()).typed(input.kind);
    if std::mem::discriminant(&value) != std::mem::discriminant(&input.default_value)
        || input
            .options
            .as_ref()
            .is_some_and(|choices| !choices.contains(&value))
    {
        return None;
    }
    let number = match &value {
        InputValue::Int(v) => Some(*v as f64),
        InputValue::Float(v) => Some(*v),
        _ => None,
    };
    if number.is_some_and(|n| {
        !n.is_finite()
            || input.min_value.is_some_and(|min| n < min)
            || input.max_value.is_some_and(|max| n > max)
    }) {
        return None;
    }
    Some(StoredInput::from(&value))
}

impl Settings {
    fn capture(instance: &PineInstance, schema: &InputSchema) -> Self {
        let inputs = schema
            .inputs
            .iter()
            .filter(|input| reusable(input))
            .filter_map(|input| {
                let value = compatible(input, instance.inputs.get(&input.id)?)?;
                Some((input.id.clone(), value))
            })
            .collect();
        Self {
            inputs,
            style: instance.style_overrides.clone(),
        }
    }

    fn apply(&self, instance: &mut PineInstance, schema: &InputSchema) -> bool {
        let mut changed = false;
        for input in schema.inputs.iter().filter(|input| reusable(input)) {
            match self.inputs.get(&input.id) {
                Some(value) => {
                    // An incompatible override should not erase a valid one.
                    if let Some(value) = compatible(input, value)
                        && instance.inputs.get(&input.id) != Some(&value)
                    {
                        instance.inputs.insert(input.id.clone(), value);
                        changed = true;
                    }
                }
                None => changed |= instance.inputs.remove(&input.id).is_some(),
            }
        }
        if self.style != instance.style_overrides {
            instance.style_overrides.clone_from(&self.style);
            changed = true;
        }
        changed
    }
}

/// The settings that tell one copy of a script from another, each input at its value whether it
/// was set or is the script's own. What belongs to one chart (a symbol, a point) is left out.
pub fn reusable_inputs(instance: &PineInstance, schema: &InputSchema) -> Vec<StoredInput> {
    schema
        .inputs
        .iter()
        .filter(|input| reusable(input))
        .map(|input| {
            instance
                .inputs
                .get(&input.id)
                .and_then(|value| compatible(input, value))
                .unwrap_or_else(|| StoredInput::from(&input.default_value))
        })
        .collect()
}

pub fn copy_settings(
    source: &PineInstance,
    target: &mut PineInstance,
    schema: &InputSchema,
) -> bool {
    same_indicator(source, target) && Settings::capture(source, schema).apply(target, schema)
}

/// Only the fields the editor changed since opening. Clearing an override
/// explicitly is a change too. Other copies keep every unrelated setting.
pub fn copy_changes(
    baseline: &PineInstance,
    source: &PineInstance,
    target: &mut PineInstance,
    schema: &InputSchema,
) -> bool {
    if !same_indicator(baseline, source) || !same_indicator(source, target) {
        return false;
    }
    let mut changed = false;
    for input in schema.inputs.iter().filter(|input| reusable(input)) {
        let key = &input.id;
        let from = source.inputs.get(key);
        if from == baseline.inputs.get(key) {
            continue;
        }
        if let Some(from) = from {
            if let Some(value) = compatible(input, from)
                && baseline
                    .inputs
                    .get(key)
                    .and_then(|v| compatible(input, v))
                    .as_ref()
                    != Some(&value)
                && target
                    .inputs
                    .get(key)
                    .and_then(|v| compatible(input, v))
                    .as_ref()
                    != Some(&value)
            {
                target.inputs.insert(key.clone(), value);
                changed = true;
            }
        } else {
            changed |= target.inputs.remove(key).is_some();
        }
    }
    for (key, value) in &source.style_overrides {
        if baseline.style_overrides.get(key) != Some(value)
            && target.style_overrides.get(key) != Some(value)
        {
            target.style_overrides.insert(key.clone(), value.clone());
            changed = true;
        }
    }
    for key in baseline.style_overrides.keys() {
        if !source.style_overrides.contains_key(key) {
            changed |= target.style_overrides.remove(key).is_some();
        }
    }
    changed
}

pub fn reset(instance: &mut PineInstance, schema: &InputSchema) -> bool {
    Settings::default().apply(instance, schema)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndicatorPreset {
    pub id: u64,
    pub name: String,
    revision: String,
    settings: Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    identity: Identity,
    entries: Vec<IndicatorPreset>,
    preferred: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    follow_templates: bool,
}

fn valid_name(name: &str, entries: &[IndicatorPreset], except: Option<u64>) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return None;
    }
    let lower = name.to_lowercase();
    entries
        .iter()
        .all(|entry| Some(entry.id) == except || entry.name.to_lowercase() != lower)
        .then(|| name.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndicatorPresets {
    groups: Vec<Group>,
    last_id: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    native: Vec<NativePreset>,
}

impl IndicatorPresets {
    fn group(&self, instance: &PineInstance) -> Option<&Group> {
        if self.groups.is_empty() {
            return None;
        }
        let identity = Identity::of(instance);
        self.groups.iter().find(|group| group.identity == identity)
    }

    pub fn matching(&self, instance: &PineInstance) -> &[IndicatorPreset] {
        self.group(instance)
            .map_or(&[], |group| group.entries.as_slice())
    }

    pub fn preferred(&self, instance: &PineInstance) -> Option<u64> {
        self.group(instance)?.preferred
    }

    pub fn create(
        &mut self,
        instance: &PineInstance,
        name: &str,
        schema: &InputSchema,
    ) -> Option<u64> {
        let name = valid_name(name, self.matching(instance), None)?;
        let id = self.last_id.checked_add(1)?;
        let entry = IndicatorPreset {
            id,
            name,
            revision: fingerprint(&instance.source),
            settings: Settings::capture(instance, schema),
        };
        let identity = Identity::of(instance);
        if let Some(group) = self
            .groups
            .iter_mut()
            .find(|group| group.identity == identity)
        {
            group.entries.push(entry);
        } else {
            self.groups.push(Group {
                identity,
                entries: vec![entry],
                preferred: None,
                follow_templates: false,
            });
        }
        self.last_id = id;
        Some(id)
    }

    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        for group in &mut self.groups {
            if let Some(index) = group.entries.iter().position(|entry| entry.id == id) {
                let Some(name) = valid_name(name, &group.entries, Some(id)) else {
                    return false;
                };
                group.entries[index].name = name;
                return true;
            }
        }
        false
    }

    pub fn update(&mut self, id: u64, instance: &PineInstance, schema: &InputSchema) -> bool {
        let identity = Identity::of(instance);
        let Some(entry) = self
            .groups
            .iter_mut()
            .find(|group| group.identity == identity)
            .and_then(|group| group.entries.iter_mut().find(|entry| entry.id == id))
        else {
            return false;
        };
        entry.revision = fingerprint(&instance.source);
        entry.settings = Settings::capture(instance, schema);
        true
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let Some(group) = self
            .groups
            .iter_mut()
            .find(|group| group.entries.iter().any(|entry| entry.id == id))
        else {
            return false;
        };
        group.entries.retain(|entry| entry.id != id);
        if group.preferred == Some(id) {
            group.preferred = None;
            group.follow_templates = false;
        }
        self.groups.retain(|group| !group.entries.is_empty());
        true
    }

    pub fn prefer(&mut self, instance: &PineInstance, id: Option<u64>) -> bool {
        let identity = Identity::of(instance);
        let Some(group) = self
            .groups
            .iter_mut()
            .find(|group| group.identity == identity)
        else {
            return id.is_none();
        };
        if id.is_some_and(|id| !group.entries.iter().any(|entry| entry.id == id)) {
            return false;
        }
        group.preferred = id;
        if id.is_none() {
            group.follow_templates = false;
        }
        true
    }

    pub fn follows_templates(&self, instance: &PineInstance) -> bool {
        self.group(instance)
            .is_some_and(|g| g.preferred.is_some() && g.follow_templates)
    }

    pub fn follow_templates(&mut self, instance: &PineInstance, on: bool) {
        let identity = Identity::of(instance);
        if let Some(group) = self.groups.iter_mut().find(|g| g.identity == identity) {
            group.follow_templates = on && group.preferred.is_some();
        }
    }

    /// Applying a saved template may opt in to full replacement, including clearing
    /// template overrides. Layout restoration never invokes this path.
    pub fn template_default(&self, instance: &PineInstance) -> Option<u64> {
        let group = self.group(instance)?;
        let id = group.preferred.filter(|_| group.follow_templates)?;
        group
            .entries
            .iter()
            .any(|e| e.id == id && e.revision == fingerprint(&instance.source))
            .then_some(id)
    }

    pub fn apply(&self, id: u64, instance: &mut PineInstance, schema: &InputSchema) -> bool {
        self.matching(instance)
            .iter()
            .find(|entry| entry.id == id)
            .is_some_and(|entry| entry.settings.apply(instance, schema))
    }

    pub fn apply_to_new(&self, instances: &mut [PineInstance]) {
        for instance in instances {
            self.apply_preferred(instance);
        }
    }

    /// Only for a new instance with its declared defaults, never a saved layout
    /// or user template. A different revision may have changed inputs into
    /// chart points. Wait for the user to review and update that preset.
    pub fn apply_preferred(&self, instance: &mut PineInstance) -> bool {
        let Some(group) = self.group(instance) else {
            return false;
        };
        let Some(entry) = group
            .entries
            .iter()
            .find(|entry| Some(entry.id) == group.preferred)
        else {
            return false;
        };
        if entry.revision != fingerprint(&instance.source) {
            return false;
        }
        let mut changed = false;
        for (id, value) in &entry.settings.inputs {
            if !instance.inputs.contains_key(id) {
                instance.inputs.insert(id.clone(), value.clone());
                changed = true;
            }
        }
        for (id, value) in &entry.settings.style {
            if !instance.style_overrides.contains_key(id) {
                instance.style_overrides.insert(id.clone(), value.clone());
                changed = true;
            }
        }
        changed
    }
}

/// Named native settings share the script preset book, including conflict detection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativePreset {
    pub id: u64,
    pub name: String,
    pub value: NativeStyle,
    pub preferred: bool,
    pub follow_templates: bool,
}

impl IndicatorPresets {
    pub fn native(&self, kind: BuiltIn) -> impl Iterator<Item = &NativePreset> {
        self.native.iter().filter(move |p| p.value.kind() == kind)
    }

    pub fn native_default(&self, kind: BuiltIn, template: bool) -> Option<NativeStyle> {
        self.native(kind)
            .find(|p| p.preferred && (!template || p.follow_templates))
            .map(|p| p.value)
    }

    pub fn apply_native(&self, config: &mut IndicatorConfig, template: bool) {
        for kind in BuiltIn::ALL {
            if kind.applied(config)
                && let Some(value) = self.native_default(kind, template)
            {
                value.apply(config, None);
            }
        }
    }

    pub fn save_native(&mut self, value: NativeStyle, name: &str, id: Option<u64>) -> bool {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > 80
            || name.chars().any(char::is_control)
            || self
                .native(value.kind())
                .any(|p| Some(p.id) != id && p.name.to_lowercase() == name.to_lowercase())
        {
            return false;
        }
        if let Some(id) = id {
            let Some(p) = self
                .native
                .iter_mut()
                .find(|p| p.id == id && p.value.kind() == value.kind())
            else {
                return false;
            };
            p.name = name.to_owned();
            p.value = value;
        } else {
            let Some(id) = self.last_id.checked_add(1) else {
                return false;
            };
            self.last_id = id;
            self.native.push(NativePreset {
                id,
                name: name.to_owned(),
                value,
                preferred: false,
                follow_templates: false,
            });
        }
        true
    }

    pub fn prefer_native(&mut self, kind: BuiltIn, id: Option<u64>, follow_templates: bool) {
        if id.is_some_and(|id| !self.native(kind).any(|p| p.id == id)) {
            return;
        }
        for p in self.native.iter_mut().filter(|p| p.value.kind() == kind) {
            p.preferred = Some(p.id) == id;
            p.follow_templates = p.preferred && follow_templates;
        }
    }

    pub fn remove_native(&mut self, id: u64) {
        self.native.retain(|p| p.id != id);
    }
}
