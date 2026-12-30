//! Claude's --allowedTools only changes prompting. The main agent's tools
//! list also limits deferred tools discovered by ToolSearch.
use std::path::Path;
use crate::harnesses::mcp::{Server, document, local, unavailable, write_error};
use crate::native_v2_runner::{DriverInvocation, NodeRunnerError};
use openengine_cluster_protocol::McpTools;

const BUILTINS: &[&str] = &[
    "Read",
    "Bash",
    "Edit",
    "Write",
    "NotebookEdit",
    "Agent",
    "CronCreate",
    "CronDelete",
    "CronList",
    "EnterWorktree",
    "ExitWorktree",
    "ListAgents",
    "Monitor",
    "ReportFindings",
    "ScheduleWakeup",
    "SendMessage",
    "Skill",
    "TaskCreate",
    "TaskGet",
    "TaskList",
    "TaskStop",
    "TaskUpdate",
    "WebFetch",
    "WebSearch",
    "Workflow",
    "StructuredOutput",
    "ToolSearch",
    "Grep",
    "Glob",
];

fn agent<'a>(servers: impl Iterator<Item = (&'a str, &'a McpTools)>) -> Vec<String> {
    let mut tools: Vec<_> = BUILTINS.iter().map(|t| t.to_string()).collect();
    for (server, selection) in servers {
        match selection.names() {
            Some(names) => tools.extend(names.iter().map(|name| format!("mcp__{server}__{name}"))),
            None => tools.push(format!("mcp__{server}__*")),
        }
    }
    let spec =
        serde_json::json!({"zeroshot":{"description":"Zeroshot agent","prompt":"","tools":tools}});
    vec![
        "--agents".into(),
        spec.to_string(),
        "--agent".into(),
        "zeroshot".into(),
    ]
}

pub(crate) fn arguments(
    invocation: &DriverInvocation,
    home: &Path,
    local_paths: Option<(&Path, &Path)>,
    redactions: &mut Vec<String>,
) -> Result<Vec<String>, NodeRunnerError> {
    let binding = &invocation.node.binding;
    let servers = &invocation.environment.mcp;
    let error = || unavailable(binding, "Claude Code");
    let (config, agent_args) = if invocation.auxiliary {
        (document(&[], Server::http), agent(std::iter::empty()))
    } else if servers.is_empty() {
        let (user, workspace) = local_paths.ok_or_else(error)?;
        let config = local::read(&user.join(".claude.json"), false).ok_or_else(error)?;
        let project = &config["projects"][workspace.to_str().ok_or_else(error)?];
        let selected = local::select(binding, "claude", &config, |name, entry, _| {
            !name.contains("__")
                && local::portable_name(name)
                && local::has_transport(entry, "url")
                && [&config, project].iter().all(|scope| {
                    scope.get("disabledMcpServers").is_none_or(|list| {
                        list.as_array()
                            .is_some_and(|items| items.iter().all(|v| v != name))
                    })
                })
        })?;
        // Native discovery connects other configured servers even if the main
        // agent hides their tools. Keep only selected definitions and leave
        // the account home and native OAuth store untouched.
        redactions.extend(local::redactions(&selected));
        let args = agent(
            binding
                .mcp()
                .as_map()
                .iter()
                .map(|(key, tools)| (key.as_str(), tools)),
        );
        (serde_json::json!({"mcpServers":selected}), args)
    } else {
        (
            document(servers, Server::http),
            agent(servers.iter().map(|s| (s.name.as_str(), &s.tools))),
        )
    };
    let path = crate::native_v2_capsule::provider_process::write_provider_file(
        home,
        "mcp.json",
        config.to_string().as_bytes(),
    )
    .map_err(write_error)?;
    let mut args = vec![
        "--strict-mcp-config".to_owned(),
        "--mcp-config".to_owned(),
        path.to_str().ok_or_else(error)?.to_owned(),
    ];
    args.extend(agent_args);
    Ok(args)
}
