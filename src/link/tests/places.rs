//! What may be served: only networks the user picked, and of those only what cannot be reached from
//! outside.

use crate::link::listen::{choices, places};
use crate::model::link::{Blocked, PickedNetwork, Route, TAILSCALE_NETWORK};
use crate::service::net::interfaces::{Adapter, Category, Network};
use std::net::IpAddr;

fn adapter(description: &str, kind: u32, addresses: &[(&str, u8)]) -> Adapter {
    Adapter {
        id: format!("{{{description}}}"),
        name: description.to_owned(),
        description: description.to_owned(),
        kind,
        is_virtual: false,
        is_default: false,
        addresses: addresses
            .iter()
            .map(|(ip, length)| (ip.parse().unwrap(), *length))
            .collect(),
        network: Some(Network {
            id: description.to_owned(),
            name: format!("{description} network"),
            category: Category::Private,
        }),
    }
}

fn pick(ids: &[&str]) -> Vec<PickedNetwork> {
    ids.iter()
        .map(|id| PickedNetwork {
            id: (*id).to_owned(),
            name: String::new(),
        })
        .collect()
}

fn served(adapters: &[Adapter]) -> Vec<String> {
    let all: Vec<&str> = adapters
        .iter()
        .filter_map(|adapter| Some(adapter.network.as_ref()?.id.as_str()))
        .chain([TAILSCALE_NETWORK])
        .collect();
    places(adapters, &pick(&all))
        .iter()
        .map(|place| place.address.to_string())
        .collect()
}

#[test]
fn only_private_addresses_of_picked_private_networks_are_served() {
    let wifi = adapter(
        "Wi-Fi",
        71,
        &[
            ("192.168.1.20", 24),
            ("fd12:3456::20", 64),
            ("2001:db8::20", 64),
            ("fe80::1", 64),
            ("169.254.3.4", 16),
            ("8.8.4.4", 24),
        ],
    );
    let wired = adapter("Ethernet", 6, &[("10.0.0.7", 8)]);
    let both = [wifi.clone(), wired.clone()];
    assert_eq!(served(&both), ["192.168.1.20", "fd12:3456::20", "10.0.0.7"]);
    assert_eq!(places(&both, &pick(&["Ethernet"])).len(), 1);
    assert!(places(&both, &[]).is_empty());

    let mut public = wifi.clone();
    public.network.as_mut().unwrap().category = Category::Public;
    let mut unknown = wired.clone();
    unknown.network = None;
    let mut domain = adapter("Office", 6, &[("172.16.0.9", 12)]);
    domain.network.as_mut().unwrap().category = Category::Domain;
    let mut hyper_v = adapter("vEthernet", 6, &[("172.20.0.1", 20)]);
    hyper_v.is_virtual = true;
    let all = [
        public,
        unknown,
        domain,
        hyper_v,
        // A provider's own network in Tailscale's range, a VPN, a phone, loopback, all addresses.
        adapter("Cable", 6, &[("100.70.1.2", 10)]),
        adapter("NordLynx", 53, &[("10.5.0.2", 16)]),
        adapter("Mobile", 243, &[("10.9.0.2", 24)]),
        adapter("Loopback", 24, &[("127.0.0.1", 8), ("::1", 128)]),
        adapter("Odd", 6, &[("0.0.0.0", 0), ("::", 0)]),
    ];
    assert_eq!(served(&all), ["172.16.0.9"]);
    let offered = choices(&all);
    let blocked: Vec<_> = offered
        .iter()
        .map(|choice| (choice.name.as_str(), choice.blocked))
        .collect();
    assert_eq!(
        blocked,
        [
            ("Wi-Fi network", Some(Blocked::Public)),
            ("Ethernet", Some(Blocked::Unknown)),
            ("Office network", None),
        ]
    );
}

