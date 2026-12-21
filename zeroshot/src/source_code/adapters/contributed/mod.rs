//! Compile-time contributor registration. Add adapters here; the common workflow and node types
//! remain unchanged. A metadata-only context must perform no filesystem, process, or network work.
use crate::source_code_provider::{SourceCodeProviderRegistry, SourceProviderRef, SourceRegistryError};

use super::SourceAdapterContext;

pub(crate) mod forgejo;

pub fn register(
    registry: &mut SourceCodeProviderRegistry,
    context: SourceAdapterContext<'_>,
) -> Result<(), SourceRegistryError> {
    register_with_selection(registry, context, None, None)
}

pub(super) fn register_with_selection(
    registry: &mut SourceCodeProviderRegistry,
    context: SourceAdapterContext<'_>,
    selected: Option<&SourceProviderRef>,
    comments: Option<std::sync::Arc<dyn crate::source_code_provider::SourceCommentAuthority>>,
) -> Result<(), SourceRegistryError> {
    forgejo::register(registry, context, selected, comments)?;
    #[cfg(test)]
    registration_tests::register(registry, context)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod registration_tests;
