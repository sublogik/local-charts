//! Secret storage on Windows, behind the same `platform::{read, exists, write, delete}` calls the
//! macOS Keychain and the Linux Secret Service answer: one Credential Manager "generic" credential
//! per item (`CredWriteW` / `CredReadW` / `CredDeleteW`).
//!
//! Credential Manager encrypts the blob with the signed-in user's DPAPI master key. Windows
//! normally lets only that user, on this computer, decrypt it (Microsoft documents an exception: a
//! roaming profile lets the same user decrypt on another computer). It is stored with
//! `CRED_PERSIST_LOCAL_MACHINE`: it survives a restart and a log-off, and Credential Manager does
//! not roam it with a domain profile. The user can see and remove the entries in Control Panel > Credential Manager >
//! Windows Credentials, under the target name `<service>/<account>`.
//!
//! What this does not give: a separate unlock step or a per-application ACL. Any process running
//! as the same user can read the items, as on the macOS Keychain without an access group. The
//! guarantee is that a secret is never in the SQLite file, a backup of it, or iCloud Sync, and is
//! not readable from another account or from the disk of a powered-off machine.
//!
//! The blob is the secret's UTF-8 bytes, without a terminator. (UTF-16, which the Credential
//! Manager window would display, halves the room: a webhook secret may be 2048 characters, and a
//! credential holds at most [`MAX_BLOB_BYTES`] bytes.) The window therefore shows the blob as
//! unreadable text; the entry is for seeing that it exists and removing it. A secret that would
//! not fit (over 2560 bytes, which only a long non-ASCII webhook secret reaches) is refused with an
//! error the Settings page shows, never truncated.
//!
//! Credential Manager never prompts, so there is no worker thread and no timeout. Calls go to a
//! local service, though, and the webhook list asks `exists` once per row every frame, so `exists`
//! is answered from a cache that this module's own writes keep current and that expires after
//! [`EXISTS_TTL`] (an item removed in the Credential Manager window shows up as gone then).
//!
//! Buffers that held a secret are overwritten before they are freed. That is best effort: the
//! caller's own `String` is not ours to wipe. Under `DEGENVIEW_NO_KEYCHAIN` the callers never reach
//! this module (`keychain::webhook_secrets::is_disabled`).
//!
//! The Keychain's access groups do not exist here, so `Scope::shared_group` is ignored: an item is
//! identified by its service and account alone.
//!
//! Only the Win32 calls are Windows-specific. The name, the encoding, the size limit and the
//! cache are plain Rust and are tested on every platform.

// Off Windows nothing but the tests reaches the helpers.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::service::webhook::delivery::SecretStoreError;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The most bytes Credential Manager keeps in one credential (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
const MAX_BLOB_BYTES: usize = 2560;
/// The longest target name a generic credential may have (`CRED_MAX_GENERIC_TARGET_NAME_LENGTH`),
/// in UTF-16 units.
const MAX_TARGET_UNITS: usize = 32767;
/// Shown as the credential's user name in the Credential Manager window.
const USER_NAME: &str = if crate::build_info::LOCAL_CHARTS {
    crate::build_info::NAME
} else {
    "degenview"
};
/// How long `exists` believes its last answer.
const EXISTS_TTL: Duration = Duration::from_secs(30);

// MARK: Pure helpers

/// The credential's target name, or `None` when it cannot be one (empty parts, a NUL, too long).
fn target_name(service: &str, account: &str) -> Option<String> {
    if service.is_empty() || account.is_empty() {
        return None;
    }
    let name = format!("{service}/{account}");
    if name.contains('\0') || name.encode_utf16().count() > MAX_TARGET_UNITS {
        return None;
    }
    Some(name)
}

/// `text` as a NUL-terminated UTF-16 string for the `...W` calls.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Tombstone target name recorded when a migrated `LocalCharts.*` credential is deleted while an
/// upstream `es.nico.degenview` profile exists, so legacy migration does not resurrect it.
fn tombstone_name(service: &str, account: &str) -> Option<String> {
    target_name(service, &format!("{account}.removed"))
}

enum Fetched {
    Found(Wiped),
    Missing,
    Failed,
}

trait CredentialBackend {
    fn fetch(&self, target: &[u16]) -> Fetched;
    fn store(&self, target: &[u16], user: &[u16], blob: &mut Wiped) -> Result<(), u32>;
    fn remove(&self, target: &[u16]) -> Result<(), u32>;
}

/// Bytes that are overwritten with zeros when dropped.
pub(crate) struct Wiped(pub(crate) Vec<u8>);

impl std::fmt::Debug for Wiped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Wiped({} bytes)", self.0.len())
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Zeroes `bytes` in a way the optimizer may not remove as a dead store.
pub(crate) fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// The credential blob for `secret`: its UTF-8 bytes. Refuses what would not fit.
fn encode_blob(secret: &str) -> Result<Wiped, SecretStoreError> {
    if secret.len() > MAX_BLOB_BYTES {
        return Err(SecretStoreError(format!(
            "Windows Credential Manager stores at most {MAX_BLOB_BYTES} bytes per item"
        )));
    }
    Ok(Wiped(secret.as_bytes().to_vec()))
}

