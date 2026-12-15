//! Browser launcher, one-shot JSON exporter, and headless timelapse renderer.
mod render_args;
mod render_cmd;
use clap::{Parser, Subcommand};
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::Arc,
};
use zeroshot_world_cli::{Output, Paths, local_terminal, serve};
use zeroshot_world_core::{
    error::Result,
    feeds::FactoryFeedSource,
    host, server,
    world::{self, WorldStore},
};

#[derive(Subcommand)]
enum Command {
    /// Render a customizable timeline replay video, GIF, PNG, or frame sequence headlessly
    #[command(
        after_help = "Examples:\n  zeroshot-world render . -o out.mp4\n  zeroshot-world render karpathy/micrograd\n  zeroshot-world render @the-open-engine --max-repos 4 -o org.mp4\n  zeroshot-world render . --subdir core -o core.gif\n  zeroshot-world render . --size vertical --skin blueprint --lighting night -o clip.mp4"
    )]
    Render(Box<render_cmd::RenderArgs>),
}

#[derive(Parser)]
#[command(
    name = "zeroshot-world",
    version = env!("ZEROSHOT_WORLD_VERSION"),
    about = "Explore Git repositories and local coding activity.",
    args_conflicts_with_subcommands = true,
    after_help = "Open this project:  zeroshot-world .\nGet one snapshot:   zeroshot-world --json .\nRender a timelapse: zeroshot-world render . -o out.mp4"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Print one status snapshot and exit
    #[arg(long)]
    json: bool,
    /// Strip local paths, agent sessions, and operational data for public embedding (requires --json)
    #[arg(long, requires = "json", conflicts_with = "factory_feeds")]
    public: bool,
    /// Serve a saved snapshot as a read-only map without discovery
    #[arg(long, value_name = "PATH", conflicts_with_all = ["json", "paths"])]
    snapshot: Option<std::path::PathBuf>,
    /// Write a versioned JSON readiness record on stdout and serve without opening a browser
    #[arg(long, conflicts_with_all = ["json", "open"])]
    ready_json: bool,
    /// Open the map in a browser (automatic in a local interactive terminal)
    #[arg(long, overrides_with = "no_open")]
    open: bool,
    /// Suppress automatic browser opening
    #[arg(long, overrides_with = "open")]
    no_open: bool,
    /// Serve on this port (default: 4180 if free, 0 for any free port)
    #[arg(long)]
    port: Option<u16>,
    /// Factory feed source (repeatable): a factory-feed-v1 JSON file or executable command (env: ZEROSHOT_WORLD_FACTORY_FEED)
    #[arg(long = "factory-feed", value_name = "SOURCE")]
    factory_feeds: Vec<String>,
    /// Git repositories to explore (default: current workspace, configured targets and agent repos)
    #[arg(value_name = "PATH")]
    paths: Vec<String>,
}

