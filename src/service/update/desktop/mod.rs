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
};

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
pub fn prepare(release: Release, progress: &dyn Fn(u64)) -> Result<Installer, Problem> {
    let folder = crate::paths::cache_dir()
        .ok_or(Problem::Disk)?
        .join("Updates");
    prepare_in(&folder, release, |release, file| {
        download::stream(&release.url(), release.size, |reader| {
            Ok(transfer(reader, file, release, progress))
        })
        .map_err(|_| Problem::Offline)?
    })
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
        Ok(meta) if meta.is_file() => match verify(&path, &release) {
            Ok(()) => return Ok(Installer { release, path }),
            Err(Problem::Integrity) => {}
            Err(problem) => return Err(problem),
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
    let result =
        fetch(&release, &mut file).and_then(|()| file.sync_all().map_err(|_| Problem::Disk));
    drop(file);
    let result = result.and_then(|()| fs::rename(&temporary, &path).map_err(|_| Problem::Disk));
    if let Err(problem) = result {
        let _ = fs::remove_file(&temporary);
        return Err(problem);
    }
    Ok(Installer { release, path })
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
        // Install silently with no setup window, never reboot the PC or close another app.
        cmd.args([
            "/SP-",
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/NOCLOSEAPPLICATIONS",
        ]);
        if restart {
            cmd.arg("/LOCALCHARTSRESTART=1");
        }
        cmd.spawn().map_err(|_| Problem::Disk)?;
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
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
        let staged = prepare(next, &|_| {}).expect("verified setup download");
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
}