/// The secret in a credential blob, or `None` when it is not UTF-8 (an entry another program
/// wrote under our name).
fn decode_blob(bytes: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

/// What `exists` last learned about each item, and when.
#[derive(Default)]
struct ExistsCache {
    known: Mutex<HashMap<String, (bool, Instant)>>,
}

impl ExistsCache {
    fn get(&self, target: &str, now: Instant) -> Option<bool> {
        let known = self.known.lock().ok()?;
        let (found, at) = known.get(target)?;
        (now.saturating_duration_since(*at) < EXISTS_TTL).then_some(*found)
    }

    fn set(&self, target: &str, found: bool, now: Instant) {
        if let Ok(mut known) = self.known.lock() {
            known.insert(target.to_owned(), (found, now));
        }
    }

    fn forget(&self, target: &str) {
        if let Ok(mut known) = self.known.lock() {
            known.remove(target);
        }
    }
}

// MARK: Win32

#[cfg(windows)]
mod os {
    use super::{Fetched, Wiped};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };

    /// Reads the credential `target` (NUL-terminated UTF-16).
    pub fn fetch(target: &[u16]) -> Fetched {
        let mut credential: *mut CREDENTIALW = null_mut();
        // SAFETY: `target` is NUL-terminated and outlives the call; `credential` receives a
        // buffer that `CredFree` releases.
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if ok == 0 || credential.is_null() {
            // SAFETY: no other Win32 call ran since the failure.
            let code = unsafe { GetLastError() };
            return if code == ERROR_NOT_FOUND {
                Fetched::Missing
            } else {
                Fetched::Failed
            };
        }
        // SAFETY: the call succeeded, so `credential` points at a valid `CREDENTIALW` whose blob
        // holds `CredentialBlobSize` bytes, until `CredFree`.
        let blob = unsafe {
            let credential_ref = &*credential;
            let size = credential_ref.CredentialBlobSize as usize;
            if credential_ref.CredentialBlob.is_null() || size == 0 {
                Vec::new()
            } else {
                let copy = std::slice::from_raw_parts(credential_ref.CredentialBlob, size).to_vec();
                // The system's copy is not ours after `CredFree`; clear it first.
                std::ptr::write_bytes(credential_ref.CredentialBlob, 0, size);
                copy
            }
        };
        // SAFETY: `credential` came from `CredReadW` and is freed once.
        unsafe { CredFree(credential as *const std::ffi::c_void) };
        Fetched::Found(Wiped(blob))
    }

    /// Creates or replaces the credential `target` with `blob`.
    pub fn store(target: &[u16], user: &[u16], blob: &mut Wiped) -> Result<(), u32> {
        let mut target = target.to_vec();
        let mut user = user.to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: blob.0.len() as u32,
            CredentialBlob: if blob.0.is_empty() {
                null_mut()
            } else {
                blob.0.as_mut_ptr()
            },
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: `credential` and the buffers it points to are valid for the call; the system
        // copies what it keeps.
        let ok = unsafe { CredWriteW(&credential, 0) };
        if ok == 0 {
            // SAFETY: no other Win32 call ran since the failure.
            Err(unsafe { GetLastError() })
        } else {
            Ok(())
        }
    }

    /// Deletes the credential `target`; a missing one counts as deleted.
    pub fn remove(target: &[u16]) -> Result<(), u32> {
        // SAFETY: `target` is NUL-terminated and outlives the call.
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok != 0 {
            return Ok(());
        }
        // SAFETY: no other Win32 call ran since the failure.
        let code = unsafe { GetLastError() };
        if code == ERROR_NOT_FOUND {
            Ok(())
        } else {
            Err(code)
        }
    }
}

// MARK: The platform seam

/// Maps a `LocalCharts.*` Windows Credential Manager service name to its pre-1.4.0 legacy target
/// so upgrades migrate saved credentials transparently without prompting or losing keys.
fn legacy_service(service: &str) -> Option<&'static str> {
    match service {
        "LocalCharts.Oanda" => Some("es.nico.degenview.oanda"),
        "LocalCharts.CoinMarketCap" => Some("es.nico.degenview.coinmarketcap"),
        "LocalCharts.Tiingo" => Some("es.nico.degenview.tiingo"),
        "LocalCharts.BitpandaData" => Some("es.nico.degenview.bitpanda-data"),
        "LocalCharts.TwelveData" => Some("es.nico.degenview.twelvedata"),
        "LocalCharts.AI" => Some("es.nico.degenview.ai"),
        "LocalCharts.Broker" => Some("es.nico.degenview.broker"),
        "LocalCharts.Data" => Some("es.nico.degenview.data"),
        "LocalCharts.MCP" => Some("es.nico.degenview.mcp"),
        "LocalCharts.Network" => Some("es.nico.degenview.network"),
        "LocalCharts.Snapshots" => Some("es.nico.degenview.snapshots"),
        "LocalCharts.Webhook" => Some("es.nico.degenview.webhook"),
        _ => None,
    }
}

/// Whether an upstream `es.nico.degenview` profile directory exists under `APPDATA` or
/// `LOCALAPPDATA`. When it does, legacy credentials belong to that install too and must not be
/// deleted by migration or uninstall.
fn has_degenview_profile(
    appdata: Option<&std::ffi::OsStr>,
    localappdata: Option<&std::ffi::OsStr>,
) -> bool {
    appdata
        .into_iter()
        .chain(localappdata)
        .filter(|base| !base.is_empty())
        .any(|base| {
            std::path::Path::new(base)
                .join("es.nico.degenview")
                .is_dir()
        })
}

