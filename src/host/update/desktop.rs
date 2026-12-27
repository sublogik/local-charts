//! Shared by all windows. No network traffic until the user presses Check
//! or chooses scheduled checks. Only Restart arms the normal quit sequence.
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
const DAY: i64 = 86_400_000;
const HALF_HOUR: i64 = 1_800_000;
const FREQUENT: &str = "localCharts.frequentUpdates";
const DOWNLOAD: &str = "localCharts.downloadUpdates";

/// A legacy daily check must never silently turn into permission to download a binary.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub enabled: bool,
    pub frequent: bool,
    pub download: bool,
}
impl Plan {
    fn read(db: &crate::store::Store) -> Self {
        let explicit = db.setting::<bool>(AUTO);
        let enabled = explicit.unwrap_or(true);
        Self {
            enabled,
            // Fresh installs check on startup, then every 30 min, and download in the background.
            // Legacy installs that explicitly set AUTO without FREQUENT keep their daily, manual choice.
            frequent: db.setting::<bool>(FREQUENT).unwrap_or(explicit.is_none()),
            download: enabled && db.setting::<bool>(DOWNLOAD).unwrap_or(explicit.is_none()),
        }
    }
    fn write(self, db: &crate::store::Store) -> rusqlite::Result<()> {
        db.in_transaction(|| {
            db.set_setting(AUTO, &self.enabled)?;
            db.set_setting(FREQUENT, &self.frequent)?;
            db.set_setting(DOWNLOAD, &self.download)
        })
    }
    fn interval(self) -> i64 {
        if self.frequent { HALF_HOUR } else { DAY }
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
    download_problem: Option<Problem>,
    checked: bool,
    plan: Plan,
    // The Settings viewport already holds SharedStore while drawing About.
    // Stage the user's choice here and save it on a root frame after drawing.
    pending_plan: Option<Plan>,
    last: i64,
    start_download: bool,
    pending_last: Option<i64>,
    viewer: Option<egui::ViewportId>,
    #[cfg(test)]
    check_override: Option<fn() -> Result<Option<Release>, Problem>>,
    next: Option<Instant>,
    manual: bool,
    dismissed: Option<String>,
    attempted: Option<String>,
    #[cfg(test)]
    prepare_override: Option<fn(Release) -> Result<Installer, Problem>>,
    armed: bool,
    file: Option<Pending<FileResult>>,
    review: Option<Box<Backup>>,
    status: Task,
}
#[derive(Clone, Default)]
pub struct Desktop(Arc<Mutex<State>>);
pub struct Display {
    pub plan: Plan,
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
        if staged {
            s.status = Task::Staged;
        }
        // Check once shortly after startup when background updates are enabled.
        s.next = plan
            .enabled
            .then(|| Instant::now() + Duration::from_secs(5));
    }
    pub fn view(&self) -> Display {
        let s = lock(&self.0);
        Self::display(&s)
    }
    fn display(s: &State) -> Display {
        Display {
            plan: s.plan,
            checked: s.checked,
            checking: s.check.is_some(),
            problem: s.problem.or(s.download_problem),
            available: s.release.clone(),
            downloaded: s.download.as_ref().map(|_| s.bytes.load(Ordering::Relaxed)),
            ready: s.ready.is_some(),
            status: s.status,
        }
    }
    pub fn configure(&self, mut plan: Plan, ctx: &egui::Context) {
        let viewer = ctx.viewport_id();
        let mut s = lock(&self.0);
        s.viewer = Some(viewer);
        if !plan.enabled {
            plan.download = false;
        }
        s.pending_plan = Some(plan);
        if plan.download && !s.plan.download && s.release.is_some() {
            s.start_download = true;
            s.dismissed = None;
            s.attempted = None;
        }
        s.plan = plan;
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
    fn save_preferences(&self, ctx: &egui::Context) {
        let (store, plan, last) = {
            let s = lock(&self.0);
            if s.pending_plan.is_none() && s.pending_last.is_none() {
                return;
            }
            (s.store.clone(), s.pending_plan, s.pending_last)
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
        let failed = plan.is_some_and(|value| value.write(&db).is_err());
        let stamp_failed = last.is_some_and(|value| db.set_setting(LAST, &value).is_err());
        let actual = failed.then(|| Plan::read(&db));
        drop(db);
        let mut s = lock(&self.0);
        if s.pending_plan == plan {
            s.pending_plan = None;
            if let Some(actual) = actual {
                s.plan = actual;
                s.start_download = false;
                s.next = actual
                    .delay(crate::clock::now_ms(), s.last)
                    .map(|d| Instant::now() + d.max(Duration::from_secs(15)));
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
    #[cfg(test)]
    pub(crate) fn present_sample(&self) {
        let mut s = lock(&self.0);
        s.release = Some(update::sample_installer("1.2.3").release);
        s.plan = Plan {
            enabled: true,
            frequent: true,
            download: false,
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
    pub fn dismiss_notice(&self) {
        let mut s = lock(&self.0);
        s.dismissed = s.release.as_ref().map(|release| release.version.clone());
    }
    pub fn tick(&self, ctx: &egui::Context) {
        self.save_preferences(ctx);
        let mut s = lock(&self.0);
        // A confirmed restart is tied to exactly the version the user chose.
        // If the quit is cancelled we can resume polling the outstanding work.
        if s.armed {
            return;
        }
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
                        s.start_download = s.plan.download && s.ready.is_none();
                    }
                }
                Err(problem) => {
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
                FileResult::Cancel | FileResult::Undone => Task::Idle,
                FileResult::Failed => Task::Failed,
            };
            repaint = true;
        }
        if s.pending_plan.is_none() && s.check.is_none() && s.download.is_none() {
            if std::mem::take(&mut s.start_download)
                && s.ready.is_none()
                && s.plan.enabled
                && s.plan.download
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
                ctx.request_repaint_of(v);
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
        s.download = Some(work_queue::UPDATES.start(Some(ctx.into()), move || {
            #[cfg(test)]
            if let Some(prepare) = prepare {
                return prepare(release);
            }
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
    #[cfg(test)]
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
    /// Runs on normal app exit: relaunches only when Restart to update was chosen;
    /// otherwise silently installs a verified background update without reopening.
    pub fn launch_on_exit(&self) -> Result<(), String> {
        let plan = {
            let mut s = lock(&self.0);
            let armed = std::mem::take(&mut s.armed);
            if armed {
                s.ready.take().map(|target| (target, true))
            } else if s.plan.enabled && s.plan.download && s.file.is_none() && s.review.is_none() {
                s.ready.take().map(|target| (target, false))
            } else {
                None
            }
        };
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
        if matches!(s.status, Task::Busy | Task::Staged | Task::Confirm(_)) || s.armed {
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
        assert!(plan.enabled && plan.frequent && plan.download);
        assert!(lock(&host.0).next.is_some());
        assert!(!host.arm());
        assert!(host.launch().is_ok());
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
        assert!(daily.enabled && !daily.frequent && !daily.download);
        assert_eq!(
            daily.delay(now, now - 60_000),
            Some(Duration::from_secs(86_340))
        );
        let plan = Plan {
            enabled: true,
            frequent: true,
            download: true,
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
                frequent: true,
                download: false,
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
                frequent: true,
                download: true,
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
        assert!(host.launch().is_ok());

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
                frequent: true,
                download: true,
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
    fn launch_on_exit_consumes_ready_only_when_auto_download_or_armed() {
        let host = Desktop::default();
        {
            let mut s = lock(&host.0);
            s.ready = Some(update::sample_installer("1.5.0"));
            s.plan = Plan {
                enabled: true,
                frequent: true,
                download: false,
            };
        }
        assert!(host.launch_on_exit().is_ok());
        assert!(lock(&host.0).ready.is_some());

        lock(&host.0).plan.download = true;
        // Sample installer has an empty path so verification fails after consuming `ready`.
        assert!(host.launch_on_exit().is_err());
        assert!(lock(&host.0).ready.is_none());
    }
}
