//! Exercise the installed factory, including its ordinary file and credential admission path.
#[path = "private_transport.rs"]
mod private_transport;

use super::*;
use std::{fs, path::Path};
use openengine_cluster_server::identity::{
    ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
};
use zeroshot_engine::{
    execution::process::HostedProcessPool,
    native_v2_files::{
        DiskFileStore, FileAccess, FileReplaceRequest, SingleAccountFiles, WorkspaceFiles,
    },
    native_v2_hosting::{ProductionHostingConfig, ProductionTargetControllerFactory},
    v2_run_ledger::sqlite::SqliteRunLedger,
};

fn factory(root: &Path) -> (ProductionTargetControllerFactory, WorkspaceFiles) {
    let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("factory-caller"),
        tenant: TenantId::new("factory-tenant"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: Default::default(),
    });
    let files = WorkspaceFiles {
        host: Arc::new(
            DiskFileStore::open(
                root.join("files"),
                "factory".into(),
                Arc::new(SingleAccountFiles {
                    principal: "factory-caller".into(),
                    tenant: "factory-tenant".into(),
                }),
            )
            .unwrap(),
        ),
        target: "factory".into(),
        identity,
        directory: root.join("inputs"),
    };
    // Admission is real; allocation deliberately cannot launch Git or providers. Full hosted
    // process isolation requires a privileged Linux host and remains an integration gate.
    let unavailable = root.join("unavailable-executable");
    let factory = ProductionTargetControllerFactory::new(ProductionHostingConfig {
        registered_launches: None,
        mcp_resolver: None,
        subscription_wait: false,
        direct_chatgpt: None,
        file_store: None,
        run_sizes: Some(zeroshot_engine::native_v2_hosting::host_run_sizes()),
        agent_context: None,
        memory_storage: None,
        memory_backend: None,
        operator_diagnostic_output: None,
        workspace_storage: None,
        workspace_files: Some(files.clone()),
        workspace_checkpoint_opt_out: false,
        suspension: None,
        request_ask: false,
        delivery_validation: None,
        forge_network: Default::default(),
        script_transport: Default::default(),
        storage_root: root.join("host"),
        copilot_executable: unavailable.clone(),
        codex_executable: unavailable.clone(),
        claude_executable: unavailable.to_string_lossy().into(),
        claude_prefix_arguments: vec![],
        claude_process_environment: Default::default(),
        pi_executable: unavailable.to_string_lossy().into(),
        pi_prefix_arguments: vec![],
        pi_process_environment: Default::default(),
        antigravity_executable: unavailable.clone(),
        executable_search_path: String::new(),
        git_program: unavailable.clone(),
        gh_program: unavailable,
        process_pool: HostedProcessPool::new(3_900_000_000, 3_900_000_000, 3_900_010_000).unwrap(),
    });
    (factory, files)
}

fn upload(files: &WorkspaceFiles, source: &Path, selection: &FileSelection, key: &str) {
    let mut transfer = Vec::new();
    zeroshot_engine::native_v2_files::pack(source, &mut transfer).unwrap();
    files
        .host
        .replace(
            &FileAccess {
                target: &files.target,
                identity: &files.identity,
            },
            &FileReplaceRequest {
                address: selection.address.clone(),
                operation: IdempotencyKey::new(key).unwrap(),
            },
            &mut std::io::Cursor::new(transfer),
        )
        .unwrap();
}

fn request(selection: &FileSelection) -> TargetRunRequest {
    let mut value = serde_json::to_value(super::submission(false)).unwrap();
    let field = json!({"type":{"kind":"filepath"},"required":true});
    value["graph"]["initialInput"]["fields"]["document"] = field.clone();
    value["graph"]["root"]["state"]["fields"]["document"] = field;
    value["initialInput"]["document"] = json!({"kind":"target","selection":selection});
    value["environment"] = json!({"connections":{"preparation":["BUILD_TOKEN"]}});
    let mut request: TargetRunRequest = serde_json::from_value(json!({
        "runId":"private-factory-task", "submission":value,
        "connections":{"preparation":{"BUILD_TOKEN":"private-preparation-fixture-token"}},
        "githubToken":"private-checkout-fixture-token",
        "gitCredentials":{"kind":"https","username":"fixture","password":"private-git-fixture-password"}
    })).unwrap();
    request.submission.submission_key = IdempotencyKey::new("factory-admission").unwrap();
    request
}

