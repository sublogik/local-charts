//! What a News tab keeps over a restart.
use super::{Scope, Settings, Source};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Saved {
    pub scope: Scope,
    /// The names of the sources that are switched off.
    pub disabled: Vec<String>,
    pub unread: bool,
}

impl From<&Settings> for Saved {
    fn from(settings: &Settings) -> Self {
        Self {
            scope: settings.scope,
            disabled: settings.disabled.iter().map(Source::key).collect(),
            unread: settings.unread,
        }
    }
}

impl From<&Saved> for Settings {
    /// The search is not kept: a page that opens filtered by a forgotten word looks empty.
    fn from(saved: &Saved) -> Self {
        Self {
            scope: saved.scope,
            disabled: saved
                .disabled
                .iter()
                .filter_map(|name| Source::parse(name))
                .collect(),
            search: String::new(),
            unread: saved.unread,
        }
    }
}