#[test]
fn tailscale_is_its_own_adapter_with_its_own_addresses() {
    let mut tailscale = adapter(
        "Tailscale Tunnel",
        53,
        &[
            ("100.101.102.103", 32),
            ("fd7a:115c:a1e0::1234", 128),
            ("169.254.83.107", 16),
        ],
    );
    // Windows marks it Public as often as not; the devices on it are the user's.
    tailscale.network.as_mut().unwrap().category = Category::Public;
    let found = places(&[tailscale.clone()], &pick(&[TAILSCALE_NETWORK]));
    let addresses: Vec<_> = found
        .iter()
        .map(|place| place.address.to_string())
        .collect();
    assert_eq!(addresses, ["100.101.102.103", "fd7a:115c:a1e0::1234"]);
    assert!(found.iter().all(|place| place.route == Route::Tailscale));
    let from = |ip: &str| {
        let ip: IpAddr = ip.parse().unwrap();
        found[0].from.iter().any(|range| range.contains(ip))
    };
    assert!(from("100.64.0.1") && from("fd7a:115c:a1e0:ab12::9"));
    assert!(!from("192.168.1.5") && !from("100.128.0.1") && !from("fd7a:115c:a1e1::9"));
    assert!(places(&[tailscale], &[]).is_empty());
}

#[test]
fn a_peer_must_be_on_the_same_link() {
    let wifi = adapter("Wi-Fi", 71, &[("192.168.1.20", 24)]);
    let place = places(&[wifi], &pick(&["Wi-Fi"])).remove(0);
    let from = |ip: &str| {
        place
            .from
            .iter()
            .any(|range| range.contains(ip.parse().unwrap()))
    };
    assert!(from("192.168.1.99") && from("::ffff:192.168.1.99"));
    for other in [
        "192.168.2.1",
        "100.101.1.1",
        "8.8.8.8",
        "127.0.0.1",
        "fd12::1",
    ] {
        assert!(!from(other), "{other}");
    }
}

/// A network that says it holds the whole internet does not make a stranger a neighbour.
#[test]
fn a_network_that_claims_too_much_is_cut_to_the_private_range() {
    for (own, claims, near, far) in [
        ("192.168.1.20", 0, "192.168.7.1", ["8.8.8.8", "10.0.0.5"]),
        ("172.16.0.9", 4, "172.31.0.1", ["172.32.0.1", "8.8.8.8"]),
        ("10.0.0.7", 1, "10.200.0.1", ["11.0.0.1", "192.168.1.1"]),
        (
            "fd12:3456:789a::20",
            0,
            "fd12:3456:789a:9::1",
            ["2001:db8::1", "fd12:3456:789b::1"],
        ),
    ] {
        let wifi = adapter("Wi-Fi", 71, &[(own, claims)]);
        let place = places(&[wifi], &pick(&["Wi-Fi"])).remove(0);
        let from = |ip: &str| {
            let ip: IpAddr = ip.parse().unwrap();
            place.from.iter().any(|range| range.contains(ip))
        };
        assert!(from(near), "{near}");
        for ip in far {
            assert!(!from(ip), "{own}/{claims} lets {ip} in");
        }
    }
}

#[test]
fn the_first_suggestion_is_tailscale_and_the_private_network_that_leads_out() {
    let mut wifi = adapter("Wi-Fi", 71, &[("192.168.1.20", 24)]);
    wifi.is_default = true;
    let lab = adapter("Lab", 6, &[("10.0.0.7", 8)]);
    let tailscale = adapter("Tailscale", 53, &[("100.101.102.103", 32)]);
    let suggested = |adapters: &[Adapter]| -> Vec<String> {
        choices(adapters)
            .into_iter()
            .filter(|choice| choice.suggested)
            .map(|choice| choice.id)
            .collect()
    };
    assert_eq!(
        suggested(&[wifi.clone(), lab.clone(), tailscale]),
        ["Wi-Fi", TAILSCALE_NETWORK]
    );
    // A VPN leads out: the phone is still on the home network.
    let mut vpn = adapter("NordLynx", 53, &[("10.5.0.2", 16)]);
    vpn.is_default = true;
    let mut behind = wifi.clone();
    behind.is_default = false;
    assert_eq!(suggested(&[vpn.clone(), behind.clone()]), ["Wi-Fi"]);
    behind.network.as_mut().unwrap().category = Category::Public;
    assert!(suggested(&[vpn, behind]).is_empty());

    wifi.network.as_mut().unwrap().category = Category::Public;
    assert!(suggested(&[wifi, lab]).is_empty());
}
