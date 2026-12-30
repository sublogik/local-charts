//! The paired phones, the live pairing code and who is connected, under one lock: a phone removed while
//! it is being let in is either refused or closed, never missed.
//!
//! Saving happens outside that lock, which the page takes once a frame, and under one of its own.
//! Whoever holds the store must not ask the roster to save.

use super::pairing::{LiveCode, Secret, check};
use crate::i18n::tr;
use crate::model::encoding::hex;
use crate::model::link::{CodeState, MAX_PHONES, Phone, PhoneView};
use local_charts_market_core::lock::lock;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::{Choice, ConstantTimeEq};
use tokio::sync::watch;
use zeroize::Zeroizing;

/// Phones connected at once.
const MAX_CONNECTED: usize = 4;
/// The least time the user has to say that a phone is theirs.
const DECIDE: Duration = Duration::from_secs(60);

/// Why this computer ends a connection: the WebSocket close codes of the protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub(super) enum Close {
    Leaving = 4001,
    Removed = 4002,
    Replaced = 4003,
    Foreign = 4004,
    Version = 4005,
    Full = 4006,
    Slow = 4007,
    LeftNetwork = 4008,
}

/// Where the phones are kept.
pub(crate) trait Keep: Send + Sync {
    fn save_phones(&self, phones: &[Phone]) -> Result<(), String>;
    fn save_port(&self, port: u16) -> Result<(), String>;
}

/// What a phone presented.
pub(super) struct Presented {
    pub key: Secret,
    pub code: Option<Secret>,
    pub name: Option<String>,
}

struct Connection {
    serial: u64,
    close: watch::Sender<Option<Close>>,
}

/// A phone that has the right code and waits for the user to say that it is theirs. Whoever saw the code
/// on the screen could have sent it.
struct Claim {
    /// The verifier of its key.
    key: String,
    name: String,
    /// The number both sides show.
    check: String,
    /// Allowing it could not be saved, and why.
    error: Option<String>,
    /// The phone's id once it is allowed. Dropped with the claim, which refuses it.
    decided: watch::Sender<Option<String>>,
}

struct Inner {
    phones: Vec<Phone>,
    /// A cancelled addition reached the store and undoing it failed.
    repair: Option<String>,
    code: Option<LiveCode>,
    claim: Option<Claim>,
    /// What the page is told of the code when it is no longer live.
    said: CodeState,
    connections: HashMap<String, Connection>,
    serial: u64,
    /// Every new connection is told this at once.
    shut: Option<Close>,
}

impl Inner {
    /// The code is over, and with it whoever waits on it.
    fn end_code(&mut self, said: CodeState) {
        self.code = None;
        self.claim = None;
        self.said = said;
    }
}

pub(super) struct Roster {
    /// Held for moments only: the page reads it once a frame.
    inner: Mutex<Inner>,
    /// Held while the phones are written, so that two writes cannot pass each other. Taken before
    /// `inner`, never after.
    saving: Mutex<()>,
    keep: Arc<dyn Keep>,
    /// Connections that are open, for the exit to wait on.
    open: watch::Sender<usize>,
}

/// What comes of a request to be let in.
pub(super) enum Admission {
    /// As this phone.
    In(String),
    /// The user is asked.
    Asked(Asked),
    Refused,
}

/// The answer the user has yet to give.
pub(super) struct Asked {
    decided: watch::Receiver<Option<String>>,
    /// How long the code still lasts.
    within: Duration,
}

impl Asked {
    /// The phone's id if it was allowed.
    pub(super) async fn answer(mut self) -> Option<String> {
        let decided = self.decided.wait_for(Option::is_some);
        let decided = tokio::time::timeout(self.within, decided).await;
        decided.ok()?.ok()?.clone()
    }
}

/// A connection that is counted. Dropping it makes room.
pub(super) struct Seat {
    roster: Arc<Roster>,
    phone: String,
    serial: u64,
    pub close: watch::Receiver<Option<Close>>,
}

impl Seat {
    /// Tells this connection from every other one there was.
    pub(super) fn serial(&self) -> u64 {
        self.serial
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut inner = lock(&self.roster.inner);
        if inner
            .connections
            .get(&self.phone)
            .is_some_and(|held| held.serial == self.serial)
        {
            inner.connections.remove(&self.phone);
        }
        self.roster.open.send_modify(|open| *open -= 1);
    }
}

impl Roster {
    pub(super) fn new(phones: Vec<Phone>, keep: Arc<dyn Keep>) -> Self {
        Self {
            inner: Mutex::new(Inner {
                phones,
                repair: None,
                code: None,
                claim: None,
                said: CodeState::None,
                connections: HashMap::new(),
                serial: 0,
                shut: None,
            }),
            saving: Mutex::default(),
            keep,
            open: watch::Sender::new(0),
        }
    }

