//! Placement belongs to the window even when several windows share a block set.
//! Remember a size choice, not pixels tied to a particular monitor.
use serde::{Deserialize, Serialize};

pub const KEY: &str = "workspace.bottomBar.trays.v1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Size {
    Two,
    Three,
    #[default]
    Full,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tray {
    pub open: bool,
    pub size: Size,
    pub overlay: bool,
}

impl Tray {
    pub fn is_full(self) -> bool {
        self.open && self.size == Size::Full
    }

    pub fn select(&mut self, size: Option<Size>) {
        self.open = size.is_some();
        if let Some(size) = size {
            self.size = size;
        }
    }

    pub fn step(&mut self, up: bool) {
        use Size::*;
        self.select(match (self.open.then_some(self.size), up) {
            (None, true) | (Some(Three), false) => Some(Two),
            (Some(Two), true) | (Some(Full), false) => Some(Three),
            (Some(Three | Full), true) => Some(Full),
            (None | Some(Two), false) => None,
        });
    }
}
