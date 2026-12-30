//! The real journal and session over a storage held in memory, for tests of whole devices.

use super::session::Session;
use super::{Exchange, Fault, Key, Listing, Result};
use crate::sync::transport::{TransportCommand, TransportEvent};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A storage any number of devices share.
#[derive(Clone)]
pub(crate) struct Workspace {
    code: String,
    packets: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl Workspace {
    /// Both mirrors start with the same packets. Each accepts uploads before
    /// either learns of the other's edits, then both see the union.
    pub(crate) fn separate_mirrors(&self, first: impl FnOnce(), second: impl FnOnce()) {
        let before = self.packets.lock().unwrap().clone();
        first();
        let left = std::mem::replace(&mut *self.packets.lock().unwrap(), before);
        second();
        self.packets.lock().unwrap().extend(left);
    }

    pub(crate) fn new() -> Self {
        Self {
            code: Key::generate().unwrap().code().to_string(),
            packets: Arc::default(),
        }
    }
}

/// What goes wrong with one command.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Trouble {
    #[default]
    None,
    /// Nothing gets through.
    Offline,
    /// What is written arrives, but not the answer.
    ReplyLost,
}

struct Storage {
    packets: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    trouble: Arc<Mutex<Trouble>>,
}

impl Storage {
    fn reach(&self) -> Result<Trouble> {
        match *self.trouble.lock().unwrap() {
            Trouble::Offline => Err(Fault::Network),
            other => Ok(other),
        }
    }
}

impl Exchange for Storage {
    fn list(&self) -> Result<Listing> {
        self.reach()?;
        let mut listing = Listing::default();
        for (id, bytes) in &*self.packets.lock().unwrap() {
            listing.add(id.clone(), bytes.len())?;
        }
        Ok(listing)
    }

    fn get(&self, id: &str) -> Result<Vec<u8>> {
        self.reach()?;
        let packets = self.packets.lock().unwrap();
        packets.get(id).cloned().ok_or(Fault::Incomplete)
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<()> {
        let trouble = self.reach()?;
        let mut packets = self.packets.lock().unwrap();
        packets.insert(id.to_owned(), bytes.to_vec());
        match trouble {
            Trouble::ReplyLost => Err(Fault::Network),
            _ => Ok(()),
        }
    }
}

/// One device's session.
pub(crate) struct Line {
    vault: String,
    session: Session,
    trouble: Arc<Mutex<Trouble>>,
    events: Arc<Mutex<Vec<TransportEvent>>>,
}

impl Line {
    pub(crate) fn new(workspace: &Workspace) -> Self {
        let key = Key::parse(&workspace.code).unwrap();
        let trouble = Arc::<Mutex<Trouble>>::default();
        let events = Arc::<Mutex<Vec<TransportEvent>>>::default();
        let storage = Storage {
            packets: workspace.packets.clone(),
            trouble: trouble.clone(),
        };
        let sink = events.clone();
        Self {
            vault: key.id(),
            session: Session::new(
                key,
                Box::new(storage),
                Arc::new(move |event| sink.lock().unwrap().push(event)),
            ),
            trouble,
            events,
        }
    }

    /// Carries out `command` and returns what the session says. The marker that names the workspace
    /// is left out: the devices of these tests joined long ago.
    pub(crate) fn run(
        &mut self,
        mut command: TransportCommand,
        trouble: Trouble,
    ) -> Vec<TransportEvent> {
        *self.trouble.lock().unwrap() = trouble;
        if let TransportCommand::Stage { account_hash, .. } = &mut command {
            account_hash.clone_from(&self.vault);
        }
        self.session.handle(command, &|| true);
        let mut events = std::mem::take(&mut *self.events.lock().unwrap());
        for event in &mut events {
            if let TransportEvent::Fetched { records, .. } = event {
                records.retain(|record| record.name != "setting.sync.dataset");
            }
        }
        events
    }
}
