//! `zeroshot-world-core`: shared replay engine, history collection, and loopback HTTP/SSE server.
pub mod agents;
pub mod cache_io;
pub mod error;
pub mod feeds;
pub mod host;
pub mod repo;
pub mod server;
pub mod target_store;
pub mod traces;
pub mod world;

/// Portable DTOs and scoped incremental reads, without collectors or player dependencies.
pub use zeroshot_world_contract as read;