fn migrate_legacy(
    secret: Option<String>,
    write_new: impl FnOnce(&str) -> Result<(), SecretStoreError>,
    remove_legacy: impl FnOnce() -> Result<(), u32>,
) -> (Option<String>, bool) {
    let Some(value) = secret else {
        return (None, false);
    };
    let migrated = write_new(&value).is_ok();
    if migrated {
        let _ = remove_legacy();
    }
    (Some(value), migrated)
}

struct Store<B: CredentialBackend, F: Fn() -> bool> {
    backend: B,
    cache: ExistsCache,
    keep_legacy: F,
}

impl<B: CredentialBackend, F: Fn() -> bool> Store<B, F> {
    fn new(backend: B, keep_legacy: F) -> Self {
        Self {
            backend,
            cache: ExistsCache::default(),
            keep_legacy,
        }
    }

    fn read(
        &self,
        scope: crate::service::keychain::webhook_secrets::Scope,
        account: &str,
    ) -> Option<String> {
        let name = target_name(scope.service, account)?;
        match self.backend.fetch(&wide(&name)) {
            Fetched::Found(blob) => {
                self.cache.set(&name, true, Instant::now());
                decode_blob(&blob.0)
            }
            Fetched::Missing => {
                if let Some(legacy) = legacy_service(scope.service) {
                    if let Some(tombstone) = tombstone_name(scope.service, account) {
                        match self.backend.fetch(&wide(&tombstone)) {
                            Fetched::Found(_) => {
                                self.cache.set(&name, false, Instant::now());
                                return None;
                            }
                            Fetched::Failed => return None,
                            Fetched::Missing => {}
                        }
                    }
                    if let Some(old_name) = target_name(legacy, account) {
                        match self.backend.fetch(&wide(&old_name)) {
                            Fetched::Found(blob) => {
                                let (value, migrated) = migrate_legacy(
                                    decode_blob(&blob.0),
                                    |secret| self.write(scope, account, secret),
                                    || Ok(()),
                                );
                                if migrated {
                                    self.cache.set(&name, true, Instant::now());
                                }
                                return value;
                            }
                            Fetched::Failed => return None,
                            Fetched::Missing => {}
                        }
                    }
                }
                self.cache.set(&name, false, Instant::now());
                None
            }
            Fetched::Failed => None,
        }
    }

    fn exists(
        &self,
        scope: crate::service::keychain::webhook_secrets::Scope,
        account: &str,
    ) -> bool {
        let Some(name) = target_name(scope.service, account) else {
            return false;
        };
        let now = Instant::now();
        if let Some(found) = self.cache.get(&name, now) {
            return found;
        }
        match self.backend.fetch(&wide(&name)) {
            Fetched::Found(_) => {
                self.cache.set(&name, true, now);
                true
            }
            Fetched::Missing => {
                if let Some(legacy) = legacy_service(scope.service) {
                    if let Some(tombstone) = tombstone_name(scope.service, account) {
                        match self.backend.fetch(&wide(&tombstone)) {
                            Fetched::Found(_) => {
                                self.cache.set(&name, false, now);
                                return false;
                            }
                            Fetched::Failed => return false,
                            Fetched::Missing => {}
                        }
                    }
                    if let Some(old_name) = target_name(legacy, account) {
                        match self.backend.fetch(&wide(&old_name)) {
                            Fetched::Found(_) => {
                                self.cache.set(&name, true, now);
                                return true;
                            }
                            Fetched::Failed => return false,
                            Fetched::Missing => {}
                        }
                    }
                }
                self.cache.set(&name, false, now);
                false
            }
            // Not knowing is not an answer worth keeping.
            Fetched::Failed => false,
        }
    }

    fn write(
        &self,
        scope: crate::service::keychain::webhook_secrets::Scope,
        account: &str,
        secret: &str,
    ) -> Result<(), SecretStoreError> {
        let name = target_name(scope.service, account)
            .ok_or_else(|| SecretStoreError("invalid Credential Manager item name".to_owned()))?;
        let mut blob = encode_blob(secret)?;
        if let Err(code) = self
            .backend
            .store(&wide(&name), &wide(USER_NAME), &mut blob)
        {
            self.cache.forget(&name);
            return Err(SecretStoreError(format!(
                "Windows Credential Manager error {code}"
            )));
        }
        let cleanup_result = if let Some(legacy) = legacy_service(scope.service) {
            let removed_tomb = match tombstone_name(scope.service, account) {
                Some(tombstone) => self.backend.remove(&wide(&tombstone)),
                None => Ok(()),
            };
            let removed_old = if !(self.keep_legacy)()
                && let Some(old_name) = target_name(legacy, account)
            {
                self.backend.remove(&wide(&old_name))
            } else {
                Ok(())
            };
            removed_tomb.and(removed_old)
        } else {
            Ok(())
        };
        match cleanup_result {
            Ok(()) => {
                self.cache.set(&name, true, Instant::now());
                Ok(())
            }
            Err(code) => {
                self.cache.forget(&name);
                Err(SecretStoreError(format!(
                    "Windows Credential Manager error {code}"
                )))
            }
        }
    }

