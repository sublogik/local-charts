//! Slots: the places of the grid, each with one or more contents stacked as tabs.
//!
//! The grid's columns hold ids. A place with one chart and the usual link is just that chart's id,
//! as it always was; every other place is a [`Slot`] whose id stands in the grid. [`Arrangement`]
//! keeps that rule: a slot that is back to a plain chart gives its place in the grid to the chart.

use super::Panel;
use crate::model::tab::link::LinkToggles;
use local_charts_chart_core::grid::ChartColumn;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// What a slot's tab shows. Matched exhaustively everywhere, so a new content cannot be forgotten.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    /// A chart of the tab, by id. The tab owns the chart itself.
    Chart(u64),
    Panel(Panel),
}

impl Content {
    pub fn id(&self) -> u64 {
        match self {
            Self::Chart(id) => *id,
            Self::Panel(panel) => panel.id,
        }
    }
}

/// What a slot's contents follow.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotLink {
    /// What its tab is linked to.
    #[default]
    AsTab,
    /// A group of its layout, from 1.
    Group(u32),
    Unlinked,
}

impl SlotLink {
    pub fn is_as_tab(&self) -> bool {
        *self == Self::AsTab
    }
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// Direction in which a slot absorbed an adjacent grid cell or adjacent column/band.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanDirection {
    /// Absorbed the next cell in the same column (below in vertical grids, right in horizontal bands).
    NextInColumn,
    /// Absorbed the previous cell in the same column (above in vertical grids, left in horizontal bands).
    PrevInColumn,
    /// Absorbed the next column/band (right in vertical grids, below in horizontal bands).
    NextColumn,
    /// Absorbed the previous column/band (left in vertical grids, above in horizontal bands).
    PrevColumn,
}

/// Restoration descriptor for one displaced place whose `Content`s are parked in the spanning slot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AbsorbedPlace {
    /// Number of consecutive `Content` entries parked in `Slot.tabs` for this place.
    pub count: usize,
    /// Active content index within those entries.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active: usize,
    /// Original link of that place.
    #[serde(default, skip_serializing_if = "SlotLink::is_as_tab")]
    pub link: SlotLink,
    /// Nested reversible span of that place if it was itself managed/combined when absorbed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Box<SlotSpan>>,
}

/// One LIFO combine/span step stored on a [`Slot`] so splitting, closing, saved layouts and
/// restarts restore every displaced chart and exact split ratio cleanly.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Absorbed {
    pub direction: SpanDirection,
    pub places: Vec<AbsorbedPlace>,
    /// Row height shares of the host column immediately before this combine (empty if even).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_heights: Vec<u32>,
    /// Row height shares of the absorbed column for `NextColumn`/`PrevColumn` (empty if even).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absorbed_column_heights: Vec<u32>,
    /// Original column id of the absorbed column for `NextColumn`/`PrevColumn` (0 if unset).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub absorbed_column_id: u64,
    /// Column width shares of the whole grid immediately before this combine (empty if even).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_widths: Vec<u32>,
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// Reversible replacement and/or multi-cell span state of any grid slot.
///
/// `Slot.tabs` layout while `span` is `Some`:
/// - `[0 .. original_count]`: original content(s) of this slot's home cell.
/// - `[original_count .. parked]`: parked content(s) of each frame in `absorbed` in order.
/// - `[parked]` (only when `panel_covering == true`): the covering `Content::Panel(...)` in front.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SlotSpan {
    pub original_count: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub original_active: usize,
    #[serde(default, skip_serializing_if = "SlotLink::is_as_tab")]
    pub original_link: SlotLink,
    /// Whether the final entry in `Slot.tabs` is a panel covering the parked chart(s).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub panel_covering: bool,
    /// Original column width shares before this cell was converted/spanned (empty if even).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_widths: Vec<u32>,
    /// Original row height shares of this cell's column before conversion/spanning (empty if even).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_heights: Vec<u32>,
    /// Original column count when `saved_widths` was captured (0 if not recorded).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub saved_column_count: usize,
    /// Original row count of this cell's column when `saved_heights` was captured (0 if not recorded).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub saved_row_count: usize,
    /// Stack of absorbed neighbor cells / columns, unwound LIFO on split or restore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absorbed: Vec<Absorbed>,
}

impl SlotSpan {
    /// Total parked content entries before any covering panel.
    pub fn parked_count(&self) -> usize {
        self.original_count
            + self
                .absorbed
                .iter()
                .flat_map(|step| &step.places)
                .map(|place| place.count)
                .sum::<usize>()
    }