fn sources(paths: &[String], has_factory_feed: bool) -> io::Result<Paths> {
    if paths.is_empty() {
        if has_factory_feed {
            return Ok(Arc::new(Vec::new));
        }
        return Ok(Arc::new(world::discover_paths));
    }
    let cwd = std::env::current_dir()?;
    let resolved: Vec<_> = paths
        .iter()
        .map(|path| {
            let absolute = cwd.join(host::expand_tilde(path));
            absolute
                .canonicalize()
                .unwrap_or(absolute)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    Ok(Arc::new(move || resolved.clone()))
}

fn print_snapshot(
    paths: &[String],
    unlisted: bool,
    focus: Option<usize>,
    public: bool,
    factory_feeds: Vec<FactoryFeedSource>,
) -> ExitCode {
    let published = if public {
        world::snapshot_public_typed(paths, unlisted, focus)
    } else {
        world::snapshot_typed_with_feeds(paths, unlisted, focus, None, factory_feeds)
    };
    let (snap, bytes) = match published {
        Ok(published) => published,
        Err(err) => {
            eprintln!("snapshot does not match the wire contract: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = io::stdout().lock();
    if out.write_all(&bytes).and_then(|()| writeln!(out)).is_err() || snap.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

async fn run(cli: Cli) -> Result<ExitCode> {
    if let Some(Command::Render(args)) = cli.command {
        return render_cmd::run(*args).await;
    }
    let open = cli.open || (!cli.no_open && !cli.ready_json && local_terminal());
    let output = if cli.ready_json {
        Output::ReadyJson
    } else {
        Output::Standalone
    };
    if let Some(path) = cli.snapshot {
        let started = server::start_snapshot_loopback(path, cli.port).await;
        return serve(started, cli.port, open, output).await;
    }
    let explicit_feeds: Vec<_> = cli
        .factory_feeds
        .iter()
        .map(|raw| FactoryFeedSource::parse(raw))
        .collect::<Result<_>>()?;
    let factory_feeds = if cli.public {
        Vec::new()
    } else {
        zeroshot_world_core::feeds::resolve_feeds(&explicit_feeds)?
    };
    let has_feeds = !factory_feeds.is_empty();
    let paths = sources(&cli.paths, has_feeds)?;
    let unlisted = cli.paths.is_empty() && !has_feeds;
    let focus = (cli.paths.len() == 1 && !has_feeds).then_some(0);
    if cli.json {
        return Ok(print_snapshot(
            &paths(),
            unlisted,
            focus,
            cli.public,
            factory_feeds,
        ));
    }
    let store = WorldStore::with_factory_feeds(paths, unlisted, focus, factory_feeds);
    let started = server::start_loopback(store, cli.port).await;
    serve(started, cli.port, open, output).await
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::Parser;

    fn parse_render(
        argv: &[&str],
    ) -> (
        super::render_cmd::RenderArgs,
        zeroshot_world_core::server::render::RenderConfig,
    ) {
        let parsed = Cli::try_parse_from(argv).unwrap();
        let Some(super::Command::Render(args)) = parsed.command else {
            panic!("expected render subcommand");
        };
        let cfg = super::render_cmd::build_render_config(&args).unwrap();
        (*args, cfg)
    }

    #[test]
    fn render_subcommand_parses_custom_flags_and_infers_format() {
        let (args, cfg) = parse_render(&[
            "zeroshot-world",
            "render",
            "the-open-engine/zeroshot",
            "--size",
            "vertical",
            "--fps",
            "30",
            "--duration",
            "12",
            "--pace",
            "linear",
            "--skin",
            "blueprint",
            "--lighting",
            "night",
            "--no-hud",
            "--title",
            "Release",
            "--branch",
            "main",
            "--clone-depth",
            "50",
            "-o",
            "out.webm",
        ]);
        assert_eq!((cfg.width, cfg.height, cfg.dpr), (1080, 1920, 1));
        assert_eq!(cfg.fps, 30);
        assert_eq!(cfg.duration_s, 12.0);
        assert_eq!(
            cfg.format,
            zeroshot_world_core::server::render::RenderFormat::Webm
        );
        assert_eq!(
            cfg.pace,
            zeroshot_world_core::server::render::RenderPace::Linear
        );
        assert_eq!(cfg.hud.date, Some(false));
        assert_eq!(cfg.hud.title.as_deref(), Some("Release"));
        assert_eq!(args.branch.as_deref(), Some("main"));
        assert_eq!(args.clone_depth, Some(50));
        assert_eq!(args.paths, vec!["the-open-engine/zeroshot"]);
    }

    #[test]
    fn render_subcommand_infers_gif_defaults_and_parses_org_subdir_brand_flags() {
        let (args, cfg) = parse_render(&[
            "zeroshot-world",
            "render",
            "@the-open-engine",
            "--dir",
            "/tmp",
            "--subdir",
            "packages/core",
            "--max-repos",
            "6",
            "--no-tags",
            "--accent",
            "#ff5500",
            "--thumbnail",
            "hero.png",
            "-o",
            "demo.gif",
        ]);
        assert_eq!(
            cfg.format,
            zeroshot_world_core::server::render::RenderFormat::Gif
        );
        assert_eq!(cfg.fps, 15);
        assert_eq!(cfg.hud.accent.as_deref(), Some("#ff5500"));
        assert!(cfg.capture_thumbnail);
        assert!(args.no_tags);
        assert_eq!(args.subdir.as_deref(), Some("packages/core"));
        assert_eq!(args.max_repos, 6);
    }

    #[test]
    fn public_flag_requires_json() {
        assert!(
            Cli::try_parse_from(["zeroshot-world", "--public", "."]).is_err(),
            "--public without --json must be rejected"
        );
        assert!(
            Cli::try_parse_from([
                "zeroshot-world",
                "--json",
                "--public",
                "--factory-feed",
                "./feed.json"
            ])
            .is_err(),
            "--public with --factory-feed must be rejected"
        );
        let parsed = Cli::try_parse_from(["zeroshot-world", "--json", "--public", "."]).unwrap();
        assert!(parsed.json);
        assert!(parsed.public);
        assert_eq!(parsed.paths, vec!["."]);
    }

    #[test]
    fn factory_feed_flag_parses_repeatable_sources() {
        let parsed = Cli::try_parse_from([
            "zeroshot-world",
            "--json",
            "--factory-feed",
            "./platform-factories.json",
            "--factory-feed",
            "./custom-adapter",
        ])
        .unwrap();
        assert!(parsed.json);
        assert_eq!(
            parsed.factory_feeds,
            vec!["./platform-factories.json", "./custom-adapter"]
        );
        assert!(parsed.paths.is_empty());
    }
}