    /// Whether `presented` is let in, and as which phone. One that is not known yet waits for the user.
    pub(super) fn admit(
        &self,
        presented: &Presented,
        fingerprint: &[u8; 32],
        now: Instant,
        now_ms: i64,
    ) -> Admission {
        let digest: [u8; 32] = Sha256::digest(presented.key.as_slice()).into();
        let key = hex(&digest);
        let mut inner = lock(&self.inner);
        if inner.shut.is_some() {
            return Admission::Refused;
        }
        // Every phone and the code are compared, whichever matches: the time taken says nothing.
        let mut known = None;
        for (index, phone) in inner.phones.iter().enumerate() {
            if bool::from(phone.key.as_bytes().ct_eq(key.as_bytes())) {
                known = Some(index);
            }
        }
        let code_fits = match (&inner.code, &presented.code) {
            (Some(live), Some(given)) => live.is(given, now),
            _ => Choice::from(0),
        };
        let code_fits = bool::from(code_fits);
        // Two phones have the code, so one of them is not the user's. Neither gets in with it.
        let contested = code_fits && inner.claim.as_ref().is_some_and(|claim| claim.key != key);
        if contested {
            inner.end_code(CodeState::Contested);
        }
        if let Some(index) = known {
            let phone = &mut inner.phones[index];
            phone.last_connected_ms = Some(now_ms);
            let (id, name) = (phone.id.clone(), phone.name.clone());
            if code_fits && !contested {
                inner.end_code(CodeState::Used(name));
            }
            drop(inner);
            // When it last connected is worth saving and no reason to refuse it.
            let _ = self.save();
            return Admission::In(id);
        }
        let Some(name) = presented.name.clone() else {
            return Admission::Refused;
        };
        if !code_fits || contested || inner.phones.len() >= MAX_PHONES {
            return Admission::Refused;
        }
        let inner = &mut *inner;
        let Some(code) = &mut inner.code else {
            return Admission::Refused;
        };
        if inner.claim.is_none() {
            // Time to look at both numbers, however late the phone came.
            code.extend(now, DECIDE);
        }
        let within = code.left(now);
        let claim = inner.claim.get_or_insert_with(|| Claim {
            check: check(&digest, fingerprint),
            key,
            name,
            error: None,
            decided: watch::Sender::new(None),
        });
        Admission::Asked(Asked {
            decided: claim.decided.subscribe(),
            within,
        })
    }

    /// Writes the phones as they are now.
    pub(super) fn save(&self) -> Result<(), String> {
        let _saving = lock(&self.saving);
        let phones = lock(&self.inner).phones.clone();
        self.keep.save_phones(&phones)?;
        lock(&self.inner).repair = None;
        Ok(())
    }

    /// Tried on the listener's next look. Only one repair can be in flight.
    pub(super) fn take_repair(&self) -> Option<String> {
        lock(&self.inner).repair.take()
    }

    pub(super) fn repair(&self) {
        let _saving = lock(&self.saving);
        self.undo_addition();
    }

    /// Hold the saving lock through the result so a later approval or removal can clear the error.
    fn undo_addition(&self) {
        let phones = lock(&self.inner).phones.clone();
        let error = self.keep.save_phones(&phones).err();
        lock(&self.inner).repair = error;
    }

    /// The user says that the phone that shows `number` is theirs. It is saved before it is let in; when
    /// that fails it goes on waiting.
    pub(super) fn allow(&self, number: &str, now: Instant, now_ms: i64) {
        let _saving = lock(&self.saving);
        let inner = lock(&self.inner);
        let alive = inner
            .code
            .as_ref()
            .is_some_and(|code| !code.left(now).is_zero());
        let claim = inner.claim.as_ref().filter(|claim| claim.check == number);
        let (true, Some(claim)) = (alive, claim) else {
            return;
        };
        let mut bytes = [0; 8];
        if getrandom::fill(&mut bytes).is_err() {
            return;
        }
        let phone = Phone {
            id: hex(&bytes),
            name: claim.name.clone(),
            key: claim.key.clone(),
            added_ms: now_ms,
            last_connected_ms: None,
        };
        // Only this claim owns the sender. A later code can have the same key and number.
        let decision = claim.decided.subscribe();
        let mut phones = inner.phones.clone();
        phones.push(phone.clone());
        drop(inner);
        let saved = self.keep.save_phones(&phones);
        let mut inner = lock(&self.inner);
        if !decision.is_closed()
            && inner
                .code
                .as_ref()
                .is_some_and(|code| code.left(Instant::now()).is_zero())
        {
            inner.end_code(CodeState::Expired);
        }
        if decision.is_closed() {
            // A contest, cancellation or shutdown won the race. Keep the page responsive
            // and the writes ordered, including a removal made while this save waited.
            if saved.is_ok() {
                drop(inner);
                self.undo_addition();
            }
            return;
        }
        if let Err(error) = saved {
            if let Some(claim) = inner.claim.as_mut() {
                claim.error = Some(error);
            }
            return;
        }
        let (id, name) = (phone.id.clone(), phone.name.clone());
        inner.repair = None;
        inner.phones.push(phone);
        if let Some(claim) = inner.claim.take() {
            claim.decided.send_replace(Some(id));
        }
        inner.end_code(CodeState::Used(name));
    }

