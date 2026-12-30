//! The interpreter: the session that runs a compiled program bar by bar, the state it accumulates, runtime values, call routing and the request.* sites.

pub mod arrays;
pub mod bars;
pub mod call_binding;
pub(crate) mod call_routes;
pub mod containers;
pub mod execution;
pub mod fast_hash;
pub mod financial;
pub mod library_call;
pub mod operators;
pub(crate) mod reclaim;
pub(crate) mod rewind;
pub mod security_call;
pub(crate) mod security_slice;
pub mod session;
pub mod site_value;
pub(crate) mod stack;
pub mod state;
pub mod support;
pub mod type_constructor;
pub mod types;
pub mod user_methods;
pub mod value;

/// The stack of every thread that runs the user's scripts. A script may go as deep as its thread's
/// stack lets it before it is stopped with an error, so this is twice the usual 2 MB: a script
/// that fits those runs, with what the engine keeps in reserve to spare. The system hands out only
/// what a thread uses.
pub const SCRIPT_STACK_BYTES: usize = 4 << 20;
