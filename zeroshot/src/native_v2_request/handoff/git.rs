//! Git plumbing runs without credentials. Only the transport touches a remote.
//! The private repository contains its own object copies and disposable index.
use super::{error, platform};
use crate::native_v2_delivery::{command, transport::object_format};
use crate::execution::process::HostedProcessIdentity;
use crate::source_code_provider::valid_git_revision;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

pub(super) struct Store<'a> {
    pub program: &'a Path,
    pub directory: PathBuf,
    pub checkout: Option<(PathBuf, HostedProcessIdentity)>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct Capture {
    pub head: String,
    pub tree: String,
}

impl<'a> Store<'a> {
    pub fn new(program: &'a Path, state: &Path) -> Self {
        Self {
            program,
            directory: state.join("objects"),
            checkout: None,
        }
    }

    fn command_at(&self, path: &Path) -> Command {
        let mut command = command::local_git_command(self.program, path);
        command
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .args(["-c", "core.fsmonitor=false", "-c", "gc.auto=0"]);
        command
    }

    pub async fn at(&self, path: &Path, args: &[&str]) -> Result<String, String> {
        // Only checkout queries may read an agent's repository config. In a
        // hosted capsule those commands run as the ordinary delivery identity.
        if let Some((checkout, identity)) = &self.checkout
            && checkout == path
        {
            let mut query =
                command::local_git_command_with_identity(self.program, path, Some(*identity));
            query
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .env("GIT_OPTIONAL_LOCKS", "0")
                .args(["-c", "core.fsmonitor=false", "-c", "gc.auto=0"]);
            return run(query.args(args)).await;
        }
        run(self.command_at(path).args(args)).await
    }

    pub async fn git(&self, args: &[&str]) -> Result<String, String> {
        self.at(&self.directory, args).await
    }

    pub async fn init(&self, revision: &str) -> Result<(), String> {
        platform::ensure_private_directory(&self.directory).map_err(error)?;
        self.git(&["init", "--quiet", "--template=", object_format(revision)])
            .await?;
        Ok(())
    }

