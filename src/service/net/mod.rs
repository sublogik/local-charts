pub mod agent;
mod current;
pub(crate) mod device_sync;
pub mod dns;
pub(in crate::service) mod gateway;
pub mod http;
pub(crate) mod interfaces;
pub mod multipart;
mod pinned;
pub mod proxy;
pub(in crate::service) mod rate_limit;
pub(in crate::service) mod schwab;
pub mod stock_activity;
mod trust;
pub(in crate::service) mod ws;

/// For the live tests that route a socket through a proxy of their own.
#[cfg(test)]
pub(in crate::service) use current::apply_proxy as apply_proxy_for_test;
pub use current::{apply_doh, follow, init, proxy_status};

/// An address of this machine that refuses every connection while the socket is held: bound, but not
/// listening. A port that was bound and let go again can be given to another test, or to the very
/// socket that connects to it, which then talks to itself.
#[cfg(test)]
pub(in crate::service) fn refusing_address() -> (tokio::net::TcpSocket, std::net::SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = socket.local_addr().unwrap();
    (socket, address)
}
