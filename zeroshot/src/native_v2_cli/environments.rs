//! Saved environments live at the named target. The controller owns validation
//! of placement, permissions and workload-specific fields.
use std::io::Write;
use std::path::PathBuf;

use openengine_cluster_protocol::RunProfileScope as Scope;
use serde_json::Value;
use uuid::Uuid;

use super::{
    ManagementOptions, ManagementRequest as Request, NativeV2CliBackend, NativeV2CliError as Error,
    execution::write_json,
};

mod document;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunEnvironmentInput {
    Saved(SavedEnvironment),
    File(PathBuf),
    Empty,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct SavedEnvironment {
    scope: Scope,
    id: String,
}

impl SavedEnvironment {
    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl std::str::FromStr for SavedEnvironment {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const FORMAT: &str = "expected user:UUID or org:UUID";
        let (scope, id) = value.split_once(':').ok_or(FORMAT)?;
        let scope = match scope {
            "org" => Scope::Org,
            "user" => Scope::User,
            _ => return Err(FORMAT),
        };
        let id = Uuid::parse_str(id).map_err(|_| FORMAT)?.to_string();
        Ok(Self { scope, id })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, clap::Subcommand)]
pub enum EnvironmentCommand {
    /// List saved environments and their execution order.
    List {
        #[command(flatten)]
        options: ManagementOptions,
        /// Select your own environments or those of the current organization.
        #[arg(long, default_value = "user", value_name = "user|org", value_parser = parse_scope)]
        scope: Scope,
    },
    /// Inspect an environment. Use --json to export the complete editable document.
    Show {
        #[command(flatten)]
        options: ManagementOptions,
        #[arg(value_name = "SCOPE:UUID")]
        environment: SavedEnvironment,
    },
    /// Create or fully replace a saved environment from JSON. Use - for standard input.
    ///
    /// Create with scope, name and definition. To replace, edit the output of
    /// environment show --json and retain its id and revision. The target refuses
    /// stale revisions. Hosted fallback can use paid capacity before queueing.
    Set {
        #[command(flatten)]
        options: ManagementOptions,
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
    /// Delete a saved environment at the revision returned by list or show.
    Remove {
        #[command(flatten)]
        options: ManagementOptions,
        #[arg(value_name = "SCOPE:UUID")]
        environment: SavedEnvironment,
        #[arg(long, value_name = "UUID")]
        revision: Uuid,
    },
}

fn parse_scope(value: &str) -> Result<Scope, &'static str> {
    match value {
        "user" => Ok(Scope::User),
        "org" => Ok(Scope::Org),
        _ => Err("expected user or org"),
    }
}

fn label(scope: Scope) -> &'static str {
    match scope {
        Scope::User => "user",
        Scope::Org => "org",
    }
}

pub(super) async fn execute(
    command: EnvironmentCommand,
    backend: &impl NativeV2CliBackend,
    output: &mut impl Write,
) -> Result<(), Error> {
    use EnvironmentCommand as Cmd;
    match command {
        Cmd::List { options, scope } => {
            let result = backend
                .management(&options.target, Request::Environments(scope))
                .await?;
            let list = document::list(scope, result.body)?;
            if options.json {
                return write_json(output, &list);
            }
            if list.is_empty() {
                writeln!(output, "No saved environments in {} scope.", label(scope))?;
            }
            for item in &list {
                print_summary(output, item)?;
            }
        }
        Cmd::Show {
            options,
            environment,
        } => {
            let result = backend
                .management(&options.target, Request::Environment(environment.clone()))
                .await?;
            let item = document::export(environment.scope, result.body, Some(&environment.id))?;
            if options.json {
                return write_json(output, &item);
            }
            serde_json::to_writer_pretty(&mut *output, &item)?;
            writeln!(output)?;
        }
        Cmd::Set { options, file } => {
            let (scope, body) = document::read(&file)?;
            let id = body["id"].as_str().map(str::to_owned);
            let result = backend
                .management(&options.target, Request::SaveEnvironment { scope, body })
                .await?;
            let item = document::export(scope, result.body, id.as_deref())?;
            if options.json {
                return write_json(output, &item);
            }
            print_summary(output, &item)?;
        }
        Cmd::Remove {
            options,
            environment,
            revision,
        } => {
            let request = Request::RemoveEnvironment {
                environment: environment.clone(),
                revision,
            };
            let result = backend.management(&options.target, request).await?;
            if result.body["deleted"] != true {
                return Err(Error::Target("target did not confirm deletion".into()));
            }
            if options.json {
                return write_json(output, &result.body);
            }
            writeln!(
                output,
                "Removed {}:{}",
                label(environment.scope),
                environment.id
            )?;
        }
    }
    Ok(())
}

fn print_summary(output: &mut impl Write, item: &Value) -> Result<(), Error> {
    let text = |field: &str| item[field].as_str().ok_or_else(document::invalid_response);
    writeln!(
        output,
        "{}:{}  {}  (revision {})",
        text("scope")?,
        text("id")?,
        text("name")?,
        text("revision")?
    )?;
    let Some(primary) = item["targetId"].as_str() else {
        writeln!(output, "  Hosted")?;
        return Ok(());
    };
    write!(output, "  Runners in priority order: {primary}")?;
    let pool = &item["targetPool"];
    if let Some(ids) = pool["fallbackTargetIds"].as_array() {
        for id in ids {
            write!(
                output,
                ", {}",
                id.as_str().ok_or_else(document::invalid_response)?
            )?;
        }
    }
    if pool["platformCli"] == true {
        write!(output, "\n  Authenticated Platform CLI enabled on runners")?;
    }
    let hosted = pool["hostedFallback"]["size"].as_str().unwrap_or("off");
    writeln!(output, "\n  Hosted fallback: {hosted}")?;
    Ok(())
}
