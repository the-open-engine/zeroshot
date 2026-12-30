//! Live adapter qualification using isolated caller-owned repositories.
use super::*;
use crate::native_v2_delivery::transport::{GitTransport, GitTransportConfig};
use crate::source_code_provider::adapters::{
    contributed::forgejo::ForgejoDeliveryAuthority,
    core::{gitlab::GitLabDeliveryAuthority, network::ForgeNetwork},
};
use openengine_cluster_protocol::{GitTransportCredentials, SourceForgeBaseUrl};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    forge: String,
    base_url: String,
    remote: String,
    repository: String,
    workspace: PathBuf,
    branch: String,
    target_branch: Option<String>,
    base: String,
    token_file: PathBuf,
    username: Option<String>,
    ca: Option<PathBuf>,
    mode: String,
    expected: Vec<String>,
}

#[tokio::test]
#[ignore = "requires a disposable live forge repository described by ZS_DELIVERY_LIVE_CASE"]
async fn live_forge_delivers_reviewed_candidate() {
    let path = std::env::var_os("ZS_DELIVERY_LIVE_CASE").expect("live forge case file");
    let case: Case = serde_json::from_slice(&fs::read(path).assert_value()).assert_value();
    let token = fs::read_to_string(&case.token_file).assert_value();
    let token = token.trim();
    assert!(!token.is_empty());
    let mode = match case.mode.as_str() {
        "pr" => DeliveryMode::PullRequestV2,
        "merge" => DeliveryMode::MergeV3,
        _ => panic!("expected pr or merge"),
    };
    let repo = TempRepo {
        root: crate::native_v2_candidate::test_support::TestDirectory::new("live-delivery"),
        remote: PathBuf::from(&case.remote),
        workspace: case.workspace.clone(),
        base: case.base.clone(),
    };
    let network = case
        .ca
        .as_ref()
        .map(|path| BTreeMap::from([("SSL_CERT_FILE".to_owned(), path.display().to_string())]))
        .unwrap_or_default();
    let transport = GitTransport::new(
        GitTransportConfig {
            git_program: "/usr/bin/git".into(),
            workspace: case.workspace.clone(),
            home_directory: repo.root.path().to_owned(),
            private_directory: repo.root.path().to_owned(),
            identity: None,
            local_environment: Some(network.clone()),
            deadline: Duration::from_secs(30),
        },
        &case.remote,
    )
    .with_forge_network(&network);
    let base_url = SourceForgeBaseUrl::new(&case.base_url).assert_value();
    let authority: Arc<dyn SourceDeliveryAuthority> = match case.forge.as_str() {
        "github" => Arc::new(
            GhCliDeliveryAuthority::new(GhCliAuthorityConfig::hosted(repo.root.path().to_owned()))
                .with_git_transport(transport),
        ),
        "gitlab" => Arc::new(
            GitLabDeliveryAuthority::new(base_url, Some(transport))
                .assert_value()
                .with_network(ForgeNetwork::from_snapshot(&network))
                .assert_value(),
        ),
        "forgejo" => Arc::new(
            ForgejoDeliveryAuthority::new(base_url, Some(transport))
                .assert_value()
                .with_network(ForgeNetwork::from_snapshot(&network))
                .assert_value(),
        ),
        _ => panic!("unsupported live forge"),
    };
    let field = EnvironmentVariableName::new(authority.forge_credential_field().assert_value())
        .assert_value();
    let run_id = "live-forge-delivery";
    let adapter = Arc::new(
        NativeV2DeliveryAdapter::new(
            NativeV2DeliveryConfig {
                local_branch: Some(case.branch.clone()),
                delivery_run_id: RunId::new(run_id),
                adopt_existing_delivery: false,
                git_identity: None,
                commit_identity: None,
                commit_co_author: None,
                workspace: case.workspace.clone(),
                git_program: "/usr/bin/git".into(),
                target: DeliveryTarget::new(
                    case.repository,
                    case.target_branch.as_deref().unwrap_or("main"),
                    &case.base,
                )
                .assert_value(),
                poll: DeliveryPollPolicy::new(120, Duration::from_secs(1)).assert_value(),
            },
            authority,
        )
        .with_local_git_environment(Some(network))
        .with_git_credentials(
            case.username
                .map(|username| GitTransportCredentials::Https {
                    username,
                    password: token.to_owned(),
                }),
        ),
    );
    let mut admitted = admitted(&repo, mode).await;
    let binding = NodeRuntimeBinding::GitDelivery {
        connections: DeclaredConnections::single(
            &case.forge,
            DeclaredEnvironment::new([field.clone()]).assert_value(),
        )
        .assert_value(),
        pull_request_feedback: PullRequestFeedback::Consider,
    };
    let node = NodeName::new("deliver").assert_value();
    admitted
        .runtime
        .nodes_mut()
        .insert(node.clone(), binding.clone());
    let runner = NativeNodeRunner::new(&admitted, adapter.clone(), adapter).assert_value();
    for (index, expected) in case.expected.iter().enumerate() {
        let head = git_output(&case.workspace, &["rev-parse", "HEAD"]);
        let environment = ResolvedEnvironment::exact(
            &binding,
            BTreeMap::from([(field.clone(), token.to_owned())]),
        )
        .assert_value();
        let handle = runner
            .start(NodeRunRequest {
                delivery_state: None,
                dispatch: Default::default(),
                invocation: NodeInvocation {
                    reference: ExecutionRef {
                        origin_run_id: None,
                        public_run_id: None,
                        run_id: RunId::new(run_id),
                        node: node.clone(),
                        node_instance: native_v2_contract::NodeInstanceId::new(1).assert_value(),
                        execution: native_v2_contract::ExecutionId::new(index as u64 + 1)
                            .assert_value(),
                    },
                    worker: WorkerRef::new(mode.worker_ref()).assert_value(),
                    instructions: None,
                    input: Value::Null,
                    binding: binding.clone(),
                },
                environment,
            })
            .await
            .assert_value();
        let (outcome, output, _) = collect_delivery_output(handle).await;
        for entry in output {
            println!("{}", entry.text);
        }
        let outcome = outcome.assert_value();
        let receipt = assert_delivery_signal(&outcome, expected);
        if matches!(
            expected.as_str(),
            "ready" | "merged" | "ci_failed" | "conflict"
        ) {
            assert_eq!(receipt["headRevision"], head);
        }
        if matches!(expected.as_str(), "ready" | "merged") {
            assert_eq!(git_output(&case.workspace, &["rev-parse", "HEAD"]), head);
        }
        println!("{receipt}");
    }
}
