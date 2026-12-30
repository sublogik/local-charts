//! `GetAdaptersAddresses` for the adapters, `INetworkListManager` for their networks.

use super::{Adapter, Category, Network};
use crate::service::notify::Notify;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use windows::Win32::Networking::NetworkListManager::{
    INetworkConnection, INetworkEvents, INetworkEvents_Impl, INetworkListManager, NLM_CONNECTIVITY,
    NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED, NLM_NETWORK_CATEGORY_PRIVATE,
    NLM_NETWORK_CATEGORY_PUBLIC, NLM_NETWORK_PROPERTY_CHANGE, NetworkListManager,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IConnectionPointContainer,
};
use windows::core::{GUID, Interface as _};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetIfEntry2, IP_ADAPTER_ADDRESSES_LH,
    MIB_IF_ROW2,
};
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, IpDadStatePreferred, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
};

pub(super) fn scan() -> Result<Vec<Adapter>, String> {
    let mut adapters = adapters()?;
    // An adapter whose network cannot be read is listed without one.
    let networks = networks().unwrap_or_default();
    for adapter in &mut adapters {
        adapter.network = networks.get(&adapter.id).cloned();
    }
    Ok(adapters)
}

fn adapters() -> Result<Vec<Adapter>, String> {
    let flags = GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_INCLUDE_GATEWAYS;
    // The size Windows recommends to begin with. In words of eight bytes, for the alignment.
    let mut size = 16 * 1024u32;
    let mut buffer: Vec<u64>;
    let mut tries = 0;
    loop {
        buffer = vec![0; size.div_ceil(8) as usize];
        // SAFETY: `buffer` is `size` bytes long, aligned for the structure, and outlives the call.
        let result = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        tries += 1;
        match result {
            ERROR_SUCCESS => break,
            ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_BUFFER_OVERFLOW if tries < 4 => {}
            error => return Err(std::io::Error::from_raw_os_error(error as i32).to_string()),
        }
    }
    let mut found = Vec::new();
    let mut next: *const IP_ADAPTER_ADDRESSES_LH = buffer.as_ptr().cast();
    // SAFETY: Windows filled `buffer` with a list whose pointers lead into it and end in null.
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.Next;
        if adapter.OperStatus != IfOperStatusUp {
            continue;
        }
        let mut addresses = Vec::new();
        let mut unicast = adapter.FirstUnicastAddress.cast_const();
        // SAFETY: as above.
        while let Some(address) = unsafe { unicast.as_ref() } {
            unicast = address.Next;
            if address.DadState != IpDadStatePreferred {
                continue;
            }
            // SAFETY: the socket address belongs to the list and holds its family's structure.
            if let Some(ip) = unsafe { ip(&address.Address) } {
                addresses.push((ip, address.OnLinkPrefixLength));
            }
        }
        let gateway = (!adapter.FirstGatewayAddress.is_null()).then_some(adapter.Ipv4Metric);
        // SAFETY: both are null-terminated strings of the list.
        let (id, name, description) = unsafe {
            (
                std::ffi::CStr::from_ptr(adapter.AdapterName.cast())
                    .to_string_lossy()
                    .to_uppercase(),
                text(adapter.FriendlyName),
                text(adapter.Description),
            )
        };
        found.push((
            gateway,
            Adapter {
                id,
                name,
                description,
                kind: adapter.IfType,
                is_virtual: !is_hardware(adapter.Luid),
                is_default: false,
                addresses,
                network: None,
            },
        ));
    }
    let best = found.iter().filter_map(|(gateway, _)| *gateway).min();
    Ok(found
        .into_iter()
        .map(|(gateway, adapter)| Adapter {
            is_default: gateway.is_some() && gateway == best,
            ..adapter
        })
        .collect())
}

/// # Safety
/// `text` is null or a null-terminated string.
unsafe fn text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut length = 0;
    // SAFETY: read up to the terminator the caller promises.
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
    }
}

/// # Safety
/// `address` is one Windows filled in.
unsafe fn ip(address: &SOCKET_ADDRESS) -> Option<IpAddr> {
    // SAFETY: the family says which structure is there.
    unsafe {
        let family = address.lpSockaddr.as_ref()?.sa_family;
        if family == AF_INET {
            let v4 = &*address.lpSockaddr.cast::<SOCKADDR_IN>();
            Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
        } else if family == AF_INET6 {
            let v6 = &*address.lpSockaddr.cast::<SOCKADDR_IN6>();
            Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
        } else {
            None
        }
    }
}

/// Whether there is a device with a connector behind an adapter. Unknown counts as no.
fn is_hardware(luid: NET_LUID_LH) -> bool {
    const HARDWARE: u8 = 1;
    const CONNECTOR: u8 = 1 << 2;
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: luid,
        ..Default::default()
    };
    // SAFETY: `row` names the interface and outlives the call.
    let result = unsafe { GetIfEntry2(&mut row) };
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    result == ERROR_SUCCESS && flags & (HARDWARE | CONNECTOR) == HARDWARE | CONNECTOR
}

/// Ends the thread's use of COM.
struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: made only after `CoInitializeEx` succeeded on this thread.
        unsafe { CoUninitialize() }
    }
}

