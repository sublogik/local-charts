//! All windows share one updater. Background checks, automatic downloads and installation
//! on a normal exit can be paused separately. Only an explicit restart reopens the app.
use super::{Phase, Progress, Stage};
use crate::i18n::tr;
use crate::service::system::file_dialog;
use crate::service::update::desktop::{self as update, Installer, Problem, Release};
use crate::service::work_queue::{self, Pending};
use crate::store::{
    SharedStore,
    preferences::{self, Backup},
};
use eframe::egui;
use local_charts_market_core::lock::lock;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

const AUTO: &str = "localCharts.checkForUpdates";
const LAST: &str = "localCharts.updateCheckTime";
mod pace;
use crate::service::update::desktop::notices::Listener;
pub use pace::Cadence;
#[cfg(test)]
use pace::{DAY, HALF_HOUR};
const DOWNLOAD: &str = "localCharts.downloadUpdates";
const INSTALL_ON_EXIT: &str = "localCharts.installOnExit";

/// A legacy daily check must never silently turn into permission to download a binary.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub enabled: bool,
    pub cadence: Cadence,
    pub download: bool,
    pub install_on_exit: bool,
}
impl Plan {
    fn read(db: &crate::store::Store) -> Self {
        // An unreadable preference must never switch an automatic action on.
        let flag = |key| db.setting_strict::<bool>(key).unwrap_or(Some(false));
        let explicit = flag(AUTO);
        let download = flag(DOWNLOAD).unwrap_or(explicit.is_none());
        Self {
            enabled: explicit.unwrap_or(true),
            // Existing daily checks without a download choice remain manual.
            cadence: Cadence::read(db, explicit.is_none()),
            download,
            // Before this switch existed, automatic downloads installed on exit.
            install_on_exit: flag(INSTALL_ON_EXIT).unwrap_or(download),
        }
    }
    fn downloads(self) -> bool {
        self.enabled && self.download
    }
    pub fn installs_on_exit(self) -> bool {
        self.downloads() && self.install_on_exit
    }
    fn write(self, db: &crate::store::Store) -> rusqlite::Result<()> {
        db.in_transaction(|| {
            db.set_setting(AUTO, &self.enabled)?;
            self.cadence.write(db)?;
            db.set_setting(DOWNLOAD, &self.download)?;
            db.set_setting(INSTALL_ON_EXIT, &self.install_on_exit)
        })
    }
    fn interval(self) -> i64 {
        self.cadence.interval()
    }
    fn delay(self, now: i64, last: i64) -> Option<Duration> {
        if !self.enabled {
            return None;
        }
        let age = now.saturating_sub(last);
        let ms = if age < 0 {
            0
        } else {
            self.interval().saturating_sub(age)
        };
        Some(Duration::from_millis(ms.max(0) as u64))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Task {
    #[default]
    Idle,
    Busy,
    Exported,
    Confirm(usize),
    Staged,
    ImportFailed,
    UndoFailed,
    Invalid,
    Failed,
}
impl Task {
    fn pending_import(self) -> bool {
        matches!(self, Self::Staged | Self::ImportFailed | Self::UndoFailed)
    }
}
enum FileResult {
    Cancel,
    Exported,
    Read(Box<Backup>),
    Invalid,
    Staged,
    Undone,
    UndoFailed,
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
    download_problem: Option<Problem>,
    checked: bool,
    plan: Plan,
    // The Settings viewport already holds SharedStore while drawing About.
    // Stage the user's choice here and save it on a root frame after drawing.
    pending_plan: Option<Plan>,
    save_failed: bool,
    last: i64,
    start_download: bool,
    pending_last: Option<i64>,
    viewer: Option<egui::ViewportId>,
    #[cfg(test)]
    check_override: Option<fn() -> Result<Option<Release>, Problem>>,
    next: Option<Instant>,
    listener: Option<Listener>,
    connected: bool,
    hint: Option<String>,
    next_hint: Option<Instant>,
    failures: u8,
    returns: pace::ReturnCheck,
    manual: bool,
    dismissed: Option<String>,
    attempted: Option<String>,
    #[cfg(test)]
    prepare_override: Option<fn(Release) -> Result<Installer, Problem>>,
    armed: bool,
    file: Option<Pending<FileResult>>,
    review: Option<Box<Backup>>,
    status: Task,
    focused_viewports: std::collections::HashSet<egui::ViewportId>,
}
#[derive(Clone, Default)]
pub struct Desktop(Arc<Mutex<State>>);
pub struct Display {
    pub plan: Plan,
    pub connected: bool,
    pub next: Option<Duration>,
    pub save_failed: bool,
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
        let (plan, last, staged) = {
            let db = lock(store);
            (
                Plan::read(&db),
                db.setting::<i64>(LAST).unwrap_or(0),
                preferences::pending(&db),
            )
        };
        let mut s = lock(&self.0);
        s.store = Some(store.clone());
        s.plan = plan;
        s.last = last;
        // Startup applies a confirmed import before connecting the updater. A pending
        // import here means that transaction rolled back and can still be cancelled.
        if staged {
            s.status = Task::ImportFailed;
        }
        // Frequent checks include startup. Daily checks keep their last timestamp across
        // restarts. Never begin a scheduled check in the first few seconds of startup.
        s.next = plan.delay(crate::clock::now_ms(), last).map(|remaining| {
            let startup = Duration::from_secs(5);
            Instant::now()
                + if plan.cadence != Cadence::Daily {
                    startup
                } else {
                    remaining.max(startup)
                }
        });
    }
    pub fn view(&self) -> Display {
        let s = lock(&self.0);
        Self::display(&s)
    }
    fn display(s: &State) -> Display {
        Display {
            plan: s.plan,
            connected: s.connected,
            next: s
                .next
                .map(|at| at.saturating_duration_since(Instant::now())),
            save_failed: s.save_failed,
            checked: s.checked,
            checking: s.check.is_some(),
            problem: s.problem.or(s.download_problem),
            available: s.release.clone(),
            downloaded: s.download.as_ref().map(|_| s.bytes.load(Ordering::Relaxed)),
            ready: s.ready.is_some(),
            status: s.status,
        }
    }
    pub fn configure(&self, plan: Plan, ctx: &egui::Context) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        s.viewer = Some(viewer);
        // Pausing the parent switch must not erase the user's other choices.
        s.pending_plan = Some(plan);
        if plan.downloads() && !s.plan.downloads() && s.release.is_some() {
            s.start_download = true;
            s.dismissed = None;
            s.attempted = None;
        }
        if s.plan.cadence != plan.cadence || s.plan.enabled != plan.enabled {
            s.failures = 0;
        }
        s.plan = plan;
        if !plan.enabled || plan.cadence != Cadence::Live {
            s.stop_listening();
        }
        if !plan.enabled {
            s.start_download = false;
            if s.ready.is_none() {
                s.dismissed = s.release.as_ref().map(|r| r.version.clone());
            }
        }
        s.next = plan
            .delay(crate::clock::now_ms(), s.last)
            .map(|delay| Instant::now() + delay);
        drop(s);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    // Never wait for the database while holding the updater mutex. A busy
    // profile leaves both writes pending and the next frame retries them.
    fn save_preferences(&self, ctx: &egui::Context) -> bool {
        let (store, plan, last) = {
            let s = lock(&self.0);
            if s.pending_plan.is_none() && s.pending_last.is_none() {
                return false;
            }
            (s.store.clone(), s.pending_plan, s.pending_last)
        };
        let Some(store) = store else {
            return false;
        };
        let db = match store.try_lock() {
            Ok(db) => db,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                ctx.request_repaint_after_for(Duration::from_millis(100), egui::ViewportId::ROOT);
                return false;
            }
        };
        let failed = plan.is_some_and(|value| value.write(&db).is_err());
        let stamp_failed = last.is_some_and(|value| db.set_setting(LAST, &value).is_err());
        drop(db);
        let mut s = lock(&self.0);
        let was_failed = s.save_failed;
        if s.pending_plan == plan {
            s.pending_plan = None;
            if plan.is_some() {
                s.save_failed = failed;
            }
            if failed {
                // A failed opt-out must not restore a previously enabled auto-install.
                s.plan.enabled = false;
                s.start_download = false;
                s.next = None;
            }
        }
        if s.pending_last == last {
            s.pending_last = None;
        }
        if stamp_failed {
            s.problem = Some(Problem::Disk);
        }
        // Settings often lives in a separate window. Wake it on failure and on recovery.
        failed || stamp_failed || was_failed != s.save_failed
    }
    #[cfg(test)]
    pub(crate) fn simulate_check(&self, run: fn() -> Result<Option<Release>, Problem>) {
        lock(&self.0).check_override = Some(run);
    }
    #[cfg(test)]
    pub(crate) fn present_sample(&self) {
        let mut s = lock(&self.0);
        s.release = Some(update::sample_installer("1.2.3").release);
        s.plan = Plan {
            enabled: true,
            cadence: Cadence::HalfHour,
            download: false,
            install_on_exit: false,
        };
    }
    /// Drive the real byte counter and completion channel without fetching an installer.
    #[cfg(test)]
    pub(crate) fn sample_download(&self) -> (Arc<AtomicU64>, impl FnOnce()) {
        let mut s = lock(&self.0);
        let installer = update::sample_installer(&s.release.as_ref().unwrap().version);
        let (send, receive) = std::sync::mpsc::channel();
        s.download = Some(Pending::from_receiver(receive));
        (s.bytes.clone(), move || send.send(Ok(installer)).unwrap())
    }
    pub fn notice(&self) -> Option<Display> {
        let s = lock(&self.0);
        let release = s.release.as_ref()?;
        if s.armed || s.dismissed.as_ref() == Some(&release.version) {
            return None;
        }
        Some(Self::display(&s))
    }
    /// What the tab strip's mark says: a release stays marked after its card was put away, until it
    /// is installed.
    pub fn mark(&self) -> Option<Phase> {
        let s = lock(&self.0);
        let release = s.release.as_ref().filter(|_| !s.armed)?;
        let version = release.version.clone();
        Some(if s.ready.is_some() {
            Phase::Ready { version }
        } else if s.download.is_some() {
            let fraction = s.bytes.load(Ordering::Relaxed) as f32 / release.size.max(1) as f32;
            Phase::Installing(Progress {
                stage: Stage::Downloading,
                fraction: fraction.min(1.0),
            })
        } else {
            Phase::Available {
                version,
                url: update::RELEASES.to_owned(),
                installable: true,
                note: None,
                notes: None,
            }
        })
    }
    /// Shows the card again after it was put away.
    pub fn recall_notice(&self) {
        lock(&self.0).dismissed = None;
    }
    pub fn dismiss_notice(&self) {
        let mut s = lock(&self.0);
        s.dismissed = s.release.as_ref().map(|release| release.version.clone());
    }
    /// Records live focus reported by a deferred viewport callback so focus tracking does not
    /// rely solely on the backend forwarding child focus into `ROOT`'s `RawInput`.
    pub fn note_viewport_focus(&self, viewport: egui::ViewportId, focused: bool) {
        let mut s = lock(&self.0);
        if focused {
            s.focused_viewports.insert(viewport);
        } else {
            s.focused_viewports.remove(&viewport);
        }
    }
    /// Drops any recorded focus for viewports that are no longer open.
    pub fn retain_focused_viewports(&self, mut keep: impl FnMut(egui::ViewportId) -> bool) {
        lock(&self.0).focused_viewports.retain(|id| keep(*id));
    }
    pub fn tick(&self, ctx: &egui::Context) {
        let (raw_focused, viewports_focused) =
            ctx.input(|input| {
                let mut s = lock(&self.0);
                s.focused_viewports.retain(|id| {
                    !input.raw.viewports.get(id).is_some_and(|info| {
                        info.minimized == Some(true) || info.focused == Some(false)
                    })
                });
                let any_live = !s.focused_viewports.is_empty();
                drop(s);
                let any_raw = (input.focused && input.viewport().minimized != Some(true))
                    || input
                        .raw
                        .viewports
                        .values()
                        .any(|info| info.focused == Some(true) && info.minimized != Some(true));
                (any_live, any_raw)
            });
        let focused = raw_focused || viewports_focused;
        let mut repaint = self.save_preferences(ctx);
        let mut s = lock(&self.0);
        // A confirmed restart is tied to exactly the version the user chose.
        // If the quit is cancelled we can resume polling the outstanding work.
        if s.armed {
            return;
        }
        if let Some(outcome) = s
            .check
            .as_mut()
            .and_then(|p| p.poll_or(|| Err(Problem::Offline)))
        {
            s.check = None;
            s.checked = true;
            match outcome {
                Ok(release) => {
                    s.failures = 0;
                    if s.manual {
                        s.dismissed = None;
                    }
                    if s.manual || s.plan.enabled {
                        if s.release != release {
                            s.ready = None;
                            s.attempted = None;
                            s.download_problem = None;
                        }
                        s.release = release;
                        s.start_download = s.plan.downloads() && s.ready.is_none();
                    }
                }
                Err(problem) => {
                    if s.plan.enabled && s.plan.cadence.fast() {
                        s.failures = s.failures.saturating_add(1);
                        s.next = Some(Instant::now() + s.plan.cadence.after_failure(s.failures));
                    }
                    // A transient outage doesn't revoke a verified local copy.
                    // A withdrawn or unverified listing does.
                    if problem != Problem::Offline {
                        s.ready = None;
                        s.release = None;
                        s.download_problem = None;
                    }
                    s.problem = Some(problem);
                }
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
                Err(problem) => s.download_problem = Some(problem),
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
                FileResult::UndoFailed => Task::UndoFailed,
                FileResult::Cancel | FileResult::Undone => Task::Idle,
                FileResult::Failed => Task::Failed,
            };
            repaint = true;
        }
        repaint |= s.schedule(ctx, focused);
        if s.pending_plan.is_none() && s.check.is_none() && s.download.is_none() {
            if std::mem::take(&mut s.start_download)
                && s.ready.is_none()
                && s.plan.downloads()
                && s.release.as_ref().is_some_and(|release| {
                    s.attempted.as_ref() != Some(&release.version)
                        && s.dismissed.as_ref() != Some(&release.version)
                })
            {
                Self::start_download(&mut s, ctx);
                repaint = true;
            } else if s.next.is_some_and(|next| Instant::now() >= next) {
                Self::begin(&mut s, ctx, false);
                repaint = true;
            }
        }
        // Keep the selected cadence even if a prepared installer has been
        // deferred. A newer stable release can supersede that file.
        let later = if s.check.is_some() || s.download.is_some() {
            Some(Duration::from_millis(250))
        } else if s.pending_plan.is_some() {
            None
        } else {
            s.next
                .map(|next| next.saturating_duration_since(Instant::now()))
        };
        let viewer = s.viewer;
        drop(s);
        if repaint {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            if let Some(v) = viewer
                && v != egui::ViewportId::ROOT
            {
                crate::host::repaint_live(ctx, v);
            }
        }
        if let Some(delay) = later {
            ctx.request_repaint_after_for(delay, egui::ViewportId::ROOT);
        }
    }
    fn begin(s: &mut State, ctx: &egui::Context, manual: bool) {
        if s.download.is_some() || s.check.is_some() || s.armed {
            return;
        }
        if s.hint.take().is_some() {
            s.next_hint = Some(Instant::now() + Duration::from_secs(60));
        }
        s.manual = manual;
        s.problem = None;
        s.last = crate::clock::now_ms();
        if s.plan.enabled {
            s.next = Some(Instant::now() + Duration::from_millis(s.plan.interval() as u64));
            s.pending_last = Some(s.last);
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
        Self::start_download(&mut s, ctx);
        drop(s);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    fn start_download(s: &mut State, ctx: &egui::Context) {
        let Some(release) = s.release.clone() else {
            return;
        };
        if s.check.is_some() || s.download.is_some() || s.ready.is_some() {
            return;
        }
        s.dismissed = None;
        s.attempted = Some(release.version.clone());
        s.problem = None;
        s.download_problem = None;
        let bytes = s.bytes.clone();
        bytes.store(0, Ordering::Relaxed);
        #[cfg(test)]
        let prepare = s.prepare_override;
        let hold = update::acquire_hold();
        s.download = Some(work_queue::UPDATES.start(Some(ctx.into()), move || {
            #[cfg(test)]
            if let Some(prepare) = prepare {
                let _hold = hold;
                return prepare(release);
            }
            update::prepare_with_hold(release, hold, &|n| bytes.store(n, Ordering::Relaxed))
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
    /// Consume the chosen installer once, only after the app is certain to close.
    fn take_installer_on_exit(&self) -> Option<(Installer, bool)> {
        let mut s = lock(&self.0);
        let restart = std::mem::take(&mut s.armed);
        if s.file.is_some() || s.review.is_some() {
            return None;
        }
        if !restart && (s.pending_plan.is_some() || !s.plan.installs_on_exit()) {
            return None;
        }
        s.ready.take().map(|target| (target, restart))
    }
    pub fn launch_on_exit(&self) -> Result<(), String> {
        let plan = self.take_installer_on_exit();
        if let Some((target, restart)) = plan {
            let result = if restart {
                target.launch()
            } else {
                target.launch_without_restart()
            };
            result.map_err(|_| tr!("Could not start the installer.").to_owned())?;
        }
        Ok(())
    }
    pub fn file(&self, ctx: &egui::Context, export: bool) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        let Some(store) = s.store.clone() else { return };
        if s.status.pending_import() || matches!(s.status, Task::Busy | Task::Confirm(_)) || s.armed
        {
            return;
        }
        s.viewer = Some(viewer);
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
                match Backup::decode(&text, crate::ui::shortcut::custom::accept_import) {
                    Ok(v) => FileResult::Read(Box::new(v)),
                    Err(_) => FileResult::Invalid,
                }
            }
        }));
    }
    pub fn confirm(&self, ctx: &egui::Context, apply: bool) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        let Some(store) = s.store.clone() else { return };
        s.viewer = Some(viewer);
        let value = s.review.take();
        if !apply && value.is_some() {
            s.status = Task::Idle;
            return;
        }
        if apply != value.is_some() || s.file.is_some() || (!apply && !s.status.pending_import()) {
            return;
        }
        s.status = Task::Busy;
        s.file = Some(work_queue::SNAPSHOTS.start(Some(ctx.into()), move || {
            if let Some(backup) = value {
                match backup.stage(&lock(&store)) {
                    Ok(()) => FileResult::Staged,
                    Err(_) => FileResult::Failed,
                }
            } else {
                match preferences::cancel(&lock(&store)) {
                    Ok(()) => FileResult::Undone,
                    Err(_) => FileResult::UndoFailed,
                }
            }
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
            host.configure(
                Plan {
                    enabled: true,
                    ..Default::default()
                },
                &ctx,
            );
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
    fn a_fresh_desktop_checks_on_startup_and_turning_it_off_stops_all_checks() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let host = Desktop::default();
        host.connect(&db);
        let ctx = egui::Context::default();
        host.tick(&ctx);
        let plan = host.view().plan;
        assert!(plan.cadence != Cadence::Daily && plan.installs_on_exit());
        assert!(lock(&host.0).next.is_some());
        assert!(!host.arm());
        assert!(host.take_installer_on_exit().is_none());
        host.configure(Plan::default(), &ctx);
        host.tick(&ctx);
        assert_eq!(lock(&db).setting::<bool>(AUTO), Some(false));
        assert!(!host.view().checking);
        assert!(host.notice().is_none());
    }

    #[test]
    fn existing_daily_consent_survives_and_frequent_checks_resume_without_bursts() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        let now = crate::clock::now_ms();
        let host = Desktop::default();
        lock(&db).set_setting(AUTO, &true).unwrap();
        lock(&db).set_setting(LAST, &(now - 60_000)).unwrap();
        host.connect(&db);
        let daily = host.view().plan;
        assert!(daily.enabled && daily.cadence == Cadence::Daily && !daily.download);
        assert!(!daily.installs_on_exit());
        assert!(
            lock(&host.0)
                .next
                .unwrap()
                .saturating_duration_since(Instant::now())
                > Duration::from_secs(86_000)
        );
        assert_eq!(
            daily.delay(now, now - 60_000),
            Some(Duration::from_secs(86_340))
        );
        let plan = Plan {
            enabled: true,
            cadence: Cadence::HalfHour,
            download: true,
            install_on_exit: false,
        };
        host.configure(plan, &ctx);
        host.tick(&ctx);
        let resumed = Desktop::default();
        resumed.connect(&db);
        assert_eq!(resumed.view().plan, plan);
        assert!(!resumed.view().checking);
        assert_eq!(
            plan.delay(now, now - 60_000),
            Some(Duration::from_secs(1740))
        );
        assert_eq!(plan.delay(now, now - HALF_HOUR), Some(Duration::ZERO));
        assert_eq!(plan.delay(now, now + DAY), Some(Duration::ZERO));
        assert_eq!(Plan::default().delay(now, 0), None);
    }
    fn fake_release() -> Result<Option<Release>, Problem> {
        Ok(Some(update::sample_installer("1.2.3").release))
    }
    fn until(host: &Desktop, ctx: &egui::Context, done: impl Fn(&Display) -> bool) {
        work_queue::wait_until("desktop update", || {
            host.tick(ctx);
            done(&host.view())
        });
    }

    #[test]
    fn a_notice_only_triggers_verification_and_pausing_disconnects() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        let host = Desktop::default();
        host.connect(&db);
        let plan = Plan {
            enabled: true,
            cadence: Cadence::Live,
            download: false,
            install_on_exit: false,
        };
        host.configure(plan, &ctx);
        host.simulate_check(fake_release);
        {
            let _busy = lock(&db);
            host.tick(&ctx);
            let s = lock(&host.0);
            assert!(s.listener.is_none() && s.check.is_none());
        }
        lock(&host.0).listener = Some(Listener::sample("9.1.0"));
        until(&host, &ctx, |s| s.checked);
        // The hint is never used as a release, URL or download instruction.
        assert_eq!(host.view().available.unwrap().version, "1.2.3");
        assert!(host.view().downloaded.is_none());
        assert_eq!(Plan::read(&lock(&db)), plan);
        lock(&host.0).listener = Some(Listener::sample("1.2.3"));
        host.tick(&ctx);
        assert!(lock(&host.0).hint.is_none());
        lock(&host.0).listener = Some(Listener::sample("9.2.0"));
        host.tick(&ctx);
        assert!(!host.view().checking);
        assert!(host.view().next.unwrap() <= Duration::from_secs(60));
        host.configure(
            Plan {
                enabled: false,
                ..plan
            },
            &ctx,
        );
        host.tick(&ctx);
        let s = lock(&host.0);
        assert!(s.listener.is_none() && s.hint.is_none() && s.next.is_none());
    }

    #[test]
    fn fast_checks_back_off_after_an_outage_and_recover_on_manual_success() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        let host = Desktop::default();
        host.connect(&db);
        host.configure(
            Plan {
                enabled: true,
                cadence: Cadence::Fast,
                download: false,
                install_on_exit: false,
            },
            &ctx,
        );
        host.simulate_check(|| Err(Problem::Offline));
        host.check(&ctx);
        until(&host, &ctx, |s| s.checked);
        assert!(host.view().next.unwrap() > Duration::from_secs(590));
        host.simulate_check(fake_release);
        host.check(&ctx);
        until(&host, &ctx, |s| !s.checking);
        assert!(host.view().next.unwrap() <= Duration::from_secs(300));
        assert_eq!(lock(&host.0).failures, 0);
        assert!(lock(&host.0).listener.is_none());
    }
    #[test]
    fn check_download_restart_are_three_separate_decisions_and_later_silences_one_version() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        let host = Desktop::default();
        host.connect(&db);
        host.simulate_check(fake_release);
        lock(&host.0).prepare_override = Some(|_| Ok(update::sample_installer("1.2.3")));
        host.configure(
            Plan {
                enabled: true,
                cadence: Cadence::HalfHour,
                download: false,
                install_on_exit: false,
            },
            &ctx,
        );
        until(&host, &ctx, |s| s.checked);
        assert!(host.notice().is_some());
        assert!(!host.arm());
        assert_eq!(host.view().downloaded, None);
        host.dismiss_notice();
        lock(&host.0).next = Some(Instant::now());
        host.tick(&ctx);
        until(&host, &ctx, |s| !s.checking);
        assert!(host.notice().is_none());
        host.simulate_check(|| Ok(Some(update::sample_installer("1.2.4").release)));
        lock(&host.0).next = Some(Instant::now());
        host.tick(&ctx);
        until(&host, &ctx, |s| !s.checking);
        assert_eq!(host.notice().unwrap().available.unwrap().version, "1.2.4");
        lock(&host.0).prepare_override = Some(|_| Ok(update::sample_installer("1.2.4")));
        host.configure(
            Plan {
                enabled: true,
                cadence: Cadence::HalfHour,
                download: true,
                install_on_exit: false,
            },
            &ctx,
        );
        until(&host, &ctx, |s| s.ready);
        assert!(host.notice().unwrap().ready);
        assert!(!lock(&host.0).armed);
        assert!(host.arm());
        assert!(host.notice().is_none());
        host.disarm();
        assert!(host.notice().unwrap().ready);
        assert!(host.take_installer_on_exit().is_none());

