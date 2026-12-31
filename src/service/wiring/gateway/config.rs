//! Where Trader Workstation or IB Gateway listens: the one setting of the Interactive Brokers
//! source. It holds no key or password (the program is signed in itself), so nothing here is
//! secret.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// The `setting` key. Local only: it names a program on this computer.
pub const KEY: &str = "ibkr.connection";

/// The ports the two programs listen on by default: Trader Workstation live and paper, IB
/// Gateway live and paper. With no port saved they are tried in this order.
pub const DEFAULT_PORTS: [u16; 4] = [7496, 7497, 4001, 4002];

/// The computer the program runs on, unless the person says another.
pub const DEFAULT_HOST: &str = "127.0.0.1";

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Connection {
    /// Empty for this computer.
    pub host: String,
    /// `None` looks for the program on its usual ports.
    pub port: Option<u16>,
    /// Market data lines reserved for another app sharing the same IBKR account (0..=50).
    pub reserved_lines: u8,
}

/// Hard cap on lines a user can reserve for another IBKR application.
pub const MAX_RESERVED_LINES: u8 = 50;

impl Connection {
    /// Whether the user explicitly saved a custom host, port or line reservation.
    pub fn is_configured(&self) -> bool {
        !self.host.trim().is_empty() || self.port.is_some() || self.reserved_lines > 0
    }

    pub fn reserved_lines(&self) -> usize {
        usize::from(self.reserved_lines.min(MAX_RESERVED_LINES))
    }

    pub fn host(&self) -> &str {
        let host = self.host.trim();
        if host.is_empty() { DEFAULT_HOST } else { host }
    }

    /// The addresses to try, in order. One of the usual ports saved for this computer comes first,
    /// not alone: the port says which program is open and whether its login is live or paper, and
    /// both change from day to day.
    pub fn addresses(&self) -> Vec<String> {
        let host = self.host();
        match self.port {
            Some(port) if !(host == DEFAULT_HOST && DEFAULT_PORTS.contains(&port)) => {
                vec![format!("{host}:{port}")]
            }
            saved => saved
                .into_iter()
                .chain(
                    DEFAULT_PORTS
                        .into_iter()
                        .filter(|port| saved != Some(*port)),
                )
                .map(|port| format!("{host}:{port}"))
                .collect(),
        }
    }
}

/// What the connection is, as the app last read or saved it.
static IN_FORCE: Mutex<Option<Connection>> = Mutex::new(None);

pub fn current() -> Connection {
    local_charts_market_core::lock::lock(&IN_FORCE)
        .clone()
        .unwrap_or_else(unset)
}

#[cfg(not(test))]
fn unset() -> Connection {
    Connection::default()
}

/// A test that names no program reaches none: the usual ports may well have the signed-in one
/// of whoever runs the tests. Port 1 refuses at once.
#[cfg(test)]
fn unset() -> Connection {
    Connection {
        port: Some(1),
        ..Connection::default()
    }
}

/// Makes `connection` the one in force; returns whether it changed.
pub fn set(connection: Connection) -> bool {
    let mut held = local_charts_market_core::lock::lock(&IN_FORCE);
    let changed = held.as_ref() != Some(&connection);
    *held = Some(connection);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_port_tries_the_four_usual_ones_on_this_computer() {
        assert_eq!(
            Connection::default().addresses(),
            [
                "127.0.0.1:7496",
                "127.0.0.1:7497",
                "127.0.0.1:4001",
                "127.0.0.1:4002"
            ]
        );
    }

    #[test]
    fn a_saved_port_is_the_only_one_tried_unless_it_is_a_usual_one_of_this_computer() {
        let saved = |host: &str, port| Connection {
            host: host.to_owned(),
            port: Some(port),
            reserved_lines: 0,
        };
        assert_eq!(
            saved(" 192.168.1.20 ", 4002).addresses(),
            ["192.168.1.20:4002"]
        );
        assert_eq!(saved("", 7500).addresses(), ["127.0.0.1:7500"]);
        assert_eq!(
            saved("", 4002).addresses(),
            [
                "127.0.0.1:4002",
                "127.0.0.1:7496",
                "127.0.0.1:7497",
                "127.0.0.1:4001"
            ],
            "TWS or a live login is found too"
        );
    }
}