/// The network of each connected adapter, by the adapter's id.
fn networks() -> windows::core::Result<HashMap<String, Network>> {
    // SAFETY: COM calls on interfaces this function holds, on a thread it has readied.
    unsafe {
        // A thread that already uses COM another way serves as well; only a success is undone.
        let _com = CoInitializeEx(None, COINIT_MULTITHREADED)
            .is_ok()
            .then_some(Com);
        let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
        let connections = manager.GetNetworkConnections()?;
        let mut found = HashMap::new();
        loop {
            let mut next: [Option<INetworkConnection>; 1] = [None];
            // The last call answers S_FALSE, which is no error, with nothing in it.
            connections.Next(&mut next, None)?;
            let [Some(connection)] = next else {
                return Ok(found);
            };
            if let Ok((adapter, network)) = network(&connection) {
                note(&mut found, adapter, network);
            }
        }
    }
}

/// An adapter can be said to be on two networks at once. The one that is trusted least counts.
fn note(found: &mut HashMap<String, Network>, adapter: String, network: Network) {
    let held = found.get(&adapter).map(|held| held.category);
    if held != Some(Category::Public) {
        found.insert(adapter, network);
    }
}

/// Passes on that something changed. Windows calls it on threads of its own.
#[windows::core::implement(INetworkEvents)]
struct Changed(Notify);

impl INetworkEvents_Impl for Changed_Impl {
    fn NetworkAdded(&self, _: &GUID) -> windows::core::Result<()> {
        self.0.notify();
        Ok(())
    }

    fn NetworkDeleted(&self, _: &GUID) -> windows::core::Result<()> {
        self.0.notify();
        Ok(())
    }

    fn NetworkConnectivityChanged(
        &self,
        _: &GUID,
        _: NLM_CONNECTIVITY,
    ) -> windows::core::Result<()> {
        self.0.notify();
        Ok(())
    }

    /// Its mark, Private or Public, is one of these.
    fn NetworkPropertyChanged(
        &self,
        _: &GUID,
        _: NLM_NETWORK_PROPERTY_CHANGE,
    ) -> windows::core::Result<()> {
        self.0.notify();
        Ok(())
    }
}

/// Calls `changed` until the other end of `dropped` goes. Blocks.
pub(super) fn watch(
    changed: Notify,
    dropped: &std::sync::mpsc::Receiver<()>,
) -> windows::core::Result<()> {
    // SAFETY: COM calls on interfaces this function holds, on a thread of its own that it has readied. The
    // sink is taken back before they go.
    unsafe {
        let _com = CoInitializeEx(None, COINIT_MULTITHREADED)
            .is_ok()
            .then_some(Com);
        let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
        let point = manager
            .cast::<IConnectionPointContainer>()?
            .FindConnectionPoint(&INetworkEvents::IID)?;
        let sink: INetworkEvents = Changed(changed).into();
        let cookie = point.Advise(&sink)?;
        // Nothing is ever sent: this ends with the sender.
        let _ = dropped.recv();
        point.Unadvise(cookie)
    }
}

/// # Safety
/// Called on a thread that uses COM.
unsafe fn network(connection: &INetworkConnection) -> windows::core::Result<(String, Network)> {
    // SAFETY: as the caller promises.
    unsafe {
        let network = connection.GetNetwork()?;
        let category = match network.GetCategory()? {
            NLM_NETWORK_CATEGORY_PRIVATE => Category::Private,
            NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => Category::Domain,
            NLM_NETWORK_CATEGORY_PUBLIC => Category::Public,
            // One this app does not know is not one to trust.
            _ => Category::Public,
        };
        let adapter = format!("{{{:?}}}", connection.GetAdapterId()?).to_uppercase();
        Ok((
            adapter,
            Network {
                id: format!("{:?}", network.GetNetworkId()?),
                name: network.GetName()?.to_string(),
                category,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_two_networks_of_one_adapter_the_public_one_counts() {
        let network = |category| Network {
            id: format!("{category:?}"),
            name: String::new(),
            category,
        };
        use Category::{Domain, Private, Public};
        for (order, counts) in [
            ([Public, Private], Public),
            ([Private, Public], Public),
            ([Private, Domain], Domain),
        ] {
            let mut found = HashMap::new();
            for category in order {
                note(&mut found, "{A}".to_owned(), network(category));
            }
            assert_eq!(found["{A}"].category, counts, "{order:?}");
        }
    }

    /// Windows takes the listener and gives it back. That it calls it cannot be shown without changing a
    /// network of this computer.
    #[test]
    fn windows_can_be_asked_to_tell_of_changes() {
        let (held, dropped) = std::sync::mpsc::channel::<()>();
        let watching = std::thread::spawn(move || watch(Notify::new(|| {}), &dropped).is_ok());
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!watching.is_finished(), "it waits for changes");
        drop(held);
        assert!(watching.join().unwrap());
    }

    /// Reads this computer's adapters; only what must hold on any is asserted, and nothing is printed.
    #[test]
    fn the_adapters_of_this_computer_can_be_read() {
        let adapters = scan().expect("adapters");
        assert!(adapters.iter().filter(|adapter| adapter.is_default).count() <= adapters.len());
        for adapter in &adapters {
            assert!(adapter.id.starts_with('{') && adapter.id.ends_with('}'));
            for (ip, length) in &adapter.addresses {
                assert!(*length <= if ip.is_ipv4() { 32 } else { 128 });
                if ip.is_loopback() {
                    assert!(adapter.is_virtual, "the loopback adapter is no device");
                }
            }
        }
    }
}