    /// Copy the reachable closure without invoking the source's upload-pack or
    /// leaving a dependency on a worker-controlled alternate or moving ref.
    pub async fn retain(&self, source: &Path, revision: &str) -> Result<(), String> {
        if !valid_git_revision(revision) {
            return Err("invalid hand-off revision".into());
        }
        let objects = self
            .at(
                source,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "objects",
                ],
            )
            .await?;
        if self
            .checkout
            .as_ref()
            .is_some_and(|(checkout, _)| checkout == source)
        {
            let expected = source.join(".git/objects");
            if Path::new(&objects) != expected
                || expected.canonicalize().map_err(error)? != expected
                || expected
                    .join("info/alternates")
                    .try_exists()
                    .map_err(error)?
            {
                return Err("unsafe hosted Git object directory".into());
            }
        }
        let alternate = std::env::join_paths([&objects]).map_err(error)?;
        let reference = format!("refs/zeroshot/pins/{revision}");
        for arguments in [
            &["update-ref", &reference, revision][..],
            &["repack", "-a", "-q"][..],
        ] {
            run(self
                .command_at(&self.directory)
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &alternate)
                .args(arguments))
            .await?;
        }
        self.git(&["cat-file", "-e", &format!("{revision}^{{commit}}")])
            .await?;
        Ok(())
    }

    pub async fn pin(&self, revision: &str) -> Result<(), String> {
        if !valid_git_revision(revision) {
            return Err("invalid hand-off revision".into());
        }
        self.git(&[
            "update-ref",
            &format!("refs/zeroshot/pins/{revision}"),
            revision,
        ])
        .await?;
        Ok(())
    }

    pub async fn ancestor(&self, base: &str, revision: &str) -> Result<(), String> {
        self.git(&["merge-base", "--is-ancestor", base, revision])
            .await
            .map_err(|_| {
                "hand-off revision does not descend from its assigned snapshot".to_owned()
            })?;
        Ok(())
    }

    pub async fn commit(&self, tree: &str, parent: &str, message: &str) -> Result<String, String> {
        let id = self
            .git(&["commit-tree", tree, "-p", parent, "-m", message])
            .await?;
        self.pin(&id).await?;
        Ok(id)
    }

    async fn head(&self, workspace: &Path) -> Result<String, String> {
        let directory = self
            .at(workspace, &["rev-parse", "--absolute-git-dir"])
            .await?;
        if let Some((checkout, _)) = &self.checkout
            && checkout == workspace
        {
            let expected = workspace.join(".git");
            if Path::new(&directory) != expected
                || expected.canonicalize().map_err(error)? != expected
            {
                return Err("unsafe hosted Git metadata directory".into());
            }
        }
        for marker in [
            "MERGE_HEAD",
            "rebase-merge",
            "rebase-apply",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "sequencer",
            "index.lock",
        ] {
            if Path::new(&directory)
                .join(marker)
                .try_exists()
                .map_err(error)?
            {
                return Err(format!(
                    "cannot transfer unfinished Git operation ({marker})"
                ));
            }
        }
        if !self
            .at(workspace, &["ls-files", "--unmerged", "-z"])
            .await?
            .is_empty()
        {
            return Err("cannot transfer unresolved Git entries".into());
        }
        self.at(workspace, &["rev-parse", "--verify", "HEAD^{commit}"])
            .await
    }

    /// Rebuild from the seed each time. Reusing the first index would allow a
    /// cached stat entry to hide a concurrent edit.
    pub async fn tree(&self, workspace: &Path, seed: &str) -> Result<String, String> {
        self.index_tree(workspace, seed, "").await
    }

    async fn index_tree(
        &self,
        workspace: &Path,
        seed: &str,
        tracked_ignored: &str,
    ) -> Result<String, String> {
        // Validation scans the private checkout itself. Keep the temporary
        // index under Git metadata so it cannot become part of its own tree.
        let temp = tempfile::tempdir_in(self.directory.join(".git")).map_err(error)?;
        let index = temp.path().join("index");
        let command = || {
            let mut command = self.command_at(workspace);
            command
                .env("GIT_INDEX_FILE", &index)
                .env("GIT_DIR", self.directory.join(".git"))
                .env("GIT_WORK_TREE", workspace);
            command
        };
        run(command().args(["read-tree", seed])).await?;
        // A staged addition can already be tracked by the real index while
        // matching an ignore rule. Read its current bytes through our own index.
        for paths in tracked_ignored
            .split_terminator('\0')
            .collect::<Vec<_>>()
            .chunks(128)
        {
            run(command()
                .args(["update-index", "--add", "--remove", "--"])
                .args(paths))
            .await?;
        }
        run(command().args(["add", "--all", "--", "."])).await?;
        let tree = run(command().arg("write-tree")).await?;
        self.supported(&tree).await?;
        Ok(tree)
    }

    async fn checkout_tree(&self, workspace: &Path, head: &str) -> Result<String, String> {
        let tracked_ignored = self
            .at(
                workspace,
                &[
                    "ls-files",
                    "--cached",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                ],
            )
            .await?;
        self.index_tree(workspace, head, &tracked_ignored).await
    }

    pub async fn supported(&self, tree: &str) -> Result<(), String> {
        let entries = self.git(&["ls-tree", "-rz", tree]).await?;
        if entries
            .split_terminator('\0')
            .any(|entry| entry.starts_with("160000 "))
        {
            return Err("embedded repositories cannot be transferred".into());
        }
        Ok(())
    }

    pub async fn capture(&self, workspace: &Path) -> Result<Capture, String> {
        let head = self.head(workspace).await?;
        self.init(&head).await?;
        self.retain(workspace, &head).await?;
        // Private input pins live outside the checkout. Respect repository-only
        // ignores without consulting a worker's helpers, filters or Git config.
        let exclude = self
            .at(
                workspace,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "info/exclude",
                ],
            )
            .await?;
        let destination = self.directory.join(".git/info/exclude");
        fs::create_dir_all(destination.parent().ok_or("missing info directory")?).map_err(error)?;
        match fs::symlink_metadata(&exclude) {
            Ok(file) if file.is_file() => {
                if self.checkout.is_some()
                    && Path::new(&exclude).canonicalize().map_err(error)?
                        != workspace.join(".git/info/exclude")
                {
                    return Err("unsafe hosted Git exclusion file".into());
                }
                fs::copy(&exclude, destination).map_err(error)?;
            }
            Ok(_) => return Err("unsafe Git exclusion file".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::write(destination, []).map_err(error)?
            }
            Err(e) => return Err(error(e)),
        }
        let tree = self.checkout_tree(workspace, &head).await?;
        if tree != self.checkout_tree(workspace, &head).await?
            || self.head(workspace).await? != head
        {
            return Err("parent workspace changed during hand-off capture".into());
        }
        Ok(Capture { head, tree })
    }

    pub async fn materialize(&self, workspace: &Path, tree: &str) -> Result<(), String> {
        let temporary = tempfile::tempdir_in(&self.directory).map_err(error)?;
        for arguments in [&["read-tree", tree][..], &["checkout-index", "--all"][..]] {
            run(self
                .command_at(workspace)
                .env("GIT_INDEX_FILE", temporary.path().join("index"))
                .env("GIT_DIR", self.directory.join(".git"))
                .env("GIT_WORK_TREE", workspace)
                .args(arguments))
            .await?;
        }
        Ok(())
    }

    pub async fn merge(
        &self,
        base: &str,
        ours: &str,
        theirs: &str,
    ) -> Result<(String, Vec<String>), String> {
        // Both synthetic commits have exactly one common parent, even if the
        // caller advanced a real branch or the child merged other history.
        let left = self.commit(ours, base, "Parent candidate").await?;
        let incoming = self
            .git(&["rev-parse", &format!("{theirs}^{{tree}}")])
            .await?;
        let right = self.commit(&incoming, base, "Incoming hand-off").await?;
        let result = output(self.command_at(&self.directory).args([
            "-c",
            "merge.conflictStyle=diff3",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            "--no-messages",
            &left,
            &right,
        ]))
        .await?;
        let conflict = result.diagnostic().exit_status == Some(1);
        if !conflict && result.diagnostic().exit_status != Some(0) {
            return Err(error(result));
        }
        let mut fields = result.stdout().split_terminator('\0');
        let tree = fields
            .next()
            .filter(|id| valid_git_revision(id))
            .ok_or("invalid merge result")?;
        let paths: Vec<_> = fields.map(str::to_owned).collect();
        if conflict == paths.is_empty() {
            return Err("ambiguous Git merge result".into());
        }
        Ok((tree.into(), paths))
    }
}

async fn output(command: &mut Command) -> Result<command::GitCommandOutput, String> {
    let result = command::capture_sensitive_with_stdout_limit(
        command,
        Duration::from_secs(600),
        &[],
        32 * 1024 * 1024,
    )
    .await
    .map_err(error)?;
    if result.stdout_truncated() || !result.stdout_valid_utf8() {
        return Err("Git hand-off output exceeded the supported size or encoding".into());
    }
    Ok(result)
}

async fn run(command: &mut Command) -> Result<String, String> {
    Ok(output(command)
        .await?
        .require_success()
        .map_err(error)?
        .stdout()
        .trim_end_matches('\n')
        .to_owned())
}
