//! Which addresses are served, and keeping the listeners to them: one for each, never one for all.
//!
//! The computer's networks are looked at every few seconds and after it has slept. Whether one may be
//! served is decided here from what Windows says of it, not left to the firewall, which can hold an old
//! rule that lets the app be reached from anywhere.

use super::Hub;
use super::door;
use super::roster::Close;
use super::wire::pc::Address;
use crate::http_server::{ConnectionLimits, serve_admitting};
use crate::i18n::tr;
use crate::model::link::{
    AddressState, AddressView, Blocked, NetworkChoice, PickedNetwork, Route, ServerState,
    TAILSCALE_NETWORK,
};
use crate::service::net::interfaces::{Adapter, Category};
use local_charts_market_core::lock::lock;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// How often the networks are looked at.
pub(super) const LOOK: Duration = Duration::from_secs(5);
/// How long a look may take. A network nobody can say anything of is not served meanwhile.
const SCAN: Duration = Duration::from_secs(3);
/// How far behind the wall clock a look may be before the computer must have slept.
const SLEPT: Duration = Duration::from_secs(10);
/// Where the port is picked from: below what systems hand out for outgoing connections.
const PORTS: std::ops::Range<u16> = 20_000..45_000;
/// Ports tried before giving up until the next look.
const TRIES: usize = 50;
/// Connections that may be signing in at once, over all addresses; the door keeps a lower count.
const CONNECTIONS: usize = 64;

/// `ifType` of wired and Wi-Fi adapters.
const ETHERNET: u32 = 6;
const WIFI: u32 = 71;

/// A range of addresses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Prefix {
    pub address: IpAddr,
    pub length: u8,
}

impl Prefix {
    pub(super) fn contains(self, ip: IpAddr) -> bool {
        match (self.address, ip.to_canonical()) {
            (IpAddr::V4(own), IpAddr::V4(ip)) if self.length <= 32 => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.length))
                    .unwrap_or(0);
                own.to_bits() & mask == ip.to_bits() & mask
            }
            (IpAddr::V6(own), IpAddr::V6(ip)) if self.length <= 128 => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.length))
                    .unwrap_or(0);
                own.to_bits() & mask == ip.to_bits() & mask
            }
            _ => false,
        }
    }
}

/// An address to serve, and who may reach it there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Place {
    pub address: IpAddr,
    pub route: Route,
    pub from: Vec<Prefix>,
}

fn tailscale() -> [Prefix; 2] {
    [
        Prefix {
            address: IpAddr::from([100, 64, 0, 0]),
            length: 10,
        },
        Prefix {
            address: IpAddr::from([0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0]),
            length: 48,
        },
    ]
}

fn is_tailscale(ip: IpAddr) -> bool {
    tailscale().iter().any(|range| range.contains(ip))
}

/// Whether `ip` is of a home or office network: RFC 1918, or the IPv6 range for the same.
fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local() && !is_tailscale(ip.into()),
    }
}

/// Whether the adapter is Tailscale's own. Some providers hand out addresses of its range, so the range
/// alone is not enough.
fn is_tailscales(adapter: &Adapter) -> bool {
    adapter.description.starts_with("Tailscale")
}

