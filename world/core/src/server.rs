//! Loopback map, cached JSON endpoints and progressive snapshots.
mod assets;
mod http;
mod identity;
mod loopback;
pub(crate) mod page;
mod post;
mod routes;
mod snapshot;
mod streams;
mod targets;
mod village;

pub(crate) use assets::asset_routes;
#[cfg(test)]
pub(crate) use http::test_call;
pub use http::{DEFAULT_PORT, ServerHandle};
pub(crate) use http::{bind_loopback, body, reply, sse, stopping};
pub use identity::running_local;
#[cfg(test)]
pub(crate) use routes::router_with_imports;
pub use routes::{router, start_loopback};
pub use snapshot::{render, start_snapshot_loopback};
