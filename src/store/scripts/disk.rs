//! Every change the library makes to the disk goes through here, and every reading of it, one function
//! for each step that can fail by itself, so a test can stop an operation at any of them.

use serde::Serialize;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Asked before each step.
fn step() -> io::Result<()> {
    #[cfg(test)]
    faults::step()?;
    Ok(())
}

pub(super) fn read(path: &Path) -> io::Result<Vec<u8>> {
    #[cfg(test)]
    if path.exists() {
        step()?;
    }
    fs::read(path)
}

/// What is in a folder: all of it, or an error.
pub(super) fn list(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
    #[cfg(test)]
    if path.exists() {
        step()?;
    }
    fs::read_dir(path)?.collect()
}

pub(super) fn create_dir_all(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    step()?;
    fs::create_dir_all(path)
}

/// Makes an empty file where there is none.
pub(super) fn claim(path: &Path) -> io::Result<()> {
    step()?;
    fs::File::create_new(path).map(drop)
}

pub(super) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    step()?;
    fs::rename(from, to)
}

/// A file that is not there is removed already.
pub(super) fn remove_file(path: &Path) -> io::Result<()> {
    step()?;
    gone(fs::remove_file(path))
}

pub(super) fn remove_dir_all(path: &Path) -> io::Result<()> {
    step()?;
    gone(fs::remove_dir_all(path))
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Keeps a copy of a file that is about to be replaced without having been understood.
pub(super) fn set_aside(path: &Path) {
    let mut copy = path.as_os_str().to_owned();
    copy.push(".damaged");
    if fs::metadata(path).is_ok_and(|file| file.len() > 0) && step().is_ok() {
        let _ = fs::copy(path, copy);
    }
}

/// Writes beside `path` and moves over it. Each write has a temporary file of its own: libraries
/// are opened more than once (a frame's, an import's on a worker), over the same folder. With
/// `flush` the bytes are on the disk before they replace the old file, which a power cut could
/// otherwise leave empty.
pub(super) fn write(path: &Path, bytes: &[u8], flush: bool) -> io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = PathBuf::from(temporary);
    let written = step()
        .and_then(|()| fs::File::create(&temporary))
        .and_then(|mut file| {
            step().inspect_err(|_| {
                // A full disk takes a part.
                let _ = file.write_all(&bytes[..bytes.len() / 2]);
            })?;
            file.write_all(bytes)?;
            if flush {
                step()?;
                file.sync_all()?;
            }
            Ok(())
        })
        .and_then(|()| rename(&temporary, path));
    written.inspect_err(|_| {
        let _ = remove_file(&temporary);
    })
}

pub(super) fn write_json<T: Serialize>(value: &T, path: &Path, flush: bool) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    write(path, &bytes, flush)
}

/// Makes a chosen step of this thread fail.
#[cfg(test)]
pub(super) mod faults {
    use std::cell::Cell;
    use std::io;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Fault {
        /// Only the step itself: a file in use for a moment.
        Once,
        /// And all after it: the app was ended there.
        Stop,
    }

    thread_local! {
        static TAKEN: Cell<usize> = const { Cell::new(0) };
        static PLAN: Cell<Option<(usize, Fault)>> = const { Cell::new(None) };
    }

    pub(super) fn step() -> io::Result<()> {
        let taken = TAKEN.get();
        TAKEN.set(taken + 1);
        match PLAN.get() {
            Some((at, fault)) if taken == at || (fault == Fault::Stop && taken > at) => {
                Err(io::Error::other(format!("step {at} fails")))
            }
            _ => Ok(()),
        }
    }

    /// Runs `work` with its step number `at` failing. Also answers whether it got that far.
    pub fn during<T>(at: usize, fault: Fault, work: impl FnOnce() -> T) -> (T, bool) {
        TAKEN.set(0);
        PLAN.set(Some((at, fault)));
        let answer = work();
        PLAN.set(None);
        (answer, TAKEN.get() > at)
    }
}