    /// The user does not know the phone that waits. Its code is over.
    pub(super) fn deny(&self) {
        let mut inner = lock(&self.inner);
        if inner.claim.is_some() {
            inner.end_code(CodeState::Denied);
        }
    }

    /// Counts the connection `phone` has just opened. The phone may have been removed since it was let in.
    pub(super) fn seat(self: &Arc<Self>, phone: &str) -> Result<Seat, Close> {
        let mut inner = lock(&self.inner);
        if let Some(close) = inner.shut {
            return Err(close);
        }
        if !inner.phones.iter().any(|held| held.id == phone) {
            return Err(Close::Removed);
        }
        if let Some(older) = inner.connections.remove(phone) {
            older.close.send_replace(Some(Close::Replaced));
        } else if inner.connections.len() >= MAX_CONNECTED {
            return Err(Close::Full);
        }
        inner.serial += 1;
        let serial = inner.serial;
        let (close, closed) = watch::channel(None);
        inner
            .connections
            .insert(phone.to_owned(), Connection { serial, close });
        self.open.send_modify(|open| *open += 1);
        Ok(Seat {
            roster: Arc::clone(self),
            phone: phone.to_owned(),
            serial,
            close: closed,
        })
    }

    /// Forgets a phone and ends its connection, at once and whether or not that can be saved: until it is,
    /// [`Self::save`] has to be tried again.
    pub(super) fn remove(&self, id: &str) -> Result<(), String> {
        {
            let mut inner = lock(&self.inner);
            inner.phones.retain(|phone| phone.id != id);
            if let Some(connection) = inner.connections.remove(id) {
                connection.close.send_replace(Some(Close::Removed));
            }
        }
        self.save()
    }

    /// The phones as they are now, for who has them next.
    pub(super) fn paired(&self) -> Vec<Phone> {
        lock(&self.inner).phones.clone()
    }

    /// Ends every connection, and with `for_good` every one that would follow.
    pub(super) fn close_all(&self, why: Close, for_good: bool) {
        let mut inner = lock(&self.inner);
        if for_good {
            inner.shut = Some(why);
            inner.end_code(CodeState::None);
        }
        for (_, connection) in inner.connections.drain() {
            connection.close.send_replace(Some(why));
        }
    }

    /// Whether the link is ending. Nobody is let in, and that says nothing about who asks.
    pub(super) fn is_ending(&self) -> bool {
        lock(&self.inner).shut.is_some()
    }

    /// Follows how many connections are open.
    pub(super) fn open(&self) -> watch::Receiver<usize> {
        self.open.subscribe()
    }

    /// Makes a new code; the one before it ends.
    pub(super) fn start_code(&self, lifetime: Duration) -> Result<(), String> {
        let mut inner = lock(&self.inner);
        if inner.phones.len() >= MAX_PHONES {
            return Err(tr!("Remove a phone before you add another.").to_owned());
        }
        let code = LiveCode::new(Instant::now(), lifetime)?;
        inner.end_code(CodeState::None);
        inner.code = Some(code);
        Ok(())
    }

    pub(super) fn end_code(&self) {
        lock(&self.inner).end_code(CodeState::None);
    }

    pub(super) fn code_text(
        &self,
        fingerprint: &[u8; 32],
        port: u16,
        addresses: &[IpAddr],
    ) -> Option<Zeroizing<String>> {
        let inner = lock(&self.inner);
        let code = inner
            .code
            .as_ref()
            .filter(|code| !code.left(Instant::now()).is_zero())?;
        code.text(fingerprint, port, addresses)
    }

    pub(super) fn code_state(&self) -> CodeState {
        let mut inner = lock(&self.inner);
        let left = inner.code.as_ref().map(|code| code.left(Instant::now()));
        match (left, &inner.claim) {
            (Some(left), _) if left.is_zero() => {
                inner.end_code(CodeState::Expired);
                CodeState::Expired
            }
            (Some(_), Some(claim)) => CodeState::Asking {
                name: claim.name.clone(),
                check: claim.check.clone(),
                error: claim.error.clone(),
            },
            (Some(left), None) => CodeState::Waiting {
                seconds_left: left.as_secs_f64().ceil() as u64,
            },
            (None, _) => inner.said.clone(),
        }
    }

    pub(super) fn phones(&self) -> Vec<PhoneView> {
        let inner = lock(&self.inner);
        inner
            .phones
            .iter()
            .map(|phone| PhoneView {
                id: phone.id.clone(),
                name: phone.name.clone(),
                last_connected_ms: phone.last_connected_ms,
                connected: inner.connections.contains_key(&phone.id),
            })
            .collect()
    }
}
