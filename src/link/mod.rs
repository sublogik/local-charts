//! The phone link: IBKR charts for the user's own phone, read from this computer.
//!
//! The phone opens one WebSocket, over TLS with a certificate this computer made and the pairing code
//! carried the fingerprint of. It carries candles, their history, symbol search and the state of the
//! feed. Only an explicitly installed workspace can add the v2 channel.
//! docs/phone-link.md describes the design and rules of the current link, and
//! docs/phone-link-protocol.md what the two say to each other.
//!
//! - [`listen`]: which addresses are served, and keeping the listeners to them.
//! - [`door`]: the one HTTP request, who is let in and how the others are refused.
//! - [`pairing`], [`roster`]: the code, the paired phones and who is connected.
//! - [`connection`]: one task for each phone.
//! - [`wire`]: the messages.
//! - [`desk`]: the thread that has the market data.
//!
//! Two threads: `phone-link` runs the listeners and the connections, `phone-link-desk` asks for data.
//! Nothing here opens the store or draws; `host::link` owns the server and hands it what it needs.

mod connection;
mod desk;
mod door;
mod listen;
mod pairing;
mod roster;
mod wire;
mod workspace;

pub(crate) use desk::source::{Desktop, Source};
pub(crate) use listen::{Scan, choices, places};
pub(crate) use roster::Keep;
pub(crate) use workspace::Workspace;

use crate::model::link::{LinkView, Phone, PickedNetwork, ServerState};
use crate::service::notify::Notify;
use crate::service::tls_identity::TlsIdentity;
use connection::Times;
use desk::Desk;
use listen::Wanted;
use local_charts_market_core::lock::lock;
use roster::{Close, Roster};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use wire::pc::Address;
use zeroize::Zeroizing;

/// How long the exit waits for the phones to be told.
const GOODBYE: Duration = Duration::from_millis(500);

/// What the listeners, the door and the connections share.
struct Hub {
    roster: Arc<Roster>,
    desk: Desk,
    gates: door::Gates,
    /// What each phone may still ask for, by its id: a new connection does not begin again.
    allowances: connection::Allowances,
    keep: Arc<dyn Keep>,
    /// The port and the addresses that are served.
    routes: watch::Sender<(u16, Vec<Address>)>,
    /// What the page shows of the listeners.
    shown: Mutex<LinkView>,
    fingerprint: OnceLock<[u8; 32]>,
    workspace: OnceLock<Arc<dyn Workspace>>,
    /// Asks for a frame when something the page shows has changed.
    redraw: Notify,
    times: Times,
}

/// What a link is started with.
pub(crate) struct Setup {
    pub phones: Vec<Phone>,
    pub networks: Vec<PickedNetwork>,
    pub port: Option<u16>,
    pub keep: Arc<dyn Keep>,
    /// Reads or makes the certificate. Called on the link's own thread.
    pub identity: Box<dyn FnOnce() -> Result<TlsIdentity, String> + Send>,
    pub scan: Scan,
    pub source: Arc<dyn Source>,
    pub redraw: Notify,
}

/// How often things are looked at. Tests shorten it.
struct Pace {
    look: Duration,
    times: Times,
}

/// A link that runs. Dropping it ends it.
pub(crate) struct LinkServer {
    hub: Arc<Hub>,
    wanted: watch::Sender<Wanted>,
    stop: CancellationToken,
    look: Arc<tokio::sync::Notify>,
    ended: mpsc::Receiver<()>,
}

impl LinkServer {
    pub(crate) fn start(setup: Setup) -> Result<Self, String> {
        let pace = Pace {
            look: listen::LOOK,
            times: Times::default(),
        };
        Self::start_at(setup, pace)
    }

