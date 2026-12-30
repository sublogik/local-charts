//! End-to-end tests of the engine that belong to no single module.

#[cfg(test)]
mod argument_order;
#[cfg(test)]
mod array_slice;
#[cfg(test)]
mod bar_close_bench;
#[cfg(test)]
pub(crate) mod bar_end;
#[cfg(test)]
pub(crate) mod bench;
#[cfg(test)]
pub(crate) mod chart_type;
#[cfg(test)]
pub(crate) mod configured_timeframe;
#[cfg(feature = "corpus")]
pub(crate) mod corpus;
#[cfg(test)]
mod determinism;
#[cfg(test)]
mod exits;
#[cfg(test)]
mod fills;
#[cfg(test)]
pub(crate) mod language;
#[cfg(test)]
mod live_feeds;
mod loop_values;
#[cfg(test)]
mod margin;
#[cfg(test)]
mod matrix_for_in;
#[cfg(test)]
mod memory_limits;
#[cfg(test)]
mod nesting;
#[cfg(test)]
mod no_volume;
#[cfg(test)]
mod random_scripts;
#[cfg(test)]
mod recent_bars;
#[cfg(test)]
pub(crate) mod request_builtin_history;
#[cfg(test)]
pub(crate) mod security;
#[cfg(test)]
mod show_last;
#[cfg(test)]
pub(crate) mod stock_session;
#[cfg(test)]
pub(crate) mod ta_reference;
#[cfg(test)]
mod ta_windows;
#[cfg(test)]
pub(crate) mod tick_rollback;
#[cfg(test)]
pub(crate) mod varip;
