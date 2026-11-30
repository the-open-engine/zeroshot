//! Private OpenCode state per node session and the one-time saved-login transfer.
//!
//! Every OpenCode process of a node session runs against private `XDG_DATA_HOME`,
//! `XDG_STATE_HOME` and `XDG_CACHE_HOME` directories inside the session's private home.
//! On local runs the user's active saved login for the lane's integration is copied into
//! that private store, unless the node declares its own credential. Go uses the OpenCode
//! account, falling back to a dedicated Go credential. The export loads a small owned plugin
//! that resolves the active connection first, so OpenCode itself renews an expiring
//! OAuth login in the user's profile. An OAuth login with a lifetime moves without its refresh
//! token and without an expiry, so the private node never renews it itself; later turns replace
//! it when the user's profile renewed it. Any other login moves once per session.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::execution::driver::WorkspaceCapability;
use crate::execution::process::{ProcessRunnerError, ProcessSessionCommand};
use crate::execution::WorkspaceAccessMode;
use crate::native_v2_capsule::provider_process::{
    ProviderExecutionFiles, ProviderProcess, apply_execution_environment, open_provider_process,
    require_process_cleanup, send_process_input,
};
use crate::native_v2_runner::{DriverControl, DriverInvocation, NodeRunnerError};

use super::command;
use super::OpenCodeAdapter;

const MAX_STORE_OUTPUT: usize = 128 * 1024;
const STORE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

const READ_LOGIN_FAILURE: &str = "OpenCode could not read the saved login from the user's store";
const STORE_LOGIN_FAILURE: &str =
    "OpenCode could not store the saved login in the private session store";
const RENEW_LOGIN_FAILURE: &str = "OpenCode could not renew the saved login in the user's profile";
const RENEWAL_PLUGIN: &str = "zeroshot-login-renewal";
// Resolving the active connection makes OpenCode renew an expiring OAuth login in this profile,
// under its own lock, before `auth export` reads the store. The marker is written only after
// the resolution succeeded.
const RENEWAL: &str = r#"import fs from 'node:fs';
import path from 'node:path';
const integration = RENEWAL_INTEGRATION;
// Go subscriptions share the OpenCode account; older standalone Go keys have their own
// integration. If both are present the native provider catalog decides which one serves Go.
async function goIntegration(ctx) {
  const stored = async (id) => (await ctx.integration.connection.active(id))?.type === 'credential';
  const shared = await stored('opencode');
  const legacy = await stored('opencode-go');
  if (!shared) return legacy ? 'opencode-go' : 'none';
  if (!legacy) return 'opencode';
  const {data} = await ctx.provider.get({providerID: 'opencode-go'});
  const owner = data.integrationID ?? data.id;
  if (owner !== 'opencode' && owner !== 'opencode-go') throw new Error('Unknown Go credential integration');
  return owner;
}
export default {
  id: 'zeroshot-login-renewal',
  async setup(ctx) {
    let selected = '';
    if (integration === null) selected = await goIntegration(ctx);
    else {
      const connection = await ctx.integration.connection.active(integration);
      if (connection) await ctx.integration.connection.resolve(connection);
    }
    fs.mkdirSync(path.dirname(LOADED_MARKER), {recursive: true}); fs.writeFileSync(LOADED_MARKER, selected);
  }
}
"#;

/// Private data, state and cache directories for a session's private home.
pub(super) fn private_environment(
    home: &Path,
) -> Result<[(&'static str, String); 3], NodeRunnerError> {
    Ok([
        ("XDG_DATA_HOME", private_path(home, "data")?),
        ("XDG_STATE_HOME", private_path(home, "state")?),
        ("XDG_CACHE_HOME", private_path(home, "cache")?),
    ])
}

fn private_path(home: &Path, name: &str) -> Result<String, NodeRunnerError> {
    home.join("opencode")
        .join(name)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            NodeRunnerError::DriverDetail(
                "OpenCode private state path is not valid UTF-8".to_owned(),
            )
        })
}

#[derive(Clone, Copy)]
pub(super) struct TransferRequest<'a> {
    pub(super) adapter: &'a OpenCodeAdapter,
    pub(super) invocation: &'a DriverInvocation,
    pub(super) files: &'a Arc<ProviderExecutionFiles>,
    pub(super) control: &'a DriverControl,
}