        // Deferring one restart must not leave a long-running app stuck on
        // an old build. A changed listing requires a fresh verification.
        host.dismiss_notice();
        host.simulate_check(|| Ok(Some(update::sample_installer("1.2.5").release)));
        lock(&host.0).prepare_override =
            Some(|release| Ok(update::sample_installer(&release.version)));
        lock(&host.0).next = Some(Instant::now());
        host.tick(&ctx);
        until(&host, &ctx, |s| !s.checking && s.ready);
        let ready = host.notice().unwrap();
        assert_eq!(ready.available.unwrap().version, "1.2.5");
        assert_eq!(
            lock(&host.0).ready.as_ref().unwrap().release.version,
            "1.2.5"
        );
        host.simulate_check(|| Err(Problem::Offline));
        host.check(&ctx);
        until(&host, &ctx, |s| !s.checking);
        assert!(host.view().ready);
        host.simulate_check(|| Err(Problem::Invalid));
        host.check(&ctx);
        until(&host, &ctx, |s| !s.checking);
        assert!(!host.view().ready);
        assert!(host.notice().is_none());
        assert!(!host.arm());
    }
    #[test]
    fn a_failed_automatic_download_never_arms_or_redownloads_in_a_loop() {
        static CALLS: AtomicU64 = AtomicU64::new(0);
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        let host = Desktop::default();
        host.connect(&db);
        host.simulate_check(fake_release);
        lock(&host.0).prepare_override = Some(|_| {
            CALLS.fetch_add(1, Ordering::Relaxed);
            Err(Problem::Integrity)
        });
        host.configure(
            Plan {
                enabled: true,
                cadence: Cadence::HalfHour,
                download: true,
                install_on_exit: false,
            },
            &ctx,
        );
        until(&host, &ctx, |s| s.problem.is_some());
        assert!(!host.arm());
        assert_eq!(host.notice().unwrap().problem, Some(Problem::Integrity));
        for _ in 0..2 {
            lock(&host.0).next = Some(Instant::now());
            host.tick(&ctx);
            until(&host, &ctx, |s| !s.checking && s.downloaded.is_none());
        }
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(host.notice().unwrap().problem, Some(Problem::Integrity));
        host.download(&ctx);
        until(&host, &ctx, |s| s.problem.is_some());
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_rolled_back_import_can_be_cancelled_even_after_a_failed_undo() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        {
            let store = lock(&db);
            store.set_setting(AUTO, &false).unwrap();
            Backup::capture(&store).unwrap().stage(&store).unwrap();
            store
                .raw_connection()
                .execute_batch("PRAGMA query_only = ON")
                .unwrap();
            assert!(preferences::apply_pending(&store, |_| true).is_err());
        }
        let ctx = egui::Context::default();
        let host = Desktop::default();
        host.connect(&db);
        assert!(host.view().status == Task::ImportFailed);
        host.confirm(&ctx, false);
        until(&host, &ctx, |s| s.status != Task::Busy);
        assert!(host.view().status == Task::UndoFailed);
        assert!(preferences::pending(&lock(&db)));
        lock(&db)
            .raw_connection()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        host.confirm(&ctx, false);
        until(&host, &ctx, |s| s.status != Task::Busy);
        assert!(host.view().status == Task::Idle);
        assert!(!preferences::pending(&lock(&db)));
    }

    #[test]
    fn confirm_records_the_settings_viewport_for_async_repaint() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        let host = Desktop::default();
        host.connect(&db);
        {
            let mut s = lock(&host.0);
            s.status = Task::Staged;
            s.viewer = None;
        }
        host.confirm(&ctx, false);
        assert_eq!(lock(&host.0).viewer, Some(ctx.viewport_id()));
        until(&host, &ctx, |s| s.status != Task::Busy);
    }

    #[test]
    fn only_an_explicit_restart_or_a_saved_exit_choice_consumes_a_ready_update() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let ctx = egui::Context::default();
        lock(&db)
            .set_setting(LAST, &crate::clock::now_ms())
            .unwrap();
        let host = Desktop::default();
        host.simulate_check(|| Ok(None));
        host.connect(&db);
        lock(&host.0).ready = Some(update::sample_installer("1.5.0"));
        let mut plan = host.view().plan;
        plan.install_on_exit = false;
        host.configure(plan, &ctx);
        assert!(host.take_installer_on_exit().is_none());
        host.tick(&ctx);
        assert!(host.take_installer_on_exit().is_none());
        plan.enabled = false;
        host.configure(plan, &ctx);
        host.tick(&ctx);
        let resumed = Desktop::default();
        resumed.simulate_check(|| Ok(None));
        resumed.connect(&db);
        assert_eq!(resumed.view().plan, plan);
        plan.enabled = true;
        resumed.configure(plan, &ctx);
        resumed.tick(&ctx);
        assert!(resumed.view().plan.downloads());
        assert!(!resumed.view().plan.installs_on_exit());

        assert!(host.arm());
        host.disarm();
        assert!(host.take_installer_on_exit().is_none());
        assert!(host.arm());
        assert!(matches!(host.take_installer_on_exit(), Some((_, true))));
        assert!(host.take_installer_on_exit().is_none());

        lock(&resumed.0).ready = Some(update::sample_installer("1.5.0"));
        plan.install_on_exit = true;
        resumed.configure(plan, &ctx);
        assert!(resumed.take_installer_on_exit().is_none());
        resumed.tick(&ctx);
        assert!(matches!(resumed.take_installer_on_exit(), Some((_, false))));
        assert!(resumed.take_installer_on_exit().is_none());
    }

    #[test]
    fn failed_update_preference_writes_pause_automatic_actions() {
        let db = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        lock(&db)
            .set_setting(LAST, &crate::clock::now_ms())
            .unwrap();
        let host = Desktop::default();
        host.simulate_check(|| Ok(None));
        host.connect(&db);
        let ctx = egui::Context::default();
        lock(&host.0).ready = Some(update::sample_installer("1.5.0"));
        let mut plan = host.view().plan;
        plan.install_on_exit = false;
        lock(&db)
            .raw_connection()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        host.configure(plan, &ctx);
        let viewer = egui::ViewportId::from_hash_of("detached settings");
        lock(&host.0).viewer = Some(viewer);
        let (sent, received) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |request| {
            if request.viewport_id == viewer {
                let _ = sent.send(());
            }
        });
        host.tick(&ctx);
        assert!(received.try_recv().is_ok(), "warn Settings immediately");
        assert!(host.view().save_failed);
        assert!(!host.view().plan.enabled);
        assert!(host.take_installer_on_exit().is_none());
        lock(&db)
            .raw_connection()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        host.configure(plan, &ctx);
        host.tick(&ctx);
        assert!(!host.view().save_failed);
        assert_eq!(Plan::read(&lock(&db)), plan);

        lock(&db).set_setting(AUTO, &"unreadable").unwrap();
        assert!(!Plan::read(&lock(&db)).enabled);
    }

    #[test]
    fn tick_sees_focus_from_a_child_viewport_when_root_is_unfocused() {
        let host = Desktop::default();
        let child = egui::ViewportId::from_hash_of("chart window");
        lock(&host.0).plan.enabled = false;
        let past = Instant::now() - Duration::from_secs(130);
        assert!(!lock(&host.0).returns.due(past, false));

        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.focused = false;
        raw.viewports.entry(child).or_default().focused = Some(true);
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();

        assert!(
            !lock(&host.0).returns.due(Instant::now(), true),
            "expected tick to consume away_since when child viewport is focused"
        );
    }

    #[test]
    fn lane_d2_36_minimized_child_cannot_consume_return_to_app() {
        let host = Desktop::default();
        let child = egui::ViewportId::from_hash_of("minimized chart");
        let now = Instant::now();
        {
            let mut state = lock(&host.0);
            state.plan.enabled = false; // never start any worker
            assert!(!state.returns.due(now - Duration::from_secs(130), false));
            assert!(!state.returns.due(now - Duration::from_secs(5), false));
        }
        host.note_viewport_focus(child, true);
        let mut raw = egui::RawInput::default();
        raw.focused = false;
        let info = raw.viewports.entry(child).or_default();
        info.minimized = Some(true);
        info.focused = Some(true); // last child callback predates minimization
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();

        assert!(
            lock(&host.0).returns.due(Instant::now(), true),
            "stale focus on a minimized child consumed the return before restoration"
        );
    }

    #[test]
    fn minimized_root_with_focused_flag_cannot_consume_return_to_app() {
        let host = Desktop::default();
        let now = Instant::now();
        {
            let mut state = lock(&host.0);
            state.plan.enabled = false;
            assert!(!state.returns.due(now - Duration::from_secs(130), false));
        }
        let mut raw = egui::RawInput::default();
        raw.focused = true;
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .minimized = Some(true);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();
        assert!(
            lock(&host.0).returns.due(Instant::now(), true),
            "minimized root viewport with focused=true consumed return_to_app"
        );
    }

    #[test]
    fn tick_sees_live_focus_recorded_by_deferred_viewport_callbacks() {
        let host = Desktop::default();
        let child = egui::ViewportId::from_hash_of("settings window");
        lock(&host.0).plan.enabled = false;
        let past = Instant::now() - Duration::from_secs(130);
        assert!(!lock(&host.0).returns.due(past, false));

        host.note_viewport_focus(child, true);
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.focused = false;
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();
        assert!(
            !lock(&host.0).returns.due(Instant::now(), true),
            "expected tick to treat recorded child viewport focus as focused"
        );
        host.note_viewport_focus(child, false);
        let mut raw = egui::RawInput::default();
        raw.focused = false;
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();
        assert!(lock(&host.0).focused_viewports.is_empty());

        host.note_viewport_focus(child, true);
        host.retain_focused_viewports(|id| id != child);
        assert!(lock(&host.0).focused_viewports.is_empty());

        // Minimizing or losing focus in raw.viewports clears stale deferred focus even when eframe
        // stops running the child callback.
        host.note_viewport_focus(child, true);
        let mut raw = egui::RawInput::default();
        raw.focused = false;
        raw.viewports.entry(child).or_default().minimized = Some(true);
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();
        assert!(lock(&host.0).focused_viewports.is_empty());

        host.note_viewport_focus(child, true);
        let mut raw = egui::RawInput::default();
        raw.focused = false;
        raw.viewports.entry(child).or_default().focused = Some(false);
        let mut out = ctx.run_ui(raw, |_| host.tick(&ctx));
        out.textures_delta.clear();
        assert!(lock(&host.0).focused_viewports.is_empty());
    }
}
