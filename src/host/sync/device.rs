//! Local control plane for encrypted workspace sync. Pairing probes remote
//! storage on a worker. Only the app thread installs the result into this store.

use super::{
    Phase, Shared, SharedStore, SyncAction, SyncHost, SyncView, account, device_name,
    hardware_hash_to_store, lock, now_ms,
};
use crate::store::scripts::ScriptStore;
use crate::sync::engine::SyncError;
use crate::sync::transport::{
    TransportFactory,
    portable::{self, Destination, Factory, Fault, Location},
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct Device {
    factory: Arc<Factory>,
    job: Mutex<Job>,
}

#[derive(Default)]
struct Job {
    pending: bool,
    completed: Option<Result<Completed, Fault>>,
    error: Option<Fault>,
}

enum Completed {
    Pair(Destination),
    Forget,
}

impl SyncHost {
    /// Keep native CloudKit on supported builds. Device sync does not inherit
    /// another backend's consent, checkpoint, credentials or upload queue.
    pub(crate) fn for_app(
        store: SharedStore,
        factory: Option<Arc<dyn TransportFactory>>,
        scripts: Option<ScriptStore>,
        backups_dir: PathBuf,
        repaint: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        if factory.is_some() || !crate::platform::has_device_sync() {
            return Self::new(store, factory, scripts, backups_dir, repaint);
        }
        let device = Arc::new(Device::default());
        let available = {
            let db = lock(&store);
            let saved = db.setting::<Destination>(portable::SETTING);
            let safe = db.sync_state().is_ok_and(|state| {
                state.is_none_or(|s| {
                    (!s.enabled && s.account_hash.is_none())
                        || (s.environment.as_deref() == Some(portable::ENVIRONMENT)
                            && saved.as_ref().is_some_and(|dest| {
                                s.account_hash
                                    .as_ref()
                                    .is_none_or(|user| user == &dest.vault)
                            }))
                })
            });
            if safe {
                device.factory.install(saved);
            }
            safe
        };
        let mut host = Self::new(
            store,
            available.then(|| device.factory.clone() as Arc<dyn TransportFactory>),
            None,
            backups_dir,
            repaint,
        );
        host.device = Some(device);
        host
    }

    #[cfg(test)]
    pub(super) fn test_device(&mut self, dest: Destination) {
        let device = Arc::new(Device::default());
        device.factory.install(Some(dest));
        self.device = Some(device);
    }

    pub(crate) fn is_device_sync(&self) -> bool {
        self.device.is_some()
    }

    pub(crate) fn destination(&self) -> Option<Destination> {
        self.device.as_ref()?.factory.configured()
    }

    pub(crate) fn device_job(&self) -> (bool, Option<Fault>) {
        let Some(device) = &self.device else {
            return (false, None);
        };
        let job = lock(&device.job);
        (job.pending, job.error)
    }

    // Settings already holds the store while dispatching a button. Neither
    // reading it again nor joining the sync worker is safe in that callback.
    fn device_task(&self, task: impl FnOnce(&Self) -> Result<Completed, Fault> + Send + 'static) {
        let Some(device) = &self.device else { return };
        if self.factory.is_none() {
            return;
        }
        {
            let mut job = lock(&device.job);
            if job.pending {
                return;
            }
            *job = Job {
                pending: true,
                ..Job::default()
            };
        }
        let result = device.clone();
        let host = self.clone();
        if std::thread::Builder::new()
            .name("workspace-pairing".into())
            .spawn(move || {
                // The pending job also prevents a resume before this check
                // and the new pairing state have been processed by tick.
                let done = if host.store_enabled() {
                    Err(Fault::Permission)
                } else {
                    task(&host)
                };
                lock(&result.job).completed = Some(done);
                (host.repaint)();
            })
            .is_err()
        {
            lock(&device.job).completed = Some(Err(Fault::Unavailable));
        }
        (self.repaint)();
    }

    pub(crate) fn pair(
        &self,
        location: Location,
        address: String,
        code: Zeroizing<String>,
        token: Zeroizing<String>,
        create: bool,
    ) {
        if self.destination().is_some() {
            return;
        }
        self.device_task(move |_| {
            Destination::pair(location, &address, &code, &token, create).map(Completed::Pair)
        });
    }

    /// Only offered after pausing. Do not remove either device's documents,
    /// or any files at the shared destination.
    pub(crate) fn unpair(&self) {
        let Some(dest) = self.destination() else {
            return;
        };
        self.device_task(move |host| {
            host.shutdown();
            dest.forget().map(|_| Completed::Forget)
        });
    }

    /// Sends what is still being gathered before the app goes, and gives up after `limit`: it stays
    /// queued for the next start. On the app thread, which has nothing left to draw.
    pub(crate) fn flush_before_exit(&self, limit: std::time::Duration) {
        let pending = || {
            lock(&self.store)
                .outbox_counts()
                .is_ok_and(|(pending, ..)| pending > 0)
        };
        let view = self.view();
        if !self.is_device_sync() || !view.enabled || !view.joined || !pending() {
            return;
        }
        // Not to keep someone waiting for a storage that does not answer.
        if matches!(view.phase, Phase::WaitingForNetwork | Phase::Error(_)) {
            return;
        }
        self.act(SyncAction::SyncNow);
        let deadline = std::time::Instant::now() + limit;
        while pending() && std::time::Instant::now() < deadline {
            self.tick();
            if self.view().phase == Phase::WaitingForNetwork {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    pub(super) fn take_device_job(&self) {
        let Some(device) = &self.device else { return };
        let result = lock(&device.job).completed.take();
        let Some(result) = result else { return };
        let done = result.and_then(|job| match job {
            Completed::Pair(dest) => self.activate_device(&device.factory, dest),
            Completed::Forget => {
                let store = lock(&self.store);
                let vault = device.factory.configured().map(|dest| dest.vault);
                account::leave_workspace(&store, vault.as_deref().unwrap_or_default())
                    .map_err(|_| Fault::Unavailable)?;
                device.factory.install(None);
                drop(store);
                *lock(&self.shared) = Shared {
                    view: Some(SyncView::initial(None)),
                    ..Shared::default()
                };
                Ok(())
            }
        });
        *lock(&device.job) = Job {
            error: done.err(),
            ..Job::default()
        };
        (self.repaint)();
    }

    fn activate_device(&self, factory: &Factory, dest: Destination) -> Result<(), Fault> {
        // The pairing form approved this exact workspace. A separate merge
        // preview is still required before anything is uploaded or applied.
        if self.store_enabled() || factory.configured().is_some() {
            return Err(Fault::Permission);
        }
        {
            let store = lock(&self.store);
            let device_name = device_name();
            let hw = hardware_hash_to_store();
            store
                .in_transaction(|| -> Result<(), SyncError> {
                    store.set_setting(portable::SETTING, &dest)?;
                    account::enable(&store, &device_name, &hw, portable::ENVIRONMENT)?;
                    account::bind(&store, &dest.vault, now_ms())
                })
                .map_err(|_| Fault::Unavailable)?;
        }
        factory.install(Some(dest));
        self.refresh_view();
        self.start_worker();
        Ok(())
    }

    pub(super) fn permitted(&self, action: &SyncAction) -> bool {
        if self.device.is_none() {
            return true;
        }
        if self.destination().is_none() || self.device_job().0 {
            return false;
        }
        match action {
            SyncAction::DeleteCloudData
            | SyncAction::ResolveAccount(_)
            | SyncAction::ResolveRemoteDeletion { .. }
            | SyncAction::ChooseJoin(crate::sync::engine::initial::JoinMode::UseCloud) => false,
            SyncAction::SetCategory(category, _) => portable::CATEGORIES.contains(category),
            _ => true,
        }
    }
}
