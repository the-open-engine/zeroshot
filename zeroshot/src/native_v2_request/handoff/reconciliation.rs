//! A batch is selected by the reducer, folded away from the parent and
//! validated in full before the journal authorizes any workspace mutation.
use super::{
    delivery::Validation,
    error,
    git::{Capture, Store},
    platform, read, repair, save, LocalTransfer,
};
use crate::execution::driver::DriverCancellation;
use crate::native_v2_supervisor::RunEnvironment;
use openengine_cluster_protocol::ExecutionRef;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path},
};
use tokio::sync::watch;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Input {
    execution: ExecutionRef,
    base: String,
    returned: String,
}

#[derive(Serialize, Deserialize)]
struct Batch {
    inputs: Vec<Input>,
    before: Capture,
    candidate: String,
    progress: usize,
    applying: bool,
    repairs: Vec<repair::Attempt>,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    completed: Vec<Batch>,
    pending: Option<Batch>,
}

impl Journal {
    fn applied(&self) -> BTreeSet<ExecutionRef> {
        self.completed
            .iter()
            .flat_map(|batch| batch.inputs.iter().map(|input| input.execution.clone()))
            .collect()
    }
}

pub(super) fn applied(storage: &Path) -> Result<BTreeSet<ExecutionRef>, String> {
    Ok(
        read::<Journal>(&storage.join("reconciliation/journal.json"))?
            .unwrap_or_default()
            .applied(),
    )
}

/// Private checkpoint payload. A successor needs the applied batches that
/// belong to the selected workspace, even when its execution cut differs.
#[derive(Serialize, Deserialize)]
pub struct AppliedReturns(Vec<Batch>);

impl AppliedReturns {
    pub fn capture(workspace: &Path) -> Result<Option<Self>, String> {
        let state = workspace
            .parent()
            .ok_or("missing run root")?
            .join("handoffs");
        let Some(journal) = read::<Journal>(&state.join("reconciliation/journal.json"))? else {
            return Ok(None);
        };
        if journal.pending.is_some_and(|batch| batch.applying) {
            return Err("cannot checkpoint a partially applied hand-off".into());
        }
        Ok(Some(Self(journal.completed)))
    }

    pub fn restore(self, workspace: &Path) -> Result<(), String> {
        let storage = workspace
            .parent()
            .ok_or("missing run root")?
            .join("handoffs");
        platform::ensure_private_directory(&storage).map_err(error)?;
        let state = storage.join("reconciliation");
        platform::ensure_private_directory(&state).map_err(error)?;
        save(
            &state.join("journal.json"),
            &Journal {
                completed: self.0,
                pending: None,
            },
        )
    }
}

