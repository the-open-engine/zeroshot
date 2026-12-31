use std::io::Write;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{Error, write_json};
use crate::native_v2_cli::ManagementResponse;

#[derive(Deserialize, Serialize)]
pub(super) struct Inventory {
    enabled: bool,
    targets: Vec<Runner>,
    unresolved: Vec<Loss>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Runner {
    #[serde(deserialize_with = "identifier")]
    target_id: String,
    name: String,
    scope: String,
    online: bool,
    allow_offline_submission: bool,
    lost_run_timeout_hours: Option<i32>,
    occupied_slots: u64,
    queued_slots: u64,
    last_seen_at: Option<String>,
    capabilities: Option<Map<String, Value>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Loss {
    #[serde(deserialize_with = "identifier")]
    target_id: String,
    #[serde(deserialize_with = "identifier")]
    run_id: String,
    name: String,
    scope: String,
    lost_at: String,
    fail_at: Option<String>,
}

fn identifier<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Uuid::parse_str(&String::deserialize(d)?)
        .map(|id| id.to_string())
        .map_err(|_| serde::de::Error::custom("invalid UUID"))
}

fn invalid() -> Error {
    Error::Target("invalid runner management response".into())
}

pub(super) fn timeout(hours: Option<i32>) -> String {
    match hours {
        None => "never".into(),
        Some(1) => "after 1 hour".into(),
        Some(n) => format!("after {n} hours"),
    }
}

impl Inventory {
    pub(super) fn parse(body: Value) -> Result<Self, Error> {
        let mut inventory: Self = serde_json::from_value(body).map_err(|_| invalid())?;
        for runner in &mut inventory.targets {
            if let Some(caps) = &mut runner.capabilities {
                // Each advertised capability is public. Ignore unfamiliar fields in newer replies.
                caps.retain(|key, _| {
                    matches!(
                        key.as_str(),
                        "runnerVersion"
                            | "os"
                            | "architecture"
                            | "cpu"
                            | "memoryMiB"
                            | "gpuCount"
                            | "labels"
                            | "slots"
                            | "execution"
                            | "runWorkspaces"
                            | "fileInputs"
                            | "files"
                            | "contained"
                            | "nativeLogin"
                            | "nativeProviders"
                            | "connections"
                            | "connectionFields"
                            | "history"
                            | "checkpoints"
                            | "memory"
                            | "upstreamProxy"
                            | "managedMcp"
                            | "enforcedEgress"
                    )
                });
            }
        }
        Ok(inventory)
    }

    pub(super) fn target_for(&self, run: Uuid) -> Result<Uuid, Error> {
        let run_id = run.to_string();
        // Revoked registrations disappear from targets, but may still hold a reservation.
        let mut matches = self.unresolved.iter().filter(|item| item.run_id == run_id);
        let item = matches.next().ok_or_else(|| {
            Error::Target(
                "no matching lost run you can resolve. Check runner list for the current state"
                    .into(),
            )
        })?;
        if matches.next().is_some() {
            return Err(invalid());
        }
        Uuid::parse_str(&item.target_id).map_err(|_| invalid())
    }

