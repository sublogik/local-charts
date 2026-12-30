//! Configurable Windows updates for Local Charts. Only the stable asset in this
//! repository is eligible. A GitHub digest verifies integrity, not a publisher
//! signature. Verified installers may run on exit or when the user chooses to restart.
pub(crate) mod notices;
use super::download;
use crate::service::net::http;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

const STALE_PART: Duration = Duration::from_secs(3_600);

/// Guards acquiring a `Hold` against checking `active` and removing `Updates/`. Never held while
/// downloading.
struct UpdatesGate {
    active: AtomicUsize,
    gate: Mutex<()>,
}

impl UpdatesGate {
    const fn new() -> Self {
        Self {
            active: AtomicUsize::new(0),
            gate: Mutex::new(()),
        }
    }

    fn acquire(self: &Arc<Self>) -> Arc<Hold> {
        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        self.active.fetch_add(1, Ordering::AcqRel);
        Arc::new(Hold(Arc::clone(self)))
    }

    fn clear_if_idle<R>(&self, clear: impl FnOnce() -> R) -> Option<R> {
        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if self.active.load(Ordering::Acquire) > 0 {
            return None;
        }
        Some(clear())
    }
}

fn updates_gate() -> &'static Arc<UpdatesGate> {
    static GATE: std::sync::OnceLock<Arc<UpdatesGate>> = std::sync::OnceLock::new();
    GATE.get_or_init(|| Arc::new(UpdatesGate::new()))
}

/// Held while an update is downloading or waiting to install so Clear Cache leaves `Updates/`.
pub(crate) struct Hold(Arc<UpdatesGate>);

impl Hold {
    fn acquire() -> Arc<Self> {
        updates_gate().acquire()
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) fn acquire_hold() -> Arc<Hold> {
    Hold::acquire()
}

pub(crate) fn clear_updates_if_idle<R>(clear: impl FnOnce() -> R) -> Option<R> {
    updates_gate().clear_if_idle(clear)
}

pub fn cleanup_stale() {
    let Some(folder) = crate::paths::cache_dir().map(|dir| dir.join("Updates")) else {
        return;
    };
    cleanup_stale_in(&folder, VERSION, SystemTime::now());
}

fn is_owned_part(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("update-")
        .and_then(|rest| rest.strip_suffix(".part"))
    else {
        return false;
    };
    let Some((pid, timestamp)) = stem.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && !timestamp.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && timestamp.bytes().all(|b| b.is_ascii_digit())
}

fn owned_installer_version(name: &str) -> Option<&str> {
    let stem = name
        .strip_prefix("Local-Charts-Setup-")?
        .strip_suffix(".exe")?;
    let version = match stem.rsplit_once('-') {
        Some((version, digest)) => {
            if digest.len() != 12
                || !digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return None;
            }
            version
        }
        None => stem,
    };
    super::windows_version::parse(version)
        .is_some()
        .then_some(version)
}

pub(crate) fn is_owned_update_file(name: &str) -> bool {
    is_owned_part(name) || owned_installer_version(name).is_some()
}

pub(crate) fn is_busy_lock_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(32)
}

/// Removes `path` only if an exclusive cross-process lock can be taken on it, skipping files held
/// by another launch's downloader, ready installer, or running setup binary.
pub(crate) fn remove_if_unlocked(path: &Path) -> io::Result<bool> {
    let file = match fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) if is_busy_lock_error(&error) => return Ok(false),
        Err(error) => return Err(error),
    };
    match file.try_lock() {
        Ok(()) => {
            let removed = match fs::remove_file(path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(error) if is_busy_lock_error(&error) => Ok(false),
                Err(error) => Err(error),
            };
            drop(file);
            removed
        }
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(fs::TryLockError::Error(error)) if is_busy_lock_error(&error) => Ok(false),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

fn cleanup_stale_in(folder: &Path, current: &str, now: SystemTime) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if is_owned_part(name) {
            let stale = meta
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > STALE_PART);
            if stale {
                let _ = remove_if_unlocked(&path);
            }
        } else if let Some(version) = owned_installer_version(name)
            && matches!(stable_is_newer(version, current), Ok(false))
        {
            let _ = remove_if_unlocked(&path);
        }
    }
}

