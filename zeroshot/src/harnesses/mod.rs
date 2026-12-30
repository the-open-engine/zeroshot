//! Host-selected harness registrations. Core and contributed adapters share execution contracts.

pub mod adapters;
pub(crate) mod cli_version;
mod contracts;
pub mod mcp;
pub use cli_version::HarnessCliVersion;
pub(crate) mod native_config;
mod registry;
pub(crate) mod runtime;

pub use contracts::{HarnessAdapter, HarnessBuildContext, HarnessConfig, HarnessError, HarnessHost};
pub use registry::{HarnessDescriptor, HarnessRegistration, HarnessRegistry, HarnessSource};
pub(crate) use contracts::ProviderAccessContract;

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
pub(crate) use tests::accept_memory_callback;

#[cfg(all(test, unix))]
mod live_tests;

#[cfg(all(test, unix))]
pub(crate) mod conversation_tests;
