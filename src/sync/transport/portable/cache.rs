//! A server's packets, kept as they came: still encrypted. They never change, so each is
//! downloaded once, and a first download that was interrupted goes on where it stopped.

use super::{Exchange, Fault, Listing, Result, valid_id};
use crate::model::encoding::sha256_hex;
use std::path::PathBuf;

pub(super) struct Cached {
    folder: PathBuf,
    upstream: Box<dyn Exchange>,
}

impl Cached {
    pub(super) fn new(folder: PathBuf, upstream: Box<dyn Exchange>) -> Self {
        Self { folder, upstream }
    }

    /// Only a help: a full or read-only disk must not stop sync.
    fn keep(&self, id: &str, bytes: &[u8]) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.folder)?;
            // One worker writes here at a time; a torn file fails its hash and is fetched again.
            let temporary = self.folder.join(format!("{id}.tmp"));
            std::fs::write(&temporary, bytes)?;
            std::fs::rename(&temporary, self.folder.join(id))
        };
        let _ = write();
    }
}

impl Exchange for Cached {
    fn list(&self) -> Result<Listing> {
        self.upstream.list()
    }

    fn get(&self, id: &str) -> Result<Vec<u8>> {
        if !valid_id(id) {
            return Err(Fault::Invalid);
        }
        if let Ok(bytes) = std::fs::read(self.folder.join(id))
            && sha256_hex(&bytes) == id
        {
            return Ok(bytes);
        }
        let bytes = self.upstream.get(id)?;
        if sha256_hex(&bytes) != id {
            return Err(Fault::Invalid);
        }
        self.keep(id, &bytes);
        Ok(bytes)
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<()> {
        self.upstream.put(id, bytes)?;
        self.keep(id, bytes);
        Ok(())
    }
}