/// The login a session holds in its private store.
#[derive(Default)]
pub(super) struct TransferredLogin {
    /// Keep earlier secrets redacted even when a refresh or a replacement import fails.
    pub(super) secrets: Vec<String>,
    state: LoginState,
}

#[derive(Default)]
enum LoginState {
    #[default]
    Unchecked,
    Fixed,
    Renewable(ExportedLogin),
}

#[derive(serde::Deserialize, serde::Serialize, PartialEq)]
struct ExportedLogin {
    id: String,
    #[serde(rename = "integrationID")]
    integration: String,
    label: String,
    active: bool,
    value: Value,
}

impl ExportedLogin {
    fn expired(&self) -> bool {
        // OpenCode can return the stored OAuth value when its native refresher is absent.
        let expires = self.value["expires"].as_u64().unwrap_or(0);
        self.value["type"] == "oauth"
            && expires > 0
            && std::time::SystemTime::UNIX_EPOCH
                .elapsed()
                .map_or(true, |now| now.as_millis() >= u128::from(expires))
    }
}

/// Copies the active saved login into the private store after OpenCode has renewed it in the
/// user's profile. Reconcile the session state after each completed private store operation.
pub(super) async fn transfer_login(
    request: TransferRequest<'_>,
    session: &mut TransferredLogin,
) -> Result<(), NodeRunnerError> {
    let adapter = request.adapter;
    if adapter.runners.is_hosted() || matches!(session.state, LoginState::Fixed) {
        return Ok(());
    }
    let field =
        command::credential_field(&adapter.config.provider).ok_or(NodeRunnerError::Driver)?;
    if request
        .invocation
        .environment
        .iter()
        .any(|(name, _)| name.as_str() == field)
    {
        return Ok(());
    }

    let provider = command::native_provider(&adapter.config.provider);
    let mut environment = store_environment(adapter, request.files)?;
    command::retain_lane_credentials(&mut environment, field);
    apply_execution_environment(&mut environment, request.invocation)?;
    let integration = if provider == "opencode-go" {
        go_integration(&request, &environment).await?
    } else {
        Some(provider)
    };
    let mut login = match integration {
        Some(integration) => export_active(&request, &environment, integration).await?,
        None => None,
    };
    if login.is_none() && matches!(session.state, LoginState::Unchecked) {
        session.state = LoginState::Fixed;
        return Ok(());
    }
    let renewable = login.as_mut().is_some_and(|entry| {
        collect_secrets(&entry.value, &mut session.secrets);
        private_copy(&mut entry.value)
    });
    for (name, value) in private_environment(request.files.home())? {
        environment.insert(name.to_owned(), value);
    }
    if let LoginState::Renewable(previous) = &session.state {
        if renewable && login.as_ref() == Some(previous) {
            return Ok(());
        }
        run_store_process(StoreProcessRequest {
            transfer: request,
            environment: &environment,
            arguments: &[
                "auth",
                "logout",
                "--standalone",
                &previous.integration,
                &previous.id,
            ],
            input: None,
            failure: STORE_LOGIN_FAILURE,
            capture: false,
        })
        .await?;
        // A failed import can now retry without trying to remove the old row a second time.
        session.state = LoginState::Unchecked;
    }
    if let Some(entry) = login {
        let input = serde_json::to_vec(&[&entry])
            .map_err(|_| NodeRunnerError::DriverDetail(STORE_LOGIN_FAILURE.to_owned()))?;
        run_store_process(StoreProcessRequest {
            transfer: request,
            environment: &environment,
            arguments: &["auth", "import", "--standalone"],
            input: Some(&input),
            failure: STORE_LOGIN_FAILURE,
            capture: false,
        })
        .await?;
        session.state = if renewable {
            LoginState::Renewable(entry)
        } else {
            LoginState::Fixed
        };
    }
    Ok(())
}

/// The native list command waits for the user's plugins and discards its nonsecret output.
/// Only the integration named by the loaded plugin can be passed to a subsequent export.
async fn go_integration(
    request: &TransferRequest<'_>,
    environment: &BTreeMap<String, String>,
) -> Result<Option<&'static str>, NodeRunnerError> {
    let mut environment = environment.clone();
    install_renewal(&mut environment, request.files, None)?;
    run_store_process(StoreProcessRequest {
        transfer: *request,
        environment: &environment,
        arguments: &["auth", "list", "--standalone"],
        input: None,
        failure: READ_LOGIN_FAILURE,
        capture: false,
    })
    .await?;
    let failure = || NodeRunnerError::DriverDetail(READ_LOGIN_FAILURE.to_owned());
    let mut selected = String::new();
    std::fs::File::open(renewal_marker(request.files)?)
        .and_then(|file| file.take(12).read_to_string(&mut selected))
        .map_err(|_| failure())?;
    match selected.as_str() {
        "opencode" => Ok(Some("opencode")),
        "opencode-go" => Ok(Some("opencode-go")),
        "none" => Ok(None),
        _ => Err(failure()),
    }
}