    fn delete(
        &self,
        scope: crate::service::keychain::webhook_secrets::Scope,
        account: &str,
    ) -> Result<(), SecretStoreError> {
        let Some(name) = target_name(scope.service, account) else {
            return Err(SecretStoreError(
                "That credential name cannot be used on Windows.".to_owned(),
            ));
        };
        if let Some(legacy) = legacy_service(scope.service) {
            if (self.keep_legacy)() {
                let Some(tombstone) = tombstone_name(scope.service, account) else {
                    self.cache.forget(&name);
                    return Err(SecretStoreError(
                        "That credential name cannot be used on Windows.".to_owned(),
                    ));
                };
                // Record the tombstone before removing our own entry so a concurrent reader,
                // an interrupted delete, or a later save in the other edition cannot resurrect
                // or switch to the legacy credential.
                let mut marker = Wiped(vec![1]);
                if let Err(code) =
                    self.backend
                        .store(&wide(&tombstone), &wide(USER_NAME), &mut marker)
                {
                    self.cache.forget(&name);
                    return Err(SecretStoreError(format!(
                        "Windows Credential Manager error {code}"
                    )));
                }
                if let Err(code) = self.backend.remove(&wide(&name)) {
                    self.cache.forget(&name);
                    return Err(SecretStoreError(format!(
                        "Windows Credential Manager error {code}"
                    )));
                }
                self.cache.set(&name, false, Instant::now());
                return Ok(());
            }
            if let Some(old_name) = target_name(legacy, account)
                && let Err(code) = self.backend.remove(&wide(&old_name))
            {
                self.cache.forget(&name);
                return Err(SecretStoreError(format!(
                    "Windows Credential Manager error {code}"
                )));
            }
            if let Err(code) = self.backend.remove(&wide(&name)) {
                self.cache.forget(&name);
                return Err(SecretStoreError(format!(
                    "Windows Credential Manager error {code}"
                )));
            }
            if let Some(tombstone) = tombstone_name(scope.service, account)
                && let Err(code) = self.backend.remove(&wide(&tombstone))
            {
                self.cache.forget(&name);
                return Err(SecretStoreError(format!(
                    "Windows Credential Manager error {code}"
                )));
            }
            self.cache.set(&name, false, Instant::now());
            return Ok(());
        }
        match self.backend.remove(&wide(&name)) {
            Ok(()) => {
                self.cache.set(&name, false, Instant::now());
                Ok(())
            }
            Err(code) => {
                self.cache.forget(&name);
                Err(SecretStoreError(format!(
                    "Windows Credential Manager error {code}"
                )))
            }
        }
    }
}

#[cfg(windows)]
mod seam {
    use super::*;
    use crate::service::keychain::webhook_secrets::Scope;
    use std::sync::OnceLock;

    struct Win32Backend;

    impl CredentialBackend for Win32Backend {
        fn fetch(&self, target: &[u16]) -> Fetched {
            os::fetch(target)
        }

        fn store(&self, target: &[u16], user: &[u16], blob: &mut Wiped) -> Result<(), u32> {
            os::store(target, user, blob)
        }

        fn remove(&self, target: &[u16]) -> Result<(), u32> {
            os::remove(target)
        }
    }

    fn store() -> &'static Store<Win32Backend, fn() -> bool> {
        static STORE: OnceLock<Store<Win32Backend, fn() -> bool>> = OnceLock::new();
        STORE.get_or_init(|| {
            Store::new(Win32Backend, || {
                has_degenview_profile(
                    std::env::var_os("APPDATA").as_deref(),
                    std::env::var_os("LOCALAPPDATA").as_deref(),
                )
            })
        })
    }

    pub fn read(scope: Scope, account: &str) -> Option<String> {
        store().read(scope, account)
    }

    pub fn exists(scope: Scope, account: &str) -> bool {
        store().exists(scope, account)
    }

    pub fn write(scope: Scope, account: &str, secret: &str) -> Result<(), SecretStoreError> {
        store().write(scope, account, secret)
    }

    pub fn delete(scope: Scope, account: &str) -> Result<(), SecretStoreError> {
        store().delete(scope, account)
    }
}

