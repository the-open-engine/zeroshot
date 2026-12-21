//! Reserve before spawning a side-effecting script. Incomplete attempts survive run recovery.
use std::path::{Path, PathBuf};
use std::time::Duration;

use openengine_cluster_protocol::ScriptEffect;
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::execution::platform::{self, FileAccess};

mod import;

#[derive(Debug, Error)]
pub(crate) enum EffectError {
    #[error("script effect storage is unavailable")]
    Unavailable,
    #[error("script effect key must contain 1 to 1024 bytes")]
    InvalidKey,
    #[error("script effect key already holds a different input")]
    Conflict,
    #[error("script effect is already reserved and has no confirmed receipt")]
    Held,
}

pub(crate) enum Reservation {
    Existing(Vec<u8>),
    Granted(Grant),
}

pub(crate) struct Grant {
    database: PathBuf,
    namespace: String,
    key: Vec<u8>,
    fingerprint: Vec<u8>,
}

fn open(path: &Path) -> Result<Connection, EffectError> {
    let db = Connection::open(path).map_err(|_| EffectError::Unavailable)?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|_| EffectError::Unavailable)?;
    db.execute_batch(
        "PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS script_effects (
            namespace TEXT NOT NULL, action_key BLOB NOT NULL, fingerprint BLOB NOT NULL,
            receipt BLOB, evidence TEXT, PRIMARY KEY(namespace, action_key)
        ) WITHOUT ROWID;",
    )
    .map_err(|_| EffectError::Unavailable)?;
    Ok(db)
}

pub(crate) async fn reserve(
    root: Option<&Path>,
    effect: &ScriptEffect,
    input: &Value,
) -> Result<Reservation, EffectError> {
    let root = root.ok_or(EffectError::Unavailable)?.to_owned();
    let key = input
        .get(effect.key_field.as_str())
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= 1024)
        .ok_or(EffectError::InvalidKey)?;
    let mut canonical = input.clone();
    canonical.sort_all_objects();
    let fingerprint =
        Sha256::digest(serde_json::to_vec(&canonical).map_err(|_| EffectError::Unavailable)?)
            .to_vec();
    let grant = Grant {
        database: root.join("journal.sqlite3"),
        namespace: effect.namespace.as_str().to_owned(),
        key: Sha256::digest(key.as_bytes()).to_vec(),
        fingerprint,
    };
    tokio::task::spawn_blocking(move || {
        platform::private_directory(&root).map_err(|_| EffectError::Unavailable)?;
        platform::private_file(&grant.database, FileAccess::ReadWrite)
            .map_err(|_| EffectError::Unavailable)?;
        let db = open(&grant.database)?;
        let saved = db
            .execute(
                "INSERT INTO script_effects(namespace,action_key,fingerprint) VALUES (?1,?2,?3)
             ON CONFLICT(namespace,action_key) DO NOTHING",
                params![grant.namespace, grant.key, grant.fingerprint],
            )
            .map_err(|_| EffectError::Unavailable)?;
        if saved == 1 {
            return Ok(Reservation::Granted(grant));
        }
        let (fingerprint, receipt): (Vec<u8>, Option<Vec<u8>>) = db.query_row(
            "SELECT fingerprint,receipt FROM script_effects WHERE namespace=?1 AND action_key=?2",
            params![grant.namespace, grant.key], |row| Ok((row.get(0)?, row.get(1)?))
        ).map_err(|_| EffectError::Unavailable)?;
        if fingerprint.is_empty() {
            return Err(EffectError::Held);
        }
        if fingerprint != grant.fingerprint {
            return Err(EffectError::Conflict);
        }
        receipt.map(Reservation::Existing).ok_or(EffectError::Held)
    })
    .await
    .map_err(|_| EffectError::Unavailable)?
}

impl Grant {
    pub(crate) async fn confirm(self, receipt: Vec<u8>) -> Result<(), EffectError> {
        tokio::task::spawn_blocking(move || {
            let db = open(&self.database)?;
            let count = db
                .execute(
                    "UPDATE script_effects SET receipt=?4 WHERE namespace=?1 AND action_key=?2
                AND fingerprint=?3 AND receipt IS NULL",
                    params![self.namespace, self.key, self.fingerprint, receipt],
                )
                .map_err(|_| EffectError::Unavailable)?;
            if count == 1 {
                Ok(())
            } else {
                Err(EffectError::Conflict)
            }
        })
        .await
        .map_err(|_| EffectError::Unavailable)?
    }
}

