use super::{Exchange, Fault, Listing, MAX_COUNT, MAX_PACKET, Result};
use crate::service::net::device_sync::{Endpoint, Issue};
use serde::Deserialize;

impl From<Issue> for Fault {
    fn from(issue: Issue) -> Self {
        match issue {
            Issue::Address => Self::Address,
            Issue::Permission => Self::Permission,
            Issue::Missing => Self::Incomplete,
            Issue::Occupied => Self::Occupied,
            Issue::Full => Self::Full,
            Issue::RateLimited => Self::RateLimited,
            Issue::Network => Self::Network,
            Issue::Invalid => Self::Invalid,
        }
    }
}

#[derive(Deserialize)]
struct Index {
    v: u8,
    packets: Vec<(String, usize)>,
}

impl Exchange for Endpoint {
    fn list(&self) -> Result<Listing> {
        let bytes = self.request(None, None, MAX_COUNT * 96 + 128)?;
        let index: Index = serde_json::from_slice(&bytes).map_err(|_| Fault::Invalid)?;
        if index.v != 1 {
            return Err(Fault::Newer);
        }
        let mut result = Listing::default();
        for (id, size) in index.packets {
            result.add(id, size)?;
        }
        Ok(result)
    }

    fn get(&self, id: &str) -> Result<Vec<u8>> {
        Ok(self.request(Some(id), None, MAX_PACKET)?)
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<()> {
        self.request(Some(id), Some(bytes), 0)?;
        Ok(())
    }
}
