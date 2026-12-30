//! Local indicator templates. A template never carries a market, chart id, drawings,
//! broker connection, alerts or credentials. Plot and input choices travel together.
mod catalog;
mod presets;
#[cfg(test)]
mod tests;

pub use catalog::{LibraryItem, known_source, library};
pub use presets::Starter;

use crate::model::IndicatorConfig;
use crate::model::pine::instance::PineInstance;
use local_charts_market_core::Timeframe;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Studies {
    pub native: IndicatorConfig,
    pub scripts: Vec<PineInstance>,
}

impl Studies {
    pub fn from_chart(native: IndicatorConfig, scripts: &[PineInstance]) -> Self {
        let mut result = Self {
            native,
            scripts: scripts.to_vec(),
        };
        result.detach();
        result.renumber();
        result
    }

    pub fn detach(&mut self) {
        // Templates carry timeframe choices, but a layout link is meaningful
        // only among the copies created together in that layout.
        for kind in crate::model::BuiltIn::ALL {
            if kind.link(&self.native).is_some() {
                let mut rule = kind.rule(&self.native);
                rule.link = None;
                kind.forget_rule(&mut self.native);
                kind.set_rule(&mut self.native, rule);
            }
        }
        for script in &mut self.scripts {
            if let Some(mut rule) = script.rule().filter(|rule| rule.link.is_some()).cloned() {
                rule.link = None;
                script.study_rule = None;
                script.set_rule(rule);
            }
        }
    }

    fn renumber(&mut self) {
        for (i, script) in self.scripts.iter_mut().enumerate() {
            script.id = i as u64 + 1;
        }
    }