pub async fn reconcile(
    transfers: &[LocalTransfer<'_>],
    environment: &RunEnvironment,
    storage: &Path,
    cancellation: watch::Receiver<bool>,
) -> Result<(), String> {
    let Some(parent) = transfers.first() else {
        return Ok(());
    };
    let state = storage.join("reconciliation");
    platform::ensure_private_directory(&state).map_err(error)?;
    let path = state.join("journal.json");
    let mut journal = read::<Journal>(&path)?.unwrap_or_default();
    let inputs = pending_inputs(&journal, transfers, parent)?;
    if inputs.is_empty() {
        return Ok(());
    }
    let mut store = Store::new(parent.store.program, &state);
    store.checkout = parent.store.checkout.clone();
    let selected = inputs
        .iter()
        .map(|(input, _)| input.clone())
        .collect::<Vec<_>>();
    let cancel = DriverCancellation::new(cancellation);
    ensure_active(&cancel)?;
    if let Some(batch) = &journal.pending {
        if batch.inputs != selected {
            return Err("retained hand-off set changed during reconciliation".into());
        }
    } else {
        let before = store.capture(parent.workspace).await?;
        store.pin(&before.tree).await?;
        for (input, transfer) in &inputs {
            store
                .retain(&transfer.store.directory, &input.returned)
                .await?;
            store.ancestor(&input.base, &input.returned).await?;
        }
        journal.pending = Some(Batch {
            inputs: selected,
            before: before.clone(),
            candidate: before.tree,
            progress: 0,
            applying: false,
            repairs: Vec::new(),
        });
        save(&path, &journal)?;
    }
    let context = repair::Context {
        store: &store,
        parent,
        environment,
        owner: parent.intent()?.owner,
        cancellation: cancel.clone(),
    };
    fold(&mut journal, &path, &context).await?;
    let batch = journal.pending.as_ref().ok_or("missing batch")?;
    let before = batch.before.clone();
    let after = batch.candidate.clone();
    if !batch.applying {
        let source = parent
            .parent
            .source
            .as_ref()
            .ok_or("missing parent source")?;
        let revision = store
            .commit(&after, &before.head, "Hand-off reconciliation")
            .await?;
        let validation = Validation {
            source,
            validator: parent.validator,
            title: parent.parent.title.as_str(),
            description: "Hand-off reconciliation",
            cancellation: cancel.clone(),
        };
        validation.check(&store, &revision, &after).await?;
        if store.capture(parent.workspace).await? != before {
            return Err("parent workspace changed during Hand-off reconciliation".into());
        }
        ensure_active(&cancel)?;
        journal.pending.as_mut().ok_or("missing batch")?.applying = true;
        save(&path, &journal)?;
    }
    apply(&store, parent.workspace, (&before, &after), &cancel).await?;
    let completed = journal.pending.take().ok_or("missing reconciliation")?;
    journal.completed.push(completed);
    save(&path, &journal)
}

fn pending_inputs<'a>(
    journal: &Journal,
    transfers: &'a [LocalTransfer<'a>],
    parent: &LocalTransfer<'_>,
) -> Result<Vec<(Input, &'a LocalTransfer<'a>)>, String> {
    let mut seen = journal.applied();
    let mut inputs = Vec::new();
    for transfer in transfers {
        let intent = transfer.intent()?;
        if !intent.returning
            || parent.workspace != transfer.workspace
            || parent
                .parent
                .public_run_id
                .as_ref()
                .is_some_and(|id| id != &intent.owner)
            || parent.parent.source.as_ref().is_none_or(|s| {
                s.repository != intent.source.repository || s.remote != intent.source.remote
            })
        {
            return Err("retained hand-off differs from the admitted parent".into());
        }
        if seen.insert(intent.execution.clone()) {
            inputs.push((
                Input {
                    execution: intent.execution,
                    base: intent.source.revision.to_string(),
                    returned: intent.returned.ok_or("unverified hand-off")?,
                },
                transfer,
            ));
        }
    }
    Ok(inputs)
}

async fn fold(
    journal: &mut Journal,
    path: &Path,
    context: &repair::Context<'_>,
) -> Result<(), String> {
    let store = context.store;
    while let Some(batch) = &journal.pending {
        ensure_active(&context.cancellation)?;
        let Some(input) = batch.inputs.get(batch.progress) else {
            break;
        };
        let (mut tree, paths) = if input.base == input.returned {
            (batch.candidate.clone(), vec![])
        } else {
            store
                .merge(&input.base, &batch.candidate, &input.returned)
                .await?
        };
        if !paths.is_empty() {
            if store.capture(context.parent.workspace).await? != batch.before {
                return Err("parent workspace changed before Hand-off reconciliation".into());
            }
            let mut attempt =
                repair::Attempt::new(&input.base, &batch.candidate, &input.returned, paths);
            if batch
                .repairs
                .iter()
                .filter(|a| a.same_inputs(&attempt))
                .count()
                >= 3
            {
                return Err(format!(
                    "Hand-off reconciliation exhausted for {}",
                    input.returned
                ));
            }
            journal
                .pending
                .as_mut()
                .ok_or("missing batch")?
                .repairs
                .push(attempt.clone());
            save(path, journal)?;
            let result = attempt.resolve(context, &tree).await;
            *journal
                .pending
                .as_mut()
                .and_then(|batch| batch.repairs.last_mut())
                .ok_or("missing reconciliation attempt")? = attempt;
            if result.is_err() {
                save(path, journal)?;
            }
            tree = result?;
        }
        store.pin(&tree).await?;
        let batch = journal.pending.as_mut().ok_or("missing batch")?;
        batch.candidate = tree;
        batch.progress += 1;
        save(path, journal)?;
    }
    Ok(())
}

fn ensure_active(cancel: &DriverCancellation) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Hand-off reconciliation cancelled".into())
    } else {
        Ok(())
    }
}

pub(super) async fn changed(
    store: &Store<'_>,
    before: &str,
    after: &str,
) -> Result<BTreeSet<String>, String> {
    let names = store
        .git(&[
            "diff-tree",
            "-r",
            "--no-renames",
            "--no-commit-id",
            "--name-only",
            "-z",
            before,
            after,
        ])
        .await?;
    Ok(names.split_terminator('\0').map(str::to_owned).collect())
}