async fn export_active(
    request: &TransferRequest<'_>,
    environment: &BTreeMap<String, String>,
    integration: &str,
) -> Result<Option<ExportedLogin>, NodeRunnerError> {
    let mut environment = environment.clone();
    install_renewal(&mut environment, request.files, Some(integration))?;
    let exported = run_store_process(StoreProcessRequest {
        transfer: *request,
        environment: &environment,
        arguments: &["auth", "export", "--standalone", integration],
        input: None,
        failure: READ_LOGIN_FAILURE,
        capture: true,
    })
    .await?
    .ok_or_else(|| NodeRunnerError::DriverDetail(READ_LOGIN_FAILURE.to_owned()))?;
    let entries: Vec<ExportedLogin> = serde_json::from_slice(&exported)
        .map_err(|_| NodeRunnerError::DriverDetail(READ_LOGIN_FAILURE.to_owned()))?;
    let active = entries
        .into_iter()
        .find(|entry| entry.active && entry.integration == integration);
    if let Some(entry) = &active
        && (entry.expired() || !renewal_marker(request.files)?.exists())
    {
        return Err(NodeRunnerError::DriverDetail(
            RENEW_LOGIN_FAILURE.to_owned(),
        ));
    }
    Ok(active)
}

fn collect_secrets(value: &Value, secrets: &mut Vec<String>) {
    let Some(value) = value.as_object() else {
        return;
    };
    for (key, leaf) in value {
        if key == "type" {
            continue;
        }
        if let Some(text) = leaf.as_str() {
            if !text.is_empty() && !secrets.iter().any(|known| known == text) {
                secrets.push(text.to_owned());
            }
        }
    }
}

/// The private store only needs an OAuth access token and account metadata. A zero expiry
/// keeps OpenCode from attempting its own renewal with the private copy.
fn private_copy(value: &mut Value) -> bool {
    if value.get("type").and_then(Value::as_str) != Some("oauth")
        || value.get("expires").and_then(Value::as_u64).unwrap_or(0) == 0
    {
        return false;
    }
    value["refresh"] = Value::String(String::new());
    value["expires"] = Value::from(0);
    true
}

fn install_renewal(
    environment: &mut BTreeMap<String, String>,
    files: &ProviderExecutionFiles,
    integration: Option<&str>,
) -> Result<(), NodeRunnerError> {
    let failure = || NodeRunnerError::DriverDetail(RENEW_LOGIN_FAILURE.to_owned());
    match std::fs::remove_file(renewal_marker(files)?) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(failure()),
    }
    let source = RENEWAL.replace(
        "RENEWAL_INTEGRATION",
        &serde_json::to_string(&integration).map_err(|_| failure())?,
    );
    super::plugin::install_into(environment, files.home(), RENEWAL_PLUGIN, &source)
        .map_err(|_| failure())
}

fn renewal_marker(files: &ProviderExecutionFiles) -> Result<PathBuf, NodeRunnerError> {
    let scratch = files
        .scratch_text()
        .map_err(|error| NodeRunnerError::DriverDetail(error.to_string()))?;
    Ok(PathBuf::from(scratch)
        .join("zeroshot-plugins")
        .join(format!("{RENEWAL_PLUGIN}.loaded")))
}

/// Environment for a store process that reads the user's own store: the base and
/// local environment, the user's home, and the scratch directory. No private
/// `XDG_*` values are set, so the process sees the user's store.
fn store_environment(
    adapter: &OpenCodeAdapter,
    files: &ProviderExecutionFiles,
) -> Result<BTreeMap<String, String>, NodeRunnerError> {
    let mut environment = adapter.config.base_environment.clone_values();
    for (name, value) in &adapter.local_environment {
        environment.insert(name.clone(), value.clone());
    }
    let home = adapter
        .config
        .local_user_home
        .as_deref()
        .unwrap_or_else(|| files.home());
    let home = home
        .to_str()
        .ok_or_else(|| NodeRunnerError::DriverDetail(READ_LOGIN_FAILURE.to_owned()))?;
    environment.insert("HOME".to_owned(), home.to_owned());
    #[cfg(windows)]
    environment.insert("USERPROFILE".to_owned(), home.to_owned());
    environment.insert(
        "TMPDIR".to_owned(),
        files
            .scratch_text()
            .map_err(|error| NodeRunnerError::DriverDetail(error.to_string()))?,
    );
    environment.insert("OPENCODE_DISABLE_AUTOUPDATE".to_owned(), "1".to_owned());
    Ok(environment)
}