/// The recovery command can confirm an existing key, but never reopens one or invokes the provider.
pub(crate) fn inspect_or_confirm(
    root: &Path,
    command: &crate::native_v2_cli::EffectCommand,
) -> Result<Value, crate::native_v2_cli::NativeV2CliError> {
    use crate::native_v2_cli::{EffectCommand, NativeV2CliError};
    use rusqlite::{OpenFlags, OptionalExtension};
    use std::io::Read;
    let (namespace, key) = match command {
        EffectCommand::ImportHolds { namespace, file } => {
            return import::holds(root, namespace, file);
        }
        EffectCommand::Status { namespace, key }
        | EffectCommand::Confirm { namespace, key, .. } => (namespace, key),
    };
    let db_path = root.join("journal.sqlite3");
    let failure = |_| NativeV2CliError::Local("script effect journal is unavailable".into());
    if !db_path.try_exists()? {
        return match command {
            EffectCommand::Status { .. } => Ok(serde_json::json!({"state":"absent"})),
            _ => Err(NativeV2CliError::Local(
                "no matching script effect reservation".into(),
            )),
        };
    }
    platform::private_file(&db_path, FileAccess::Read)?;
    let flags = match command {
        EffectCommand::Status { .. } => OpenFlags::SQLITE_OPEN_READ_ONLY,
        _ => OpenFlags::SQLITE_OPEN_READ_WRITE,
    };
    let db = Connection::open_with_flags(&db_path, flags).map_err(failure)?;
    db.busy_timeout(Duration::from_secs(5)).map_err(failure)?;
    let hash = Sha256::digest(key.as_bytes()).to_vec();
    if let EffectCommand::Confirm {
        fingerprint,
        receipt,
        evidence,
        ..
    } = command
    {
        if evidence.trim().is_empty() || evidence.len() > 4096 {
            return Err(NativeV2CliError::Usage(
                "provide 1 to 4096 bytes of provider evidence".into(),
            ));
        }
        let mut bytes = Vec::new();
        std::fs::File::open(receipt)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        let value = serde_json::from_slice::<Value>(&bytes)
            .map_err(|_| NativeV2CliError::Usage("invalid JSON receipt".into()))?;
        if bytes.len() > 1024 * 1024 {
            return Err(NativeV2CliError::Usage("receipt exceeds 1 MiB".into()));
        }
        let canonical = serde_json::to_vec(&value)
            .map_err(|_| NativeV2CliError::Usage("invalid receipt".into()))?;
        let count = db
            .execute(
                "UPDATE script_effects SET receipt=?4, evidence=?5
            WHERE namespace=?1 AND action_key=?2 AND lower(hex(fingerprint))=?3
            AND length(fingerprint)>0 AND (receipt IS NULL OR (receipt=?4 AND evidence=?5))",
                params![namespace, hash, fingerprint, canonical, evidence],
            )
            .map_err(failure)?;
        if count != 1 {
            return Err(NativeV2CliError::Local("no matching unconfirmed script effect or reconciliation conflicts with the existing receipt".into()));
        }
    }
    let row = db
        .query_row(
            "SELECT lower(hex(fingerprint)),receipt IS NOT NULL,evidence FROM script_effects
        WHERE namespace=?1 AND action_key=?2",
            params![namespace, hash],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(failure)?;
    Ok(match row {
        Some((fingerprint, _, evidence)) if fingerprint.is_empty() => {
            serde_json::json!({"state":"held", "evidence":evidence})
        }
        Some((fingerprint, confirmed, evidence)) => {
            serde_json::json!({"state": if confirmed {"confirmed"} else {"reserved"}, "fingerprint":fingerprint,"evidence": evidence})
        }
        None => serde_json::json!({"state":"absent"}),
    })
}

#[cfg(test)]
mod tests;
