//! A chart's interval is an identity, not a duration. A calendar day and 24h
//! can start on different bars and must be selectable independently.
use super::{BuiltIn, IndicatorConfig};
use crate::model::Visibility;
use local_charts_market_core::Timeframe;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Intervals {
    Groups(Visibility),
    Only(BTreeSet<Timeframe>),
}

impl Default for Intervals {
    fn default() -> Self {
        Self::Groups(Visibility::ALL)
    }
}

impl Intervals {
    pub fn shows(&self, timeframe: Option<Timeframe>) -> bool {
        match self {
            Self::Groups(groups) => {
                timeframe.map_or_else(|| groups.is_all(), |tf| groups.shows(tf))
            }
            Self::Only(chosen) => {
                chosen.is_empty() || timeframe.is_some_and(|tf| chosen.contains(&tf))
            }
        }
    }
}

/// A link identifies one addition to this layout. It is independent of the
/// per-chart instance id and of the script id (which can have many copies).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub intervals: Intervals,
    pub link: Option<NonZeroU64>,
}

/// An explicit reset survives a sync round trip and is distinguishable from
/// a missing field in an older build. Keep future formats intact on rewrite.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum StoredRule {
    Current(Rule),
    Unknown(serde_json::Value),
}

impl StoredRule {
    pub fn known(&self) -> Option<&Rule> {
        match self {
            Self::Current(rule) => Some(rule),
            Self::Unknown(_) => None,
        }
    }
}

/// A future build can change even the shape of the container. Treat an
/// unreadable choice as absent and round-trip it until the user replaces it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum NativeRules {
    ByStudy(Arc<BTreeMap<String, StoredRule>>),
    Unknown(Arc<serde_json::Value>),
}

impl BuiltIn {
    pub fn rule(self, config: &IndicatorConfig) -> Rule {
        let mut rule = self.stored_rule(config).cloned().unwrap_or_default();
        // The original profile mask stays authoritative, including edits made
        // in a build that knows only the profile's interval groups.
        if self == Self::Vrvp && matches!(rule.intervals, Intervals::Groups(_)) {
            rule.intervals = Intervals::Groups(config.profile.visibility);
        }
        rule
    }

    pub fn link(self, config: &IndicatorConfig) -> Option<NonZeroU64> {
        self.stored_rule(config)?.link
    }

    fn stored_rule(self, config: &IndicatorConfig) -> Option<&Rule> {
        let NativeRules::ByStudy(rules) = config.study_rules.as_ref()? else {
            return None;
        };
        rules.get(self.id())?.known()
    }

    pub fn shows(self, config: &IndicatorConfig, timeframe: Option<Timeframe>) -> bool {
        let intervals = self.stored_rule(config).map(|rule| &rule.intervals);
        if self == Self::Vrvp && !matches!(intervals, Some(Intervals::Only(_))) {
            return timeframe.is_none_or(|tf| config.profile.visibility.shows(tf));
        }
        intervals.is_none_or(|choice| choice.shows(timeframe))
    }

    pub fn set_rule(self, config: &mut IndicatorConfig, mut rule: Rule) {
        if self == Self::Vrvp {
            config.profile.visibility = match rule.intervals {
                Intervals::Groups(groups) => {
                    rule.intervals = Intervals::default();
                    groups
                }
                Intervals::Only(_) => Visibility::ALL,
            };
        }
        if rule == Rule::default() && self.stored_rule(config).is_none() {
            return;
        }
        let value = StoredRule::Current(rule);
        if let Some(NativeRules::ByStudy(rules)) = &mut config.study_rules {
            Arc::make_mut(rules).insert(self.id().to_owned(), value);
        } else {
            config.study_rules = Some(NativeRules::ByStudy(Arc::new(
                [(self.id().to_owned(), value)].into(),
            )));
        }
    }

    /// Removal followed by re-adding the same study can reach sync in one
    /// save. An absent field means an older build may have stripped the
    /// rules, so record the reset only for a previously configured study.
    pub(super) fn reset_rule(self, config: &mut IndicatorConfig) {
        if let Some(NativeRules::ByStudy(rules)) = &mut config.study_rules
            && rules.contains_key(self.id())
        {
            Arc::make_mut(rules).insert(self.id().to_owned(), StoredRule::Current(Rule::default()));
        }
    }

