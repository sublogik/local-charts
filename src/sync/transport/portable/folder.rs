//! OneDrive, Google Drive and other mirrored directories do not provide locks
//! across devices. A new name per batch avoids last-writer-wins file replacement.

use super::{Exchange, Fault, Listing, MAX_PACKET, Result, packet_file, valid_id, valid_vault};
use crate::model::encoding::sha256_hex;
use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

pub(super) struct Folder {
    path: PathBuf,
    vault: String,
}

fn local(error: std::io::Error) -> Fault {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::PermissionDenied => Fault::Permission,
        ErrorKind::StorageFull => Fault::Full,
        _ => Fault::Unavailable,
    }
}

impl Folder {
    pub(super) fn new(path: &Path, vault: &str) -> Result<Self> {
        // A missing drive must never be recreated on top of the user's filesystem.
        if !path.is_absolute() || !path.is_dir() || !valid_vault(vault) {
            return Err(Fault::Unavailable);
        }
        Ok(Self {
            path: path.to_owned(),
            vault: vault.to_owned(),
        })
    }

    pub(super) fn target(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            return Err(Fault::Invalid);
        }
        Ok(self.path.join(format!("lc-{}-{id}.lcj", self.vault)))
    }
}

impl Exchange for Folder {
    fn list(&self) -> Result<Listing> {
        let mut result = Listing::default();
        for entry in fs::read_dir(&self.path).map_err(local)? {
            let entry = entry.map_err(local)?;
            let file = entry.file_name();
            let Some((vault, id)) = file.to_str().and_then(packet_file) else {
                continue;
            };
            if vault != self.vault {
                result.shared = true;
                continue;
            }
            if !entry.file_type().map_err(local)?.is_file() {
                return Err(Fault::Invalid);
            }
            // No packet is ever written with another size, so the mirror is not done with it.
            let size = usize::try_from(entry.metadata().map_err(local)?.len())
                .ok()
                .filter(|size| (32..=MAX_PACKET).contains(size))
                .ok_or(Fault::Incomplete)?;
            result.add(id.to_owned(), size)?;
        }
        Ok(result)
    }

    fn get(&self, id: &str) -> Result<Vec<u8>> {
        let path = self.target(id)?;
        if !fs::symlink_metadata(&path).map_err(local)?.is_file() {
            return Err(Fault::Invalid);
        }
        let mut bytes = Vec::new();
        File::open(&path)
            .map_err(local)?
            .take(MAX_PACKET as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(local)?;
        if bytes.len() > MAX_PACKET || sha256_hex(&bytes) != id {
            return Err(Fault::Invalid);
        }
        Ok(bytes)
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<()> {
        if !(32..=MAX_PACKET).contains(&bytes.len()) || sha256_hex(bytes) != id {
            return Err(Fault::Invalid);
        }
        let destination = self.target(id)?;
        if destination.try_exists().map_err(local)? {
            return self.get(id).map(|_| ());
        }
        let mut suffix = [0; 16];
        getrandom::fill(&mut suffix).map_err(|_| Fault::Random)?;
        let temporary = self
            .path
            .join(format!("lc-{}.tmp", &sha256_hex(&suffix)[..32]));
        let mut file = File::create_new(&temporary).map_err(local)?;
        let write = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = write.and_then(|()| fs::rename(&temporary, &destination));
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary);
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return self.get(id).map(|_| ());
            }
            return Err(local(error));
        }
        Ok(())
    }
}