    pub fn is_combined(&self) -> bool {
        !self.absorbed.is_empty()
    }

    /// Whether `tabs` still matches `parked_count() + panel_covering` (and ends with a panel when
    /// `panel_covering` is set). Any external pruning that violates this invalidates the span.
    pub fn is_consistent(&self, tabs: &[Content]) -> bool {
        let expected = self.parked_count() + usize::from(self.panel_covering);
        if expected != tabs.len() {
            return false;
        }
        !self.panel_covering || matches!(tabs.last(), Some(Content::Panel(_)))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Slot {
    pub id: u64,
    pub tabs: Vec<Content>,
    /// The id of the content in front.
    pub active: u64,
    #[serde(default, skip_serializing_if = "SlotLink::is_as_tab")]
    pub link: SlotLink,
    /// Present while this slot is temporarily hosting a panel over a chart and/or spanning
    /// adjacent grid cells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<SlotSpan>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Slot {
    pub fn new(id: u64, content: Content) -> Self {
        Self {
            id,
            active: content.id(),
            tabs: vec![content],
            link: SlotLink::AsTab,
            span: None,
            rest: Map::new(),
        }
    }

    /// The content in front. A slot always has one: an emptied slot is removed.
    pub fn front(&self) -> Option<&Content> {
        self.tabs
            .iter()
            .find(|content| content.id() == self.active)
            .or_else(|| self.tabs.first())
    }

    pub fn holds(&self, content: u64) -> bool {
        self.tabs.iter().any(|tab| tab.id() == content)
    }

    pub fn panels(&self) -> impl Iterator<Item = &Panel> {
        self.tabs.iter().filter_map(|content| match content {
            Content::Chart(_) => None,
            Content::Panel(panel) => Some(panel),
        })
    }

    pub fn charts(&self) -> impl Iterator<Item = u64> + '_ {
        self.tabs.iter().filter_map(|content| match content {
            Content::Chart(id) => Some(*id),
            Content::Panel(_) => None,
        })
    }

    /// The one chart of a slot that is nothing more than it.
    fn plain_chart(&self) -> Option<u64> {
        match self.tabs.as_slice() {
            [Content::Chart(id)]
                if self.link.is_as_tab() && self.span.is_none() && self.rest.is_empty() =>
            {
                Some(*id)
            }
            _ => None,
        }
    }
}

/// The slots of a tab that are more than a chart, and the switches of its link groups.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Arrangement {
    #[serde(default)]
    pub slots: Vec<Slot>,
    /// What each link group keeps in step. A group not named here has the usual switches.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "numbered"
    )]
    pub groups: BTreeMap<u32, LinkToggles>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// The keys as the text JSON has them. A tab's row is read through an untagged enum, which hands
/// over keys as text and lets none be read as a number.
fn numbered<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<u32, LinkToggles>, D::Error> {
    BTreeMap::<String, LinkToggles>::deserialize(deserializer)?
        .into_iter()
        .map(|(key, toggles)| Ok((key.parse().map_err(serde::de::Error::custom)?, toggles)))
        .collect()
}

impl Arrangement {
    /// Nothing here that a layout of charts alone could not say.
    pub fn is_plain(&self) -> bool {
        self.slots.is_empty() && self.rest.is_empty()
    }

    pub fn slot(&self, id: u64) -> Option<&Slot> {
        self.slots.iter().find(|slot| slot.id == id)
    }

    /// The slot a content is in. `None` for a chart that stands in the grid by itself.
    pub fn slot_of(&self, content: u64) -> Option<&Slot> {
        self.slots.iter().find(|slot| slot.holds(content))
    }

    pub fn panels(&self) -> impl Iterator<Item = &Panel> {
        self.slots.iter().flat_map(Slot::panels)
    }

    pub fn panel_mut(&mut self, id: u64) -> Option<&mut Panel> {
        self.slots
            .iter_mut()
            .flat_map(|slot| &mut slot.tabs)
            .find_map(|content| match content {
                Content::Panel(panel) if panel.id == id => Some(panel),
                Content::Chart(_) | Content::Panel(_) => None,
            })
    }

    pub fn link_of(&self, content: u64) -> SlotLink {
        self.slot_of(content)
            .map_or(SlotLink::AsTab, |slot| slot.link)
    }

    /// The id that stands in the grid for a content.
    pub fn place_of(&self, content: u64) -> u64 {
        self.slot_of(content).map_or(content, |slot| slot.id)
    }

