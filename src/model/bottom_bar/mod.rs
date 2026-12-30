//! Footer settings live outside chart documents so an older build can still
//! save a layout without losing its bar.
use crate::model::timezone::ChartTimezone;
use local_charts_market_core::InstrumentId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub(crate) mod range;
pub(crate) mod tray;

pub const KEY: &str = "workspace.bottomBar.v1";
pub const WINDOWS: &str = "workspace.bottomBar.windows.v1";
pub const MAX_BLOCKS: usize = 48;
pub const MAX_PICKS: usize = 10;
pub const MAX_SETS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Ranges,
    Date,
    Scale,
    Quotes,
    Calendar,
    Company,
    Alerts,
    Profit,
    Feeds,
    Session,
    Clock,
    Replay,
    Layout,
    Version,
    Portfolio,
    Holdings,
    Watchlist,
    Breadth,
    Sectors,
    Positions,
    Dividend,
    Countdown,
    World,
    Sessions,
    Note,
    Headlines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Side {
    Left,
    Middle,
    Right,
}

impl Kind {
    pub const ALL: [Self; 26] = {
        use Kind::*;
        [
            Ranges, Date, Scale, Quotes, Calendar, Company, Alerts, Profit, Feeds, Session, Clock,
            Replay, Layout, Version, Portfolio, Holdings, Watchlist, Breadth, Sectors, Positions,
            Dividend, Countdown, World, Sessions, Note, Headlines,
        ]
    };

    pub fn side(self) -> Side {
        use Kind::*;
        match self {
            Ranges | Date | Scale | Note => Side::Left,
            Quotes | Holdings | Watchlist | Sectors | Breadth | World | Sessions | Headlines => {
                Side::Middle
            }
            _ => Side::Right,
        }
    }