/// The networks this computer is on that could be served, for the user to pick from. Other tunnels and
/// virtual adapters are left out.
pub(crate) fn choices(adapters: &[Adapter]) -> Vec<NetworkChoice> {
    let mut choices: Vec<NetworkChoice> = Vec::new();
    for adapter in adapters {
        if is_tailscales(adapter) {
            let addresses: Vec<IpAddr> = adapter
                .addresses
                .iter()
                .map(|(ip, _)| *ip)
                .filter(|ip| is_tailscale(*ip))
                .collect();
            if !addresses.is_empty() {
                choices.push(NetworkChoice {
                    id: TAILSCALE_NETWORK.to_owned(),
                    name: "Tailscale".to_owned(),
                    route: Route::Tailscale,
                    addresses,
                    blocked: None,
                    suggested: true,
                });
            }
            continue;
        }
        let addresses: Vec<IpAddr> = adapter
            .addresses
            .iter()
            .map(|(ip, _)| *ip)
            .filter(|ip| is_private(*ip))
            .collect();
        if !matches!(adapter.kind, ETHERNET | WIFI) || adapter.is_virtual || addresses.is_empty() {
            continue;
        }
        let (id, name, blocked) = match &adapter.network {
            Some(network) => (
                network.id.clone(),
                network.name.clone(),
                match network.category {
                    Category::Public => Some(Blocked::Public),
                    Category::Private | Category::Domain => None,
                },
            ),
            None => (
                format!("adapter:{}", adapter.id),
                adapter.name.clone(),
                Some(Blocked::Unknown),
            ),
        };
        // A laptop can be on one network by cable and by Wi-Fi.
        match choices.iter_mut().find(|choice| choice.id == id) {
            Some(choice) => {
                choice.addresses.extend(addresses);
                choice.suggested |= adapter.is_default && choice.blocked.is_none();
            }
            None => choices.push(NetworkChoice {
                id,
                name,
                route: Route::Lan,
                addresses,
                suggested: adapter.is_default && blocked.is_none(),
                blocked,
            }),
        }
    }
    // A VPN that takes all traffic is what leads out instead of the home network, which is still where
    // the phone is.
    let tunnelled = adapters.iter().any(|adapter| {
        adapter.is_default
            && !is_tailscales(adapter)
            && (!matches!(adapter.kind, ETHERNET | WIFI) || adapter.is_virtual)
    });
    if tunnelled {
        for choice in choices
            .iter_mut()
            .filter(|choice| choice.route == Route::Lan)
        {
            choice.suggested = choice.blocked.is_none();
        }
    }
    choices
}

/// The addresses to serve now: those of the networks the user picked that may be served.
pub(crate) fn places(adapters: &[Adapter], picked: &[PickedNetwork]) -> Vec<Place> {
    let allowed: Vec<NetworkChoice> = choices(adapters)
        .into_iter()
        .filter(|choice| {
            choice.blocked.is_none() && picked.iter().any(|picked| picked.id == choice.id)
        })
        .collect();
    let mut places = Vec::new();
    for adapter in adapters {
        for (address, length) in &adapter.addresses {
            let Some(choice) = allowed
                .iter()
                .find(|choice| choice.addresses.contains(address))
            else {
                continue;
            };
            let from = match choice.route {
                Route::Tailscale => tailscale().to_vec(),
                Route::Lan => vec![neighbours(*address, *length)],
            };
            places.push(Place {
                address: *address,
                route: choice.route,
                from,
            });
        }
    }
    places
}

/// Who shares the network of `address`: its prefix, and never more than the private range it is in. The
/// length comes from the network's own DHCP server, which can say anything.
fn neighbours(address: IpAddr, length: u8) -> Prefix {
    let least = match address {
        IpAddr::V4(ip) => match ip.octets()[0] {
            10 => 8,
            172 => 12,
            _ => 16,
        },
        // What one site is given of the private range.
        IpAddr::V6(_) => 48,
    };
    Prefix {
        address,
        length: length.max(least),
    }
}

/// Finds the [`Place`]s of the picked networks. Blocks.
pub(crate) type Scan = Arc<dyn Fn(&[PickedNetwork]) -> Result<Vec<Place>, String> + Send + Sync>;

/// What the user wants of the listeners.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Wanted {
    pub networks: Vec<PickedNetwork>,
    pub port: Option<u16>,
    /// Raised to have another port picked.
    pub another_port: u64,
}

/// How the networks are looked at.
pub(super) struct Looks {
    pub scan: Scan,
    pub every: Duration,
    /// Something has changed: look at once.
    pub now: Arc<tokio::sync::Notify>,
}

