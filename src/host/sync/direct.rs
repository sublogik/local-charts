//! Local ownership of the paired workspace. The chart server can route a
//! message here, but a chart pairing alone never grants access to this data.
//! Opening SQLite and reconciling membership happen on the pairing worker.

use super::DeviceIssue;
use super::{
    SharedStore, SyncHost, WorkerMsg, account, device_name, hardware_hash_to_store, lock, now_ms,
};
use crate::link::Workspace;
use crate::model::link::{PHONES_KEY, Phone};
use crate::store::Store;
use crate::sync::engine::SyncError;
use crate::sync::hub::{Device, Hub};
use crate::sync::transport::{TransportFactory, hub};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

const PAIRING: &str = "localCharts.pairedWorkspace";
const COMPUTER: &str = "this-computer";

#[derive(Clone, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Pairing {
    workspace: String,
    /// Chart id and the public fingerprint of the approved phone.
    approved: BTreeMap<String, String>,
}

#[derive(Clone)]
pub(super) struct Mounted {
    hub: Hub,
    approved: BTreeMap<String, String>,
    factory: Arc<dyn TransportFactory>,
}

pub(super) struct Direct {
    path: PathBuf,
    mounted: Mutex<Option<Mounted>>,
}

fn phones(store: &Store) -> Result<Vec<Phone>, DeviceIssue> {
    store
        .setting_strict(PHONES_KEY)
        .map(|s| s.unwrap_or_default())
        .map_err(|_| DeviceIssue::Unavailable)
}

fn pairing(store: &Store) -> Result<Option<Pairing>, DeviceIssue> {
    store
        .setting_strict(PAIRING)
        .map_err(|_| DeviceIssue::Unavailable)
}

impl Direct {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            mounted: Mutex::default(),
        }
    }

    /// No access to the old destination, even if the previous version
    /// recorded it as enabled. Never rebind an old inbox to a new owner.
    pub(super) fn existing(store: &Store) -> Result<bool, DeviceIssue> {
        let saved = pairing(store)?;
        let state = store.sync_state().map_err(|_| DeviceIssue::Unavailable)?;
        if let Some(saved) = saved {
            if store
                .setting_strict::<serde_json::Value>(crate::sync::hub::LEGACY_SETTING)
                .map_err(|_| DeviceIssue::Unavailable)?
                .is_some()
                || !state.as_ref().is_some_and(|s| {
                    s.environment.as_deref() == Some(crate::sync::hub::ENVIRONMENT)
                        && s.account_hash.as_deref() == Some(&saved.workspace)
                })
            {
                return Err(DeviceIssue::Occupied);
            }
            return Ok(true);
        }
        if store
            .setting_strict::<serde_json::Value>(crate::sync::hub::LEGACY_SETTING)
            .map_err(|_| DeviceIssue::Unavailable)?
            .is_some()
            || state
                .is_some_and(|s| s.enabled || s.account_hash.is_some() || s.engine_state.is_some())
        {
            return Err(DeviceIssue::Occupied);
        }
        Ok(false)
    }

    pub(super) fn mount(
        &self,
        store: SharedStore,
        change: Option<(String, bool)>,
    ) -> Result<Mounted, DeviceIssue> {
        let (original, roster) = {
            let db = lock(&store);
            Self::existing(&db)?;
            (pairing(&db)?, phones(&db)?)
        };
        if original.is_none() && !matches!(change, Some((_, true))) {
            return Err(DeviceIssue::Unpaired);
        }
        let mut approved = original
            .as_ref()
            .map(|p| p.approved.clone())
            .unwrap_or_default();
        approved.retain(|id, key| roster.iter().any(|p| &p.id == id && &p.key == key));
        if let Some((id, on)) = change {
            if on {
                let phone = roster
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or(DeviceIssue::Unpaired)?;
                approved.insert(id, phone.key.clone());
            } else {
                approved.remove(&id);
            }
        }
        let prior = lock(&self.mounted).clone();
        let hub = if let Some(existing) = prior {
            existing.hub
        } else {
            if original.is_some() && !self.path.is_file() {
                return Err(DeviceIssue::Incomplete);
            }
            Hub::open(&self.path).map_err(|_| DeviceIssue::Unavailable)?
        };
        if original
            .as_ref()
            .is_some_and(|p| p.workspace != hub.workspace())
        {
            return Err(DeviceIssue::Occupied);
        }
        if original.is_none() && !hub.unused().map_err(|_| DeviceIssue::Unavailable)? {
            return Err(DeviceIssue::Occupied);
        }
        let desired = Pairing {
            workspace: hub.workspace().to_owned(),
            approved: approved.clone(),
        };
        let identity = original
            .is_none()
            .then(|| (device_name(), hardware_hash_to_store()));
        let saved = {
            let db = lock(&store);
            db.in_transaction(|| -> Result<bool, SyncError> {
                // A concurrent instance or phone removal must win over this
                // worker's earlier view. Compare keys, ignoring last-seen times.
                if Self::existing(&db) != Ok(original.is_some())
                    || pairing(&db) != Ok(original.clone())
                    || !phones(&db).is_ok_and(|current| {
                        approved
                            .iter()
                            .all(|(id, key)| current.iter().any(|p| &p.id == id && &p.key == key))
                    })
                {
                    return Ok(false);
                }
                if let Some((name, hardware)) = &identity {
                    account::enable_direct(&db, name, hardware)?;
                    account::bind(&db, &desired.workspace, now_ms())?;
                }
                if original.as_ref() != Some(&desired) {
                    db.set_setting(PAIRING, &desired)?;
                }
                Ok(true)
            })
            .map_err(|_| DeviceIssue::Unavailable)?
        };
        if !saved {
            return Err(DeviceIssue::Permission);
        }
        // The profile owns the binding before the first enrollment. A restart
        // can complete enrollment without adopting an unbound workspace.
        let pc = hub
            .pair(COMPUTER, Device::Computer)
            .map_err(|_| DeviceIssue::Unavailable)?;
        let factory =
            Arc::new(hub::factory(pc, store.clone()).map_err(|_| DeviceIssue::Unavailable)?);
        let ids = approved.keys().cloned().collect::<Vec<_>>();
        hub.retain_phones(&ids)
            .map_err(|_| DeviceIssue::Unavailable)?;
        for id in &ids {
            hub.pair(id, Device::Phone)
                .map_err(|_| DeviceIssue::Unavailable)?;
        }
        Ok(Mounted {
            hub,
            approved,
            factory,
        })
    }

    pub(super) fn install(&self, mounted: Mounted) {
        *lock(&self.mounted) = Some(mounted);
    }

    pub(super) fn factory(&self) -> Option<Arc<dyn TransportFactory>> {
        lock(&self.mounted).as_ref().map(|m| m.factory.clone())
    }

    pub(super) fn approved(&self) -> Vec<String> {
        lock(&self.mounted)
            .as_ref()
            .map(|m| m.approved.keys().cloned().collect())
            .unwrap_or_default()
    }
}

