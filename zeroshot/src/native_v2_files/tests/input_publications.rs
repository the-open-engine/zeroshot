//! Artifacts bound to accepted input files publish under the runner's filepath authority.
use super::publications::read_member;
use super::*;
use std::sync::Mutex;
use openengine_cluster_protocol::{FieldName, PublishedFile, PublishedFiles, UnixTimestampMillis};
use crate::execution::driver::DriverCancellation;
use crate::native_v2_files::publication::{FilePublication, LocalFilePublisher, RunFilePublisher};

struct Inputs {
    temp: tempfile::TempDir,
    workspace: PathBuf,
    root: PathBuf,
    file: String,
}

fn inputs() -> Inputs {
    let temp = tempdir();
    let workspace = temp.path().join("workspace");
    let root = temp.path().join("inputs/key");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(workspace.join("report"), b"workspace bytes").unwrap();
    std::fs::write(root.join("accepted"), b"input bytes").unwrap();
    std::fs::write(temp.path().join("secret"), b"outside every root").unwrap();
    let root = root.canonicalize().unwrap();
    let file = root.join("accepted").to_str().unwrap().to_owned();
    Inputs {
        temp,
        workspace,
        root,
        file,
    }
}

fn publication(
    owner: FilePublicationOwner,
    paths: &[(&str, &str)],
    inputs: &[PathBuf],
) -> FilePublication {
    FilePublication {
        public_run_id: None,
        owner,
        paths: paths
            .iter()
            .map(|(field, path)| (FieldName::new(*field).unwrap(), (*path).to_owned()))
            .collect(),
        inputs: inputs.to_vec(),
        now: UnixTimestampMillis::new(1).unwrap(),
        cancellation: DriverCancellation::new(tokio::sync::watch::channel(false).1),
        preflight: Arc::new(|_| Ok(())),
    }
}

fn request() -> FilePublicationOwner {
    FilePublicationOwner::Request {
        run_id: pin().run_id,
        request: operation("question"),
    }
}

fn final_owner() -> FilePublicationOwner {
    FilePublicationOwner::Final {
        run_id: pin().run_id,
    }
}

fn managed_bytes(disk: &DiskFileStore, access: &FileAccess<'_>, file: &PublishedFile) -> Vec<u8> {
    let PublishedFile::Managed { address, .. } = file else {
        panic!("managed receipt expected: {file:?}")
    };
    read_member(disk, access, address.clone(), "")
}

#[test]
fn managed_capture_publishes_accepted_input_files_beside_workspace_paths() {
    let fixture = inputs();
    let disk = store(fixture.temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let files = disk
        .capture_publication(
            &access,
            &fixture.workspace,
            &publication(
                final_owner(),
                &[("doc", &fixture.file), ("report", "report")],
                std::slice::from_ref(&fixture.root),
            ),
        )
        .unwrap();
    assert_eq!(
        managed_bytes(&disk, &access, &files[&FieldName::new("doc").unwrap()]),
        b"input bytes"
    );
    assert_eq!(
        managed_bytes(&disk, &access, &files[&FieldName::new("report").unwrap()]),
        b"workspace bytes"
    );
}

#[test]
fn managed_capture_confines_input_paths_to_accepted_roots() {
    let fixture = inputs();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        fixture.temp.path().join("secret"),
        fixture.root.join("escape"),
    )
    .unwrap();
    let disk = store(fixture.temp.path());
    let identity = identity("user");
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    let secret = fixture.temp.path().join("secret");
    // A sibling whose name extends the accepted root's, and a path that climbs out of the root.
    let sibling = fixture.root.with_file_name("key-evil");
    std::fs::create_dir(&sibling).unwrap();
    std::fs::write(sibling.join("accepted"), b"sibling bytes").unwrap();
    let sibling = sibling.join("accepted");
    let climbing = format!("{}/../../secret", fixture.root.display());
    let escape = fixture.root.join("escape");
    let mut refused = vec![
        // An input path outside the accepted roots, and an accepted path without its root.
        (secret.to_str().unwrap(), vec![fixture.root.clone()]),
        (sibling.to_str().unwrap(), vec![fixture.root.clone()]),
        (climbing.as_str(), vec![fixture.root.clone()]),
        (fixture.file.as_str(), Vec::new()),
        // Only absolute values name input files; a relative one stays in the workspace.
        ("accepted", vec![fixture.root.clone()]),
    ];
    if cfg!(unix) {
        refused.push((escape.to_str().unwrap(), vec![fixture.root.clone()]));
    }
    for (path, roots) in refused {
        let error = disk
            .capture_publication(
                &access,
                &fixture.workspace,
                &publication(final_owner(), &[("doc", path)], &roots),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with(&format!("artifacts.doc path {path:?}: ")),
            "{error}"
        );
    }
}

#[tokio::test]
async fn in_place_publication_captures_input_files_and_keeps_workspace_references_live() {
    let fixture = inputs();
    let disk = Arc::new(store(fixture.temp.path()));
    let identity = identity("user");
    let workspace = fixture.workspace.canonicalize().unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&fixture.root, workspace.join("link")).unwrap();
    let alias = workspace.join("link").join("accepted");
    let mut paths = vec![
        ("doc", fixture.file.clone()),
        ("report", "report".to_owned()),
    ];
    if cfg!(unix) {
        // Another spelling the runner accepts: through a workspace link into the input root.
        paths.push(("alias", alias.to_str().unwrap().to_owned()));
    }
    let paths = paths
        .iter()
        .map(|(field, path)| (*field, path.as_str()))
        .collect::<Vec<_>>();
    let publisher = LocalFilePublisher {
        workspace,
        inputs: Some((disk.clone(), identity.clone())),
    };
    let previewed = Arc::new(Mutex::new(Vec::<PublishedFiles>::new()));
    let mut request = publication(request(), &paths, std::slice::from_ref(&fixture.root));
    let seen = previewed.clone();
    request.preflight = Arc::new(move |files| {
        seen.lock().unwrap().push(files.clone());
        Ok(())
    });
    let files = publisher.publish(request.clone()).await.unwrap();
    // The caller's envelope sees the complete receipt before any bytes are imported.
    assert!(previewed.lock().unwrap().iter().all(|seen| *seen == files));
    assert!(!previewed.lock().unwrap().is_empty());
    assert!(
        matches!(&files[&FieldName::new("report").unwrap()], PublishedFile::Local { path, .. } if path == "report")
    );
    // Accepted inputs are released with the run; the published copy remains readable.
    std::fs::remove_dir_all(&fixture.root).unwrap();
    let access = FileAccess {
        target: "target-one",
        identity: &identity,
    };
    for field in paths
        .iter()
        .map(|(field, _)| *field)
        .filter(|field| *field != "report")
    {
        assert_eq!(
            managed_bytes(&disk, &access, &files[&FieldName::new(field).unwrap()]),
            b"input bytes"
        );
    }
    assert_eq!(
        publisher.publish(request).await.unwrap(),
        files,
        "replay keeps its receipt"
    );
}