pub const PROJECT: &str = "https://github.com/sublogik/local-charts";
pub const RELEASES: &str = "https://github.com/sublogik/local-charts/releases/latest";
const API: &str = "https://api.github.com/repos/sublogik/local-charts/releases/latest";
const ASSET: &str = "Local-Charts-Setup.exe";
const LIMIT: u64 = 220 * 1024 * 1024;
pub const VERSION: &str = env!("LOCAL_CHARTS_VERSION");

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Problem {
    Offline,
    Missing,
    Invalid,
    Disk,
    Integrity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub size: u64,
    digest: String,
}
#[derive(Clone)]
pub struct Installer {
    pub release: Release,
    path: PathBuf,
    _hold: Option<Arc<Hold>>,
    /// Shared cross-process lock held while this installer is kept ready, so another launch's
    /// Clear Cache leaves the file untouched.
    _lock: Option<Arc<File>>,
}

fn lock_shared(path: &Path) -> Result<Arc<File>, Problem> {
    let file = File::open(path).map_err(|_| Problem::Disk)?;
    file.try_lock_shared().map_err(|_| Problem::Disk)?;
    Ok(Arc::new(file))
}
impl Release {
    fn url(&self) -> String {
        format!("{PROJECT}/releases/download/v{}/{ASSET}", self.version)
    }
}
#[derive(Deserialize)]
struct Listing {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    browser_download_url: String,
    digest: Option<String>,
}
/// Only the local build may be a candidate. The remote must be a stable,
/// canonical Windows version, even if GitHub labels a prerelease as stable.
pub(crate) fn stable_is_newer(tag: &str, current: &str) -> Result<bool, Problem> {
    let Some((next, None)) = super::windows_version::parse(tag) else {
        return Err(Problem::Invalid);
    };
    let (running, candidate) = super::windows_version::parse(current).ok_or(Problem::Invalid)?;
    Ok(next > running || (next == running && candidate.is_some()))
}
fn parse(body: &str, current: &str) -> Result<Option<Release>, Problem> {
    let listing: Listing = serde_json::from_str(body).map_err(|_| Problem::Invalid)?;
    if listing.draft || listing.prerelease {
        return Err(Problem::Invalid);
    }
    let tag = listing.tag_name.strip_prefix('v').ok_or(Problem::Invalid)?;
    if !stable_is_newer(tag, current)? {
        return Ok(None);
    }
    let mut candidates = listing.assets.into_iter().filter(|a| a.name == ASSET);
    let asset = candidates.next().ok_or(Problem::Missing)?;
    if candidates.next().is_some()
        || asset.state != "uploaded"
        || !(1..=LIMIT).contains(&asset.size)
    {
        return Err(Problem::Invalid);
    }
    let digest = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Problem::Integrity)?;
    let release = Release {
        version: tag.to_string(),
        size: asset.size,
        digest: digest.to_ascii_lowercase(),
    };
    if asset.browser_download_url != release.url() {
        return Err(Problem::Invalid);
    }
    Ok(Some(release))
}
pub fn check() -> Result<Option<Release>, Problem> {
    check_for(VERSION)
}

