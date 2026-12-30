//! The phone link's settings and what its page shows. The link itself is `crate::link`; the design is
//! docs/phone-link.md.

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// `setting` key of [`LinkSettings`]: this computer's own, never synced.
pub const SETTINGS_KEY: &str = "localCharts.phoneLink";
/// `setting` key of the paired phones ([`Phone`]).
pub const PHONES_KEY: &str = "localCharts.phoneLink.phones";
/// Phones that can be paired at once.
pub const MAX_PHONES: usize = 8;

/// What the user chose. Off until they turn it on.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkSettings {
    pub enabled: bool,
    /// Picked once by the app and then kept: the phones have it from their pairing code.
    pub port: Option<u16>,
    /// `None` until the user has chosen, so the first page can suggest some.
    pub networks: Option<Vec<PickedNetwork>>,
    /// A new certificate was asked for and is not made yet. Until it is, nothing is served: the old one
    /// may be in somebody else's hands.
    pub renew: bool,
}

/// How a phone reaches an address.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Lan,
    Tailscale,
}

/// A network the link may be used on. The choice is the network's and not its adapter's, so another
/// Wi-Fi is not served until it is picked too.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PickedNetwork {
    /// Windows' id of the network; [`TAILSCALE_NETWORK`] for Tailscale.
    pub id: String,
    pub name: String,
}

/// The id of the one network that is known by its adapter.
pub const TAILSCALE_NETWORK: &str = "tailscale";

/// A phone the user paired.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// SHA-256 of the key the phone made, in hex. The key itself is never kept.
    pub key: String,
    pub added_ms: i64,
    #[serde(default)]
    pub last_connected_ms: Option<i64>,
}

/// Why a network cannot be picked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Blocked {
    /// Windows marks it Public.
    Public,
    /// Windows did not say what it is.
    Unknown,
}

/// A network this computer is on, as the page lists it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetworkChoice {
    pub id: String,
    pub name: String,
    pub route: Route,
    pub addresses: Vec<IpAddr>,
    pub blocked: Option<Blocked>,
    /// Picked for a user who has not chosen yet.
    pub suggested: bool,
}

impl NetworkChoice {
    pub fn picked(&self) -> PickedNetwork {
        PickedNetwork {
            id: self.id.clone(),
            name: self.name.clone(),
        }
    }
}

/// How one address is doing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AddressState {
    Listening,
    /// Another program has the port. Tried again every few seconds.
    PortInUse,
    Failed(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddressView {
    pub address: IpAddr,
    pub route: Route,
    pub state: AddressState,
}

/// How Gateway stands, as the phones are told.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayStatus {
    #[default]
    Unknown,
    Connected,
    Closed,
    SignedOut,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ServerState {
    #[default]
    Off,
    Starting,
    On,
    /// It cannot run, and why.
    Failed(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhoneView {
    pub id: String,
    pub name: String,
    pub last_connected_ms: Option<i64>,
    pub connected: bool,
}

/// Where the pairing code the page asked for stands.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum CodeState {
    #[default]
    None,
    Waiting {
        seconds_left: u64,
    },
    /// A phone used it and waits for the user to allow it.
    Asking {
        name: String,
        /// The number that phone shows too.
        check: String,
        /// It was allowed, which could not be saved. It can be allowed again.
        error: Option<String>,
    },
    /// This phone used it.
    Used(String),
    Expired,
    /// The user did not allow the phone that used it.
    Denied,
    /// Two phones sent it. Neither was let in.
    Contested,
}

/// Everything the page shows of a running link. Compared by the page to know when to redraw.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LinkView {
    pub state: ServerState,
    pub port: Option<u16>,
    pub addresses: Vec<AddressView>,
    pub phones: Vec<PhoneView>,
    pub gateway: GatewayStatus,
    pub code: CodeState,
}

impl LinkView {
    pub fn is_listening(&self) -> bool {
        self.addresses
            .iter()
            .any(|address| address.state == AddressState::Listening)
    }
}