    /// What a place of the grid shows.
    pub fn shown_at(&self, place: u64) -> Content {
        self.slot(place)
            .and_then(Slot::front)
            .cloned()
            .unwrap_or(Content::Chart(place))
    }

    /// Whether the content is behind another one of its slot.
    pub fn is_behind(&self, content: u64) -> bool {
        self.slot_of(content)
            .is_some_and(|slot| slot.front().is_some_and(|front| front.id() != content))
    }

    /// Brings a content to the front of its slot. Returns whether that changed anything.
    pub fn bring_forward(&mut self, content: u64) -> bool {
        let Some(slot) = self.slots.iter_mut().find(|slot| slot.holds(content)) else {
            return false;
        };
        let changed = slot.active != content;
        slot.active = content;
        changed
    }

    /// Every id in use, for the tab's counter to stay above.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.slots
            .iter()
            .flat_map(|slot| std::iter::once(slot.id).chain(slot.tabs.iter().map(Content::id)))
    }

    pub fn toggles(&self, group: u32) -> LinkToggles {
        self.groups.get(&group).copied().unwrap_or_default()
    }

    /// The lowest number no slot is in and no switches are kept for.
    pub fn next_group(&self) -> u32 {
        let used = |number: u32| {
            self.groups.contains_key(&number)
                || self
                    .slots
                    .iter()
                    .any(|slot| slot.link == SlotLink::Group(number))
        };
        (1..).find(|number| !used(*number)).unwrap_or(u32::MAX)
    }

    /// The slot at `place`, made from the chart standing there if it has none yet. `mint` gives
    /// the new slot its id.
    pub fn slot_at(
        &mut self,
        columns: &mut [ChartColumn],
        place: u64,
        mint: impl FnOnce() -> u64,
    ) -> &mut Slot {
        let index = match self.slots.iter().position(|slot| slot.id == place) {
            Some(index) => index,
            None => {
                let id = mint();
                rename(columns, place, id);
                self.slots.push(Slot::new(id, Content::Chart(place)));
                self.slots.len() - 1
            }
        };
        &mut self.slots[index]
    }

    /// Takes a content out of its slot. Returns it, and the slot's id when that left it empty (its
    /// place in the grid then goes too).
    pub fn take(&mut self, content: u64) -> Option<(Content, Option<u64>)> {
        let index = self.slots.iter().position(|slot| slot.holds(content))?;
        let slot = &mut self.slots[index];
        let at = slot.tabs.iter().position(|tab| tab.id() == content)?;
        let taken = slot.tabs.remove(at);
        if slot.tabs.is_empty() {
            return Some((taken, Some(self.slots.remove(index).id)));
        }
        if slot.active == content {
            slot.active = slot.tabs[at.min(slot.tabs.len() - 1)].id();
        }
        Some((taken, None))
    }

    /// Gives the place of every slot that is a plain chart again back to the chart, so such a
    /// layout is written as it always was.
    pub fn settle(&mut self, columns: &mut [ChartColumn]) {
        self.slots.retain(|slot| match slot.plain_chart() {
            Some(chart) => {
                rename(columns, slot.id, chart);
                false
            }
            None => true,
        });
        if self.slots.is_empty() {
            self.groups.clear();
        }
    }

    /// Makes a stored arrangement consistent with the charts there are: contents named twice,
    /// charts that are gone and empty slots go, and no panel is ever dropped. Returns the places of
    /// the grid: a chart in no slot, and each slot, in the order the columns had them.
    pub fn repair(&mut self, charts: &[u64]) -> Vec<u64> {
        let mut seen = std::collections::HashSet::new();
        for slot in &mut self.slots {
            slot.tabs.retain(|content| match content {
                Content::Chart(id) => charts.contains(id) && seen.insert(*id),
                Content::Panel(_) => true,
            });
            if slot
                .span
                .as_ref()
                .is_some_and(|span| !span.is_consistent(&slot.tabs))
            {
                slot.span = None;
            }
            if !slot.holds(slot.active)
                && let Some(first) = slot.tabs.first()
            {
                slot.active = first.id();
            }
        }
        self.slots.retain(|slot| !slot.tabs.is_empty());
        charts
            .iter()
            .copied()
            .filter(|chart| !seen.contains(chart))
            .chain(self.slots.iter().map(|slot| slot.id))
            .collect()
    }
}

/// Gives the place `from` holds in the grid to `to`.
fn rename(columns: &mut [ChartColumn], from: u64, to: u64) {
    for column in columns {
        column.rename(from, to);
    }
}