#[cfg(windows)]
pub use seam::{delete, exists, read, write};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_d3_windows_16_read_during_remove_cannot_undo_successful_remove() {
        use crate::service::keychain::webhook_secrets::Scope;
        let scope = Scope {
            service: "LocalCharts.TwelveData",
            shared_group: false,
        };
        let account = "api-key-v1";

        // A second Local Charts instance reads between the first one's platform calls.
        // No threads, shared test fixtures or OS credential calls are used.
        struct ReadAfterLocalRemoval {
            backend: MemoryBackend,
            scope: Scope,
            account: &'static str,
        }
        impl CredentialBackend for ReadAfterLocalRemoval {
            fn fetch(&self, target: &[u16]) -> Fetched {
                self.backend.fetch(target)
            }
            fn store(&self, target: &[u16], user: &[u16], value: &mut Wiped) -> Result<(), u32> {
                self.backend.store(target, user, value)
            }
            fn remove(&self, target: &[u16]) -> Result<(), u32> {
                self.backend.remove(target)?;
                if target == wide("LocalCharts.TwelveData/api-key-v1").as_slice() {
                    let second = Store::new(self.backend.clone(), || true);
                    let _ = second.read(self.scope, self.account);
                }
                Ok(())
            }
        }

        let backend = MemoryBackend::default();
        let old = wide("es.nico.degenview.twelvedata/api-key-v1");
        backend
            .state
            .lock()
            .unwrap()
            .entries
            .insert(old.clone(), b"other-test".to_vec());
        let wrapped = ReadAfterLocalRemoval {
            backend: backend.clone(),
            scope,
            account,
        };
        let first = Store::new(wrapped, || true);
        first.write(scope, account, "local-test").unwrap();
        first.delete(scope, account).unwrap();

        let reopened = Store::new(backend.clone(), || true);
        assert!(
            reopened.read(scope, account).is_none(),
            "successful Remove was undone"
        );
        assert!(!reopened.exists(scope, account));
        assert!(backend.state.lock().unwrap().entries.contains_key(&old));
    }

    #[test]
    fn the_target_name_joins_service_and_account() {
        assert_eq!(
            target_name("es.nico.degenview.webhook", "endpoint-3").as_deref(),
            Some("es.nico.degenview.webhook/endpoint-3")
        );
    }

    #[test]
    fn legacy_service_maps_all_migrated_local_charts_targets() {
        assert_eq!(
            legacy_service("LocalCharts.Oanda"),
            Some("es.nico.degenview.oanda")
        );
        assert_eq!(
            legacy_service("LocalCharts.CoinMarketCap"),
            Some("es.nico.degenview.coinmarketcap")
        );
        assert_eq!(
            legacy_service("LocalCharts.Tiingo"),
            Some("es.nico.degenview.tiingo")
        );
        assert_eq!(
            legacy_service("LocalCharts.BitpandaData"),
            Some("es.nico.degenview.bitpanda-data")
        );
        assert_eq!(
            legacy_service("LocalCharts.TwelveData"),
            Some("es.nico.degenview.twelvedata")
        );
        assert_eq!(
            legacy_service("LocalCharts.AI"),
            Some("es.nico.degenview.ai")
        );
        assert_eq!(
            legacy_service("LocalCharts.Broker"),
            Some("es.nico.degenview.broker")
        );
        assert_eq!(
            legacy_service("LocalCharts.Data"),
            Some("es.nico.degenview.data")
        );
        assert_eq!(
            legacy_service("LocalCharts.MCP"),
            Some("es.nico.degenview.mcp")
        );
        assert_eq!(
            legacy_service("LocalCharts.Network"),
            Some("es.nico.degenview.network")
        );
        assert_eq!(
            legacy_service("LocalCharts.Snapshots"),
            Some("es.nico.degenview.snapshots")
        );
        assert_eq!(
            legacy_service("LocalCharts.Webhook"),
            Some("es.nico.degenview.webhook")
        );
        assert_eq!(legacy_service("LocalCharts.Unknown"), None);
    }

    #[test]
    fn a_target_name_that_cannot_be_one_is_refused() {
        assert_eq!(target_name("", "a"), None);
        assert_eq!(target_name("s", ""), None);
        assert_eq!(target_name("s", "a\0b"), None);
        assert_eq!(target_name("s", &"x".repeat(MAX_TARGET_UNITS)), None);
        assert!(target_name("s", &"x".repeat(MAX_TARGET_UNITS - 2)).is_some());
    }

    #[test]
    fn wide_strings_end_in_nul() {
        assert_eq!(wide("ab"), vec![b'a' as u16, b'b' as u16, 0]);
        assert_eq!(wide(""), vec![0]);
    }

    #[test]
    fn a_blob_round_trips_any_text() {
        for text in ["", "token", "s3cret ünï/😀", "日本語のキー"] {
            let blob = encode_blob(text).unwrap();
            assert_eq!(decode_blob(&blob.0).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_blob_is_the_utf8_bytes_without_a_terminator() {
        assert_eq!(encode_blob("Ab").unwrap().0, b"Ab".to_vec());
        assert_eq!(encode_blob("😀").unwrap().0.len(), 4);
    }

    #[test]
    fn a_webhook_secret_at_its_longest_fits() {
        use crate::model::webhook::policy::MAXIMUM_SECRET_LENGTH;
        assert!(encode_blob(&"k".repeat(MAXIMUM_SECRET_LENGTH)).is_ok());
    }

    #[test]
    fn a_secret_that_does_not_fit_is_refused_not_truncated() {
        assert!(encode_blob(&"k".repeat(MAX_BLOB_BYTES)).is_ok());
        let error = encode_blob(&"k".repeat(MAX_BLOB_BYTES + 1)).unwrap_err();
        assert!(error.0.contains("2560"));
        // The limit counts bytes, so a four-byte character counts four times.
        assert!(encode_blob(&"😀".repeat(MAX_BLOB_BYTES / 4)).is_ok());
        assert!(encode_blob(&"😀".repeat(MAX_BLOB_BYTES / 4 + 1)).is_err());
    }

    #[test]
    fn a_blob_that_is_not_text_reads_as_nothing() {
        assert_eq!(decode_blob(&[0xFF, 0xFE, 0x41]), None);
    }

    #[test]
    fn errors_never_contain_the_secret() {
        let error = encode_blob(&"hunter2".repeat(400)).unwrap_err();
        assert!(!error.0.contains("hunter2"));
    }

    #[test]
    fn wiped_bytes_are_zeroed_on_drop() {
        let mut bytes = vec![1u8, 2, 3];
        wipe(&mut bytes);
        assert_eq!(bytes, vec![0, 0, 0]);
    }

    #[test]
    fn the_exists_cache_expires_and_forgets() {
        let cache = ExistsCache::default();
        let start = Instant::now();
        assert_eq!(cache.get("a", start), None);
        cache.set("a", true, start);
        assert_eq!(cache.get("a", start), Some(true));
        assert_eq!(
            cache.get("a", start + EXISTS_TTL - Duration::from_secs(1)),
            Some(true)
        );
        assert_eq!(cache.get("a", start + EXISTS_TTL), None);
        cache.set("a", false, start);
        assert_eq!(cache.get("a", start), Some(false));
        cache.forget("a");
        assert_eq!(cache.get("a", start), None);
    }

    /// A round trip through the real Credential Manager. `is_disabled` does not apply here: this
    /// calls the store itself, with an account of its own that it removes again.
    #[cfg(windows)]
    #[test]
    fn credential_manager_round_trip() {
        use crate::service::keychain::webhook_secrets::Scope;

        struct Cleanup(Scope, String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = delete(self.0, &self.1);
            }
        }

        let scope = Scope {
            service: "es.nico.degenview.test",
            shared_group: false,
        };
        let account = format!("test-{}", std::process::id());
        let _cleanup = Cleanup(scope, account.clone());

        delete(scope, &account).unwrap();
        assert!(!exists(scope, &account));
        assert_eq!(read(scope, &account), None);

        write(scope, &account, "s3cret ünï/😀").unwrap();
        assert!(exists(scope, &account));
        assert_eq!(read(scope, &account).as_deref(), Some("s3cret ünï/😀"));

        write(scope, &account, "replaced").unwrap();
        assert_eq!(read(scope, &account).as_deref(), Some("replaced"));

        // The largest secret that fits.
        let longest = "k".repeat(MAX_BLOB_BYTES);
        write(scope, &account, &longest).unwrap();
        assert_eq!(read(scope, &account).as_deref(), Some(longest.as_str()));
        assert!(write(scope, &account, &(longest + "k")).is_err());
        // A refused write leaves the old value alone.
        assert_eq!(read(scope, &account).map(|v| v.len()), Some(MAX_BLOB_BYTES));

        delete(scope, &account).unwrap();
        assert!(!exists(scope, &account));
        assert_eq!(read(scope, &account), None);
        // Deleting what is not there is fine.
        delete(scope, &account).unwrap();
    }

    #[test]
    fn windows_uninstaller_removes_legacy_targets_for_every_removed_key() {
        let script = include_str!("../../../packaging/windows/local-charts.iss");
        let mut removed = Vec::new();
        for line in script.lines() {
            if let Some(rest) = line.split("RemoveKey('").nth(1)
                && let Some(target) = rest.split("')").next()
            {
                removed.push(target);
            }
        }
        assert!(!removed.is_empty());
        for target in &removed {
            if let Some((service, account)) = target.split_once('/')
                && !account.ends_with(".removed")
                && let Some(legacy) = legacy_service(service)
            {
                let old_target = format!("{legacy}/{account}");
                assert!(
                    removed.contains(&old_target.as_str()),
                    "missing RemoveKey for legacy target {old_target}"
                );
                let tombstone = format!("{target}.removed");
                assert!(
                    removed.contains(&tombstone.as_str()),
                    "missing RemoveKey for tombstone {tombstone}"
                );
            }
        }
    }

    #[derive(Clone, Default)]
    struct MemoryBackend {
        state: std::sync::Arc<Mutex<MemoryState>>,
    }

    #[derive(Default)]
    struct MemoryState {
        entries: HashMap<Vec<u16>, Vec<u8>>,
        fail_fetch: Option<Vec<u16>>,
        fail_store: Option<Vec<u16>>,
        removes: Vec<Vec<u16>>,
    }

    impl CredentialBackend for MemoryBackend {
        fn fetch(&self, target: &[u16]) -> Fetched {
            let state = self.state.lock().unwrap();
            if state.fail_fetch.as_deref() == Some(target) {
                return Fetched::Failed;
            }
            match state.entries.get(target) {
                Some(bytes) => Fetched::Found(Wiped(bytes.clone())),
                None => Fetched::Missing,
            }
        }

        fn store(&self, target: &[u16], _user: &[u16], blob: &mut Wiped) -> Result<(), u32> {
            let mut state = self.state.lock().unwrap();
            if state.fail_store.as_deref() == Some(target) {
                return Err(5);
            }
            state.entries.insert(target.to_vec(), blob.0.clone());
            Ok(())
        }

        fn remove(&self, target: &[u16]) -> Result<(), u32> {
            let mut state = self.state.lock().unwrap();
            state.removes.push(target.to_vec());
            state.entries.remove(target);
            Ok(())
        }
    }

    #[test]
    fn lane_d3_windows_16_explicit_remove_survives_a_later_other_edition_save() {
        use crate::service::keychain::webhook_secrets::Scope;
        let scope = Scope {
            service: "LocalCharts.TwelveData",
            shared_group: false,
        };
        let backend = MemoryBackend::default();
        let stock = Store::new(backend.clone(), || true);
        let account = "api-key-v1";
        stock.write(scope, account, "local-test").unwrap();
        stock.delete(scope, account).unwrap();
        assert!(!stock.exists(scope, account));

        // The other edition was present, but only configured this source after Remove.
        let other = wide("es.nico.degenview.twelvedata/api-key-v1");
        backend
            .state
            .lock()
            .unwrap()
            .entries
            .insert(other.clone(), b"other-test".to_vec());
        let reopened = Store::new(backend.clone(), || true);
        let advertised = reopened.exists(scope, account);
        assert!(
            reopened.read(scope, account).is_none(),
            "Remove was undone on reopen"
        );
        assert!(!advertised);
        assert!(backend.state.lock().unwrap().entries.contains_key(&other));
    }

    fn interrupted_remove_does_not_switch_edition(fail_marker: bool) {
        use crate::service::keychain::webhook_secrets::Scope;
        let scope = Scope {
            service: "LocalCharts.TwelveData",
            shared_group: false,
        };
        let backend = MemoryBackend::default();
        let stock = Store::new(backend.clone(), || true);
        let account = "api-key-v1";
        let other = wide("es.nico.degenview.twelvedata/api-key-v1");
        stock.write(scope, account, "local-test").unwrap();
        {
            let mut state = backend.state.lock().unwrap();
            state.entries.insert(other.clone(), b"other-test".to_vec());
            if fail_marker {
                state.fail_store = Some(wide("LocalCharts.TwelveData/api-key-v1.removed"));
            } else {
                state.fail_fetch = Some(other.clone());
            }
        }
        let removed = stock.delete(scope, account).is_ok();
        {
            let mut state = backend.state.lock().unwrap();
            state.fail_store = None;
            state.fail_fetch = None;
        }
        let reopened = Store::new(backend.clone(), || true);
        // A successful Remove means no configuration. If it fails, keep the prior choice.
        let expected = if removed { None } else { Some("local-test") };
        assert_eq!(reopened.read(scope, account).as_deref(), expected);
        assert!(backend.state.lock().unwrap().entries.contains_key(&other));
    }

    #[test]
    fn lane_d3_windows_16_failed_marker_write_does_not_select_another_edition() {
        interrupted_remove_does_not_switch_edition(true);
    }

    #[test]
    fn lane_d3_windows_16_failed_check_does_not_select_another_edition() {
        interrupted_remove_does_not_switch_edition(false);
    }

    #[test]
    fn deleted_legacy_credential_stays_deleted_next_to_degenview_across_reopen() {
        use crate::service::keychain::webhook_secrets::Scope;

        let scope = Scope {
            service: "LocalCharts.TwelveData",
            shared_group: false,
        };
        let account = "api-key-v1";
        let old_key = wide("es.nico.degenview.twelvedata/api-key-v1");
        let new_key = wide("LocalCharts.TwelveData/api-key-v1");
        let tombstone_key = wide("LocalCharts.TwelveData/api-key-v1.removed");

        let backend = MemoryBackend::default();
        backend
            .state
            .lock()
            .unwrap()
            .entries
            .insert(old_key.clone(), b"legacy-secret".to_vec());

        // First open migrates while leaving the DegenView key intact.
        let store = Store::new(backend.clone(), || true);
        assert_eq!(store.read(scope, account).as_deref(), Some("legacy-secret"));
        assert!(store.exists(scope, account));
        assert!(backend.state.lock().unwrap().entries.contains_key(&old_key));

        // Deleting removes LocalCharts.* and writes a tombstone, keeping DegenView's key.
        store.delete(scope, account).unwrap();
        assert!(!store.exists(scope, account));
        assert_eq!(store.read(scope, account), None);
        {
            let state = backend.state.lock().unwrap();
            assert!(state.entries.contains_key(&old_key));
            assert!(!state.entries.contains_key(&new_key));
            assert!(state.entries.contains_key(&tombstone_key));
        }

        // Reopening with a fresh cache must not resurrect the legacy credential.
        let reopened = Store::new(backend.clone(), || true);
        assert!(!reopened.exists(scope, account));
        assert_eq!(reopened.read(scope, account), None);

        // A failed fetch of the tombstone fails closed instead of migrating legacy.
        backend.state.lock().unwrap().fail_fetch = Some(tombstone_key.clone());
        let closed = Store::new(backend.clone(), || true);
        assert!(!closed.exists(scope, account));
        assert_eq!(closed.read(scope, account), None);
        backend.state.lock().unwrap().fail_fetch = None;

        // A failed write leaves the tombstone intact.
        backend.state.lock().unwrap().fail_store = Some(new_key.clone());
        assert!(reopened.write(scope, account, "fresh-secret").is_err());
        assert!(
            backend
                .state
                .lock()
                .unwrap()
                .entries
                .contains_key(&tombstone_key)
        );
        backend.state.lock().unwrap().fail_store = None;

        // Writing a new secret clears the tombstone and persists across reopen.
        reopened.write(scope, account, "fresh-secret").unwrap();
        {
            let state = backend.state.lock().unwrap();
            assert!(!state.entries.contains_key(&tombstone_key));
        }
        let reopened_after_write = Store::new(backend.clone(), || true);
        assert!(reopened_after_write.exists(scope, account));
        assert_eq!(
            reopened_after_write.read(scope, account).as_deref(),
            Some("fresh-secret")
        );

        // Deleting once DegenView is gone removes both keys and any tombstone.
        reopened_after_write.delete(scope, account).unwrap();
        assert!(
            backend
                .state
                .lock()
                .unwrap()
                .entries
                .contains_key(&tombstone_key)
        );
        let standalone = Store::new(backend.clone(), || false);
        standalone.delete(scope, account).unwrap();
        let state = backend.state.lock().unwrap();
        assert!(!state.entries.contains_key(&old_key));
        assert!(!state.entries.contains_key(&new_key));
        assert!(!state.entries.contains_key(&tombstone_key));
    }

    #[test]
    fn failed_legacy_fetch_is_not_cached_and_standalone_write_removes_legacy() {
        use crate::service::keychain::webhook_secrets::Scope;

        let scope = Scope {
            service: "LocalCharts.TwelveData",
            shared_group: false,
        };
        let account = "api-key-v1";
        let old_key = wide("es.nico.degenview.twelvedata/api-key-v1");
        let new_key = wide("LocalCharts.TwelveData/api-key-v1");

        let backend = MemoryBackend::default();
        backend
            .state
            .lock()
            .unwrap()
            .entries
            .insert(old_key.clone(), b"legacy-secret".to_vec());
        backend.state.lock().unwrap().fail_fetch = Some(old_key.clone());

        let store = Store::new(backend.clone(), || true);
        assert!(!store.exists(scope, account));
        assert_eq!(store.read(scope, account), None);
        backend.state.lock().unwrap().fail_fetch = None;
        assert!(
            store.exists(scope, account),
            "transient legacy fetch failure must not be cached as missing"
        );

        let standalone = Store::new(backend.clone(), || false);
        standalone.write(scope, account, "replacement").unwrap();
        {
            let state = backend.state.lock().unwrap();
            assert!(state.entries.contains_key(&new_key));
            assert!(
                !state.entries.contains_key(&old_key),
                "standalone write must drop superseded legacy entry"
            );
        }
        // Standalone migration via read() removes old_key once (not twice).
        backend.state.lock().unwrap().entries.remove(&new_key);
        backend
            .state
            .lock()
            .unwrap()
            .entries
            .insert(old_key.clone(), b"legacy-2".to_vec());
        backend.state.lock().unwrap().removes.clear();
        let migrating = Store::new(backend.clone(), || false);
        assert_eq!(migrating.read(scope, account).as_deref(), Some("legacy-2"));
        let old_removes = backend
            .state
            .lock()
            .unwrap()
            .removes
            .iter()
            .filter(|k| k.as_slice() == old_key.as_slice())
            .count();
        assert_eq!(
            old_removes, 1,
            "standalone migration must delete legacy entry only once"
        );
    }

    #[test]
    fn legacy_credential_is_deleted_only_after_migration_write_succeeds() {
        let mut deleted = false;
        let (value, migrated) = migrate_legacy(
            Some("secret".to_owned()),
            |_| Ok(()),
            || {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(
            (value.as_deref(), migrated, deleted),
            (Some("secret"), true, true)
        );

        let mut deleted = false;
        let (value, migrated) = migrate_legacy(
            Some("secret".to_owned()),
            |_| Err(SecretStoreError("failed".to_owned())),
            || {
                deleted = true;
                Ok(())
            },
        );
        assert_eq!(
            (value.as_deref(), migrated, deleted),
            (Some("secret"), false, false)
        );
    }

    #[test]
    fn degenview_profile_detection_checks_appdata_and_localappdata_directories() {
        let root = std::env::temp_dir().join(format!(
            "local-charts-degenview-profile-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let appdata = root.join("roaming");
        let local = root.join("local");
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        assert!(!has_degenview_profile(
            Some(appdata.as_os_str()),
            Some(local.as_os_str())
        ));
        assert!(!has_degenview_profile(
            Some(std::ffi::OsStr::new("")),
            Some(std::ffi::OsStr::new(""))
        ));
        std::fs::write(appdata.join("es.nico.degenview"), b"").unwrap();
        assert!(!has_degenview_profile(
            Some(appdata.as_os_str()),
            Some(local.as_os_str())
        ));
        assert!(!has_degenview_profile(
            Some(std::ffi::OsStr::new("")),
            Some(std::ffi::OsStr::new(""))
        ));
        std::fs::remove_file(appdata.join("es.nico.degenview")).unwrap();
        std::fs::create_dir(local.join("es.nico.degenview")).unwrap();
        assert!(has_degenview_profile(
            Some(appdata.as_os_str()),
            Some(local.as_os_str())
        ));
        std::fs::remove_dir(local.join("es.nico.degenview")).unwrap();
        std::fs::create_dir(appdata.join("es.nico.degenview")).unwrap();
        assert!(has_degenview_profile(
            Some(appdata.as_os_str()),
            Some(local.as_os_str())
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_uninstaller_removes_keys_even_when_profile_folder_cannot_be_deleted() {
        let script = include_str!("../../../packaging/windows/local-charts.iss");
        let after_deltree = script
            .split("DelTree(Dir, True, True, True);")
            .nth(1)
            .expect("DelTree step");
        let before_keys = after_deltree
            .split("RemoveKey(")
            .next()
            .expect("RemoveKey block");
        assert!(
            !before_keys.contains("if Complete then"),
            "RemoveKey calls must not be skipped when Complete is false:\n{before_keys}"
        );
    }
}
