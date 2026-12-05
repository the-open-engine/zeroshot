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
mod tests {
    use std::fs;

    use openengine_cluster_testkit::assertions::AssertValue;

    use super::*;

    struct Lineage {
        root: tempfile::TempDir,
        repository: PathBuf,
    }

    impl Lineage {
        fn new() -> Self {
            let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().assert_value())
                .assert_value();
            let repository = root.path().join("checkpoint-repositories").join("run");
            Self { root, repository }
        }

        fn part(&self, name: &str) -> PathBuf {
            let storage = self.root.path().join("runs").join(name);
            fs::create_dir_all(&storage).assert_value();
            storage
        }

        fn owe(&self, part: &Path, predecessor: Option<&Path>) -> bool {
            owe_prepared_root(part, predecessor, &self.repository).assert_value()
        }

        async fn capture_root(&self, part: &Path) {
            let workspace = self.root.path().join("workspace");
            fs::create_dir_all(&workspace).assert_value();
            ResticCheckpointStore::with_program(ResticCheckpointStoreTestConfig {
                directory: part.join("checkpoints"),
                repository: self.repository.clone(),
                workspace,
                writers: BTreeSet::new(),
                program: restic::ResticProgram::fake(self.root.path()).assert_value(),
            })
            .prepared_root(&crate::native_v2_runner::test_support::admitted())
            .await
            .assert_value();
        }
    }

    #[test]
    fn the_debt_passes_to_successors_until_a_part_saves_the_root() {
        let lineage = Lineage::new();
        let (first, second, third, fourth) = (
            lineage.part("first"),
            lineage.part("second"),
            lineage.part("third"),
            lineage.part("fourth"),
        );
        assert!(lineage.owe(&first, None));
        // Neither earlier part saved a root, so the third still captures it.
        assert!(lineage.owe(&second, Some(&first)));
        assert!(lineage.owe(&third, Some(&second)));
        settle_prepared_root(&third).assert_value();
        assert!(!lineage.owe(&fourth, Some(&third)));
        assert!(!fourth.join(DEBT).exists());
        // Settling a part that owes nothing records nothing.
        settle_prepared_root(&fourth).assert_value();
        assert!(!fourth.join(DEBT).exists());
        assert!(!lineage.owe(&lineage.part("fifth"), Some(&fourth)));
    }

    #[test]
    fn a_predecessor_without_a_readable_record_passes_no_debt() {
        let lineage = Lineage::new();
        let (earlier, damaged) = (lineage.part("earlier"), lineage.part("damaged"));
        assert!(!lineage.owe(&lineage.part("successor"), Some(&earlier)));
        fs::write(damaged.join(DEBT), "tru").assert_value();
        assert!(!lineage.owe(&lineage.part("other"), Some(&damaged)));
    }

    #[tokio::test]
    async fn a_root_discarded_after_it_was_saved_is_not_owed_again() {
        let lineage = Lineage::new();
        let (first, second) = (lineage.part("first"), lineage.part("second"));
        assert!(lineage.owe(&first, None));
        lineage.capture_root(&first).await;
        // A checkpoint discard removes the root after nodes ran on the prepared files.
        fs::remove_file(first.join("checkpoints/root.json")).assert_value();
        assert!(!lineage.owe(&second, Some(&first)));
        assert!(!second.join(DEBT).exists());
    }

    #[tokio::test]
    async fn a_part_that_saved_no_root_leaves_the_capture_to_its_successor() {
        let lineage = Lineage::new();
        let (first, second, third) = (
            lineage.part("first"),
            lineage.part("second"),
            lineage.part("third"),
        );
        // The first part ended before its root was saved, for example in a failed first backup.
        assert!(lineage.owe(&first, None));
        assert!(lineage.owe(&second, Some(&first)));
        lineage.capture_root(&second).await;
        assert!(second.join("checkpoints/root.json").exists());
        assert!(!lineage.owe(&third, Some(&second)));
    }

    #[tokio::test]
    async fn an_existing_root_is_never_owed_again() {
        let lineage = Lineage::new();
        let (first, second) = (lineage.part("first"), lineage.part("second"));
        assert!(lineage.owe(&first, None));
        lineage.capture_root(&first).await;
        let root = fs::read(first.join("checkpoints/root.json")).assert_value();
        // Saving the root settled the debt; the record of a part that died right after saving
        // would still read as owing. Even then nothing is owed while the lineage holds a root.
        assert!(!still_owed(&first));
        catalog::write_atomic(&first.join(DEBT), &true).assert_value();
        assert!(!lineage.owe(&second, Some(&first)));
        assert!(!second.join(DEBT).exists());
        assert_eq!(
            fs::read(first.join("checkpoints/root.json")).assert_value(),
            root
        );
    }
}
