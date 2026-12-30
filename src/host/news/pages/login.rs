//! Which login the archive belongs to, and the connection to it.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// `setting`, on this computer only: whose archive was read last, so that it can be read again
/// before a login is known.
const KEY: &str = "news.archive";
/// How long to wait before looking for the program again.
const AGAIN_MS: i64 = 30_000;

/// Names no account: the numbers are mixed with a random salt that is kept here alone.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Owners {
    salt: Vec<u8>,
    last: Vec<u8>,
}

impl Owners {
    fn load(store: &SharedStore) -> Self {
        let store = lock(store);
        let mut owners: Self = store.setting(KEY).unwrap_or_default();
        if owners.salt.len() != 32 {
            let mut salt = [0; 32];
            if getrandom::fill(&mut salt).is_err() {
                // Without a random salt the names would only be weaker, not wrong.
                salt[..8].copy_from_slice(&crate::clock::now_ms().to_le_bytes());
            }
            owners = Self {
                salt: salt.into(),
                last: Vec::new(),
            };
            let _ = store.set_setting(KEY, &owners);
        }
        owners
    }

    fn of(&self, accounts: &[String]) -> [u8; 32] {
        let mut accounts: Vec<&str> = accounts.iter().map(String::as_str).collect();
        accounts.sort_unstable();
        let mut hash = Sha256::new();
        hash.update(&self.salt);
        for account in accounts {
            hash.update(account.as_bytes());
            hash.update([0]);
        }
        hash.finalize().into()
    }
}

/// The archive to open before any login is known: the last one's.
pub(super) fn last_owner(store: &SharedStore) -> [u8; 32] {
    let owners = Owners::load(store);
    <[u8; 32]>::try_from(owners.last.as_slice()).unwrap_or_else(|_| owners.of(&[]))
}

/// The archive of the login with `accounts`, and remembers it as the last one.
fn owner(store: &SharedStore, accounts: &[String]) -> [u8; 32] {
    let mut owners = Owners::load(store);
    let owner = owners.of(accounts);
    if owners.last != owner {
        owners.last = owner.into();
        let _ = lock(store).set_setting(KEY, &owners);
    }
    owner
}

pub(super) enum Found {
    /// A login, and whose archive it reads.
    Login(Arc<dyn Ibkr>, [u8; 32], u64),
    /// There is no program to read, or it is not signed in.
    Nothing,
}

#[derive(Default)]
pub(super) struct Login {
    connecting: Option<Job<(Arc<dyn Ibkr>, u64)>>,
    reaching: Option<Job<()>>,
    retry: i64,
}

impl Login {
    /// Looks again at once.
    pub fn hurry(&mut self) {
        self.retry = 0;
    }

    /// When to look again.
    pub fn delay(&self, now: i64) -> u64 {
        if self.connecting.is_some() || self.reaching.is_some() {
            return 500;
        }
        // A chart can bring the connection up meanwhile, which costs nothing to see.
        (self.retry - now).clamp(500, 2_000) as u64
    }

    pub(super) fn checking(&self) -> bool {
        self.connecting.is_some()
    }

    /// One step towards a login, while there is none.
    pub fn step(&mut self, setup: &Setup, now: i64, notify: &Notify) -> Option<Found> {
        if let Some(job) = &mut self.connecting {
            let answer = job.poll()?;
            self.connecting = None;
            self.retry = now.saturating_add(AGAIN_MS);
            return Some(match answer {
                Ok((ibkr, generation))
                    if ibkr.current() && setup.wire.generation() == Some(generation) =>
                {
                    let accounts = ibkr.accounts();
                    // An empty directory does not identify the previous reader.
                    if accounts.is_empty() || accounts.iter().any(|a| a.trim().is_empty()) {
                        return Some(Found::Nothing);
                    }
                    let owner = owner(&setup.store, accounts);
                    Found::Login(ibkr, owner, generation)
                }
                _ => Found::Nothing,
            });
        }
        if let Some(job) = &mut self.reaching {
            let _ = job.poll()?;
            self.reaching = None;
            self.retry = now.saturating_add(AGAIN_MS);
            if setup.wire.generation().is_none() {
                return Some(Found::Nothing);
            }
            self.connecting = Some(self.connect(setup, notify)?);
            return None;
        }
        if setup.wire.generation().is_some() {
            if now >= self.retry {
                self.connecting = self.connect(setup, notify);
            }
            return None;
        }
        if now < self.retry {
            return None;
        }
        self.retry = now.saturating_add(AGAIN_MS);
        if !setup.wire.is_wanted() {
            return Some(Found::Nothing);
        }
        let wire = setup.wire.clone();
        self.reaching = Some(Job::start(Lane::Ibkr, Some(notify), move |_| {
            wire.reach();
            Ok(())
        }));
        None
    }

    fn connect(&self, setup: &Setup, notify: &Notify) -> Option<Job<(Arc<dyn Ibkr>, u64)>> {
        let generation = setup.wire.generation()?;
        let wire = setup.wire.clone();
        Some(Job::start(Lane::Ibkr, Some(notify), move |_| {
            wire.connect(generation).map(|ibkr| (ibkr, generation))
        }))
    }
}