    fn start_at(setup: Setup, pace: Pace) -> Result<Self, String> {
        let said = |error: std::io::Error| error.to_string();
        let desk = Desk::start(setup.source).map_err(said)?;
        let hub = Arc::new(Hub {
            roster: Arc::new(Roster::new(setup.phones, Arc::clone(&setup.keep))),
            desk,
            gates: door::Gates::default(),
            allowances: connection::Allowances::default(),
            keep: setup.keep,
            routes: watch::Sender::new((0, Vec::new())),
            shown: Mutex::new(LinkView {
                state: ServerState::Starting,
                port: setup.port,
                ..LinkView::default()
            }),
            fingerprint: OnceLock::new(),
            workspace: OnceLock::new(),
            redraw: setup.redraw,
            times: pace.times,
        });
        let wanted = watch::Sender::new(Wanted {
            networks: setup.networks,
            port: setup.port,
            another_port: 0,
        });
        let stop = CancellationToken::new();
        let (ending, ended) = mpsc::channel();
        let (shared, asked, stopping) = (Arc::clone(&hub), wanted.subscribe(), stop.clone());
        let (identity, scan) = (setup.identity, setup.scan);
        let look = Arc::new(tokio::sync::Notify::new());
        let looks = Arc::clone(&look);
        std::thread::Builder::new()
            .name("phone-link".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => return shared.fail(error.to_string()),
                };
                let tls = identity().and_then(|identity| {
                    let _ = shared.fingerprint.set(identity.digest());
                    identity.server_config()
                });
                match tls {
                    Ok(tls) => {
                        let hub = Arc::clone(&shared);
                        runtime.block_on(async move {
                            let mut open = hub.roster.open();
                            listen::keep_listening(
                                hub,
                                tokio_rustls::TlsAcceptor::from(tls),
                                listen::Looks {
                                    scan,
                                    every: pace.look,
                                    now: looks,
                                },
                                asked,
                                stopping,
                            )
                            .await;
                            // Each says goodbye by itself; none is waited for longer than this.
                            let _ = tokio::time::timeout(GOODBYE, open.wait_for(|open| *open == 0))
                                .await;
                        });
                    }
                    Err(error) => shared.fail(error),
                }
                let _ = ending.send(());
                runtime.shutdown_background();
            })
            .map_err(said)?;
        Ok(Self {
            hub,
            wanted,
            stop,
            look,
            ended,
        })
    }

    /// Serves these networks and no others from now on.
    pub(crate) fn set_networks(&self, networks: Vec<PickedNetwork>) {
        self.wanted.send_if_modified(|wanted| {
            let changed = wanted.networks != networks;
            wanted.networks = networks;
            changed
        });
    }

    /// Looks at the networks again at once: something about them has changed.
    pub(crate) fn look_now(&self) -> Notify {
        let look = Arc::clone(&self.look);
        Notify::new(move || look.notify_one())
    }

    /// Picks another port. Every phone has to scan a code again.
    pub(crate) fn use_another_port(&self) {
        self.wanted.send_modify(|wanted| wanted.another_port += 1);
    }

    /// Makes a code that pairs one phone. The one before it ends.
    pub(crate) fn start_code(&self) -> Result<(), String> {
        self.hub.roster.start_code(pairing::LIFETIME)
    }

    pub(crate) fn end_code(&self) {
        self.hub.roster.end_code();
    }

    /// The live code as text, with the addresses served now.
    pub(crate) fn code(&self) -> Option<Zeroizing<String>> {
        let fingerprint = self.hub.fingerprint.get()?;
        let (port, addresses) = {
            let routes = self.hub.routes.borrow();
            let addresses: Vec<IpAddr> = routes.1.iter().map(|route| route.address).collect();
            (routes.0, addresses)
        };
        self.hub.roster.code_text(fingerprint, port, &addresses)
    }

    /// The user says that the phone that shows `number` is theirs.
    pub(crate) fn allow(&self, number: &str) {
        let now_ms = self.hub.desk.now_ms();
        self.hub.roster.allow(number, Instant::now(), now_ms);
    }

    /// The user does not know the phone that waits.
    pub(crate) fn deny(&self) {
        self.hub.roster.deny();
    }

    /// The host opts in once, after opening this owner's workspace. The
    /// existing link has no workspace by default.
    pub(crate) fn install_workspace(&self, service: Arc<dyn Workspace>) -> std::io::Result<()> {
        if self.hub.workspace.get().is_some() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        service.retain_phones(&self.phone_ids())?;
        self.hub
            .workspace
            .set(service)
            .map_err(|_| std::io::ErrorKind::AlreadyExists.into())
    }

    fn phone_ids(&self) -> Vec<String> {
        self.paired().into_iter().map(|p| p.id).collect()
    }

    fn retain_phones(&self) -> std::io::Result<()> {
        if let Some(service) = self.hub.workspace.get() {
            service.retain_phones(&self.phone_ids())?;
        }
        Ok(())
    }

    /// Writes the phones again, after a [`Self::remove`] that could not be saved.
    pub(crate) fn save(&self) -> Result<(), String> {
        let saved = self.hub.roster.save();
        self.retain_phones().map_err(|e| e.to_string())?;
        saved
    }

    /// The phones as they are now.
    pub(crate) fn paired(&self) -> Vec<Phone> {
        self.hub.roster.paired()
    }

    /// Forgets a phone and ends its connection. That holds while this runs even if it cannot be saved.
    pub(crate) fn remove(&self, phone: &str) -> Result<(), String> {
        let saved = self.hub.roster.remove(phone);
        self.retain_phones().map_err(|e| e.to_string())?;
        saved
    }

    pub(crate) fn view(&self) -> LinkView {
        let mut view = lock(&self.hub.shown).clone();
        view.phones = self.hub.roster.phones();
        view.code = self.hub.roster.code_state();
        view.gateway = self.hub.desk.gateway();
        view
    }

    /// Tells every phone and ends the link, without waiting. [`Self::has_ended`] says when it is done.
    pub(crate) fn leave(&self) {
        self.hub.roster.close_all(Close::Leaving, true);
        self.hub.desk.stop();
        self.stop.cancel();
    }

    /// Whether the link's thread is done, and with it the port.
    pub(crate) fn has_ended(&self) -> bool {
        !matches!(self.ended.try_recv(), Err(mpsc::TryRecvError::Empty))
    }

    /// Tells every phone and ends the link. Waits for that, and never long.
    pub(crate) fn stop(&self) {
        self.leave();
        let _ = self.ended.recv_timeout(GOODBYE * 3 / 2);
    }
}

impl Drop for LinkServer {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Hub {
    fn fail(&self, error: String) {
        lock(&self.shown).state = ServerState::Failed(error);
        self.redraw.notify();
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::direct::TestConnection;
