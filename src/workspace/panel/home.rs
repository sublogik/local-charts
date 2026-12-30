//! A slot in a tab of its own and the layout it left. It stays part of that layout: it is in its
//! link groups, shows and edits the drawings shared within it, and can go back.
//!
//! A saved layout's drawings are in the store, under its id. Those of one that was never saved are
//! held by its tab alone, so the app carries them between the tabs once a frame: first what was
//! done here goes home (`for_home`, `take_from_away`), then what home says counts (`at_home`,
//! `take_home_drawings`). The layout is known by its tab and by its stay there (`Sitting`): once
//! that tab shows another layout, it is not the home any more.

use super::ChartWorkspace;
use crate::model::drawings::synced::{Scope, SyncedDrawing};
use crate::model::tab::link::LinkToggles;
use crate::workspace::chart::drawing_sets::SharedChanges;
use crate::workspace::drawing::shared::{UNSAVED, copied};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Names one stay of a layout in a tab: from its opening there until another takes its place,
/// through every save. Never written down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Sitting(u64);

impl Default for Sitting {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The layout a slot left.
#[derive(Clone, Debug)]
pub(super) struct Home {
    /// The tab it was in.
    pub(super) tab: u64,
    /// The saved layout, or `None` while it was never saved.
    pub(super) layout: Option<u64>,
    /// Its stay in that tab. `None` while the tab is closed or shows something else.
    pub(super) sitting: Option<Sitting>,
    /// We have already exchanged drawings with this layout during its stay here.
    met: bool,
    /// A handoff started and the layout has not confirmed its write yet.
    awaiting_write: bool,
    /// It has places for a slot to go back to.
    takes_back: bool,
    /// The home's count of changes when its unsaved shared drawings were last taken over.
    seen: Option<u64>,
    /// What was done here to the drawings of a home that was never saved, and is not told yet.
    pending: AwayEdits,
}

impl Home {
    pub(super) fn new(tab: u64, layout: Option<u64>, sitting: Option<Sitting>) -> Self {
        Self {
            tab,
            layout,
            sitting,
            met: false,
            awaiting_write: false,
            takes_back: false,
            seen: None,
            pending: AwayEdits::default(),
        }
    }

    fn acknowledged(&self) -> bool {
        self.met && !self.awaiting_write
    }
}

/// Edits of a home's unsaved shared drawings made in the tab of a slot that left it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AwayEdits {
    put: BTreeMap<u64, SyncedDrawing>,
    remove: BTreeSet<u64>,
    /// All it holds, when the two meet: what home has never seen is added there.
    all: Vec<SyncedDrawing>,
}

impl AwayEdits {
    pub fn is_empty(&self) -> bool {
        self.put.is_empty() && self.remove.is_empty() && self.all.is_empty()
    }
}

/// What a layout's tab says to the slots that left it.
#[derive(Clone, Debug)]
pub struct Standing {
    layout: Option<u64>,
    sitting: Sitting,
    takes_back: bool,
    groups: BTreeMap<u32, LinkToggles>,
    /// Its count of changes, while its shared drawings are not in the store.
    drawings: Option<u64>,
}

impl Standing {
    /// Takes over switches one of its slots changed.
    pub fn add_groups(&mut self, made: BTreeMap<u32, LinkToggles>) {
        self.groups.extend(made);
    }
}

impl ChartWorkspace {
    /// The saved layout whose shared drawings the tab shows and adds to: its own, or that of the
    /// slot's home.
    pub(in crate::workspace) fn sharing_layout(&self) -> Option<u64> {
        self.layout
            .active_view_id()
            .or_else(|| self.panels.home.as_ref()?.layout)
    }

    /// The tab whose layout this one's groups belong to, itself for most.
    pub fn link_home(&self) -> u64 {
        self.panels.home.as_ref().map_or(self.id, |home| home.tab)
    }

    /// Whether the slot of this tab can go back into the layout it left.
    pub fn can_go_home(&self) -> bool {
        let home = self.panels.home.as_ref();
        home.is_some_and(|home| home.acknowledged() && home.takes_back)
    }

    /// Whether what is shared within the layout this tab has not saved is safe in another tab.
    pub(in crate::workspace) fn drawings_are_at_home(&self) -> bool {
        self.panels.home.as_ref().is_some_and(Home::acknowledged)
    }

    /// The home a slot leaving this tab has.
    pub(super) fn home_of_leaving(&self) -> Home {
        match &self.panels.home {
            Some(home) => Home::new(home.tab, home.layout, home.sitting),
            None => Home::new(
                self.id,
                self.layout.active_view_id(),
                Some(self.panels.sitting),
            ),
        }
    }

    pub fn standing(&self) -> Standing {
        let layout = self.layout.active_view_id();
        Standing {
            layout,
            sitting: self.panels.sitting,
            takes_back: !self.panels.alone,
            groups: self.group_toggles(),
            drawings: layout.is_none().then(|| self.shared.generation()),
        }
    }

