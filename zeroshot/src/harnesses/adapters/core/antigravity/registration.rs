use std::sync::Arc;

use crate::active_memory::hooks::ActiveMemoryHooks;
use crate::harnesses::runtime::{executable_text, local_parts, pool, process_environment};
use crate::harnesses::{
    HarnessAdapter, HarnessBuildContext, HarnessCliVersion, HarnessDescriptor, HarnessError,
    HarnessRegistration, HarnessSource, ProviderAccessContract,
};
use crate::native_v2_capsule::provider_process::ProviderProcessRunners;

/// The saved sign-in on a local run; a Gemini API key wherever a connection is declared or
/// the placement has no user.
const GOOGLE: ProviderAccessContract = ProviderAccessContract::new(
    true,
    "google",
    &[super::command::GEMINI_KEY],
    &[&[super::command::GEMINI_KEY]],
);

const CLI_VERSION: HarnessCliVersion = HarnessCliVersion {
    minimum: [1, 5, 20],
    first_unsupported: None,
    arguments: &["--version"],
    parse: |reported| crate::harnesses::cli_version::release(reported),
    upgrade: "Upgrade with `agy update`.",
    local_environment: |native| native.selected(super::command::LOCAL_ENVIRONMENT),
};

pub(crate) fn registration() -> HarnessRegistration {
    HarnessRegistration {
        cli_version: Some(CLI_VERSION),
        descriptor: HarnessDescriptor {
            id: "antigravity",
            label: "Antigravity",
            providers: &["google"],
            executable: "agy",
            source: HarnessSource::Core,
        },
        build,
        access: |_| Ok(GOOGLE),
        normalize_local: |_, _| Ok(()),
        validate_config: super::native_config::validate,
    }
}

fn build(
    context: HarnessBuildContext,
    memory: Option<Arc<ActiveMemoryHooks>>,
) -> Result<HarnessAdapter, HarnessError> {
    let (local_user_home, native_environment) = local_parts(&context);
    let runners = if context.host.is_local() {
        ProviderProcessRunners::local()
    } else {
        ProviderProcessRunners::hosted(pool(&context))
    };
    let adapter = super::AntigravityAdapter {
        executable: executable_text(&context.executable)?,
        base_environment: process_environment(&context)?,
        local_environment: native_environment.selected(super::command::LOCAL_ENVIRONMENT),
        local_user_home,
        runners,
        workspace: context.workspace,
        runtime_home: context.runtime_home,
        active_memory: None,
    };
    Ok(HarnessAdapter::new(adapter.with_active_memory(memory)))
}
