//! Approval changes run on a worker. Only the app thread installs a mount.

use super::{Phase, Shared, SharedStore, SyncAction, SyncHost, SyncView, account, lock};
use crate::i18n::tr;
use crate::store::scripts::ScriptStore;
use crate::sync::transport::TransportFactory;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceIssue {
    Unpaired,
    Occupied,
    Unavailable,
    Permission,
    Stopped,
    Incomplete,
}

#[derive(Default)]
pub(super) struct Device {
    pub(super) direct: Option<super::direct::Direct>,
    /// No transport may run for this profile. This is independent of the
    /// current UI message, which may refer to a different sync engine.
    pub(super) blocked: bool,
    job: Mutex<Job>,
}

#[derive(Default)]
struct Job {
    pending: bool,
    completed: Option<Result<super::direct::Mounted, DeviceIssue>>,
    error: Option<DeviceIssue>,
}

impl SyncHost {
    /// Keep native CloudKit on supported builds. Device sync does not inherit
    /// another backend's consent, checkpoint, credentials or upload queue.
    pub(crate) fn for_app(
        store: SharedStore,
        factory: Option<Arc<dyn TransportFactory>>,
        scripts: Option<ScriptStore>,
        backups_dir: impl Into<Option<PathBuf>>,
        repaint: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let backups_dir = backups_dir.into();
        if factory.is_some() || !crate::platform::has_device_sync() {
            let backups_dir =
                backups_dir.unwrap_or_else(|| std::env::temp_dir().join("DegenViewSyncBackups"));
            return Self::new(store, factory, scripts, backups_dir, repaint);
        }
        // A missing profile is not a request to persist the workspace in a
        // shared temporary directory, or relative to the current process.
        let path = backups_dir
            .as_deref()
            .and_then(std::path::Path::parent)
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|p| p.join("LocalCharts-Workspace.sqlite"));
        let existing = super::direct::Direct::existing(&lock(&store));
        // The generic constructor normally resumes whatever is enabled. On
        // desktop an old preference must never restore the superseded transport.
        let mut host = Self::new(store, None, None, backups_dir.unwrap_or_default(), repaint);
        let mut device = Device::default();
        if let Some(path) = path {
            device.direct = Some(super::direct::Direct::new(path));
        }
        let reason = match (&existing, device.direct.as_ref()) {
            (_, None) => Some(tr!("Local Charts has no data folder.")),
            (Err(DeviceIssue::Occupied), _) => {
                Some(tr!("This database is linked to another sync service."))
            }
            (Err(_), _) => Some(tr!(
                "Cannot open sync storage. Check that it is available on this device."
            )),
            _ => None,
        };
        device.blocked = reason.is_some();
        host.device = Some(Arc::new(device));
        *lock(&host.shared) = Shared {
            view: Some(SyncView::initial(reason.map(str::to_string))),
            ..Shared::default()
        };
        if existing == Ok(true) && reason.is_none() {
            host.change_phone(None);
        }
        host
    }

    pub(crate) fn share_phone(&self, id: String, on: bool) {
        self.change_phone(Some((id, on)));
    }

    #[cfg(test)]
    pub(super) fn test_device(&mut self) {
        self.device = Some(Arc::default());
        self.factory.get_or_insert_with(|| {
            crate::sync::transport::portable::memory::Workspace::new().factory()
        });
    }

    pub(crate) fn is_device_sync(&self) -> bool {
        self.device.is_some()
    }

    pub(crate) fn device_job(&self) -> (bool, Option<DeviceIssue>) {
        let Some(device) = &self.device else {
            return (false, None);
        };
        let job = lock(&device.job);
        (job.pending, job.error)
    }

    // Settings already holds the store while dispatching a button. Neither
    // reading it again nor joining the sync worker is safe in that callback.
    fn change_phone(&self, change: Option<(String, bool)>) {
        let Some(device) = &self.device else { return };
        if device.blocked || device.direct.is_none() {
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
                let done = result
                    .direct
                    .as_ref()
                    .ok_or(DeviceIssue::Unavailable)
                    .and_then(|direct| direct.mount(host.store.clone(), change));
                lock(&result.job).completed = Some(done);
                (host.repaint)();
            })
            .is_err()
        {
            lock(&device.job).completed = Some(Err(DeviceIssue::Unavailable));
        }
        (self.repaint)();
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
        let done = result.and_then(|mounted| {
            device
                .direct
                .as_ref()
                .ok_or(DeviceIssue::Unavailable)?
                .install(mounted);
            self.refresh_view();
            if self.store_enabled() {
                let identity = (self.hardware)();
                let valid = account::check_device_identity(&lock(&self.store), identity.as_deref());
                match valid {
                    Ok(_) => self.start_worker(),
                    Err(error) => self.refuse_to_start(&error),
                }
            }
            Ok(())
        });
        *lock(&device.job) = Job {
            error: done.err(),
            ..Job::default()
        };
        (self.repaint)();
    }

    pub(super) fn permitted(&self, action: &SyncAction) -> bool {
        if self.device.is_none() {
            return true;
        }
        if self.active_factory().is_none() || self.device_job().0 {
            return false;
        }
        match action {
            SyncAction::DeleteCloudData
            | SyncAction::ResolveAccount(_)
            | SyncAction::ResolveRemoteDeletion { .. }
            | SyncAction::ChooseJoin(crate::sync::engine::initial::JoinMode::UseCloud) => false,
            SyncAction::SetCategory(category, _) => crate::sync::hub::CATEGORIES.contains(category),
            _ => true,
        }
    }
}
