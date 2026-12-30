//! The network adapters of this computer, their addresses, and what Windows says of the network each is
//! on. Read by the phone link to decide what it may serve (`link::listen`); nothing is decided here.
//!
//! Windows only. Elsewhere there are none, so nothing is ever served.

#[cfg(windows)]
mod windows;

use crate::service::notify::Notify;
use std::net::IpAddr;

/// How far Windows trusts a network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Category {
    Public,
    Private,
    Domain,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Network {
    pub id: String,
    pub name: String,
    pub category: Category,
}

/// An adapter that is up.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Adapter {
    pub id: String,
    /// As the user can rename it.
    pub name: String,
    /// As its driver names it.
    pub description: String,
    /// `ifType` of the IANA list: 6 is Ethernet, 71 Wi-Fi.
    pub kind: u32,
    /// Made by software (Hyper-V, a virtual machine's host), whatever `kind` says.
    pub is_virtual: bool,
    /// It holds the route to the internet.
    pub is_default: bool,
    /// Each with the length of the prefix that is on its link.
    pub addresses: Vec<(IpAddr, u8)>,
    /// `None` where Windows did not say.
    pub network: Option<Network>,
}

/// Windows saying that networks changed, for as long as this is held.
pub(crate) struct Watch(
    #[expect(dead_code, reason = "held for its drop")] std::sync::mpsc::Sender<()>,
);

/// Calls `changed` whenever Windows connects to, leaves or marks a network anew: at once, where [`scan`]
/// only tells when it is asked. It may call for less than that, and says nothing of what changed.
pub(crate) fn watch(changed: Notify) -> Result<Watch, String> {
    let (held, dropped) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("network-watch".to_owned())
        .spawn(move || {
            #[cfg(windows)]
            let _ = windows::watch(changed, &dropped);
            #[cfg(not(windows))]
            drop((changed, dropped));
        })
        .map_err(|error| error.to_string())?;
    Ok(Watch(held))
}

/// The adapters that are up now. Blocks for some milliseconds.
pub(crate) fn scan() -> Result<Vec<Adapter>, String> {
    #[cfg(windows)]
    {
        windows::scan()
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}