    pub fn add(&mut self, mut instance: PineInstance) {
        instance.id = self
            .scripts
            .iter()
            .map(|i| i.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.scripts.push(instance);
    }

    pub fn count(&self) -> usize {
        self.scripts.len() + self.native.study_count()
    }

    /// Copy just one study, preserving the recipient's other studies. Multiple copies
    /// are matched by occurrence so two differently tuned RSIs stay independent.
    fn with_indicator(&self, from: &Self, pick: Study) -> Option<Self> {
        let mut next = self.clone();
        next.copy_one(from, pick);
        next.detach();
        (next != *self).then_some(next)
    }

    /// Preview and commit use the same transformation, including duplicate
    /// occurrences, visibility and the recipient's own instance IDs.
    pub fn copy_effect(&self, from: &Self, pick: Study) -> Option<CopyEffect> {
        let next = self.with_indicator(from, pick)?;
        Some(if next.count() > self.count() {
            CopyEffect::Add
        } else {
            CopyEffect::Update
        })
    }

    fn copy_one(&mut self, from: &Self, pick: Study) {
        match pick {
            Study::Profile => {
                self.native.visible_volume_profile = from.native.visible_volume_profile;
                self.native.hide_volume_profile = from.native.hide_volume_profile;
                self.native.profile = from.native.profile;
                let kind = crate::model::BuiltIn::Vrvp;
                kind.set_rule(&mut self.native, kind.rule(&from.native));
            }
            Study::Script(index) => {
                let Some(source) = from.scripts.get(index) else {
                    return;
                };
                let same = |other: &PineInstance| Self::same_study(source, other);
                let nth = from.scripts[..index].iter().filter(|s| same(s)).count();
                // A saved pane's size and collapsed state belong to the
                // recipient's layout, independent of the study's settings.
                let updated = |target: &PineInstance| PineInstance {
                    id: target.id,
                    pane: target.pane,
                    ..source.clone()
                };
                if let Some(target) = self.scripts.iter_mut().filter(|s| same(s)).nth(nth) {
                    *target = updated(target);
                } else {
                    // A recipient with no earlier copies may already have
                    // received this occurrence at a lower index.
                    if nth > 0
                        && self
                            .scripts
                            .iter()
                            .filter(|s| same(s))
                            .any(|other| updated(other) == *other)
                    {
                        return;
                    }
                    self.add(source.clone());
                }
            }
        }
    }

    pub fn same_study(a: &PineInstance, b: &PineInstance) -> bool {
        match (&a.script_id, &b.script_id) {
            (Some(a), Some(b)) => a == b,
            (None, None) => a.source == b.source,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyEffect {
    Add,
    Update,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Study {
    Script(usize),
    Profile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Choice {
    Preset(Starter),
    Saved(u64),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub name: String,
    pub studies: Studies,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    Taken,
    TooLong,
    Missing,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    pub entries: Vec<Entry>,
    pub preferred: Option<Choice>,
    next_id: u64,
}

impl Book {
    /// A generated name never overwrites an existing template or obscures
    /// which item is a built-in preset. Reserve room for the numeric suffix.
    pub fn next_name(&self, base: &str) -> String {
        let base = base.split_whitespace().collect::<Vec<_>>().join(" ");
        let known = self
            .entries
            .iter()
            .map(|item| item.name.to_lowercase())
            .collect::<std::collections::HashSet<_>>();
        for i in 1.. {
            let suffix = format!(" {i}");
            let prefix = base.chars().take(48 - suffix.len()).collect::<String>();
            let name = format!("{}{suffix}", prefix.trim_end());
            if !known.contains(&name.to_lowercase()) {
                return name;
            }
        }
        unreachable!()
    }

    pub fn choice(&self, personal: bool) -> Choice {
        self.preferred
            .filter(|c| self.name(*c).is_some())
            .unwrap_or(Choice::Preset(if personal {
                Starter::Desk
            } else {
                Starter::Price
            }))
    }

    pub fn name(&self, choice: Choice) -> Option<&str> {
        match choice {
            Choice::Preset(s) => Some(s.name()),
            Choice::Saved(id) => self
                .entries
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.name.as_str()),
        }
    }

    pub fn studies(&self, choice: Choice, tf: Timeframe) -> Option<Studies> {
        match choice {
            Choice::Preset(s) => Some(s.studies(tf)),
            Choice::Saved(id) => self
                .entries
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.studies.clone()),
        }
    }

    pub fn save(
        &mut self,
        update: Option<u64>,
        name: &str,
        mut studies: Studies,
    ) -> Result<u64, NameError> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err(NameError::Empty);
        }
        if name.chars().count() > 48 {
            return Err(NameError::TooLong);
        }
        if self.entries.iter().any(|entry| {
            Some(entry.id) != update && entry.name.to_lowercase() == name.to_lowercase()
        }) {
            return Err(NameError::Taken);
        }
        studies.detach();
        studies.renumber();
        if let Some(id) = update {
            let target = self
                .entries
                .iter_mut()
                .find(|entry| entry.id == id)
                .ok_or(NameError::Missing)?;
            target.name = name;
            target.studies = studies;
            Ok(id)
        } else {
            self.next_id = self
                .entries
                .iter()
                .map(|entry| entry.id)
                .max()
                .unwrap_or(0)
                .max(self.next_id)
                .checked_add(1)
                .ok_or(NameError::Missing)?;
            self.entries.push(Entry {
                id: self.next_id,
                name,
                studies,
            });
            Ok(self.next_id)
        }
    }

    pub fn delete(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
        if self.preferred == Some(Choice::Saved(id)) {
            self.preferred = Some(Choice::Preset(Starter::Price));
        }
    }

    /// Apply to the reviewed saved templates only. An empty selection never
    /// means "all", and neither ordering nor duplicate keys can broaden it.
    pub fn copy_to(&mut self, source: &Studies, which: Study, ids: &[u64]) -> usize {
        let mut changed = 0;
        for entry in &mut self.entries {
            if ids.contains(&entry.id)
                && let Some(next) = entry.studies.with_indicator(source, which)
            {
                entry.studies = next;
                changed += 1;
            }
        }
        changed
    }
}