struct StoreProcessRequest<'a> {
    transfer: TransferRequest<'a>,
    environment: &'a BTreeMap<String, String>,
    arguments: &'a [&'a str],
    input: Option<&'a [u8]>,
    failure: &'static str,
    capture: bool,
}

/// Runs one `opencode auth` store process against the user's or the session's store.
/// The process output never appears in any error: it may contain secrets.
async fn run_store_process(
    request: StoreProcessRequest<'_>,
) -> Result<Option<Vec<u8>>, NodeRunnerError> {
    let StoreProcessRequest {
        transfer,
        environment,
        arguments,
        input,
        failure,
        capture,
    } = request;
    let mut process = open_store_process(transfer, environment, arguments, failure).await?;
    // An input failure still drains and reaps the process before the node fails.
    let input_failed = match input {
        Some(input) => send_process_input(&mut process, input).await.is_err(),
        None => process.close_stdin().await.is_err(),
    };
    let mut buffer = Vec::new();
    let mut truncated = false;
    let mut stdout = process.detach_stdout();
    while let Some(chunk) = stdout.recv().await {
        if capture && !truncated {
            buffer.extend_from_slice(chunk.as_slice());
            if buffer.len() > MAX_STORE_OUTPUT {
                truncated = true;
                buffer.truncate(MAX_STORE_OUTPUT);
            }
        }
    }
    wait_store_process(&mut process, failure).await?;
    if input_failed || truncated {
        return Err(NodeRunnerError::DriverDetail(failure.to_owned()));
    }
    Ok(if capture { Some(buffer) } else { None })
}

pub(super) async fn wait_store_process(
    process: &mut ProviderProcess,
    failure: &'static str,
) -> Result<(), NodeRunnerError> {
    let completion = process.wait().await;
    let output = require_process_cleanup(&completion)?;
    if output.cancelled {
        Err(NodeRunnerError::Cancelled)
    } else if output.exit_code != Some(0) || output.timed_out || output.post_launch_error.is_some()
    {
        Err(NodeRunnerError::DriverDetail(failure.to_owned()))
    } else {
        Ok(())
    }
}

/// Launch a private store operation under the active execution's cleanup and cancellation scope.
pub(super) async fn open_store_process(
    transfer: TransferRequest<'_>,
    environment: &BTreeMap<String, String>,
    arguments: &[&str],
    failure: &'static str,
) -> Result<ProviderProcess, NodeRunnerError> {
    let TransferRequest {
        adapter,
        files,
        control,
        ..
    } = transfer;
    let mut argv = adapter.config.prefix_arguments.clone();
    for argument in arguments {
        argv.push(argument.to_string());
    }
    let command = ProcessSessionCommand {
        program: adapter.config.executable.clone(),
        argv,
        environment: environment.clone(),
        workspace: WorkspaceCapability {
            current_dir: files.workspace.clone(),
            mode: WorkspaceAccessMode::ReadWrite,
        },
        deadline: Some(tokio::time::Instant::now() + STORE_DEADLINE),
    };
    let opened = open_provider_process(Arc::clone(files), command, control).await;
    launched(opened, control, failure)
}

/// A launch that may have started a process keeps its fatal error. Launch details stay out of the
/// failure because the command environment can carry credentials.
pub(super) fn launched<T>(
    opened: Result<Result<T, ProcessRunnerError>, NodeRunnerError>,
    control: &DriverControl,
    failure: &'static str,
) -> Result<T, NodeRunnerError> {
    match opened? {
        Ok(process) => Ok(process),
        Err(_) => Err(failure_error(control, failure)),
    }
}

fn failure_error(control: &DriverControl, failure: &'static str) -> NodeRunnerError {
    if control.is_cancelled() {
        NodeRunnerError::Cancelled
    } else {
        NodeRunnerError::DriverDetail(failure.to_owned())
    }
}
