//! Host-owned, versioned lessons and deterministic resident retrieval.
//!
//! Provider adapters and postmortem orchestration depend on this module; the store
//! and matcher never invoke a model, a process, or a network service.

pub(crate) mod hooks;
pub(crate) mod postmortem;
pub(crate) mod runtime;

mod backend;
pub use backend::*;

mod model;
mod retrieval;
pub(crate) mod source_guard;
mod store;

pub use model::*;
pub use retrieval::*;
pub use store::*;
pub use store::export::export_memory;

#[cfg(test)]
mod tests;
