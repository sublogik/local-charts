//! Keep OS credential lookups, mirror placeholder downloads, HTTP and history
//! reconstruction off the GUI and the sync core. Commands execute in order and
//! each stop invalidates the previous generation, including queued sends.

use super::{Destination, ENVIRONMENT, Exchange, Fault, Key, Result, generation, session::Session};
use crate::sync::transport::{
    AccountStatus, EventSink, SyncTransport, TransportCommand, TransportEvent, TransportFactory,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};

#[derive(Default)]
pub(crate) struct Factory {
    destination: Mutex<Option<Destination>>,
}

impl Factory {
    pub(crate) fn install(&self, destination: Option<Destination>) {
        *self.destination.lock().unwrap_or_else(|e| e.into_inner()) = destination;
    }
    pub(crate) fn configured(&self) -> Option<Destination> {
        self.destination
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl TransportFactory for Factory {
    fn environment(&self) -> std::result::Result<String, String> {
        Ok(ENVIRONMENT.to_string())
    }

    fn create(&self, events: EventSink) -> Box<dyn SyncTransport + Send> {
        let dest = self.configured();
        let id = dest.as_ref().map(|d| d.vault.clone()).unwrap_or_default();
        spawn(id, events, move || {
            dest.as_ref().ok_or(Fault::Unpaired)?.open()
        })
    }
}

struct Worker {
    tx: mpsc::Sender<(u64, TransportCommand)>,
    generation: Arc<AtomicU64>,
    events: EventSink,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

impl SyncTransport for Worker {
    fn explicit_deletions_only(&self) -> bool {
        true
    }

    fn upload_interval_ms(&self) -> i64 {
        60_000
    }

    fn send(&mut self, command: TransportCommand) {
        let serial = if matches!(
            command,
            TransportCommand::Stop | TransportCommand::Start { .. }
        ) {
            self.generation.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            self.generation.load(Ordering::Acquire)
        };
        if let Err(error) = self.tx.send((serial, command)) {
            (self.events)(Fault::Unavailable.event(&error.0.1));
        }
    }

    fn server_modified(&self, fields: &[u8]) -> Option<i64> {
        generation(fields)
    }
}

pub(super) fn spawn(
    vault: String,
    events: EventSink,
    open: impl Fn() -> Result<(Key, Box<dyn Exchange>)> + Send + 'static,
) -> Box<dyn SyncTransport + Send> {
    let (tx, rx) = mpsc::channel::<(u64, TransportCommand)>();
    let epoch = Arc::new(AtomicU64::new(0));
    let worker = Worker {
        tx,
        generation: epoch.clone(),
        events: events.clone(),
    };
    let _ = std::thread::Builder::new()
        .name("workspace-sync".into())
        .spawn(move || {
            let mut session: Option<Session> = None;
            let mut checkpoint = None;
            let mut unavailable = None;
            while let Ok((serial, command)) = rx.recv() {
                let active = || epoch.load(Ordering::Acquire) == serial;
                if !active() {
                    continue;
                }
                match command {
                    TransportCommand::Start { engine_state, .. } => {
                        session = None;
                        checkpoint = engine_state;
                        unavailable = None;
                        events(TransportEvent::Ready);
                        continue;
                    }
                    TransportCommand::AccountCheck => {
                        let status = if vault.is_empty() {
                            AccountStatus::NoAccount
                        } else {
                            AccountStatus::Available {
                                user_hash: vault.clone(),
                            }
                        };
                        events(TransportEvent::Account(status));
                        continue;
                    }
                    TransportCommand::Stop => {
                        session = None;
                        checkpoint = None;
                        continue;
                    }
                    TransportCommand::EnsureZone => continue,
                    _ => {}
                }
                // A stage which failed to load the credential must not be
                // acknowledged as an empty, successful send.
                if matches!(command, TransportCommand::Send)
                    && let Some(issue) = unavailable.take()
                {
                    events(Fault::event(issue, &command));
                    continue;
                }
                if session.is_none() {
                    match open() {
                        Ok((key, store)) if key.id() == vault => {
                            let forward = events.clone();
                            let generation = epoch.clone();
                            let mut ready = Session::new(
                                key,
                                store,
                                Arc::new(move |event| {
                                    if !matches!(event, TransportEvent::Ready)
                                        && generation.load(Ordering::Acquire) == serial
                                    {
                                        forward(event);
                                    }
                                }),
                            );
                            ready.handle(
                                TransportCommand::Start {
                                    zone: String::new(),
                                    engine_state: checkpoint.take(),
                                },
                                &active,
                            );
                            session = Some(ready);
                        }
                        attempt => {
                            let fault = attempt.err().unwrap_or(Fault::Code);
                            if matches!(command, TransportCommand::Stage { .. }) {
                                unavailable = Some(fault);
                            } else if active() {
                                events(fault.event(&command));
                            }
                            continue;
                        }
                    }
                }
                if let Some(current) = &mut session {
                    current.handle(command, &active);
                }
            }
        });
    Box::new(worker)
}
