//! Windows has one opt-in per user. The exact quoted Run value is the
//! preference. A stale path, a missing file or a read error cannot opt in.

use super::background_service::NativeServiceStatus as Status;

pub(super) const AGENT: &str = "Local Charts Alerts.exe";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Request {
    Check,
    Launch,
    Enable,
    Disable,
}

pub(super) trait Startup {
    fn installed(&self) -> bool;
    fn enabled(&self) -> Result<bool, ()>;
    fn save(&self, enabled: bool) -> Result<(), ()>;
    fn launch(&self) -> Result<(), ()>;
}

pub(super) fn change(startup: &impl Startup, request: Request) -> Status {
    let Ok(enabled) = startup.enabled() else {
        return Status::Failed;
    };
    if request == Request::Disable {
        return if enabled && startup.save(false).is_err() {
            Status::Failed
        } else {
            Status::NotRegistered
        };
    }
    if !enabled && request != Request::Enable {
        return Status::NotRegistered;
    }
    if !startup.installed() {
        return Status::NotFound;
    }
    if !enabled && startup.save(true).is_err() {
        return Status::Failed;
    }
    if request != Request::Check && startup.launch().is_err() {
        if !enabled {
            let _ = startup.save(false);
        }
        return Status::Failed;
    }
    Status::Enabled
}

#[cfg(windows)]
pub(crate) mod native {
    use super::{AGENT, Request, Startup, Status, change};
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "LocalCharts.Alerts";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    struct Login(PathBuf);

    impl Login {
        fn command(&self) -> Vec<u16> {
            let quote = u16::from(b'"');
            [quote]
                .into_iter()
                .chain(self.0.as_os_str().encode_wide())
                .chain([quote, 0])
                .collect()
        }
    }

    impl Startup for Login {
        fn installed(&self) -> bool {
            self.0.is_file() && self.0.with_file_name("Local Charts.exe").is_file()
        }

        fn enabled(&self) -> Result<bool, ()> {
            let mut buffer = [0u16; 261];
            let mut bytes = std::mem::size_of_val(&buffer) as u32;
            // SAFETY: strings are NUL-terminated and the byte count is the
            // size of the live, aligned output buffer.
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    wide(RUN).as_ptr(),
                    wide(VALUE).as_ptr(),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            match result {
                ERROR_FILE_NOT_FOUND => Ok(false),
                ERROR_SUCCESS => {
                    Ok(buffer.get(..bytes as usize / 2) == Some(self.command().as_slice()))
                }
                _ => Err(()),
            }
        }

        fn save(&self, enabled: bool) -> Result<(), ()> {
            let key = wide(RUN);
            let value = wide(VALUE);
            let result = if enabled {
                let command = self.command();
                // Windows limits a Run command to 260 characters.
                if command.len() > 261 {
                    return Err(());
                }
                // SAFETY: terminated UTF-16 including the command's final NUL.
                unsafe {
                    RegSetKeyValueW(
                        HKEY_CURRENT_USER,
                        key.as_ptr(),
                        value.as_ptr(),
                        REG_SZ,
                        command.as_ptr().cast(),
                        (command.len() * 2) as u32,
                    )
                }
            } else {
                // SAFETY: both strings live for the call. Remove just our value.
                unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) }
            };
            if result == ERROR_SUCCESS || !enabled && result == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(())
            }
        }

        fn launch(&self) -> Result<(), ()> {
            std::process::Command::new(&self.0)
                .current_dir(self.0.parent().ok_or(())?)
                .spawn()
                .map(|_| ())
                .map_err(|_| ())
        }
    }

    pub(in crate::service::alert) fn request(action: Request) -> Status {
        let Ok(exe) = std::env::current_exe() else {
            return Status::Failed;
        };
        change(&Login(exe.with_file_name(AGENT)), action)
    }

    pub(super) fn updating(executable: &std::path::Path) -> bool {
        // Setup holds a non-shared, delete-on-close file next to this installation.
        // A stale, readable file must not suppress alerts.
        matches!(
            std::fs::File::open(executable.with_file_name("Local Charts Alerts.updating")),
            Err(error) if error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
        )
    }

    pub(crate) fn permitted() -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        exe.file_name().is_some_and(|name| name == AGENT)
            && !updating(&exe)
            && change(&Login(exe), Request::Check) == Status::Enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Fake {
        enabled: Cell<bool>,
        launches: Cell<usize>,
        fail_launch: bool,
        fail_read: bool,
        missing: bool,
    }
    impl Startup for Fake {
        fn installed(&self) -> bool {
            !self.missing
        }
        fn enabled(&self) -> Result<bool, ()> {
            (!self.fail_read).then(|| self.enabled.get()).ok_or(())
        }
        fn save(&self, enabled: bool) -> Result<(), ()> {
            self.enabled.set(enabled);
            Ok(())
        }
        fn launch(&self) -> Result<(), ()> {
            self.launches.set(self.launches.get() + 1);
            (!self.fail_launch).then_some(()).ok_or(())
        }
    }

    #[test]
    fn first_alert_retry_and_status_never_grant_consent() {
        let login = Fake::default();
        for action in [Request::Launch, Request::Check, Request::Launch] {
            assert_eq!(change(&login, action), Status::NotRegistered);
        }
        assert_eq!(login.launches.get(), 0);
        assert_eq!(change(&login, Request::Enable), Status::Enabled);
        assert_eq!(change(&login, Request::Check), Status::Enabled);
        assert_eq!(login.launches.get(), 1);
        assert_eq!(change(&login, Request::Launch), Status::Enabled);
        assert_eq!(change(&login, Request::Disable), Status::NotRegistered);
        assert_eq!(change(&login, Request::Launch), Status::NotRegistered);
        assert_eq!(login.launches.get(), 2);
        assert!(!login.enabled.get());
    }

    #[cfg(windows)]
    #[test]
    fn setup_pauses_only_the_helper_in_the_installation_being_replaced() {
        use std::fs::{self, OpenOptions};
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!(
            "lc-alert-setup-{}",
            crate::model::watchlist::new_id()
        ));
        fs::create_dir(&root).unwrap();
        let agent = root.join(AGENT);
        let other = root.join("other").join(AGENT);
        let path = root.join("Local Charts Alerts.updating");
        assert!(!native::updating(&agent));
        let gate = OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .custom_flags(0x04000000) // FILE_FLAG_DELETE_ON_CLOSE
            .open(&path)
            .unwrap();
        assert!(native::updating(&agent));
        assert!(!native::updating(&other));
        drop(gate);
        assert!(!path.exists());
        assert!(!native::updating(&agent));
        fs::write(&path, b"stale").unwrap();
        assert!(!native::updating(&agent));
        // A later installer can hold a pre-existing marker without replacing it.
        let lock_existing = || OpenOptions::new().read(true).share_mode(0).open(&path);
        let gate = lock_existing().unwrap();
        assert!(native::updating(&agent));
        assert!(lock_existing().is_err());
        drop(gate);
        assert!(!native::updating(&agent));
        assert_eq!(fs::read(&path).unwrap(), b"stale");
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn no_orphan_registration_after_a_failed_opt_in() {
        for login in [
            Fake {
                missing: true,
                ..Default::default()
            },
            Fake {
                fail_read: true,
                ..Default::default()
            },
            Fake {
                fail_launch: true,
                ..Default::default()
            },
        ] {
            assert_ne!(change(&login, Request::Enable), Status::Enabled);
            assert!(!login.enabled.get());
        }
        let manifest = include_str!("../../../packaging/windows/local-charts.iss");
        assert!(manifest.contains(AGENT));
    }
}
