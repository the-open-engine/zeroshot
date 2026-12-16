//! The embedded beta and standalone renderer share the same loopback server lifecycle.
mod clip;
pub use clip::{Clip, render};

use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};
pub use zeroshot_world_core;
use zeroshot_world_core::{
    error::{Result, WorldError},
    feeds::{FactoryFeedSet, RunFeed, CliRunFeed},
    agents::AgentFeedSet,
    host, repo, server,
    world::{self, WorldConfig, WorldStore},
};

/// Resolve user configuration only at the launcher boundary.
pub fn default_config_dir() -> PathBuf {
    host::home_dir().join(".config/zeroshot-world")
}

pub fn discover_paths() -> Vec<String> {
    let cwd = std::env::current_dir().unwrap_or_default();
    world::discover_paths(&cwd, &default_config_dir())
}

/// Explicit flags override the single environment feed source.
pub fn factory_feeds_from_cli(raw: &[String]) -> Result<FactoryFeedSet> {
    use zeroshot_world_core::feeds::{FACTORY_FEED_ENV, FactoryFeedSource};
    let sources = if raw.is_empty() {
        std::env::var(FACTORY_FEED_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .into_iter()
            .collect()
    } else {
        raw.to_vec()
    };
    sources
        .iter()
        .map(|s| FactoryFeedSource::parse(s))
        .collect::<Result<Vec<_>>>()
        .map(FactoryFeedSet::from_sources)
}

/// Flags override the environment source; library callers pass a resolved set.
pub fn agent_feeds_from_cli(raw: &[String]) -> Result<AgentFeedSet> {
    use zeroshot_world_core::agents::{AGENT_FEED_ENV, AgentFeedSource};
    let sources = if raw.is_empty() {
        std::env::var(AGENT_FEED_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .into_iter()
            .collect()
    } else {
        raw.to_vec()
    };
    sources
        .iter()
        .map(|s| AgentFeedSource::parse(s))
        .collect::<Result<Vec<_>>>()
        .map(AgentFeedSet::from_sources)
}

pub enum Output {
    Standalone,
    ReadyJson,
    Beta(Arc<WorldStore>),
}

pub fn local_terminal() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var_os("SSH_CONNECTION").is_none_or(|v| v.is_empty())
}

pub type Paths = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

fn open_browser(url: &str) -> io::Result<()> {
    let command = if cfg!(target_os = "macos") {
        vec!["open", url]
    } else if cfg!(target_os = "windows") {
        vec!["rundll32", "url.dll,FileProtocolHandler", url]
    } else {
        vec!["xdg-open", url]
    };
    let mut child = host::spawn_detached(&host::run_strings(&command), None)?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(unix)]
fn termination() -> io::Result<impl Future<Output = io::Result<()>>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => Ok(()),
            _ = term.recv() => Ok(()),
        }
    })
}

#[cfg(not(unix))]
fn termination() -> io::Result<impl Future<Output = io::Result<()>>> {
    Ok(tokio::signal::ctrl_c())
}

/// A missing path means explicit broad discovery. Never fall back to it on a bad path.
pub async fn replay(
    path: Option<PathBuf>,
    include_agents: bool,
    no_open: bool,
    port: Option<u16>,
    factory_feeds: Vec<String>,
) -> Result<()> {
    let feeds = factory_feeds_from_cli(&factory_feeds)?;
    let all = path.is_none();
    replay_with_feeds(path, all, include_agents, no_open, port, feeds).await
}

/// Replay with an already-resolved `FactoryFeedSet`.
///
/// When `all` is `false` and `path` is `None`, the map renders only the supplied factory
/// feeds (for example `zeroshot world --target platform`) without requiring a local Git repo.
pub async fn replay_with_feeds(
    path: Option<PathBuf>,
    all: bool,
    include_agents: bool,
    no_open: bool,
    port: Option<u16>,
    feeds: FactoryFeedSet,
) -> Result<()> {
    replay_with_sources(
        path,
        all,
        include_agents,
        no_open,
        port,
        ReplaySources {
            factories: feeds,
            agents: agent_feeds_from_cli(&[])?,
            runs: Arc::new(CliRunFeed::default()),
        },
    )
    .await
}

pub struct ReplaySources {
    pub factories: FactoryFeedSet,
    pub agents: AgentFeedSet,
    pub runs: Arc<dyn RunFeed>,
}

