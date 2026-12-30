use super::*;
use crate::execution::SessionScope;
use crate::native_v2_contract::{
    DeclaredConnections, DeclaredEnvironment, EnvironmentVariableName, NodeRuntimeBinding,
};

#[test]
fn remote_control_case_aliases_from_declared_and_base_environment_are_removed() {
    const MARKER: &str = "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED";
    for alias in [
        MARKER,
        "codex_internal_app_server_remote_control_disabled",
        "Codex_Internal_App_Server_Remote_Control_Disabled",
    ] {
        let binding = NodeRuntimeBinding::Agent {
            lane: None,
            model: crate::worker_catalog::ModelId::new("opaque").unwrap(),
            effort: None,
            harness_config: None,
            mcp: Default::default(),
            context_window: None,
            max_tokens: None,
            session_scope: SessionScope::Execution,
            connections: DeclaredConnections::single(
                "provider",
                DeclaredEnvironment::new(
                    ["OPENAI_API_KEY", alias]
                        .map(|name| EnvironmentVariableName::new(name).unwrap()),
                )
                .unwrap(),
            )
            .unwrap(),
        };
        let declared = ResolvedEnvironment::exact(
            &binding,
            [("OPENAI_API_KEY", "fixture-key"), (alias, "0")]
                .map(|(name, value)| {
                    (
                        EnvironmentVariableName::new(name).unwrap(),
                        value.to_owned(),
                    )
                })
                .into(),
        )
        .unwrap();
        for local in [false, true] {
            let config = NativeV2CodexConfig {
                provider: CodexProvider::OpenAi,
                executable: PathBuf::from("codex"),
                workspace: PathBuf::from("workspace"),
                runtime_home: PathBuf::from("runtime"),
                local_user: None,
                native_environment: LocalHarnessEnvironment::default(),
                base_environment: [
                    (alias.to_owned(), "0".to_owned()),
                    ("NORMAL_SETTING".to_owned(), "preserved".to_owned()),
                ]
                .into(),
                search_path: "fixture-path".to_owned(),
                process_pool: HostedProcessPool::new(10_002, 10_002, 20_000).unwrap(),
            };
            let adapter = if local {
                NativeV2CodexAdapter::new_local(config)
            } else {
                NativeV2CodexAdapter::new(config)
            };
            let environment = adapter
                .provider_environment(&declared, Path::new("runtime"))
                .unwrap();
            let markers = environment
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case(MARKER))
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect::<Vec<_>>();
            assert_eq!(markers, [(MARKER, "1")], "{alias}, local={local}");
            assert_eq!(environment["NORMAL_SETTING"], "preserved");
        }
    }
}