fn check_for(current: &str) -> Result<Option<Release>, Problem> {
    let body = http::get_text_with_limit(
        API,
        &[
            ("Accept", "application/vnd.github+json"),
            ("User-Agent", "Local-Charts"),
        ],
        http::Retry::Never,
        1024 * 1024,
        &http::AnyTurn,
    )
    .map_err(|e| match e {
        http::Error::Status(404) => Problem::Missing,
        _ => Problem::Offline,
    })?;
    parse(&body, current)
}
fn transfer(
    mut input: impl Read,
    mut output: impl Write,
    release: &Release,
    progress: &dyn Fn(u64),
) -> Result<(), Problem> {
    let mut hasher = Sha256::new();
    let mut bytes = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer).map_err(|_| Problem::Offline)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > release.size {
            return Err(Problem::Integrity);
        }
        hasher.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|_| Problem::Disk)?;
        progress(bytes);
    }
    if bytes != release.size || format!("{:x}", hasher.finalize()) != release.digest {
        return Err(Problem::Integrity);
    }
    output.flush().map_err(|_| Problem::Disk)
}
fn verify(path: &Path, release: &Release) -> Result<(), Problem> {
    let file = File::open(path).map_err(|_| Problem::Disk)?;
    if file.metadata().map_err(|_| Problem::Disk)?.len() != release.size {
        return Err(Problem::Integrity);
    }
    transfer(file, io::sink(), release, &|_| {})
}
pub(crate) fn prepare_with_hold(
    release: Release,
    hold: Arc<Hold>,
    progress: &dyn Fn(u64),
) -> Result<Installer, Problem> {
    let folder = crate::paths::cache_dir()
        .ok_or(Problem::Disk)?
        .join("Updates");
    let mut installer = prepare_in(&folder, release, |release, file| {
        download::stream(&release.url(), release.size, |reader| {
            Ok(transfer(reader, file, release, progress))
        })
        .map_err(|_| Problem::Offline)?
    })?;
    installer._hold = Some(hold);
    Ok(installer)
}

fn prepare_in(
    folder: &Path,
    release: Release,
    fetch: impl FnOnce(&Release, &mut File) -> Result<(), Problem>,
) -> Result<Installer, Problem> {
    fs::create_dir_all(folder).map_err(|_| Problem::Disk)?;
    let path = folder.join(format!(
        "Local-Charts-Setup-{}-{}.exe",
        release.version,
        &release.digest[..12]
    ));
    // An interrupted copy or disk corruption must not poison every future
    // attempt. Never launch it. Replace only our own regular cache file, and
    // only after the entire replacement has passed the same integrity check.
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => match lock_shared(&path) {
            Ok(lock) => match verify(&path, &release) {
                Ok(()) => {
                    return Ok(Installer {
                        release,
                        path,
                        _hold: None,
                        _lock: Some(lock),
                    });
                }
                Err(Problem::Integrity) => drop(lock),
                Err(problem) => return Err(problem),
            },
            Err(_) => {}
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(Problem::Disk),
    }
    let temporary = folder.join(format!(
        "update-{}-{}.part",
        std::process::id(),
        crate::clock::now_ms()
    ));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| Problem::Disk)?;
    let _ = file.try_lock();
    let result =
        fetch(&release, &mut file).and_then(|()| file.sync_all().map_err(|_| Problem::Disk));
    drop(file);
    if let Err(problem) = result {
        let _ = fs::remove_file(&temporary);
        return Err(problem);
    }
    // Prefer an already-verified file at `path` instead of clobbering another launch's locked inode.
    if let Ok(existing_lock) = lock_shared(&path) {
        if verify(&path, &release).is_ok() {
            let _ = fs::remove_file(&temporary);
            return Ok(Installer {
                release,
                path,
                _hold: None,
                _lock: Some(existing_lock),
            });
        }
        drop(existing_lock);
    }
    if fs::rename(&temporary, &path).is_err() {
        let _ = fs::remove_file(&temporary);
        if let Ok(existing_lock) = lock_shared(&path)
            && verify(&path, &release).is_ok()
        {
            return Ok(Installer {
                release,
                path,
                _hold: None,
                _lock: Some(existing_lock),
            });
        }
        return Err(Problem::Disk);
    }
    let lock = lock_shared(&path)?;
    Ok(Installer {
        release,
        path,
        _hold: None,
        _lock: Some(lock),
    })
}
fn launch_args(restart: bool, pid: u32) -> Vec<String> {
    // Install silently with no setup window, never reboot the PC or close another app.
    let mut args = vec![
        "/SP-".to_owned(),
        "/VERYSILENT".to_owned(),
        "/SUPPRESSMSGBOXES".to_owned(),
        "/NORESTART".to_owned(),
        "/NOCLOSEAPPLICATIONS".to_owned(),
        format!("/LOCALCHARTSPID={pid}"),
    ];
    if restart {
        args.push("/LOCALCHARTSRESTART=1".to_owned());
    }
    args
}