impl SyncHost {
    pub(super) fn active_factory(&self) -> Option<Arc<dyn TransportFactory>> {
        self.factory.clone().or_else(|| self.direct()?.factory())
    }

    pub(super) fn direct(&self) -> Option<&Direct> {
        self.device.as_ref()?.direct.as_ref()
    }

    pub(crate) fn sharing_with(&self) -> Vec<String> {
        self.direct().map(Direct::approved).unwrap_or_default()
    }

    fn workspace_for(&self, phone: &str) -> Result<(Hub, Vec<super::Category>), DeviceIssue> {
        let direct = self.direct().ok_or(DeviceIssue::Unpaired)?;
        let mounted = lock(&direct.mounted).clone().ok_or(DeviceIssue::Unpaired)?;
        let key = mounted.approved.get(phone).ok_or(DeviceIssue::Unpaired)?;
        let db = lock(&self.store);
        let saved = pairing(&db)?.ok_or(DeviceIssue::Unpaired)?;
        if saved.workspace != mounted.hub.workspace()
            || saved.approved.get(phone) != Some(key)
            || !phones(&db)?.iter().any(|p| p.id == phone && p.key == *key)
        {
            return Err(DeviceIssue::Unpaired);
        }
        let state = db
            .sync_state()
            .map_err(|_| DeviceIssue::Unavailable)?
            .ok_or(DeviceIssue::Unpaired)?;
        if !state.enabled
            || !state.initial_sync_done
            || state.account_hash.as_deref() != Some(mounted.hub.workspace())
            || state.environment.as_deref() != Some(crate::sync::hub::ENVIRONMENT)
        {
            return Err(DeviceIssue::Stopped);
        }
        let choices: BTreeMap<String, bool> =
            serde_json::from_str(&state.categories).map_err(|_| DeviceIssue::Unavailable)?;
        let sharing = crate::sync::hub::CATEGORIES
            .into_iter()
            .filter(|c| choices.get(c.key()) != Some(&false))
            .collect();
        Ok((mounted.hub, sharing))
    }
}

impl Workspace for SyncHost {
    fn exchange(&self, phone: &str, request: &[u8], reply: &mut dyn Write) -> io::Result<()> {
        let (hub, sharing) = match self.workspace_for(phone) {
            Ok(hub) => hub,
            Err(DeviceIssue::Stopped) => return reply.write_all(br#"{"error":"paused"}"#),
            Err(DeviceIssue::Unavailable) => return reply.write_all(br#"{"error":"storage"}"#),
            Err(_) => return reply.write_all(br#"{"error":"unpaired"}"#),
        };
        hub.exchange_selected(phone, request, reply, Some(sharing), || {
            self.tell(WorkerMsg::SyncNow)
        })
    }

    fn retain_phones(&self, paired: &[String]) -> io::Result<()> {
        let Some(direct) = self.direct() else {
            return Ok(());
        };
        let mut held = lock(&direct.mounted);
        let Some(active) = held.as_mut() else {
            return Ok(());
        };
        let count = active.approved.len();
        active.approved.retain(|id, _| paired.contains(id));
        if active.approved.len() == count {
            return Ok(());
        }
        let hub = active.hub.clone();
        let ids = active.approved.keys().cloned().collect::<Vec<_>>();
        drop(held);
        hub.retain_phones(&ids)
    }
}
