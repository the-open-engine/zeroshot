//! Manage execution runners registered with a named controller. Local target aliases
//! and the runner's own identity remain separate from the controller's registry.
use std::io::Write;

use serde_json::json;
use uuid::Uuid;

use super::{
    ManagementOptions, ManagementRequest as Request, NativeV2CliBackend, NativeV2CliError as Error,
    execution::write_json,
};

#[path = "runners/output.rs"]
mod output;
#[cfg(test)]
#[path = "runners/tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LostTimeout(Option<i32>);

impl std::str::FromStr for LostTimeout {
    type Err = &'static str;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if input == "never" {
            return Ok(Self(None));
        }
        input
            .parse::<i32>()
            .ok()
            .filter(|&h| h > 0)
            .map(|hours| Self(Some(hours)))
            .ok_or("expected a positive whole number of hours or never")
    }
}

fn runner_name(input: &str) -> Result<String, &'static str> {
    let name = input.trim();
    if name.is_empty() || name.len() > 100 || name.chars().any(char::is_control) {
        return Err("runner names must contain 1 to 100 UTF-8 bytes without control characters");
    }
    Ok(name.to_owned())
}

#[derive(Clone, Debug, Eq, PartialEq, clap::Subcommand)]
pub enum RunnerCommand {
    /// List registered runners, slot usage and lost runs you can resolve.
    List(ManagementOptions),
    /// Inspect one runner's capabilities, settings and lost runs.
    Show {
        #[command(flatten)]
        options: ManagementOptions,
        /// Registration UUID from runner list.
        id: Uuid,
    },
    /// Register a runner and print its one-time enrollment command. Keep the output private.
    Register {
        #[command(flatten)]
        options: ManagementOptions,
        /// Display name. Use a dedicated machine account trusted with the workload.
        #[arg(value_parser = runner_name)]
        name: String,
        /// Personal or shared registration. An organization registration requires an owner or admin.
        #[arg(long, value_parser = ["user", "org"], default_value = "user")]
        scope: String,
        /// Allow the controller to queue work while this runner is offline after its first connection.
        #[arg(long)]
        allow_offline: bool,
        /// Fail lost runs and release capacity after this many hours, even if the process is still running.
        #[arg(long, value_name = "HOURS|never", default_value = "never")]
        lost_timeout_hours: LostTimeout,
    },
    /// Change automatic failure for lost runs. A shorter timeout can release capacity immediately.
    Set {
        #[command(flatten)]
        options: ManagementOptions,
        /// Registration UUID from runner list.
        id: Uuid,
        /// Hours since contact was lost, or never. Does not stop the remote process.
        #[arg(long, value_name = "HOURS|never")]
        lost_timeout_hours: LostTimeout,
    },
    /// Invalidate the current credential and print a new one-time enrollment command.
    Rotate {
        #[command(flatten)]
        options: ManagementOptions,
        /// Registration UUID from runner list.
        id: Uuid,
        /// Confirm invalidation. Finish or cancel queued and active work before rotating.
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// Permanently revoke a runner. Queued runs fail. Active processes may continue.
    Revoke {
        #[command(flatten)]
        options: ManagementOptions,
        /// Registration UUID from runner list.
        id: Uuid,
        /// Confirm permanent revocation.
        #[arg(long, required = true)]
        confirm: bool,
    },
    /// Mark a lost run failed and release capacity after verifying that the process stopped.
    Resolve {
        #[command(flatten)]
        options: ManagementOptions,
        /// Lost run UUID from runner list.
        run_id: Uuid,
        /// Confirm you verified the process has stopped and cannot start later. This action is irreversible.
        #[arg(long, required = true)]
        confirmed_stopped: bool,
    },
}

async fn inventory(
    options: &ManagementOptions,
    backend: &impl NativeV2CliBackend,
) -> Result<output::Inventory, Error> {
    let response = backend
        .management(&options.target, Request::Runners)
        .await?;
    output::Inventory::parse(response.body)
}

pub(super) async fn execute(
    command: RunnerCommand,
    backend: &impl NativeV2CliBackend,
    output: &mut impl Write,
) -> Result<(), Error> {
    use RunnerCommand::*;
    match command {
        List(options) => inventory(&options, backend)
            .await?
            .render(None, options.json, output),
        Show { options, id } => {
            inventory(&options, backend)
                .await?
                .render(Some(id), options.json, output)
        }
        Register {
            options,
            name,
            scope,
            allow_offline,
            lost_timeout_hours,
        } => {
            let request = Request::Register(json!({
                "name": name,
                "scope": if scope == "org" { "org" } else { "personal" },
                "allowOfflineSubmission": allow_offline,
                "lostRunTimeoutHours": lost_timeout_hours.0,
            }));
            let response = backend.management(&options.target, request).await?;
            output::enrollment(response, None, options.json, output)
        }
        Rotate {
            options,
            id,
            confirm: true,
        } => {
            let response = backend
                .management(&options.target, Request::Rotate(id))
                .await?;
            output::enrollment(response, Some(id), options.json, output)
        }
        Revoke {
            options,
            id,
            confirm: true,
        } => {
            backend
                .management(&options.target, Request::Revoke(id))
                .await?;
            if options.json {
                write_json(output, &json!({"targetId":id.to_string(), "revoked":true}))
            } else {
                writeln!(
                    output,
                    "Revoked runner {id}. Check the machine for any remaining processes."
                )?;
                Ok(())
            }
        }
        Rotate { .. } | Revoke { .. } => Err(Error::Usage(
            "pass --confirm to invalidate the credential".into(),
        )),
        Set {
            options,
            id,
            lost_timeout_hours: LostTimeout(hours),
        } => {
            backend
                .management(&options.target, Request::SetRunner { id, hours })
                .await?;
            if options.json {
                write_json(
                    output,
                    &json!({"targetId":id.to_string(), "lostRunTimeoutHours":hours}),
                )
            } else {
                writeln!(
                    output,
                    "Runner {id} · Automatic failure {}",
                    output::timeout(hours)
                )?;
                Ok(())
            }
        }
        Resolve {
            options,
            run_id: run,
            confirmed_stopped,
        } => {
            if !confirmed_stopped {
                return Err(Error::Usage(
                    "verify the process stopped and cannot start later, then pass --confirmed-stopped".into(),
                ));
            }
            let target = inventory(&options, backend).await?.target_for(run)?;
            backend
                .management(&options.target, Request::Resolve { target, run })
                .await?;
            if options.json {
                write_json(
                    output,
                    &json!({"targetId":target.to_string(), "runId":run.to_string(), "resolved":true}),
                )
            } else {
                writeln!(output, "Marked run {run} failed and released its capacity.")?;
                Ok(())
            }
        }
    }
}
