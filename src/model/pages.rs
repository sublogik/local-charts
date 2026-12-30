//! How a long list is shown: one scrolling list, or pages of a chosen number of rows.

use crate::model::watchlist::EntryId;
use serde::{Deserialize, Serialize};

/// Device-local. Turning pages off keeps the size for next time.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PageSettings {
    pub enabled: bool,
    size: u8,
}

impl Default for PageSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            size: 10,
        }
    }
}

impl PageSettings {
    pub fn paged(size: u8) -> Self {
        Self {
            enabled: true,
            size: size.clamp(1, 100),
        }
    }

    pub fn size(self) -> u8 {
        self.size.clamp(1, 100)
    }
}

/// A list whose rows can be shown in pages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PagedList {
    Watchlist(EntryId),
    /// The Portfolio tab's Holdings, one choice for every portfolio.
    Positions,
}

/// How each long list is shown now, for Settings.
#[derive(Clone, Debug, Default)]
pub struct ListPages {
    /// Each watchlist by its name, in the sidebar's order.
    pub watchlists: Vec<(EntryId, String, PageSettings)>,
    pub positions: PageSettings,
}
