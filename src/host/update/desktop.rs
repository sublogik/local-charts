//! Shared by all windows. No network traffic until the user presses Check
//! or chooses the daily check. Only Install arms the normal quit sequence.
use crate::i18n::tr;
use crate::service::system::file_dialog;
use crate::service::update::desktop::{self as update, Installer, Problem, Release};
use crate::service::work_queue::{self, Pending};
use crate::store::{
    SharedStore,
    preferences::{self, Backup},
};
use degenview_market_core::lock::lock;
use eframe::egui;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

const AUTO: &str = "localCharts.checkForUpdates";
const LAST: &str = "localCharts.updateCheckTime";
const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Task {
    #[default]
    Idle,
    Busy,
    Exported,
    Confirm(usize),
    Staged,
    Invalid,
    Failed,
}
enum FileResult {
    Cancel,
    Exported,
    Read(Box<Backup>),
    Invalid,
    Staged,
    Undone,
    Failed,
}
#[derive(Default)]
struct State {
    store: Option<SharedStore>,
    check: Option<Pending<Result<Option<Release>, Problem>>>,
    download: Option<Pending<Result<Installer, Problem>>>,
    bytes: Arc<AtomicU64>,
    release: Option<Release>,
    ready: Option<Installer>,
    problem: Option<Problem>,
    checked: bool,
    auto: bool,
    // The Settings viewport already holds SharedStore while drawing About.
    // Stage the user's choice here and save it on a root frame after drawing.
    pending_auto: Option<bool>,
    pending_last: Option<i64>,
    viewer: Option<egui::ViewportId>,
    #[cfg(test)]
    check_override: Option<fn() -> Result<Option<Release>, Problem>>,
    next: Option<Instant>,
    manual: bool,
    notice: bool,
    armed: bool,
    file: Option<Pending<FileResult>>,
    review: Option<Box<Backup>>,
    status: Task,
}
#[derive(Clone, Default)]
pub struct Desktop(Arc<Mutex<State>>);
pub struct Display {
    pub auto: bool,
    pub checked: bool,
    pub checking: bool,
    pub problem: Option<Problem>,
    pub available: Option<Release>,
    pub downloaded: Option<u64>,
    pub ready: bool,
    pub status: Task,
}
impl Desktop {
    pub fn connect(&self, store: &SharedStore) {
        let (auto, last, staged) = {
            let db = lock(store);
            (
                db.setting::<bool>(AUTO).unwrap_or(false),
                db.setting::<i64>(LAST).unwrap_or(0),
                preferences::pending(&db),
            )
        };
        let mut s = lock(&self.0);
        s.store = Some(store.clone());
        s.auto = auto;
        if staged {
            s.status = Task::Staged;
        }
        if auto {
            let age = crate::clock::now_ms().saturating_sub(last);
            let delay = if age < 0 {
                15_000
            } else {
                (DAY - age).max(15_000)
            };
            s.next = Some(Instant::now() + Duration::from_millis(delay as u64));
        }
    }
    pub fn view(&self) -> Display {
        let s = lock(&self.0);
        Display {
            auto: s.auto,
            checked: s.checked,
            checking: s.check.is_some(),
            problem: s.problem,
            available: s.release.clone(),
            downloaded: s.download.as_ref().map(|_| s.bytes.load(Ordering::Relaxed)),
            ready: s.ready.is_some(),
            status: s.status,
        }
    }
    pub fn schedule(&self, enabled: bool, ctx: &egui::Context) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        s.viewer = Some(viewer);
        s.pending_auto = Some(enabled);
        s.auto = enabled;
        if !enabled {
            s.notice = false;
        }
        s.next = enabled.then(Instant::now);
        drop(s);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    // Never wait for the database while holding the updater mutex. A busy
    // profile leaves both writes pending and the next frame retries them.
    fn save_preferences(&self, ctx: &egui::Context) {
        let (store, auto, last) = {
            let s = lock(&self.0);
            if s.pending_auto.is_none() && s.pending_last.is_none() {
                return;
            }
            (s.store.clone(), s.pending_auto, s.pending_last)
        };
        let Some(store) = store else {
            return;
        };
        let db = match store.try_lock() {
            Ok(db) => db,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                ctx.request_repaint_after_for(Duration::from_millis(100), egui::ViewportId::ROOT);
                return;
            }
        };
        let failed = auto.is_some_and(|value| db.set_setting(AUTO, &value).is_err());
        let stamp_failed = last.is_some_and(|value| db.set_setting(LAST, &value).is_err());
        let actual = failed && db.setting::<bool>(AUTO).unwrap_or(false);
        drop(db);
        let mut s = lock(&self.0);
        if s.pending_auto == auto {
            s.pending_auto = None;
            if failed {
                s.auto = actual;
                s.next = actual.then(|| Instant::now() + Duration::from_millis(DAY as u64));
            }
        }
        if s.pending_last == last {
            s.pending_last = None;
        }
        if failed || stamp_failed {
            s.problem = Some(Problem::Disk);
        }
    }
    #[cfg(test)]
    pub(crate) fn simulate_check(&self, run: fn() -> Result<Option<Release>, Problem>) {
        lock(&self.0).check_override = Some(run);
    }
    pub fn notice(&self) -> Option<String> {
        let s = lock(&self.0);
        if s.notice {
            Some(s.release.as_ref()?.version.clone())
        } else {
            None
        }
    }
    pub fn dismiss_notice(&self) {
        lock(&self.0).notice = false;
    }
    pub fn tick(&self, ctx: &egui::Context) {
        self.save_preferences(ctx);
        let mut s = lock(&self.0);
        let mut repaint = false;
        if let Some(outcome) = s
            .check
            .as_mut()
            .and_then(|p| p.poll_or(|| Err(Problem::Offline)))
        {
            s.check = None;
            s.checked = true;
            match outcome {
                Ok(release) => {
                    s.notice = s.auto && !s.manual && release.is_some();
                    s.release = release;
                }
                Err(problem) => s.problem = Some(problem),
            }
            repaint = true;
        }
        if let Some(outcome) = s
            .download
            .as_mut()
            .and_then(|p| p.poll_or(|| Err(Problem::Disk)))
        {
            s.download = None;
            match outcome {
                Ok(installer) => s.ready = Some(installer),
                Err(problem) => s.problem = Some(problem),
            }
            repaint = true;
        }
        if let Some(answer) = s
            .file
            .as_mut()
            .and_then(|p| p.poll_or(|| FileResult::Failed))
        {
            s.file = None;
            s.status = match answer {
                FileResult::Exported => Task::Exported,
                FileResult::Read(backup) => {
                    let n = backup.count();
                    s.review = Some(backup);
                    Task::Confirm(n)
                }
                FileResult::Invalid => Task::Invalid,
                FileResult::Staged => Task::Staged,
                FileResult::Cancel | FileResult::Undone => Task::Idle,
                FileResult::Failed => Task::Failed,
            };
            repaint = true;
        }
        let mut later = None;
        if let Some(next) = s.next
            && s.pending_auto.is_none()
        {
            let delay = next.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                s.next = Some(Instant::now() + Duration::from_millis(DAY as u64));
                Self::begin(&mut s, ctx, false);
                repaint = true;
            } else {
                later = Some(delay);
            }
        }
        let viewer = s.viewer;
        drop(s);
        if repaint {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            if let Some(v) = viewer
                && v != egui::ViewportId::ROOT
            {
                ctx.request_repaint_of(v);
            }
        }
        if let Some(delay) = later {
            ctx.request_repaint_after(delay);
        }
    }
    fn begin(s: &mut State, ctx: &egui::Context, manual: bool) {
        if s.download.is_some() || s.check.is_some() || s.ready.is_some() {
            return;
        }
        s.manual = manual;
        s.problem = None;
        s.notice = false;
        if s.auto {
            s.next = Some(Instant::now() + Duration::from_millis(DAY as u64));
            s.pending_last = Some(crate::clock::now_ms());
        }
        #[cfg(test)]
        let request = s.check_override.unwrap_or(update::check);
        #[cfg(not(test))]
        let request = update::check;
        s.check = Some(work_queue::UPDATES.start(Some(ctx.into()), request));
    }
    pub fn check(&self, ctx: &egui::Context) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        s.viewer = Some(viewer);
        Self::begin(&mut s, ctx, true);
        drop(s);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    pub fn download(&self, ctx: &egui::Context) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        s.viewer = Some(viewer);
        let Some(release) = s.release.clone() else {
            return;
        };
        if s.check.is_some() || s.download.is_some() || s.ready.is_some() {
            return;
        }
        s.notice = false;
        s.problem = None;
        let bytes = s.bytes.clone();
        bytes.store(0, Ordering::Relaxed);
        s.download = Some(work_queue::UPDATES.start(Some(ctx.into()), move || {
            update::prepare(release, &|n| bytes.store(n, Ordering::Relaxed))
        }));
    }
    pub fn arm(&self) -> bool {
        let mut s = lock(&self.0);
        s.armed = s.ready.is_some() && s.file.is_none() && s.review.is_none();
        s.armed
    }
    pub fn disarm(&self) {
        lock(&self.0).armed = false;
    }
    pub fn launch(&self) -> Result<(), String> {
        let installer = {
            let mut s = lock(&self.0);
            if !std::mem::take(&mut s.armed) {
                return Ok(());
            }
            s.ready.take()
        };
        if let Some(target) = installer {
            target
                .launch()
                .map_err(|_| tr!("Could not start the installer.").to_owned())?;
        }
        Ok(())
    }
    pub fn file(&self, ctx: &egui::Context, export: bool) {
        let mut s = lock(&self.0);
        let Some(store) = s.store.clone() else { return };
        if matches!(s.status, Task::Busy | Task::Staged | Task::Confirm(_)) || s.armed {
            return;
        }
        let title = if export {
            tr!("Export settings")
        } else {
            tr!("Import settings")
        };
        s.status = Task::Busy;
        s.file = Some(work_queue::SNAPSHOTS.start(Some(ctx.into()), move || {
            if export {
                let path = match file_dialog::choose_save_path(title, "Local-Charts-Settings.json")
                {
                    Ok(Some(p)) => p,
                    Ok(None) => return FileResult::Cancel,
                    Err(_) => return FileResult::Failed,
                };
                let backup = Backup::capture(&lock(&store));
                let Ok(text) = backup.and_then(|b| b.encode()) else {
                    return FileResult::Failed;
                };
                if file_dialog::write_text(&path, &text).is_ok() {
                    FileResult::Exported
                } else {
                    FileResult::Failed
                }
            } else {
                let path = match file_dialog::choose_json(title) {
                    Ok(Some(p)) => p,
                    Ok(None) => return FileResult::Cancel,
                    Err(_) => return FileResult::Failed,
                };
                let Ok(text) = file_dialog::read_text_up_to(&path, preferences::MAX_BYTES) else {
                    return FileResult::Failed;
                };
                match Backup::decode(&text) {
                    Ok(v) => FileResult::Read(Box::new(v)),
                    Err(_) => FileResult::Invalid,
                }
            }
        }));
    }
    pub fn confirm(&self, ctx: &egui::Context, apply: bool) {
        let mut s = lock(&self.0);
        let Some(store) = s.store.clone() else { return };
        let value = s.review.take();
        if !apply && value.is_some() {
            s.status = Task::Idle;
            return;
        }
        if apply != value.is_some() || s.file.is_some() || (!apply && s.status != Task::Staged) {
            return;
        }
        s.status = Task::Busy;
        s.file = Some(work_queue::SNAPSHOTS.start(Some(ctx.into()), move || {
            if let Some(backup) = value {
                if backup.stage(&lock(&store)).is_ok() {
                    return FileResult::Staged;
                }
            } else if preferences::cancel(&lock(&store)).is_ok() {
                return FileResult::Undone;
            }
            FileResult::Failed
        }));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_check_waits_for_the_store_then_runs_once_and_records_the_time() {
        static CHECKS: AtomicU64 = AtomicU64::new(0);
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let host = Desktop::default();
        host.connect(&db);
        host.simulate_check(|| {
            CHECKS.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        });
        let ctx = egui::Context::default();
        {
            let held = lock(&db);
            host.schedule(true, &ctx);
            host.tick(&ctx);
            assert!(!host.view().checking);
            assert!(held.setting::<bool>(AUTO).is_none());
        }
        host.tick(&ctx);
        let start = Instant::now();
        while !host.view().checked && start.elapsed() < Duration::from_secs(3) {
            host.tick(&ctx);
            std::thread::yield_now();
        }
        for _ in 0..5 {
            host.tick(&ctx);
        }
        assert!(host.view().checked);
        assert!(!host.view().checking);
        assert_eq!(CHECKS.load(Ordering::SeqCst), 1);
        let db = lock(&db);
        assert_eq!(db.setting::<bool>(AUTO), Some(true));
        assert!(db.setting::<i64>(LAST).is_some());
    }

    #[test]
    fn a_fresh_desktop_never_contacts_github_by_itself() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let host = Desktop::default();
        host.connect(&db);
        let ctx = egui::Context::default();
        host.tick(&ctx);
        assert!(!host.view().checking);
        assert!(!host.view().auto);
        assert!(!host.arm());
        assert!(host.launch().is_ok());
        host.schedule(true, &ctx);
        host.schedule(false, &ctx);
        host.tick(&ctx);
        assert_eq!(lock(&db).setting::<bool>(AUTO), Some(false));
        assert!(!host.view().checking);
        assert!(host.notice().is_none());
    }
}