    /// First to move into More. A connection warning has a separate, reserved slot.
    pub fn priority(self) -> u8 {
        use Kind::*;
        match self {
            Version | Layout => 0,
            Replay | Company | Calendar | Dividend | Note | Headlines => 1,
            Scale | Date => 2,
            Quotes | World | Sessions | Holdings | Watchlist | Breadth | Sectors => 3,
            Alerts | Clock | Countdown => 4,
            Session | Ranges => 5,
            Portfolio | Positions | Profit => 6,
            Feeds => 7,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    #[default]
    Percent,
    Price,
    Both,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Up,
    Down,
    #[default]
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub id: u64,
    pub kind: Kind,
    pub side: Side,
    pub visible: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expanded_only: bool,
    pub pinned: bool,
    pub rotate: bool,
    pub count: u8,
    pub direction: Direction,
    pub change: Change,
    pub mark: bool,
    pub price: bool,
    pub spark: bool,
    pub movement: bool,
    pub seconds: bool,
    pub picks: Vec<InstrumentId>,
    pub list: Option<u64>,
    pub zones: Vec<ChartTimezone>,
}

impl Block {
    pub fn new(kind: Kind, id: u64) -> Self {
        use Kind::*;
        Self {
            id,
            kind,
            side: kind.side(),
            visible: true,
            expanded_only: false,
            pinned: matches!(
                kind,
                Ranges | Date | Quotes | Alerts | Profit | Feeds | Session | Clock
            ),
            rotate: false,
            count: 2,
            direction: Direction::Both,
            change: Change::Percent,
            mark: true,
            price: true,
            spark: true,
            movement: true,
            seconds: true,
            picks: if kind == Sessions {
                use local_charts_market_core::DataSource;
                vec![
                    InstrumentId::new(DataSource::Yahoo, "SPY"),
                    InstrumentId::new(DataSource::Binance, "BTCUSDT"),
                ]
            } else {
                Vec::new()
            },
            list: None,
            zones: if kind == World {
                vec![
                    ChartTimezone::NewYork,
                    ChartTimezone::London,
                    ChartTimezone::Tokyo,
                ]
            } else {
                Vec::new()
            },
        }
    }

    pub fn shown(&self, expanded: bool) -> bool {
        self.visible && (expanded || !self.expanded_only)
    }

    pub fn toggle_quote(&mut self, instrument: InstrumentId) {
        let key = instrument.key();
        if let Some(at) = self.picks.iter().position(|i| i.key() == key) {
            self.picks.remove(at);
        } else if self.picks.len() < MAX_PICKS && !instrument.symbol.is_empty() {
            self.picks.push(instrument);
        }
    }

    fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        self.id != 0
            && self.id != u64::MAX
            && (1..=MAX_PICKS as u8).contains(&self.count)
            && self.zones.len() <= MAX_PICKS
            && self.picks.len() <= MAX_PICKS
            && self.picks.iter().all(|i| {
                !i.symbol.is_empty()
                    && !i.symbol.trim().is_empty()
                    && i.symbol.len() <= 512
                    && !i.symbol.chars().any(char::is_control)
                    && seen.insert(i.key())
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Simple,
    Trading,
    LongTerm,
    Markets,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bar {
    /// Switching to a broader scope leaves this override available for later.
    /// Absent on earlier v1 saves, which were always active.
    #[serde(default)]
    suspended: bool,
    pub hidden: bool,
    pub height: u8,
    pub shorten: bool,
    pub group_ranges: bool,
    pub blocks: Vec<Block>,
}

impl Default for Bar {
    fn default() -> Self {
        use Kind::*;
        let mut bar = Self::with(&[
            Ranges, Date, Scale, Quotes, Calendar, Company, Alerts, Profit, Feeds, Session, Clock,
            Replay, Layout, Version,
        ]);
        for block in &mut bar.blocks {
            block.visible = !matches!(block.kind, Layout | Version);
        }
        bar
    }
}

impl Bar {
    fn with(kinds: &[Kind]) -> Self {
        let mut bar = Self {
            suspended: false,
            hidden: false,
            height: 30,
            shorten: true,
            group_ranges: true,
            blocks: Vec::with_capacity(kinds.len()),
        };
        for kind in kinds {
            bar.add(*kind);
        }
        bar
    }

    pub fn preset(preset: Preset) -> Self {
        use Kind::*;
        Self::with(match preset {
            Preset::Simple => &[Ranges, Date, Calendar, Feeds, Session, Clock],
            Preset::Trading => &[
                Ranges, Date, Scale, Quotes, Alerts, Positions, Profit, Countdown, Feeds, Session,
                Clock,
            ],
            Preset::LongTerm => &[
                Ranges, Date, Holdings, Portfolio, Dividend, Company, Calendar, Feeds, Clock,
            ],
            Preset::Markets => &[
                Ranges, Quotes, Sectors, Breadth, Watchlist, World, Sessions, Feeds, Clock,
            ],
        })
    }

    pub fn add(&mut self, kind: Kind) -> Option<u64> {
        if self.blocks.len() >= MAX_BLOCKS {
            return None;
        }
        let id = self
            .blocks
            .iter()
            .map(|b| b.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .filter(|id| *id != u64::MAX)
            .or_else(|| {
                (1..=MAX_BLOCKS as u64).find(|id| self.blocks.iter().all(|b| b.id != *id))
            })?;
        let block = Block::new(kind, id);
        let index = self.blocks.partition_point(|b| b.side <= block.side);
        self.blocks.insert(index, block);
        Some(id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Block> {
        self.blocks.iter_mut().find(|b| b.id == id)
    }

    pub fn move_to(&mut self, id: u64, target: usize) {
        let Some(index) = self.blocks.iter().position(|b| b.id == id) else {
            return;
        };
        let Some(side) = self.blocks.get(target).map(|b| b.side) else {
            return;
        };
        let mut block = self.blocks.remove(index);
        block.side = side;
        self.blocks.insert(target, block);
    }

    pub fn place(&mut self, id: u64, side: Side) {
        if let Some(block) = self.get_mut(id) {
            block.side = side;
            self.blocks.sort_by_key(|b| b.side);
        }
    }

    pub fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        matches!(self.height, 28 | 30 | 32)
            && self.blocks.len() <= MAX_BLOCKS
            && self.blocks.is_sorted_by_key(|b| b.side)
            && self.blocks.iter().all(|b| b.valid() && ids.insert(b.id))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub shared: Bar,
    pub layouts: BTreeMap<u64, Bar>,
    pub sets: BTreeMap<String, Bar>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Shared,
    Window(u64),
    Layout(u64),
}

/// A saved layout can travel. A window belongs to this device's tab session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub library: Library,
    pub windows: BTreeMap<u64, Bar>,
    pub trays: BTreeMap<u64, tray::Tray>,
}

impl Settings {
    pub fn active(&self, window: u64, layout: Option<u64>) -> (Scope, &Bar) {
        if let Some(id) = layout
            && let Some(bar) = self.library.layouts.get(&id)
            && !bar.suspended
        {
            return (Scope::Layout(id), bar);
        }
        if let Some(bar) = self.windows.get(&window)
            && !bar.suspended
        {
            return (Scope::Window(window), bar);
        }
        (Scope::Shared, &self.library.shared)
    }

    pub fn set(&mut self, scope: Scope, bar: Bar) {
        match scope {
            Scope::Shared => self.library.shared = bar,
            Scope::Window(id) => {
                self.windows.insert(id, bar);
            }
            Scope::Layout(id) => {
                self.library.layouts.insert(id, bar);
            }
        }
    }

    /// A new scope starts with what is on the screen. Re-selecting an
    /// existing one brings back its own settings, even after a restart.
    pub fn select(&mut self, window: u64, layout: Option<u64>, target: Scope) {
        if matches!(target,Scope::Window(id) if id!=window)
            || matches!(target,Scope::Layout(id) if Some(id)!=layout)
        {
            return;
        }
        let (scope, shown) = self.active(window, layout);
        if target == scope {
            return;
        }
        let current = shown.clone();
        if let Some(id) = layout
            && let Some(own) = self.library.layouts.get_mut(&id)
        {
            own.suspended = target != Scope::Layout(id);
        }
        match target {
            Scope::Shared => {
                if let Some(own) = self.windows.get_mut(&window) {
                    own.suspended = true;
                }
            }
            Scope::Window(id) => self.windows.entry(id).or_insert(current).suspended = false,
            Scope::Layout(id) => {
                self.library.layouts.entry(id).or_insert(current).suspended = false
            }
        }
    }

    pub fn valid(&self) -> bool {
        !self.library.shared.suspended
            && self.library.sets.values().all(|b| !b.suspended)
            && self.library.sets.len() <= MAX_SETS
            && self.library.sets.keys().all(|s| {
                !s.trim().is_empty() && s.chars().count() <= 48 && !s.chars().any(char::is_control)
            })
            && self.library.shared.valid()
            && self
                .library
                .layouts
                .values()
                .chain(self.windows.values())
                .chain(self.library.sets.values())
                .all(Bar::valid)
    }
}

#[cfg(test)]
mod tests;