    /// Undo and detached templates can restore the original absence of a rule.
    pub(crate) fn forget_rule(self, config: &mut IndicatorConfig) {
        if let Some(NativeRules::ByStudy(rules)) = &mut config.study_rules
            && rules.contains_key(self.id())
        {
            Arc::make_mut(rules).remove(self.id());
            if rules.is_empty() {
                config.study_rules = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::VisibilityRow;
    use crate::model::pine::instance::PineInstance;

    #[test]
    fn native_studies_follow_the_interval_without_changing_the_eye_or_removing_the_study() {
        let chosen = [
            Timeframe::MINUTE_15,
            Timeframe::HOUR_1,
            Timeframe::DAY_1,
            Timeframe::parse("17m").unwrap(),
        ];
        let only = Rule {
            intervals: Intervals::Only(chosen.into()),
            link: NonZeroU64::new(7),
        };
        let mut config = IndicatorConfig::default();
        for kind in BuiltIn::ALL {
            kind.set_applied(&mut config, true);
            kind.set_rule(&mut config, only.clone());
        }
        let saved = serde_json::to_string(&config).unwrap();
        let mut config: IndicatorConfig = serde_json::from_str(&saved).unwrap();
        for kind in BuiltIn::ALL {
            for tf in Timeframe::PRESETS
                .into_iter()
                .chain(chosen)
                .chain([Timeframe::parse("24h").unwrap()])
            {
                assert_eq!(
                    kind.applied(&config.drawn_on(Some(tf))),
                    chosen.contains(&tf),
                    "{kind:?} on {tf}"
                );
            }
            assert!(kind.applied(&config) && !kind.hidden(&config));
            assert_eq!(kind.rule(&config), only);
            kind.toggle_visible(&mut config);
            assert!(!kind.applied(&config.drawn_on(Some(Timeframe::DAY_1))));
            kind.set_applied(&mut config, false);
            kind.set_applied(&mut config, true);
            assert_eq!(kind.rule(&config), Rule::default());
        }
        // The picker skips writing a default on addition. The reset must
        // still be explicit to a reader that retained the previous rules.
        let saved = serde_json::to_string(&config).unwrap();
        let loaded: IndicatorConfig = serde_json::from_str(&saved).unwrap();
        for kind in BuiltIn::ALL {
            assert_eq!(kind.stored_rule(&loaded), Some(&Rule::default()));
        }
    }

    #[test]
    fn old_profile_groups_are_still_authoritative_and_unchanged_rows_need_no_new_fields() {
        let mut config = IndicatorConfig::default();
        let kind = BuiltIn::Vrvp;
        kind.set_applied(&mut config, true);
        config.profile.visibility = Visibility::ALL.with_row(VisibilityRow::Hours, false);
        let before = serde_json::to_string(&config).unwrap();
        assert!(!before.contains("study_rules"));
        assert!(!kind.shows(&config, Some(Timeframe::HOUR_1)));
        assert!(kind.shows(&config, Some(Timeframe::MINUTE_15)));
        let mut loaded: IndicatorConfig = serde_json::from_str(&before).unwrap();
        let rule = kind.rule(&loaded);
        assert_eq!(rule.intervals, Intervals::Groups(config.profile.visibility));
        kind.set_rule(&mut loaded, rule);
        assert_eq!(serde_json::to_string(&loaded).unwrap(), before);
        let mut script = PineInstance::new(9, None, "One", "plot(1)");
        script.set_rule(Rule::default());
        assert!(
            !serde_json::to_string(&script)
                .unwrap()
                .contains("study_rule")
        );
    }

    #[test]
    fn damaged_or_unknown_choices_do_not_hide_a_study_everywhere_or_break_a_layout() {
        let mut config = IndicatorConfig::default();
        BuiltIn::Ema.set_applied(&mut config, true);
        let mut row = serde_json::to_value(config).unwrap();
        for rules in [
            serde_json::json!([5]),
            serde_json::json!({"ema":{"intervals":"bad"},"future":42}),
        ] {
            row["study_rules"] = rules.clone();
            let mut loaded: IndicatorConfig = serde_json::from_value(row.clone()).unwrap();
            assert!(loaded.drawn_on(Some(Timeframe::HOUR_1)).show_ema);
            assert_eq!(serde_json::to_value(&loaded).unwrap()["study_rules"], rules);
            BuiltIn::Ema.set_rule(
                &mut loaded,
                Rule {
                    intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
                    link: None,
                },
            );
            assert!(!loaded.drawn_on(Some(Timeframe::HOUR_1)).show_ema);
            if rules.is_object() {
                assert_eq!(
                    serde_json::to_value(&loaded).unwrap()["study_rules"]["future"],
                    42
                );
            }
        }
        let mut row = serde_json::to_value(PineInstance::new(1, None, "One", "plot(1)")).unwrap();
        for rule in [
            serde_json::json!({"intervals":{"only":[]},"link":null}),
            serde_json::json!({"intervals":{"future":[5]},"link":12}),
            serde_json::json!({"intervals":{"only":["0W"]},"link":23}),
        ] {
            row["study_rule"] = rule.clone();
            let script: PineInstance = serde_json::from_value(row.clone()).unwrap();
            assert!(script.runs_on(Some(Timeframe::MINUTE_15)));
            assert_eq!(serde_json::to_value(script).unwrap()["study_rule"], rule);
        }
    }
}