pub(super) fn validate_path(path: &str) -> Result<(), String> {
    if path.is_empty() || Path::new(path).components().any(|component| {
        !matches!(component,Component::Normal(name) if !name.eq_ignore_ascii_case(".git"))
    }) {
        return Err("unsafe hand-off path".into());
    }
    Ok(())
}

/// Read regular files only. Refuse symlinks, directory/file obstructions
/// and ignored files in the way before changing any path.
fn bytes(root: &Path, path: &str) -> Result<Option<(Vec<u8>, bool)>, String> {
    validate_path(path)?;
    let mut cursor = root.to_path_buf();
    let mut components = Path::new(path).components().peekable();
    while let Some(part) = components.next() {
        cursor.push(part);
        let metadata = match fs::symlink_metadata(&cursor) {
            Ok(entry) => entry,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error(e)),
        };
        if components.peek().is_some() && metadata.is_dir() {
            continue;
        }
        if !metadata.is_file() || components.peek().is_some() {
            return Err(format!("unsafe or obstructed hand-off path {path}"));
        }
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt as _;
            metadata.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        return Ok(Some((fs::read(&cursor).map_err(error)?, executable)));
    }
    Err("missing hand-off path".into())
}

fn replace(root: &Path, source: &Path, name: &str) -> Result<(), String> {
    let path = root.join(name);
    let directory = path.parent().ok_or("missing hand-off directory")?;
    let from = source.join(name);
    if from.try_exists().map_err(error)? {
        fs::create_dir_all(directory).map_err(error)?;
        let temp = tempfile::NamedTempFile::new_in(directory).map_err(error)?;
        fs::copy(&from, temp.path()).map_err(error)?;
        temp.as_file().sync_all().map_err(error)?;
        temp.persist(&path).map_err(error)?;
    } else {
        fs::remove_file(&path).map_err(error)?;
    }
    #[cfg(unix)]
    fs::File::open(directory)
        .and_then(|f| f.sync_all())
        .map_err(error)?;
    Ok(())
}

async fn apply(
    store: &Store<'_>,
    workspace: &Path,
    (before, after): (&Capture, &str),
    cancel: &DriverCancellation,
) -> Result<(), String> {
    ensure_active(cancel)?;
    let current = store.capture(workspace).await?;
    let changes = changed(store, &before.tree, after).await?;
    if current.head != before.head
        || !changed(store, &before.tree, &current.tree)
            .await?
            .is_subset(&changes)
    {
        return Err("parent changed outside the pending hand-off".into());
    }
    if changes.is_empty() {
        return Ok(());
    }
    let old = tempfile::tempdir_in(&store.directory).map_err(error)?;
    let new = tempfile::tempdir_in(&store.directory).map_err(error)?;
    store.materialize(old.path(), &before.tree).await?;
    store.materialize(new.path(), after).await?;
    let to_apply = preimages(workspace, old.path(), new.path(), &changes)?;
    let mut written = Vec::new();
    let result = async {
        for name in to_apply {
            ensure_active(cancel)?;
            if bytes(workspace, name)? != bytes(old.path(), name)? {
                return Err(format!("hand-off path {name} changed before apply"));
            }
            replace(workspace, new.path(), name)?;
            written.push(name);
        }
        let current = store.capture(workspace).await?;
        if current.head != before.head || current.tree != after {
            return Err("parent did not retain the complete hand-off tree".into());
        }
        ensure_active(cancel)
    }
    .await;
    if result.is_err() {
        for name in written.into_iter().rev() {
            if bytes(workspace, name)? == bytes(new.path(), name)? {
                replace(workspace, old.path(), name)?;
            }
        }
    }
    result
}

fn preimages<'a>(
    workspace: &Path,
    old: &Path,
    new: &Path,
    changes: &'a BTreeSet<String>,
) -> Result<Vec<&'a String>, String> {
    let mut to_apply = Vec::new();
    for name in changes {
        let actual = bytes(workspace, name)?;
        let expected = bytes(old, name)?;
        let result = bytes(new, name)?;
        if actual == expected {
            to_apply.push(name)
        } else if actual != result {
            return Err(format!(
                "hand-off path {name} has an external edit or ignored obstruction"
            ));
        }
    }
    Ok(to_apply)
}