struct Listening {
    place: Place,
    left: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// Keeps the listeners to what is wanted until `stop`.
pub(super) async fn keep_listening(
    hub: Arc<Hub>,
    tls: tokio_rustls::TlsAcceptor,
    looks: Looks,
    mut wanted: watch::Receiver<Wanted>,
    stop: CancellationToken,
) {
    let mut listening: BTreeMap<IpAddr, Listening> = BTreeMap::new();
    let first = wanted.borrow().clone();
    let (mut port, mut picks) = (first.port, first.another_port);
    let mut looked = SystemTime::now();
    'look: loop {
        let asked = wanted.borrow_and_update().clone();
        let networks = asked.networks.clone();
        let scanner = Arc::clone(&looks.scan);
        let mut scanning = tokio::task::spawn_blocking(move || scanner(&networks));
        let found = tokio::select! {
            () = stop.cancelled() => break,
            found = tokio::time::timeout(SCAN, &mut scanning) => found,
        };
        let Ok(found) = found else {
            for (_, held) in std::mem::take(&mut listening) {
                held.left.cancel();
            }
            let trouble = tr!("Windows does not say which networks this computer is on.");
            publish(&hub, port, Vec::new(), Some(trouble.to_owned()));
            // No second one is begun beside it. What it says in the end is old by then.
            tokio::select! {
                () = stop.cancelled() => break,
                _ = scanning => continue 'look,
            }
        };
        let found = found.unwrap_or_else(|error| Err(error.to_string()));
        // A network that cannot be read is not served.
        let (places, trouble) = match found {
            Ok(places) => (places, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let now = SystemTime::now();
        let slept = now
            .duration_since(looked)
            .is_ok_and(|passed| passed > looks.every + SLEPT + SCAN);
        looked = now;
        if slept {
            hub.roster.close_all(Close::LeftNetwork, false);
            hub.desk.read_again();
        }
        if asked.another_port != picks {
            picks = asked.another_port;
            port = None;
        }
        // Gone, moved to another network, or made again after sleep: Windows does not promise that a listener
        // outlives its address.
        let gone: Vec<IpAddr> = listening
            .iter()
            .filter(|(_, held)| slept || port.is_none() || !places.contains(&held.place))
            .map(|(address, _)| *address)
            .collect();
        for address in gone {
            if let Some(held) = listening.remove(&address) {
                held.left.cancel();
                let _ = held.task.await;
            }
        }
        let mut trouble = trouble;
        if let Some(error) = hub.roster.take_repair() {
            trouble = Some(tr!(
                "The phone is refused, but this could not be saved: {error}. Keep Local Charts open while it tries again.",
                error = error
            ));
            let roster = Arc::clone(&hub.roster);
            tokio::task::spawn_blocking(move || roster.repair());
        }
        let mut opened = Vec::new();
        if port.is_none() && !places.is_empty() {
            match pick_port(&places, TcpListener::bind).await {
                Some((picked, listeners)) => {
                    let keep = Arc::clone(&hub.keep);
                    let saved = tokio::task::spawn_blocking(move || keep.save_port(picked)).await;
                    match saved.unwrap_or_else(|error| Err(error.to_string())) {
                        Ok(()) => {
                            port = Some(picked);
                            opened = listeners;
                        }
                        Err(error) => trouble = Some(error),
                    }
                }
                None => trouble = Some(tr!("No free port was found.").to_owned()),
            }
        }
        let mut views = Vec::new();
        for place in &places {
            let Some(port) = port else { break };
            let state = if listening.contains_key(&place.address) {
                AddressState::Listening
            } else {
                let ready = opened
                    .iter()
                    .position(|(address, _)| *address == place.address)
                    .map(|index| opened.swap_remove(index).1);
                let bound = match ready {
                    Some(listener) => Ok(listener),
                    None => TcpListener::bind((place.address, port)).await,
                };
                match bound {
                    Ok(listener) => {
                        let held = serve(&hub, &tls, listener, place.clone());
                        listening.insert(place.address, held);
                        AddressState::Listening
                    }
                    Err(error) => unserved(&error),
                }
            };
            views.push(AddressView {
                address: place.address,
                route: place.route,
                state,
            });
        }
        publish(&hub, port, views, trouble);
        tokio::select! {
            () = stop.cancelled() => break,
            () = tokio::time::sleep(looks.every) => {}
            () = looks.now.notified() => {}
            changed = wanted.changed() => if changed.is_err() { break },
        }
    }
    for (_, held) in listening {
        held.left.cancel();
    }
}

fn serve(
    hub: &Arc<Hub>,
    tls: &tokio_rustls::TlsAcceptor,
    listener: TcpListener,
    place: Place,
) -> Listening {
    let left = CancellationToken::new();
    let router = door::router(Arc::clone(hub), left.clone());
    let limits = ConnectionLimits {
        max_connections: CONNECTIONS,
        tls_handshake_timeout: door::PATIENCE,
        header_read_timeout: door::PATIENCE,
        ..ConnectionLimits::default()
    };
    let (gate, from) = (Arc::clone(hub.gates.of(place.route)), place.from.clone());
    let task = tokio::spawn(serve_admitting(
        listener,
        router,
        limits,
        Some(tls.clone()),
        move |peer, end| {
            from.iter()
                .any(|range| range.contains(peer.ip))
                .then(|| gate.enter(peer.ip, Instant::now(), end.clone()))?
        },
        left.clone(),
    ));
    Listening { place, left, task }
}

/// Whether another port would do where this one could not be had. Windows says "in use" only of a port that
/// is taken on the same address or shared. One that a program holds for itself on every address, or that
/// Windows keeps back, is "not permitted".
fn is_of_the_port(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{AddrInUse, PermissionDenied};
    matches!(error.kind(), AddrInUse | PermissionDenied)
}

/// How an address stands that could not be listened on.
pub(super) fn unserved(error: &std::io::Error) -> AddressState {
    if is_of_the_port(error) {
        AddressState::PortInUse
    } else {
        AddressState::Failed(error.to_string())
    }
}

/// A port that is free on every address, and the listeners that show it. `bind` listens on one.
pub(super) async fn pick_port(
    places: &[Place],
    bind: impl AsyncFn((IpAddr, u16)) -> std::io::Result<TcpListener>,
) -> Option<(u16, Vec<(IpAddr, TcpListener)>)> {
    'port: for _ in 0..TRIES {
        let random = getrandom::u32().ok()?;
        let width = u32::from(PORTS.end - PORTS.start);
        let port = PORTS.start + (random % width) as u16;
        let mut listeners = Vec::new();
        for place in places {
            match bind((place.address, port)).await {
                Ok(listener) => listeners.push((place.address, listener)),
                Err(error) if is_of_the_port(&error) => continue 'port,
                // The address is the trouble and not the port. The others are not held up by it, and it is
                // tried and reported by itself.
                Err(_) => {}
            }
        }
        return Some((port, listeners));
    }
    None
}

fn publish(hub: &Hub, port: Option<u16>, addresses: Vec<AddressView>, trouble: Option<String>) {
    let routes: Vec<Address> = addresses
        .iter()
        .filter(|view| view.state == AddressState::Listening)
        .map(|view| Address {
            address: view.address,
            kind: view.route,
        })
        .collect();
    let next = (port.unwrap_or_default(), routes);
    hub.routes.send_if_modified(|held| {
        let changed = *held != next;
        if changed {
            *held = next;
        }
        changed
    });
    let state = trouble.map_or(ServerState::On, ServerState::Failed);
    let mut shown = lock(&hub.shown);
    if shown.state != state || shown.port != port || shown.addresses != addresses {
        shown.state = state;
        shown.port = port;
        shown.addresses = addresses;
        drop(shown);
        hub.redraw.notify();
    }
}