    /// Looks for the layout this slot left in the tab it was in, and returns what was done here to
    /// its drawings since they last met. `None` when it is not there.
    pub fn for_home(&mut self, standing: Option<&Standing>) -> Option<AwayEdits> {
        let home = self.panels.home.as_mut()?;
        let same = standing.is_some_and(|there| match (home.layout, home.sitting) {
            // Save a Copy can change the layout without replacing the tab's charts.
            (Some(layout), _) => there.layout == Some(layout),
            // An unnamed layout can be saved for the first time while the slot is away.
            (None, Some(sitting)) => sitting == there.sitting,
            // Restored together from a session, before their first meeting.
            (None, None) => there.layout.is_none(),
        });
        if same {
            let mut edits = home.pending.clone();
            if !home.met && home.layout.is_none() {
                edits.all.clone_from(&self.shared.unsaved);
            }
            // A failed write is retried with the same pending edits. Keep the first
            // meeting separate so a retry cannot send back a stale copy of every drawing.
            home.awaiting_write = !edits.is_empty();
            return Some(edits);
        }
        (home.met, home.takes_back, home.sitting) = (false, false, None);
        // Never saved, and another layout stands in its tab: it is gone for good.
        if standing.is_some() && home.layout.is_none() {
            self.leave_home();
        }
        None
    }

    /// Home knows everything done here. From now on what it says counts.
    pub fn at_home(&mut self, there: &Standing) {
        let Some(home) = &mut self.panels.home else {
            return;
        };
        home.pending = AwayEdits::default();
        home.awaiting_write = false;
        home.sitting = Some(there.sitting);
        home.takes_back = there.takes_back;
        if !home.met || home.layout != there.layout {
            home.met = true;
            home.seen = None;
            // Saved meanwhile, its drawings are in the store.
            if home.layout != there.layout {
                home.layout = there.layout;
                self.drop_unsaved_shared();
            }
            self.follow_shared_drawings();
        }
        self.adopt_group_toggles(&there.groups);
    }

    /// Whether home's unsaved shared drawings changed since they were taken over.
    pub fn lags_behind(&self, there: &Standing) -> bool {
        let home = self.panels.home.as_ref();
        home.is_some_and(|home| {
            home.acknowledged() && there.drawings.is_some() && home.seen != there.drawings
        })
    }

    /// The shared drawings of a layout that was never saved, for the slots that left it.
    pub fn unsaved_drawings(&self) -> Vec<SyncedDrawing> {
        self.shared.unsaved.clone()
    }

    /// Shows what home holds now.
    pub fn take_home_drawings(&mut self, rows: Vec<SyncedDrawing>, there: &Standing) {
        if let Some(home) = &mut self.panels.home {
            home.seen = there.drawings;
        }
        if self.shared.unsaved != rows {
            self.keep_as_unsaved(rows);
            self.follow_shared_drawings();
        }
    }

    /// Does here what was done to this layout's drawings in the tab of a slot that left it.
    /// `false` when it could not be stored: it is still wanted.
    pub fn take_from_away(&mut self, edits: AwayEdits) -> bool {
        let AwayEdits { put, remove, all } = edits;
        let missing = all.into_iter().filter(|row| {
            !remove.contains(&row.id) && !put.contains_key(&row.id) && !self.shared.contains(row.id)
        });
        let mut put: Vec<SyncedDrawing> = missing.chain(put.values().cloned()).collect();
        let here = Scope::Layout(self.layout.active_view_id().unwrap_or(UNSAVED));
        for row in &mut put {
            row.scope = here;
        }
        // One that was made global meanwhile is in the store now, and not to be removed there.
        let remove = remove.into_iter();
        let remove = remove.filter(|id| self.shared.holds_within(*id, here));
        let remove = remove.collect();
        self.publish_shared(SharedChanges {
            put,
            remove,
            ..SharedChanges::default()
        })
    }

    /// Notes an edit of the drawings home holds, for it to be told.
    pub(in crate::workspace) fn note_for_home(&mut self, put: &[SyncedDrawing], remove: &[u64]) {
        if self.layout.active_view_id().is_some() {
            return;
        }
        let Some(home) = self
            .panels
            .home
            .as_mut()
            .filter(|home| home.layout.is_none())
        else {
            return;
        };
        for id in remove {
            home.pending.put.remove(id);
            home.pending.remove.insert(*id);
        }
        for row in put {
            home.pending.remove.remove(&row.id);
            home.pending.put.insert(row.id, row.clone());
        }
    }

    /// The slot is on its own from now on. What it shows of the layout it left stays, as copies:
    /// the layout may still be somewhere, with the originals.
    pub(in crate::workspace) fn leave_home(&mut self) {
        let Some(home) = self.panels.home.take() else {
            return;
        };
        let rows = match home.layout {
            Some(layout) => self.shared.stored_within(layout),
            None => std::mem::take(&mut self.shared.unsaved),
        };
        self.keep_as_unsaved(copied(rows));
    }

    /// The tab was saved as a layout of its own, with its own copies of the drawings.
    pub(in crate::workspace) fn settle_as_own_layout(&mut self) {
        self.panels.home = None;
    }
}
