//! Only the destination and an opaque workspace identifier belong in SQLite.
//! Credentials are held by the OS, bound to both the workspace and endpoint.

use super::{Exchange, Fault, Key, Result, cache::Cached, folder::Folder};
use crate::model::encoding::sha256_hex;
use crate::service::keychain::webhook_secrets::{self, Scope, platform};
use crate::service::net::device_sync::{Endpoint, origin};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub(crate) const SETTING: &str = "localCharts.deviceSync";
const SCOPE: Scope = Scope {
    service: "com.sublogik.local-charts.device-sync",
    shared_group: false,
};

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Location {
    #[default]
    OneDrive,
    GoogleDrive,
    Folder,
    PrivateCloud,
    Server,
}

impl Location {
    pub(crate) fn remote(self) -> bool {
        matches!(self, Self::PrivateCloud | Self::Server)
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Destination {
    pub location: Location,
    pub address: String,
    pub vault: String,
}

impl Destination {
    fn account(&self) -> String {
        sha256_hex(format!("{:?}\n{}\n{}", self.location, self.address, self.vault).as_bytes())
    }

    fn exchange(&self, token: &str) -> Result<Box<dyn Exchange>> {
        if self.location.remote() {
            Ok(Box::new(Endpoint::new(&self.address, token, &self.vault)?))
        } else {
            Ok(Box::new(Folder::new(
                Path::new(&self.address),
                &self.vault,
            )?))
        }
    }

    /// Probe storage without modifying it. The first fetch can create an
    /// encrypted marker once both the OS and local database hold the pairing.
    /// A connection loss during that write cannot strand an unrecoverable key.
    pub(crate) fn pair(
        location: Location,
        address: &str,
        code: &str,
        token: &str,
        create: bool,
    ) -> Result<Self> {
        let key = Key::parse(code)?;
        let address = if location.remote() {
            origin(address)?
        } else {
            address.to_owned()
        };
        let token = if location.remote() { token.trim() } else { "" };
        let dest = Self {
            location,
            address,
            vault: key.id(),
        };
        dest.verify(&key, token, create)?;
        if webhook_secrets::is_disabled() {
            return Err(Fault::Secret);
        }
        let secret = Zeroizing::new(format!("{}\n{}", key.code().as_str(), token));
        let account = dest.account();
        platform::write(SCOPE, &account, &secret).map_err(|_| Fault::Secret)?;
        let stored = Zeroizing::new(platform::read(SCOPE, &account).ok_or(Fault::Secret)?);
        if stored != secret {
            return Err(Fault::Secret);
        }
        Ok(dest)
    }

    fn verify(&self, key: &Key, token: &str, create: bool) -> Result<()> {
        let store = self.exchange(token)?;
        let listed = store.list()?;
        if let Some((id, _)) = listed.sizes.first_key_value() {
            let mut probe = Zeroizing::new(store.get(id)?);
            if sha256_hex(&probe) != *id {
                return Err(Fault::Invalid);
            }
            key.open(&mut probe)?;
        } else if !create {
            return Err(Fault::Unpaired);
        } else if listed.shared {
            // Two workspaces side by side would never exchange anything.
            return Err(Fault::Occupied);
        }
        Ok(())
    }

    fn read(&self) -> Result<Zeroizing<String>> {
        if webhook_secrets::is_disabled() {
            return Err(Fault::Secret);
        }
        platform::read(SCOPE, &self.account())
            .map(Zeroizing::new)
            .ok_or(Fault::Secret)
    }

    fn key(&self, code: &str) -> Result<Key> {
        let key = Key::parse(code)?;
        if key.id() != self.vault {
            return Err(Fault::Code);
        }
        Ok(key)
    }

    pub(super) fn open(&self) -> Result<(Key, Box<dyn Exchange>)> {
        let secret = self.read()?;
        let (code, token) = secret.split_once('\n').ok_or(Fault::Secret)?;
        let key = self.key(code)?;
        let store = self.exchange(token)?;
        // A folder is on this computer already.
        Ok(match self.packets().filter(|_| self.location.remote()) {
            Some(folder) => (key, Box::new(Cached::new(folder, store))),
            None => (key, store),
        })
    }

    pub(crate) fn code(&self) -> Result<Zeroizing<String>> {
        let secret = self.read()?;
        let (code, _) = secret.split_once('\n').ok_or(Fault::Secret)?;
        Ok(self.key(code)?.code())
    }

    /// Where the encrypted packets of a server are kept, so they are downloaded once.
    fn packets(&self) -> Option<PathBuf> {
        Some(
            crate::paths::cache_dir()?
                .join("device-sync")
                .join(&self.vault),
        )
    }

    pub(crate) fn forget(&self) -> Result<()> {
        if webhook_secrets::is_disabled() {
            return Err(Fault::Secret);
        }
        if let Some(folder) = self.packets().filter(|_| super::valid_vault(&self.vault)) {
            let _ = std::fs::remove_dir_all(folder);
        }
        platform::delete(SCOPE, &self.account()).map_err(|_| Fault::Secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_credential_and_workspace_change_when_the_destination_changes() {
        let key = Key::generate().unwrap();
        let first = Destination {
            location: Location::Server,
            address: "https://alpha.example".into(),
            vault: key.id(),
        };
        let second = Destination {
            address: "https://beta.example".into(),
            ..first.clone()
        };
        assert_ne!(first.account(), second.account());
        assert!(first.key(&Key::generate().unwrap().code()).is_err());
        let text = serde_json::to_string(&first).unwrap();
        assert!(!text.contains(key.code().as_str()));
        assert!(!crate::sync::record::policy::setting_is_portable(SETTING));
    }

    #[test]
    fn joining_requires_an_existing_authenticated_workspace_and_never_creates_one() {
        let path =
            std::env::temp_dir().join(format!("lc-join-{}", crate::store::sync::new_device_id()));
        std::fs::create_dir(&path).unwrap();
        let key = Key::generate().unwrap();
        let dest = Destination {
            location: Location::Folder,
            address: path.to_string_lossy().into_owned(),
            vault: key.id(),
        };
        assert_eq!(dest.verify(&key, "", false), Err(Fault::Unpaired));
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
        dest.verify(&key, "", true).unwrap();
        assert_eq!(
            std::fs::read_dir(&path).unwrap().count(),
            0,
            "creation probe writes nothing before credentials are safe"
        );
        super::super::journal::Journal::default()
            .append(&key, &*dest.exchange("").unwrap(), vec![])
            .unwrap();
        dest.verify(&key, "", false).unwrap();
        assert_eq!(
            dest.verify(&Key::generate().unwrap(), "", false),
            Err(Fault::Invalid)
        );
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
        // A second "Set up here" in the same folder would never meet the first.
        let other = Key::generate().unwrap();
        let second = Destination {
            vault: other.id(),
            ..dest
        };
        assert_eq!(second.verify(&other, "", true), Err(Fault::Occupied));
        assert_eq!(second.verify(&other, "", false), Err(Fault::Unpaired));
        std::fs::remove_dir_all(path).unwrap();
    }
}
