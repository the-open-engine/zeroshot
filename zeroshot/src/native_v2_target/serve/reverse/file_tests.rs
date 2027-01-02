use super::*;
use crate::native_v2_files::{self, FileAccess};
use openengine_cluster_protocol::{
    FileAddress, FilePath, FileScope, FileSelection, FileRequest, IdempotencyKey,
    TARGET_FILES_MEDIA_TYPE, TARGET_FILES_PATH,
};
use tokio::sync::mpsc::Receiver;

fn address(path: &str) -> FileAddress {
    FileAddress {
        scope: FileScope::Org,
        path: FilePath::new(path).assert_value(),
    }
}

fn frame(tag: u8, data: &[u8]) -> Message {
    let mut bytes = vec![0, 0, 0, 1, tag];
    bytes.extend_from_slice(data);
    Message::binary(bytes)
}

async fn transmit(
    streams: &mut streams::Streams,
    output: &mut Receiver<Message>,
    request: &FileRequest,
    payload: &[u8],
) -> String {
    let body = serde_json::to_vec(request).assert_value();
    let length = body.len() + 4 + payload.len();
    let mut wire = format!("POST {TARGET_FILES_PATH} HTTP/1.1\r\nHost: 127.0.0.1:8100\r\nContent-Type: {TARGET_FILES_MEDIA_TYPE}\r\nContent-Length: {length}\r\n\r\n").into_bytes();
    wire.extend_from_slice(&(body.len() as u32).to_be_bytes());
    wire.extend_from_slice(&body);
    wire.extend_from_slice(payload);
    streams
        .dispatch(frame(1, b"http://127.0.0.1:8100"))
        .await
        .assert_value();
    for chunk in wire.chunks(1024) {
        streams.dispatch(frame(2, chunk)).await.assert_value();
    }
    let mut response = Vec::new();
    loop {
        let bytes = tokio::time::timeout(Duration::from_secs(5), output.recv())
            .await
            .assert_value()
            .assert_value()
            .into_data();
        if bytes[4] == 3 {
            break;
        }
        response.extend_from_slice(&bytes[5..]);
    }
    streams.dispatch(frame(3, &[])).await.assert_value();
    String::from_utf8(response).assert_value()
}

#[tokio::test]
async fn registered_transfer_is_write_only_and_drops_stale_names_without_losing_pins() {
    let root = tempfile::tempdir().assert_value();
    let storage = root.path().canonicalize().assert_value().join("runner");
    let files = runner_files(&storage).assert_value();
    let mut options = super::super::super::tests::loopback_config(storage.clone());
    options.reverse = Some(config("https://platform.example"));
    let (target, _) = prepare_target(&options, None, Some(files.clone()), None)
        .await
        .assert_value();
    let (mut service, mut output) = streams::Streams::new(target.clone(), Some(files.clone()));
    let run = Uuid::now_v7().to_string();
    let path = address(&format!(".zeroshot-staging/{run}/0/report.txt"));
    let mut input = Vec::new();
    let source = root.path().join("report.txt");
    std::fs::write(&source, b"report").assert_value();
    native_v2_files::pack(&source, &mut input).assert_value();
    let upload = FileRequest::Replace {
        address: path.clone(),
        operation: IdempotencyKey::new("replace").assert_value(),
    };
    let result = transmit(&mut service, &mut output, &upload, &input).await;
    assert!(result.starts_with("HTTP/1.1 200"), "{result}");
    let selection = FileSelection {
        address: path.clone(),
        member: FilePath::new("").assert_value(),
    };
    for denied in [
        FileRequest::Download {
            selection: selection.clone(),
        },
        FileRequest::List {
            scope: FileScope::Org,
            path: FilePath::new("").assert_value(),
        },
        FileRequest::Cleanup { all: true },
        FileRequest::Remove {
            address: address("library"),
        },
        FileRequest::Remove {
            address: address(".zeroshot-staging/not-a-run/0/report.txt"),
        },
        FileRequest::Remove {
            address: address(&format!(".zeroshot-staging/{run}/00/report.txt")),
        },
        FileRequest::Remove {
            address: address(&format!(".zeroshot-staging/{run}/0/a/b")),
        },
        FileRequest::Remove {
            address: FileAddress {
                scope: FileScope::User,
                ..path.clone()
            },
        },
    ] {
        let result = transmit(&mut service, &mut output, &denied, &[]).await;
        assert!(result.starts_with("HTTP/1.1 401"), "{result}");
    }
    let access = FileAccess {
        target: &files.target,
        identity: &files.identity,
    };
    let pin = native_v2_files::FilePin {
        run_id: openengine_cluster_protocol::RunId::new(run),
        operation: IdempotencyKey::new("pin").assert_value(),
    };
    let turn = target.submission_turn().await;
    let cleanup = reset_staging(&target, files.clone());
    tokio::pin!(cleanup);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut cleanup)
            .await
            .is_err()
    );
    files
        .host
        .pin(
            &access,
            &native_v2_files::FilePinRequest {
                pin: pin.clone(),
                source: selection.clone(),
            },
        )
        .assert_value();
    let other = openengine_cluster_protocol::RunId::new(Uuid::now_v7().to_string());
    clear_staging(&files, Some(&other)).assert_value();
    files.host.list_members(&access, &selection).assert_value();
    drop(turn);
    cleanup.await.assert_value();
    assert!(files.host.list_members(&access, &selection).is_err());
    assert!(files.host.pin_exists(&access, &pin).assert_value());
    let catalog: serde_json::Value =
        serde_json::from_slice(&std::fs::read(storage.join("files/catalog.json")).assert_value())
            .assert_value();
    assert_eq!(catalog["operations"], serde_json::json!({}));
    // Lost acknowledgment followed by cleanup can replay a transient request.
    let result = transmit(&mut service, &mut output, &upload, &input).await;
    assert!(result.starts_with("HTTP/1.1 200"), "{result}");
    files.host.list_members(&access, &selection).assert_value();
    let result = transmit(
        &mut service,
        &mut output,
        &FileRequest::Remove { address: path },
        &[],
    )
    .await;
    assert!(result.starts_with("HTTP/1.1 200"), "{result}");
    let result = transmit(&mut service, &mut output, &upload, &input).await;
    assert!(result.starts_with("HTTP/1.1 200"), "{result}");
    let mut disabled = config("https://platform.example");
    disabled.policy = policy(&["--disable-capability", "files,file-inputs"]);
    let restored = restore_runner_files(&storage, &disabled)
        .assert_value()
        .assert_value();
    assert!(restored.host.list_members(&access, &selection).is_err());
    assert!(restored.host.pin_exists(&access, &pin).assert_value());
}
