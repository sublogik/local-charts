//! Portable, non-secret shortcut settings. Only overrides are saved. A missing action
//! takes its current default, while a null binding explicitly disables the shortcut.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SETTING: &str = "localCharts.shortcuts";
pub type Overrides = BTreeMap<String, Option<Stroke>>;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub key: String,
    pub primary: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

pub fn valid_shape(bindings: &Overrides) -> bool {
    bindings.len() <= 256
        && bindings.iter().all(|(id, chord)| {
            (1..=64).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b == b'_' || b.is_ascii_digit())
                && chord.as_ref().is_none_or(|c| {
                    (1..=32).contains(&c.key.len())
                        && c.key.bytes().all(|b| b.is_ascii_alphanumeric())
                })
        })
}
