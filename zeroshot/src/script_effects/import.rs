//! Historical holds occupy the same unique slot as executable grants, including for older readers.
use std::io::Read;
use std::path::Path;

use rusqlite::{TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::execution::platform::{self, FileAccess};
use crate::native_v2_cli::NativeV2CliError;

const MANIFEST_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    namespace: openengine_cluster_protocol::NodeName,
    holds: Vec<Hold>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    key: String,
    evidence: String,
}

fn manifest(file: &Path, namespace: &str) -> Result<Manifest, NativeV2CliError> {
    let input = std::fs::File::open(file)?;
    let mut bytes = Vec::new();
    input.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(NativeV2CliError::Usage(
            "effect hold manifest exceeds 32 MiB".into(),
        ));
    }
    let data: Manifest = serde_json::from_slice(&bytes)
        .map_err(|_| NativeV2CliError::Usage("invalid effect hold manifest".into()))?;
    if data.version != 1 || data.namespace.as_str() != namespace {
        return Err(NativeV2CliError::Usage(
            "effect hold manifest version or namespace does not match".into(),
        ));
    }
    if data.holds.iter().any(|h| {
        h.key.trim().is_empty()
            || h.key.len() > 1024
            || h.evidence.trim().is_empty()
            || h.evidence.len() > 4096
    }) {
        return Err(NativeV2CliError::Usage(
            "each historical hold requires a key and bounded source evidence".into(),
        ));
    }
    Ok(data)
}

pub(super) fn holds(root: &Path, namespace: &str, file: &Path) -> Result<Value, NativeV2CliError> {
    let data = manifest(file, namespace)?;
    let db_path = root.join("journal.sqlite3");
    platform::private_directory(root)?;
    platform::private_file(&db_path, FileAccess::ReadWrite)?;
    let mut db =
        super::open(&db_path).map_err(|error| NativeV2CliError::Local(error.to_string()))?;
    let failure = |_| NativeV2CliError::Local("could not commit historical effect holds".into());
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(failure)?;
    let mut inserted = 0;
    for h in &data.holds {
        let key = Sha256::digest(h.key.as_bytes()).to_vec();
        // A legacy action has no current typed input. Its empty fingerprint cannot equal a SHA-256 digest.
        let changed = tx.execute("INSERT INTO script_effects(namespace,action_key,fingerprint,evidence) VALUES(?1,?2,X'',?3)
            ON CONFLICT(namespace,action_key) DO NOTHING",params![namespace,key,h.evidence]).map_err(failure)?;
        if changed == 0 {
            let imported:bool=tx.query_row("SELECT length(fingerprint)=0 FROM script_effects WHERE namespace=?1 AND action_key=?2",
                params![namespace,key],|row|row.get(0)).map_err(failure)?;
            if !imported {
                return Err(NativeV2CliError::Local(
                    "existing execution conflicts with historical hold; no holds imported".into(),
                ));
            }
        }
        inserted += changed;
    }
    tx.commit().map_err(failure)?;
    Ok(json!({"namespace":namespace,"imported":inserted,"alreadyHeld":data.holds.len()-inserted}))
}
