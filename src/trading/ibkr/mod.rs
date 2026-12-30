//! What an Interactive Brokers login holds, as the signed-in program (Trader Workstation or IB
//! Gateway) tells it: accounts, positions, orders, trades and account values.
//!
//! This is the reading half. Nothing here can send, change or cancel an order: there is no such
//! function in the port, in its adapter (`service::wiring::gateway_trading`) or in the host over
//! them (`host::account`), and a test reads their source to keep it so.
//!
//! [`port::AccountReader`] is the port. What the program says becomes an [`event::Event`], and
//! [`book::Book`] merges the events into a [`snapshot::Snapshot`].

pub mod balances;
pub mod book;
pub mod contract;
pub mod event;
pub mod flex;
pub mod gap;
pub mod port;
pub mod snapshot;
pub mod standing;
pub mod trade;

#[cfg(test)]
mod tests;