impl Installer {
    pub fn launch(self) -> Result<(), Problem> {
        self.launch_with(true)
    }

    pub fn launch_without_restart(self) -> Result<(), Problem> {
        self.launch_with(false)
    }

    fn launch_with(self, restart: bool) -> Result<(), Problem> {
        verify(&self.path, &self.release)?;
        if !cfg!(windows) {
            return Err(Problem::Invalid);
        }
        let mut cmd = std::process::Command::new(&self.path);
        for name in ["DEGENVIEW_CACHE_DIR", "DEGENVIEW_DATA_DIR"] {
            let key = std::ffi::OsStr::new(name);
            if let Some(value) = std::env::var_os(key)
                && let Some(abs) = super::install::absolute_dir_override(key, &value)
            {
                cmd.env(key, abs);
            }
        }
        cmd.args(launch_args(restart, std::process::id()));
        let launched = cmd.spawn().map_err(|_| Problem::Disk);
        drop(self._lock);
        launched?;
        Ok(())
    }
}
#[cfg(test)]
pub(crate) fn sample_installer(version: &str) -> Installer {
    Installer {
        release: Release {
            version: version.to_owned(),
            size: 37 * 1024 * 1024,
            digest: "a".repeat(64),
        },
        // Never runnable, even if a test attempts to exit.
        path: PathBuf::new(),
        _hold: None,
        _lock: None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_d3_windows_37_unrelated_part_is_not_a_local_charts_download() {
        assert!(is_owned_update_file("update-4242-1798672345678.part"));
        assert!(!is_owned_update_file("update-photos.part"));
    }

    #[test]
    fn lane_d3_windows_37_manual_copy_is_not_a_local_charts_cache_file() {
        assert!(is_owned_update_file(
            "Local-Charts-Setup-1.10.8-abcdef012345.exe"
        ));
        assert!(!is_owned_update_file(
            "Local-Charts-Setup-manual-backup.exe"
        ));
    }

    #[test]
    fn prerelease_installer_with_digest_is_still_owned() {
        assert!(is_owned_update_file(
            "Local-Charts-Setup-2.0.0-rc.1-abcdef012345.exe"
        ));
        assert!(!is_owned_update_file(
            "Local-Charts-Setup-2.0.0-rc.1-backup.exe"
        ));
    }

    #[test]
    fn windows_installer_waits_for_the_exiting_process_and_relaunches_after_it() {
        let with_restart = launch_args(true, 4242);
        assert!(with_restart.contains(&"/LOCALCHARTSPID=4242".to_owned()));
        assert!(with_restart.contains(&"/LOCALCHARTSRESTART=1".to_owned()));
        assert!(with_restart.contains(&"/NOCLOSEAPPLICATIONS".to_owned()));
        let without_restart = launch_args(false, 4242);
        assert!(without_restart.contains(&"/LOCALCHARTSPID=4242".to_owned()));
        assert!(!without_restart.contains(&"/LOCALCHARTSRESTART=1".to_owned()));

        let script = include_str!("../../../../packaging/windows/local-charts.iss");
        for needle in [
            "PrepareToInstall",
            "LOCALCHARTSPID",
            "OpenProcess",
            "WaitForSingleObject",
            "CloseHandle",
            "CreateFileW",
            "WaitForAppFileClosed",
            "INVALID_HANDLE_VALUE = $FFFFFFFF",
            "--relaunch-after",
        ] {
            assert!(
                script.contains(needle),
                "local-charts.iss is missing {needle}"
            );
        }
        assert!(
            script.contains("Pos('/NOCLOSEAPPLICATIONS', UpperCase(GetCmdTail)) > 0"),
            "PrepareToInstall must wait only when caller PID or /NOCLOSEAPPLICATIONS is passed"
        );
        assert!(
            !script.contains("if Pid = 0 then exit;"),
            "PrepareToInstall must still wait for executable release when LOCALCHARTSPID is 0"
        );
    }

    #[test]
    fn clear_updates_never_deletes_while_a_hold_is_active() {
        use std::sync::Barrier;

        let dir = std::env::temp_dir().join(format!(
            "local-charts-updates-gate-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("update.part");
        fs::write(&file, b"partial").unwrap();

        let gate = Arc::new(UpdatesGate::new());
        let g1 = Arc::clone(&gate);
        let g2 = Arc::clone(&gate);
        let barrier = Arc::new(Barrier::new(2));
        let b1 = Arc::clone(&barrier);
        let b2 = Arc::clone(&barrier);
        let dir_clear = dir.clone();
        let (hold, cleared) = std::thread::scope(|scope| {
            let downloader = scope.spawn(move || {
                b1.wait();
                g1.acquire()
            });
            let cleaner = scope.spawn(move || {
                b2.wait();
                g2.clear_if_idle(|| {
                    let _ = fs::remove_dir_all(&dir_clear);
                })
            });
            (downloader.join().unwrap(), cleaner.join().unwrap())
        });
        assert_eq!(
            cleared.is_none(),
            file.exists(),
            "clear_if_idle must either run before hold or preserve the file"
        );
        // Once the hold is held deterministically, clearing must be skipped.
        fs::create_dir_all(&dir).unwrap();
        fs::write(&file, b"partial").unwrap();
        let cleared_while_held = gate.clear_if_idle(|| {
            let _ = fs::remove_dir_all(&dir);
        });
        assert!(cleared_while_held.is_none());
        assert!(file.exists());
        drop(hold);
        assert!(
            gate.clear_if_idle(|| fs::remove_dir_all(&dir).unwrap())
                .is_some(),
            "clearing succeeds after the hold drops"
        );
        assert!(!dir.exists());
    }

    /// Check both the running build and a simulated older installation. Use a
    /// scratch cache and verify the published installer without starting it.
    #[test]
    #[ignore = "contacts GitHub Releases, requires a scratch cache and an expected stable version"]
    fn validate_published_desktop_release() {
        assert!(std::env::var_os(crate::paths::CACHE_DIR_ENV).is_some());
        let expected = std::env::var("LOCAL_CHARTS_EXPECT_RELEASE").unwrap();
        let result = check().expect("GitHub latest stable release");
        let (from, next) = if !stable_is_newer(&expected, VERSION).unwrap() {
            assert!(
                result.is_none(),
                "a current installation cannot update to itself or downgrade"
            );
            (
                "0.0.0",
                check_for("0.0.0")
                    .expect("GitHub latest stable release")
                    .expect("published installer"),
            )
        } else {
            (VERSION, result.expect("a newer stable release"))
        };
        assert_eq!(next.version, expected);
        let staged =
            prepare_with_hold(next, Hold::acquire(), &|_| {}).expect("verified setup download");
        verify(&staged.path, &staged.release).expect("second verification from disk");
        println!(
            "Checked {from} → {expected}, {} bytes, SHA-256 {}",
            staged.release.size, staged.release.digest
        );
    }
    fn example() -> serde_json::Value {
        serde_json::json!({"tag_name":"v1.12.0","draft":false,"prerelease":false,"assets":[{
            "name":ASSET,"size":3,"state":"uploaded","browser_download_url":format!("{PROJECT}/releases/download/v1.12.0/{ASSET}"),
            "digest":format!("sha256:{:x}",Sha256::digest(b"abc"))
        }]})
    }
    #[test]
    fn lane_d2_37_other_process_does_not_erase_ready_installer() {
        use crate::service::cache::disk::{Kind, testing::TempCache};

        // Two launches have separate process statics but can share the same cache path.
        let cache = TempCache::new();
        let first = Arc::new(UpdatesGate::new());
        let other = Arc::new(UpdatesGate::new());
        let hold = first.acquire();
        let release = parse(&example().to_string(), "1.0.0").unwrap().unwrap();
        let mut ready = prepare_in(&cache.path().join("Updates"), release, |r, file| {
            transfer(&b"abc"[..], file, r, &|_| {})
        })
        .unwrap();
        ready._hold = Some(hold);
        assert_eq!(verify(&ready.path, &ready.release), Ok(()));

        other.clear_if_idle(|| cache.cache.clear_only(Kind::Updates));
        assert_eq!(
            verify(&ready.path, &ready.release),
            Ok(()),
            "a second launch cleared the first launch's prepared update"
        );
    }

    #[test]
    fn a_corrupt_cached_installer_can_be_replaced_only_by_a_verified_download() {
        let release = parse(&example().to_string(), "1.0.0").unwrap().unwrap();
        let root = std::env::temp_dir().join(format!(
            "lc-update-cache-{}-{}",
            std::process::id(),
            crate::clock::now_ms()
        ));
        let prepare = |body: &[u8]| {
            prepare_in(&root, release.clone(), |release, file| {
                transfer(body, file, release, &|_| {})
            })
        };
        let path = prepare(b"abc").unwrap().path;
        assert!(
            prepare_in(&root, release.clone(), |_, _| panic!(
                "re-downloaded good cache"
            ))
            .is_ok()
        );
        fs::write(&path, b"xyz").unwrap();
        assert_eq!(verify(&path, &release), Err(Problem::Integrity));
        assert!(matches!(prepare(b"abd"), Err(Problem::Integrity)));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(fs::read(&path).unwrap(), b"xyz");
        assert_eq!(prepare(b"abc").unwrap().path, path);
        assert_eq!(verify(&path, &release), Ok(()));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(prepare(b"abc"), Err(Problem::Disk)));
        fs::remove_dir(&path).unwrap();
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn only_an_exact_newer_stable_release_with_a_digest_qualifies() {
        let fixture = example();
        let parse_json = |v: &serde_json::Value| parse(&v.to_string(), "1.9.0");
        let release = parse_json(&fixture).unwrap().unwrap();
        assert_eq!(release.version, "1.12.0");
        assert!(parse(&fixture.to_string(), "1.12.0").unwrap().is_none());
        assert!(parse(&fixture.to_string(), "2.0.0").unwrap().is_none());
        assert!(
            parse(&fixture.to_string(), "1.12.0-rc.1")
                .unwrap()
                .is_some()
        );
        assert!(
            parse(&fixture.to_string(), "1.13.0-rc.1")
                .unwrap()
                .is_none()
        );
        for bad in [
            "01.0.0",
            "+1.0.0",
            "1.0.",
            "1.1.2-rc.+3",
            "65536.0.0",
            "v1.0.0",
            "1.0.0+test",
            "1.0.0-rc.0",
            "1.0.0-rc.02",
            "1.0.0-rc.2.3",
            "1.0.0-beta.1",
            "1.0.0-rc.1 ",
        ] {
            assert_eq!(stable_is_newer("1.12.0", bad), Err(Problem::Invalid));
        }
        assert_eq!(
            stable_is_newer("1.12.0-rc.1", "1.10.0"),
            Err(Problem::Invalid)
        );
        for (key, value) in [
            ("tag_name", "v1.12.0-beta".into()),
            ("prerelease", true.into()),
            ("draft", true.into()),
        ] {
            let mut changed = fixture.clone();
            changed[key] = value;
            assert!(parse_json(&changed).is_err());
        }
        for (key, value) in [
            ("size", 0.into()),
            ("size", (LIMIT + 1).into()),
            ("digest", serde_json::Value::Null),
            ("digest", "sha256:000".into()),
            ("name", "other.exe".into()),
            (
                "browser_download_url",
                "https://github.com/another/release".into(),
            ),
        ] {
            let mut changed = fixture.clone();
            changed["assets"][0][key] = value;
            assert!(parse_json(&changed).is_err());
        }
        let mut bytes = Vec::new();
        assert_eq!(transfer(&b"abc"[..], &mut bytes, &release, &|_| {}), Ok(()));
        assert_eq!(bytes, b"abc");
        for input in [&b"ab"[..], &b"abd"[..], &b"abcd"[..]] {
            assert_eq!(
                transfer(input, io::sink(), &release, &|_| {}),
                Err(Problem::Integrity)
            );
        }
    }

    #[test]
    fn lane_d3_windows_37_startup_cleanup_only_removes_generated_downloads() {
        let dir = std::env::temp_dir().join(format!(
            "lc-only-owned-{}-{}",
            std::process::id(),
            crate::model::watchlist::new_id()
        ));
        fs::create_dir(&dir).unwrap();
        let now = SystemTime::now();
        let names = [
            "Local-Charts-Setup-1.10.6-abcdef012345.exe",
            "update-4242-1798672345678.part",
            "Local-Charts-Setup-1.10.6-backup.exe",
            "update-photos.part",
            "other.txt",
        ];
        for name in names {
            let path = dir.join(name);
            let file = File::options()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            file.set_modified(now - STALE_PART - Duration::from_secs(60))
                .unwrap();
        }
        cleanup_stale_in(&dir, "1.10.8", now);
        let present = names.map(|name| dir.join(name).exists());
        for name in names {
            if dir.join(name).exists() {
                fs::remove_file(dir.join(name)).unwrap();
            }
        }
        fs::remove_dir(dir).unwrap();
        assert_eq!(
            present,
            [false, false, true, true, true],
            "deleted a file outside the generated update names"
        );
    }

    #[test]
    fn cleanup_stale_removes_old_installers_and_stale_parts() {
        let dir = std::env::temp_dir().join(format!(
            "local-charts-updates-cleanup-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old_exe = dir.join("Local-Charts-Setup-1.10.5-abcdef012345.exe");
        let same_exe = dir.join("Local-Charts-Setup-1.10.6-abcdef012345.exe");
        let newer_exe = dir.join("Local-Charts-Setup-1.11.0-abcdef012345.exe");
        let fresh_part = dir.join("update-1-100.part");
        let stale_part = dir.join("update-2-100.part");
        for path in [&old_exe, &same_exe, &newer_exe, &fresh_part, &stale_part] {
            fs::write(path, b"x").unwrap();
        }
        let now = SystemTime::now();
        File::options()
            .write(true)
            .open(&stale_part)
            .unwrap()
            .set_modified(now - STALE_PART - Duration::from_secs(60))
            .unwrap();
        cleanup_stale_in(&dir, "1.10.6", now);
        assert!(!old_exe.exists());
        assert!(!same_exe.exists());
        assert!(newer_exe.exists());
        assert!(!stale_part.exists());
        assert!(fresh_part.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_if_unlocked_treats_sharing_violation_and_permission_denied_as_busy() {
        assert!(is_busy_lock_error(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
        #[cfg(windows)]
        assert!(is_busy_lock_error(&io::Error::from_raw_os_error(32)));
        assert!(!is_busy_lock_error(&io::Error::from(
            io::ErrorKind::InvalidData
        )));
    }

    #[test]
    fn prepare_in_falls_through_to_download_when_existing_file_is_exclusively_locked() {
        let release = parse(&example().to_string(), "1.0.0").unwrap().unwrap();
        let root = std::env::temp_dir().join(format!(
            "lc-update-locked-reuse-{}-{}",
            std::process::id(),
            crate::clock::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!(
            "Local-Charts-Setup-{}-{}.exe",
            release.version,
            &release.digest[..12]
        ));
        fs::write(&path, b"xyz").unwrap();
        let exclusive = File::options().read(true).write(true).open(&path).unwrap();
        exclusive.try_lock().unwrap();
        let mut held = Some(exclusive);
        let installer = prepare_in(&root, release.clone(), |r, file| {
            // The transient exclusive lock releases while the fresh download runs.
            drop(held.take());
            transfer(&b"abc"[..], file, r, &|_| {})
        })
        .expect("transient exclusive lock on corrupt cache file must fall through to download");
        assert_eq!(verify(&installer.path, &release), Ok(()));
        drop(installer);
        let _ = fs::remove_dir_all(&root);
    }
}