#[test]
fn production_factory_preserves_hosted_origin_through_normal_credentials_and_files() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for profile in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let (factory, files) = factory(&root);
        let authority = factory.target_authority();
        // Handle::block_on drives admission and SQLite's blocking work, but cannot poll spawned
        // preparation on this current-thread runtime. Inspect accepted pins before allocation
        // may fail and legitimately release them; Runtime::block_on below then permits cleanup.
        let (controller, task) = runtime.handle().block_on(async {
            let controller = authority.controller().await.unwrap();
            assert!(Arc::ptr_eq(&controller, &authority.controller().await.unwrap()));
            let source = root.join("document.txt");
            fs::write(&source, b"first accepted bytes").unwrap();
            let selection: FileSelection = serde_json::from_value(json!({
                "address":{"scope":{"kind":"user"},"path":"library/document.txt"},"member":""
            }))
            .unwrap();
            upload(&files, &source, &selection, "original");
            let request = request(&selection);
            let original_input = request.submission.initial_input.clone();
            let task = request.run_id.clone();
            let public = RunId::new("original-public-factory-run");
            let digest = profile.then(|| Sha256Digest::new("a".repeat(64)).unwrap());

            // Both static credentials and resolver configuration go through normal factory checks.
            // Neither an origin nor valid file input may bypass those checks or admit a run.
            for resolver in [false, true] {
                let mut invalid = request.clone();
                invalid.run_id = RunId::new(if resolver {
                    "invalid-resolver"
                } else {
                    "missing-credential"
                });
                invalid.submission.submission_key =
                    IdempotencyKey::new(invalid.run_id.as_str()).unwrap();
                if resolver {
                    invalid.connection_resolver = Some(serde_json::from_value(json!({
                        "endpoint":"http://refused.invalid/resolve", "bearerToken":"private-resolver-token",
                        "keys":["preparation"]
                    })).unwrap());
                } else {
                    invalid.connections.clear();
                }
                assert!(
                    factory
                        .submit_hosted_with_origin(&controller, (invalid, None, public.clone()),)
                        .await
                        .is_err()
                );
            }
            assert!(controller.list().await.unwrap().is_empty());

            let receipt = factory
                .submit_hosted_with_origin(
                    &controller,
                    (request.clone(), digest.clone(), public.clone()),
                )
                .await
                .unwrap();
            assert_eq!(receipt.current_part_id, task);
            assert_eq!(
                receipt.run_id, task,
                "factory receipts retain private host routing"
            );
            let ledger = SqliteRunLedger::open(root.join("host/runs.sqlite3")).unwrap();
            let stored = ledger.get(&task).await.unwrap().unwrap();
            assert_eq!(stored.snapshot.phase, zeroshot_engine::v2_run_ledger::RunPhase::Admitted);
            assert_eq!(stored.snapshot.run_id, task);
            assert_eq!(stored.admitted.public_run_id, Some(public.clone()));
            assert_eq!(stored.admitted.original_input, Some(original_input.clone()));
            assert!(ledger.get(&public).await.unwrap().is_none());
            assert!(!files.file_input_roots(&task).unwrap().is_empty());
            assert!(files.file_input_roots(&public).unwrap().is_empty());

            // Same-key replay preserves the original task, origin and bytes without consulting
            // changed source bytes, credentials, or a newly proposed origin.
            fs::write(&source, b"replacement library bytes").unwrap();
            upload(&files, &source, &selection, "replacement");
            let mut retry = request.clone();
            retry.run_id = RunId::new("retry-private-task");
            retry.connections.clear();
            let replay = factory
                .submit_hosted_with_origin(
                    &controller,
                    (retry, digest, RunId::new("replacement-public-origin")),
                )
                .await
                .unwrap();
            assert_eq!(replay, receipt);
            files.materialize_file_inputs(&task, true).unwrap();
            let runtime_path = stored.admitted.initial_input["document"].as_str().unwrap();
            assert_eq!(fs::read(runtime_path).unwrap(), b"first accepted bytes");
            let retained = ledger.get(&task).await.unwrap().unwrap();
            assert_eq!(retained.snapshot.phase, zeroshot_engine::v2_run_ledger::RunPhase::Admitted);
            assert_eq!(retained.admitted.public_run_id, Some(public));
            assert_eq!(retained.admitted.original_input, Some(original_input));
            let persisted = serde_json::to_string(&retained).unwrap();
            for secret in [
                "private-preparation-fixture-token",
                "private-checkout-fixture-token",
                "private-git-fixture-password",
                "private-resolver-token",
            ] {
                assert!(!persisted.contains(secret));
            }

            for field in ["publicRunId", "originalInput", "origin"] {
                let mut wire = serde_json::to_value(&request).unwrap();
                wire[field] = json!("untrusted-override");
                assert!(serde_json::from_value::<TargetRunRequest>(wire).is_err());
                let mut wire = serde_json::to_value(&request.submission).unwrap();
                wire[field] = json!("untrusted-override");
                assert!(serde_json::from_value::<RunSubmission>(wire).is_err());
            }
            (controller, task)
        });

        runtime.block_on(async {
            let (_, mut updates) = controller
                .watch(RunWatchParams {
                    run_id: task.clone(),
                    part_id: None,
                    from_cursor: None,
                })
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(30), async {
                while let Some(event) = updates.recv().await.unwrap() {
                    if let RunStatus::Finished {
                        terminal_result, ..
                    } = event.status
                    {
                        assert!(matches!(terminal_result, TerminalResult::Failed { .. }));
                        return;
                    }
                }
                panic!("preparation watch ended without the allocation failure");
            })
            .await
            .expect("allocation failure must settle");
            assert!(
                !controller
                    .status(RunStatusParams::new(task.clone()))
                    .await
                    .unwrap()
                    .workspace_recovery
                    .recoverable
            );
        });
        assert!(
            files.file_input_roots(&task).unwrap().is_empty(),
            "unrecoverable allocation must release its accepted input pins"
        );
    }
}