    pub(super) fn render(
        mut self,
        id: Option<Uuid>,
        json: bool,
        output: &mut impl Write,
    ) -> Result<(), Error> {
        if let Some(id) = id {
            let wanted = id.to_string();
            self.targets.retain(|item| item.target_id == wanted);
            self.unresolved.retain(|item| item.target_id == wanted);
            if self.targets.is_empty() && self.unresolved.is_empty() {
                return Err(Error::Target(format!("runner {id} not found")));
            }
        }
        if json {
            return write_json(output, &self);
        }
        if !self.enabled {
            writeln!(
                output,
                "New runner registrations are disabled on this target."
            )?;
        }
        if self.targets.is_empty() {
            writeln!(output, "No active registrations.")?;
        }
        for runner in &self.targets {
            runner.render(output, id.is_some())?;
        }
        if !self.unresolved.is_empty() {
            writeln!(
                output,
                "\nLost runs · Verify the process stopped before resolving."
            )?;
            for item in self.unresolved {
                writeln!(output, "Run {} · {:?}", item.run_id, item.name)?;
                writeln!(output, "  Runner {}", item.target_id)?;
                writeln!(
                    output,
                    "  Lost {} · Automatic failure {}",
                    item.lost_at.escape_debug(),
                    item.fail_at.as_deref().unwrap_or("never").escape_debug(),
                )?;
            }
        }
        Ok(())
    }
}

impl Runner {
    fn render(&self, output: &mut impl Write, details: bool) -> Result<(), Error> {
        let status = if self.online {
            "online"
        } else if self.capabilities.is_some() {
            "offline"
        } else {
            // Rotation also clears the last announcement and heartbeat.
            "awaiting connection"
        };
        let slots = self
            .capabilities
            .as_ref()
            .and_then(|c| c.get("slots"))
            .and_then(Value::as_u64)
            .map_or_else(|| "—".into(), |n| n.to_string());
        let scope = match self.scope.as_str() {
            "personal" => "user",
            "org" => "org",
            _ => return Err(invalid()),
        };
        let offline = if self.allow_offline_submission {
            "allowed"
        } else {
            "off"
        };
        writeln!(
            output,
            "{}  {:?} · {scope} · {status}",
            self.target_id, self.name
        )?;
        writeln!(
            output,
            "  {}/{slots} slots in use · {} queued · Offline submissions {offline} · Auto-fail {}",
            self.occupied_slots,
            self.queued_slots,
            timeout(self.lost_run_timeout_hours)
        )?;
        if details {
            if let Some(last_seen) = &self.last_seen_at {
                writeln!(output, "  Last seen {}", last_seen.escape_debug())?;
            }
            if let Some(capabilities) = &self.capabilities {
                for (key, value) in capabilities {
                    writeln!(output, "  {key}: {value}")?;
                }
            }
        }
        Ok(())
    }
}

// A one-use secret may only appear in a successful registration or rotation receipt.
// Never derive Debug or forward a raw server response in an error message.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Enrollment {
    #[serde(deserialize_with = "identifier")]
    target_id: String,
    enrollment_code: String,
    expires_at: String,
}

fn shell_origin(origin: &str) -> Result<String, Error> {
    // The connector supplies a normalized origin. Quote bracketed IPv6 hosts
    // against shell globs and refuse metacharacters even in a malformed response.
    if origin.is_empty()
        || !origin.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b':' | b'/' | b'-' | b'.' | b'[' | b']')
        })
    {
        return Err(invalid());
    }
    Ok(if origin.contains('[') {
        format!("'{origin}'")
    } else {
        origin.to_owned()
    })
}

pub(super) fn enrollment(
    response: ManagementResponse,
    rotate: Option<Uuid>,
    json: bool,
    output: &mut impl Write,
) -> Result<(), Error> {
    let receipt: Enrollment = serde_json::from_value(response.body).map_err(|_| invalid())?;
    let id = &receipt.target_id;
    let code = &receipt.enrollment_code;
    if rotate.is_some_and(|expected| expected.to_string() != *id)
        || code.is_empty()
        || code.starts_with('-')
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(invalid());
    }
    if json {
        return write_json(output, &receipt);
    }
    let origin = shell_origin(&response.origin)?;
    let base = format!("zeroshot target serve --connect {origin} --registration {id}");
    let suffix = if rotate.is_some() { " --rotate" } else { "" };
    writeln!(output, "Runner {id}")?;
    writeln!(
        output,
        "Run on the machine before {}. Keep the one-time code private and out of shell history.",
        receipt.expires_at.escape_debug()
    )?;
    if rotate.is_some() {
        writeln!(
            output,
            "Reuse the original --storage directory. Omit --rotate if the machine has never enrolled."
        )?;
    }
    writeln!(output, "\n{base} --enrollment-code {code}{suffix}\n")?;
    writeln!(output, "Restart with the same storage.\n{base}")?;
    Ok(())
}
