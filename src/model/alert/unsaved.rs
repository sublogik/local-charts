//! What the alert runtime changed since its last save, row by row, so that a save writes what
//! changed and a second in which nothing did writes nothing.

use super::AlertId;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Unsaved {
    /// Alerts added, edited, or judged in a way the next judgement depends on. These are saved in
    /// the same second: after a crash the alert must fire, or not fire, as if nothing happened.
    pub alerts: BTreeSet<AlertId>,
    /// Alerts whose price moved without crossing anything ([`super::PriceAlert::judges_like`]):
    /// the row in the store is older and says the same, so it can wait.
    pub drifted: BTreeSet<AlertId>,
    pub deleted: BTreeSet<AlertId>,
    pub history_cleared: bool,
    /// Triggers the store does not have yet.
    pub fired: BTreeSet<u64>,
    /// Triggers the store has, delivered or tried again since.
    pub redelivered: BTreeSet<u64>,
    pub settings: bool,
    /// The processed and rejected command ids.
    pub commands: bool,
}

impl Unsaved {
    pub(super) fn alert_changed(&mut self, id: AlertId) {
        self.drifted.remove(&id);
        self.alerts.insert(id);
    }

    pub(super) fn alert_drifted(&mut self, id: AlertId) {
        if !self.alerts.contains(&id) {
            self.drifted.insert(id);
        }
    }

    /// Remembered even if the same id comes back: it then goes to the end of the list.
    pub(super) fn alert_deleted(&mut self, id: AlertId) {
        self.drifted.remove(&id);
        self.alerts.remove(&id);
        self.deleted.insert(id);
    }

    pub(super) fn event_redelivered(&mut self, id: u64) {
        if !self.fired.contains(&id) {
            self.redelivered.insert(id);
        }
    }

    pub(super) fn history_cleared(&mut self) {
        self.fired.clear();
        self.redelivered.clear();
        self.history_cleared = true;
    }

    /// Whether there is something that must not wait. What only drifted can.
    pub fn is_urgent(&self) -> bool {
        let Self {
            alerts,
            drifted: _,
            deleted,
            history_cleared,
            fired,
            redelivered,
            settings,
            commands,
        } = self;
        !alerts.is_empty()
            || !deleted.is_empty()
            || !fired.is_empty()
            || !redelivered.is_empty()
            || *history_cleared
            || *settings
            || *commands
    }

    /// Everything was saved, what drifted included or not.
    pub(super) fn saved(&mut self, with_drift: bool) {
        let drifted = std::mem::take(&mut self.drifted);
        *self = Self::default();
        if !with_drift {
            self.drifted = drifted;
        }
    }
}