pub async fn replay_with_sources(
    path: Option<PathBuf>,
    all: bool,
    include_agents: bool,
    no_open: bool,
    port: Option<u16>,
    sources: ReplaySources,
) -> Result<()> {
    let ReplaySources {
        factories: feeds,
        agents,
        runs: run_feed,
    } = sources;
    let has_feeds = !feeds.is_empty() || !agents.is_empty();
    let sources: Paths = if all {
        Arc::new(discover_paths)
    } else if let Some(path) = path {
        if let Some(root) = repo::repo_root(&path) {
            Arc::new(move || vec![root.clone()])
        } else if has_feeds && path == std::path::Path::new(".") {
            Arc::new(Vec::new)
        } else {
            return Err(WorldError::InvalidInput(format!(
                "No Git repository at {}. Pass a checkout or use --all for discovery.",
                path.display()
            )));
        }
    } else if has_feeds {
        Arc::new(Vec::new)
    } else {
        return Err(WorldError::InvalidInput(
            "Pass a Git checkout, --all, --target, or --factory-feed.".into(),
        ));
    };
    host::use_current_executable()?;
    let store = WorldStore::new(
        WorldConfig::new(default_config_dir())
            .paths(sources)
            .unlisted(all)
            .include_agents(include_agents)
            .focus((!all && !has_feeds).then_some(0))
            .factory_feeds(feeds)
            .agent_feeds(agents)
            .run_feed(run_feed),
    );
    let started = server::start_loopback(Arc::clone(&store), port).await;
    serve(
        started,
        port,
        !no_open && local_terminal(),
        Output::Beta(store),
    )
    .await?;
    Ok(())
}

pub async fn serve<S>(
    started: Result<server::ServerHandle<S>>,
    port: Option<u16>,
    open: bool,
    output: Output,
) -> Result<ExitCode> {
    let terminated = termination()?;
    let handle = started.map_err(|err| match err {
        WorldError::Io(ref io) if io.kind() == io::ErrorKind::AddrInUse => {
            WorldError::Conflict(format!(
                "Port {} is in use. Omit --port to use a free port.",
                port.unwrap_or(server::DEFAULT_PORT)
            ))
        }
        other => other,
    })?;
    match &output {
        Output::ReadyJson => {
            println!(
                "{}",
                serde_json::json!({
                    "type": "zeroshot-world:ready", "schemaVersion": world::SCHEMA_VERSION, "url": handle.url
                })
            );
        }
        Output::Standalone => println!("zeroshot-world: {}", handle.url),
        Output::Beta(_) => {
            println!(
                "zeroshot world (beta)\n\n{}\n\nPress Ctrl+C to stop.",
                handle.url
            );
        }
    }
    io::stdout().flush()?;
    if open {
        if matches!(output, Output::Beta(_)) {
            println!("Opening browser...");
        }
        if let Err(err) = open_browser(&handle.url) {
            eprintln!("Could not open browser: {err}");
        }
    }
    let summary = match output {
        Output::Beta(store) => Some(tokio::spawn(describe(store))),
        _ => None,
    };
    let signal = terminated.await;
    if let Some(task) = summary {
        task.abort();
    }
    handle.shutdown().await;
    signal?;
    Ok(ExitCode::SUCCESS)
}

// The browser can start while Git history is still loading. Print the totals once,
// using the same settlement the player displays.
async fn describe(store: Arc<WorldStore>) {
    let mut updates = store.subscribe();
    let snapshot = loop {
        if let Some(snapshot) = store.complete_snapshot() {
            break snapshot;
        }
        if updates.changed().await.is_err() {
            return;
        }
    };
    let Some(repos) = snapshot["factories"].as_array() else {
        return;
    };
    let [repo] = repos.as_slice() else {
        println!("{} repositories", repos.len());
        return;
    };
    let settlement = &repo["settlement"];
    let (Some(commits), Some(lines)) = (
        settlement["totalCommits"].as_u64(),
        settlement["totalLoc"].as_u64(),
    ) else {
        return;
    };
    let name: String = repo["factory"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let authors = if let (Some(path), Some(head)) =
        (repo["repoRoot"].as_str(), settlement["head"].as_str())
    {
        let (path, head) = (path.to_owned(), head.to_owned());
        tokio::task::spawn_blocking(move || repo::git_tools::contributor_count(&path, &head))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let suffix = authors
        .map(|n| format!("    {n} contributor{}", if n == 1 { "" } else { "s" }))
        .unwrap_or_default();
    println!("\n{name}\n{commits} commits    {lines} lines{suffix}");
}
