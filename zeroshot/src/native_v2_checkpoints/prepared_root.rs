//! Which local part captures a run's prepared root. The record lives in the part's storage,
//! outside its catalog, so it exists before the part has captured anything.
use super::*;

const DEBT: &str = "prepared-root-owed.json";

/// Decides, before admission, whether the part stored in `storage` captures the prepared root
/// when its graph starts, and records a positive decision there. A first part owes the root. A
/// successor inherits the debt only from a predecessor that still owes it while no catalog of
/// the lineage holds a root: that predecessor never saved one, and the root is saved before the
/// first node is dispatched, so no node has changed the prepared files. Every other successor,
/// including one whose predecessor has no record, captures no root, so an existing root is
/// neither captured again nor replaced, and a root discarded later is not taken from used files.
pub(crate) fn owe_prepared_root(
    storage: &Path,
    predecessor: Option<&Path>,
    repository: &Path,
) -> Result<bool, CheckpointError> {
    let owed = match predecessor {
        None => true,
        Some(predecessor) => {
            still_owed(predecessor) && !lineage_has_root(&storage.join("checkpoints"), repository)?
        }
    };
    if owed {
        catalog::write_atomic(&storage.join(DEBT), &true)?;
    }
    Ok(owed)
}

/// Settles the part's debt once its root is saved, which precedes its first node. A part that
/// still reads as owing has therefore saved no root and run no node: a failed or interrupted
/// capture leaves the debt to the successor.
pub(super) fn settle_prepared_root(storage: &Path) -> Result<(), CheckpointError> {
    let record = storage.join(DEBT);
    if record.try_exists()? {
        catalog::write_atomic(&record, &false)?;
    }
    Ok(())
}

fn still_owed(storage: &Path) -> bool {
    // A missing or unreadable record is not evidence that the files are still the prepared ones.
    catalog::read(&storage.join(DEBT)).unwrap_or(false)
}

fn lineage_has_root(directory: &Path, repository: &Path) -> Result<bool, CheckpointError> {
    for catalog in lineage_catalogs(directory, repository)? {
        if catalog.join("root.json").try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
#[path = "prepared_root_tests.rs"]
mod tests;
