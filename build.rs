#[cfg(windows)]
#[path = "src/service/update/windows_version.rs"]
mod windows_version;

fn main() {
    let version = include_str!("packaging/windows/VERSION").trim();
    println!("cargo:rerun-if-changed=packaging/windows/VERSION");
    println!("cargo:rerun-if-changed=src/service/update/windows_version.rs");
    #[cfg(windows)]
    let (parts, _) = windows_version::parse(version).expect("Windows version X.Y.Z or X.Y.Z-rc.N");
    println!("cargo:rustc-env=LOCAL_CHARTS_VERSION={version}");
    build_id();
    build_time();
    // Embed the app icon in the Windows executable (Explorer, taskbar, shortcuts).
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        let icon = if std::env::var_os("CARGO_FEATURE_PERSONAL_IBKR").is_some() {
            let packed = (u64::from(parts[0]) << 48)
                | (u64::from(parts[1]) << 32)
                | (u64::from(parts[2]) << 16);
            let edition = if std::env::var_os("CARGO_FEATURE_SHARE_DESKTOP").is_some() {
                "Provider selection at first launch"
            } else {
                "Personal Gateway layout"
            };
            resource
                .set("FileVersion", version)
                .set("ProductVersion", version)
                .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
                .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
                .set("Comments", edition)
                .set("ProductName", "Local Charts")
                .set("FileDescription", "Local Charts")
                .set("InternalName", "Local Charts")
                .set("OriginalFilename", "Local Charts.exe")
                .set("CompanyName", "Local Charts")
                .set(
                    "LegalCopyright",
                    "Based on DegenView. See LICENSE.md and the included source.",
                );
            "assets/brand/local-charts.ico"
        } else {
            "assets/brand/local-charts.ico"
        };
        println!("cargo:rerun-if-changed={icon}");
        resource
            .set_icon(icon)
            .compile()
            .expect("embed Windows icon");
    }
    // The main thread reads the user's scripts, whose nesting it follows on its stack. Windows gives
    // it 1 MB unless told; this is what macOS and Linux give theirs.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    swift_bridge();
}

/// Exposes `DEGENVIEW_BUILD_ID` to the crate: the short commit hash the build was made from, with
/// `-dirty` when the tree had uncommitted changes so a local build never claims to be a clean
/// commit. A release is built from its tag's commit, so every release gets its own id.
/// Debug builds are `dev` and do not look at git at all.
/// `DEGENVIEW_BUILD_ID` in the environment overrides it; with no git (a source tarball) it is
/// `unknown`. Informational only: Settings > About shows it.
fn build_id() {
    use std::process::Command;

    println!("cargo:rerun-if-env-changed=DEGENVIEW_BUILD_ID");
    // A debug build (`cargo run`, `cargo test`) is a development build: it says so instead of
    // naming a commit. Following the checked-out commit made every commit or branch switch re-run
    // this script and recompile the whole library (~2 min) before the next test run.
    if std::env::var("PROFILE").is_ok_and(|profile| profile != "release")
        && std::env::var_os("DEGENVIEW_BUILD_ID").is_none()
    {
        println!("cargo:rustc-env=DEGENVIEW_BUILD_ID=dev");
        return;
    }
    // A given id says what the build is, so no commit is followed either.
    if let Ok(id) = std::env::var("DEGENVIEW_BUILD_ID") {
        let id = id.trim();
        if !id.is_empty() && !id.contains(char::is_whitespace) {
            println!("cargo:rustc-env=DEGENVIEW_BUILD_ID={id}");
            return;
        }
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    // Rebuild when the checked-out commit changes. `--git-path` finds the right files in a linked
    // worktree, where `.git` is a file.
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git(&["rev-parse", "--git-path", &reference])
    {
        println!("cargo:rerun-if-changed={path}");
    }
    let id = git(&["rev-parse", "--short=9", "HEAD"])
        .filter(|hash| !hash.is_empty())
        .map(|hash| {
            // Untracked files (docs scratch, build output) do not change what was compiled.
            let dirty = git(&["status", "--porcelain", "--untracked-files=no"])
                .is_some_and(|status| !status.is_empty());
            if dirty { format!("{hash}-dirty") } else { hash }
        })
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=DEGENVIEW_BUILD_ID={id}");
}

/// Exposes `DEGENVIEW_BUILD_TIME_MS`: when the build ran, as epoch milliseconds, or
/// `SOURCE_DATE_EPOCH` (seconds) when a reproducible build sets it. Settings > About prefers the
/// executable's modification time, but a Flatpak installs every file with a modification time of
/// 1 Jan 1970, so it falls back to this when the file claims to be older than the build.
fn build_time() {
    use std::time::{SystemTime, UNIX_EPOCH};

    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let millis = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|seconds| seconds.trim().parse::<u64>().ok())
        .map(|seconds| seconds * 1_000)
        .or_else(|| {
            let since = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
            u64::try_from(since.as_millis()).ok()
        })
        .unwrap_or(0);
    println!("cargo:rustc-env=DEGENVIEW_BUILD_TIME_MS={millis}");
}

/// Compiles the CloudKit bridge (`native/swift`) into a static library and links it into the
/// `degenview` binary only: the background alert agent shares the library crate but not CloudKit.
///
/// Only with the `icloud` feature, and only when building *for* macOS. `cfg(target_os)` in a
/// build script describes the machine running the build, so the target is read from Cargo's
/// environment instead.
fn swift_bridge() {
    use std::path::PathBuf;
    use std::process::Command;

    println!("cargo:rerun-if-changed=native/swift");
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_ICLOUD");
    if std::env::var_os("CARGO_FEATURE_ICLOUD").is_none()
        || std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
    {
        return;
    }

    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        other => panic!("the iCloud bridge supports arm64 and x86_64 Macs, not {other:?}"),
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let library = out.join("libdvsync.a");
    let mut sources: Vec<PathBuf> = std::fs::read_dir("native/swift")
        .expect("native/swift")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "swift"))
        .collect();
    sources.sort();

    let status = Command::new("xcrun")
        .args([
            "swiftc",
            "-swift-version",
            "5",
            "-parse-as-library",
            "-O",
            "-wmo",
        ])
        .args(["-emit-library", "-static", "-module-name", "DVSync"])
        .args(["-target", &format!("{arch}-apple-macos14.0")])
        .arg("-o")
        .arg(&library)
        .args(&sources)
        .status()
        .expect("run xcrun swiftc (install the Xcode command line tools to build with iCloud)");
    assert!(status.success(), "compiling the Swift iCloud bridge failed");

    let sdk = Command::new("xcrun")
        .args(["--show-sdk-path"])
        .output()
        .expect("run xcrun --show-sdk-path");
    let sdk = String::from_utf8_lossy(&sdk.stdout).trim().to_string();

    let link = |arg: String| println!("cargo:rustc-link-arg-bin=degenview={arg}");
    link(format!("-L{}", out.display()));
    link("-ldvsync".into());
    // The Swift runtime ships with macOS; link against the SDK's stubs and find it at run time.
    link(format!("-L{sdk}/usr/lib/swift"));
    link("-Wl,-rpath,/usr/lib/swift".into());
    for framework in ["CloudKit", "CryptoKit", "Network", "Foundation"] {
        link("-framework".into());
        link(framework.into());
    }
}
