use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

#[path = "parser/delegations.rs"]
mod delegations;
use delegations::DelegationCliCommand;
#[path = "parser/files.rs"]
mod files;
use files::FileCliCommand;

/// Enforce your team's QA process on coding agents: run the graph you define locally or on named
/// Zeroshot targets.
///
/// Runner and environment commands offer `--json` for scripts. Other single-result commands
/// write JSON. Foreground `run`, `watch`, `logs`, and `attach` stream newline-delimited JSON (NDJSON).
#[derive(Debug, Parser)]
#[command(
    name = "zeroshot",
    version,
    disable_version_flag = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Print the Zeroshot version.
    #[arg(short = 'V', long, exclusive = true)]
    version: bool,

    /// Exact private sidecar contract; obsolete binaries reject this before any command runs.
    #[arg(long, hide = true, value_parser = ["zeroshot.hosted-runs/v6"])]
    api_contract: Option<String>,

    #[command(subcommand)]
    command: Option<CliCommand>,
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    /// Explicitly remove managed publications and discardable checkpoint lineages retained for at least 60 days. Logs, ledgers, library files and live local outputs are kept.
    Cleanup {
        #[arg(long)]
        target: Option<String>,
        /// Remove every eligible publication and checkpoint lineage regardless of age.
        #[arg(long)]
        all: bool,
    },
    /// Inspect and reconcile durable local script effects.
    Effect {
        #[command(subcommand)]
        command: super::EffectCommand,
    },
    /// Manage files and named directory trees on the selected target. Bytes stream outside graph JSON.
    File {
        #[command(subcommand)]
        command: FileCliCommand,
    },
    /// Export Active Memory lessons or initialize local memory.
    Memory {
        #[command(subcommand)]
        command: super::MemoryCommand,
    },

    #[command(flatten)]
    Interface(InterfaceCommand),

    /// Manage named targets or serve a direct target.
    ///
    /// The built-in `platform` target points to https://api.app.zeroshot.sh.
    /// Run `zeroshot target login platform` to sign in.
    /// For unattended access, set ZEROSHOT_API_KEY instead of logging in.
    /// See https://app.zeroshot.sh/docs for Platform setup.
    Target {
        #[command(subcommand)]
        command: TargetCommand,
    },

    /// Register execution runners and manage them on a hosted target.
    Runner {
        #[command(subcommand)]
        command: super::RunnerCommand,
    },

    /// Manage saved environments on a hosted target using JSON files.
    Environment {
        #[command(subcommand)]
        command: super::EnvironmentCommand,
    },

    /// Manage user or organization machine delegations and API keys.
    ///
    /// Requires human login. Set ZEROSHOT_API_KEY for unattended target commands;
    /// set ZEROSHOT_ORGANIZATION to select an organization with a user-owned key.
    Delegation {
        #[command(subcommand)]
        command: DelegationCliCommand,
    },

    /// Inspect and manage named runtime connections.
    Connection {
        #[command(subcommand)]
        command: ConnectionCommand,
    },

    /// Manage reusable graph/runtime profiles.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },

    /// Inspect built-in graph templates.
    Template {
        #[command(subcommand)]
        command: TemplateCommand,
    },

    /// Print offline JSON Schema from the installed graph and runtime types.
    ///
    /// Output is JSON in terminals and when redirected. No credentials, network access or
    /// repository are needed. Structural schema validation does not replace admission checks.
    Schema {
        #[command(subcommand)]
        command: super::SchemaCommand,
    },

    /// Validate, submit, and observe hosted stacks of dependent runs.
    Stack {
        #[command(subcommand)]
        command: StackCommand,
    },

    /// Submit a graph run locally or to a named target.
    ///
    /// Local runs use --cwd or the invoking folder; Git worktrees use their root. Local Git delivery
    /// requires an attached, committed branch and an HTTPS/SSH remote. PR/merge also require a
    /// supported forge. Named repository runs require a committed Git source. Local workspaces must not
    /// overlap Zeroshot state.
    /// Local delivery commits on the checked-out branch and pushes that same branch, including
    /// existing unpushed commits. PR/merge targets a different upstream branch, or the remote's
    /// default branch; starting on that target is refused. Start from a feature branch or use
    /// --worktree. Explicit --push can publish any branch, including main, without force-pushing.
    /// --worktree creates a retained worktree and managed run branch from local HEAD by default.
    /// --worktree-base remote fetches the invoking branch's upstream and requires one to be set.
    /// Worktree PR/merge targets the invoking branch's upstream, or its name without an upstream.
    /// Preparation verifies the target before agents start. Worktrees contain committed files only;
    /// dependencies and untracked resources are not copied or installed. Resume reuses the same
    /// workspace and attached branch without rewinding shared refs. Remove worktrees explicitly.
    ///
    /// Select --workspace for file work without a Git source. Locally it uses the
    /// exact invoking folder or --cwd in place, including a Git subfolder. --copy-workspace freezes
    /// that folder's contents into a disposable managed copy. --workspace-placement managed starts
    /// empty, or accepts repeated --workspace-seed user:PATH / org:PATH selections from target files
    /// (append #MEMBER to select a subtree). Files keep their basename; folders keep their name and
    /// descendants. Named targets always use managed placement. Inputs are pinned before acceptance;
    /// later library edits do not change the run. Workspace mode supports issue and comment delivery. It rejects Git delivery, Git source flags,
    /// and context repositories. Managed copies reject external Git administration such as linked
    /// worktree .git pointers; use in-place placement or select files without Git metadata.
    /// Only graph memory applies.
    ///
    /// A foreground run follows NDJSON events until completion or suspension. Suspension exits 0.
    /// --detach returns after submission.
    /// It prints graphResult when the graph ends and keeps waiting through the Active Memory
    /// postmortem and finalization; its exit code follows the final terminalResult.
    /// Ctrl-C before the submission attempt begins cancels the command; once it begins, Ctrl-C waits for the
    /// receipt and then detaches. During observation, Ctrl-C detaches without stopping the run.
    Run(Box<RunArgs>),

    #[command(flatten)]
    Utility(UtilityCommand),
}

#[derive(Debug, Subcommand)]
enum WorldAction {
    /// Save a local Git history replay as an MP4 using headless Chrome or Chromium.
    ///
    /// Only the selected checkouts contribute to the video. No agent sessions, local runs
    /// or factory feeds are included. Review visible repository and folder names before sharing.
    Render(Box<WorldRenderArgs>),
}

#[derive(Clone, Debug, Eq, PartialEq, Args)]
pub struct WorldRenderArgs {
    /// Local Git checkouts. Defaults to the current repository.
    #[arg(value_name = "PATH", default_value = ".")]
    pub paths: Vec<PathBuf>,

    /// New MP4 file. Existing files are never overwritten.
    #[arg(short, long, value_name = "FILE", default_value = "replay.mp4")]
    pub out: PathBuf,

    /// Video dimensions (square, vertical, 720p, 1080p, 4k or WxH).
    #[arg(long, default_value = "square")]
    pub size: String,

    /// Built-in map theme.
    #[arg(long, default_value = "blueprint", value_parser = ["blueprint", "world", "orbital"])]
    pub skin: String,

    /// Duration in seconds.
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u32).range(1..=600))]
    pub duration: u32,

    /// Frames per second.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=120))]
    pub fps: u32,

    /// Display this title above the map.
    #[arg(long, value_name = "TEXT")]
    pub title: Option<String>,

    /// Optional credit in the lower left during the final hold.
    #[arg(long, value_name = "TEXT")]
    pub watermark: Option<String>,

    /// Chrome or Chromium executable. Otherwise use CHROME_BIN or a system installation.
    #[arg(long, value_name = "PATH")]
    pub chrome: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum InterfaceCommand {
    /// Serve one local Zeroshot profile as an experimental ACP agent over stdio.
    ///
    /// The MVP supports one active session and text prompts. The profile must accept one task
    /// string and return one response string from every success node. It supports registered local
    /// harnesses with node-instance sessions, without maps, delivery, connections, MCP, or session
    /// reload.
    Acp(AcpArgs),

    /// Replay your repository's history on a local map (beta).
    ///
    /// Opens a browser in a local terminal. Press Space to play or drag the timeline to scrub.
    /// Reads Git history and local zeroshot runs. Press Ctrl+C to stop the player.
    /// Use ./render for a checkout named render.
    #[command(args_conflicts_with_subcommands = true)]
    World {
        #[command(subcommand)]
        action: Option<WorldAction>,

        /// Git checkout to replay. Defaults to the current repository.
        #[arg(value_name = "PATH", conflicts_with = "all")]
        path: Option<PathBuf>,

        /// Discover repositories in the workspace, configured targets and local run history.
        #[arg(long)]
        all: bool,

        /// Also read local session archives from external coding agents.
        #[arg(long)]
        include_agents: bool,

        /// Print the player URL without opening a browser.
        #[arg(long)]
        no_open: bool,

        /// Bind this loopback port. Use 0 to pick a free port.
        #[arg(long)]
        port: Option<u16>,

        /// Factory feed source (repeatable): a factory-feed-v1 JSON file or executable command.
        #[arg(long = "factory-feed", value_name = "SOURCE")]
        factory_feeds: Vec<String>,

        /// Agent feed source (repeatable): an agent-feed-v1 JSON file or executable command (env: ZEROSHOT_WORLD_AGENT_FEED).
        #[arg(long = "agent-feed", value_name = "SOURCE")]
        agent_feeds: Vec<String>,

        /// Visualize hosted Platform factories from this configured target (e.g. platform).
        #[arg(long, value_name = "NAME")]
        target: Option<String>,
    },

    /// Serve the local profile editor and live or recorded run history.
    ///
    /// Open the printed /ui/ URL. Profiles always use the CLI's local store. Run history uses the
    /// local controller unless --target selects a configured target. Ctrl-C stops the UI
    /// server; active runs continue.
    Ui {
        /// Loopback address for the local UI.
        #[arg(long, default_value = "127.0.0.1:4173")]
        listen: SocketAddr,

        /// Read run history from this configured target. Profiles remain local.
        #[arg(long, value_name = "NAME")]
        target: Option<String>,
    },
}

#[derive(Debug, Args)]
struct AcpArgs {
    /// Local profile exposed by this agent process, in local:NAME form.
    #[arg(long, value_name = "local:NAME")]
    profile: String,
}

#[derive(Debug, Subcommand)]
enum UtilityCommand {
    /// Update this executable and managed agent skills to the newest canonical release.
    ///
    /// Downloads the declared archive and agent skills from the latest GitHub Release, verifies
    /// their SHA256SUMS entries and the executable version, then replaces this executable and any
    /// unchanged Zeroshot-managed skill copies. User-edited skills are preserved and reported as
    /// conflicts. The executable's directory must be writable; Zeroshot does not elevate
    /// privileges. Set ZEROSHOT_SKIP_SKILLS=1 to skip skill downloads and installation while
    /// updating the executable.
    Update,

    /// List runs as JSON. Hosted targets return one newest-first page (20 runs by default).
    ///
    /// An unfinished local run whose controller does not answer includes optional controller
    /// metadata: state (lost or unknown) and observedAt (Unix epoch milliseconds). Exit status is 0.
    /// Hosted pages include nextCursor when older runs remain; pass it with --cursor to continue.
    List(RunListArgs),

    /// Read a run's current status as JSON. While finalizing, graphResult carries the recorded graph outcome; finished runs use terminalResult and separate native delivery evidence.
    ///
    /// Local reads leave durable status unchanged. An unavailable controller is reported separately
    /// as controller.state (lost or unknown) and controller.observedAt (Unix epoch milliseconds).
    /// Finished runs need no controller and omit this entry. A successful read exits 0.
    Status(RunSelectorArgs),

    /// Read one bounded page of retained run history as JSON, without starting or recovering a controller.
    ///
    /// Local runs only. Reads the surviving history across continuation and rewind.
    /// A successful read exits 0, whatever the run's result.
    History(RunHistoryArgs),

    /// Follow durable status as NDJSON. graphResult appears when the graph ends; following continues until the run finishes, including its postmortem and finalization.
    Watch(RunWatchArgs),

    /// Follow a run's log stream as NDJSON.
    Logs(RunLogsArgs),

    /// Attach to an execution's interactive event stream as NDJSON.
    ///
    /// If a local controller is unavailable, prints retained execution output, then exits 1 and
    /// names the resume and force-stop commands. Closing this read-only stream never stops work.
    Attach(AttachArgs),

    /// Force a run to stop and write the result as JSON.
    ForceStop(RunSelectorArgs),

    /// Request suspension at the next checkpoint and print status immediately.
    ///
    /// Resuming continues captured node-instance conversations from that checkpoint.
    Suspend(RunSelectorArgs),

    /// Send direction to agents or publish guidance to authorized graph networks.
    Steer(RunSteerArgs),

    /// Answer a named request from a JSON file and continue the run.
    ///
    /// The file contains signals and output matching the request's declared shape. At or after
    /// the deadline, the authority applies expiry and the command exits 1.
    /// The retained workspace is used as it is; earlier nodes and agent sessions do not restart.
    Answer(RunAnswerArgs),

    /// Read pending requests or show the request made by one run. Reads never apply expiry.
    Inbox(InboxArgs),

    /// Read one page of the run vector record, or show an entry in full.
    Vectors(RunVectorsArgs),

    /// Continue or rewind a run, keeping its public ID and current workspace.
    ///
    /// A failed run selects its newest surviving entry checkpoint by default. The selected node
    /// can run again. Use --from-checkpoint for an earlier surviving entry, or --restart to begin
    /// at the original graph entry, including after an answer, resume or rewind. A suspended run's
    /// ordinary continuation preserves completed work; waits continue once due and requests need
    /// an answer. List surviving entries with `zeroshot checkpoints RUN_ID`.
    ///
    /// Graph selection keeps the exact current workspace by default. Add --discard-workspace-changes
    /// to restore the selected checkpoint's files, or the original prepared files with --restart.
    /// Local restoration keeps attached HEAD, branch tips and Git configuration. In-place folders
    /// cannot restore snapshots. An interrupted file restore must finish before another run starts.
    /// Each recovery runs setup and startup again. Credentials resolve freshly.
    ///
    /// Named targets must advertise workspace preservation before a failed run's keep request can
    /// be submitted; continuing a suspended run needs no advertisement because it restores nothing.
    /// Unsupported choices fail before mutation. Hosted v2 recovery prints an operation key before
    /// writing; reuse --operation-key with identical arguments after a lost reply. The Python SDK
    /// requires a caller-retained operation_key. Failed canonical requests never fall back to
    /// another history or file selection.
    ///
    /// Checkpoint and suspended continuations restore supported node-instance conversations;
    /// unavailable conversations start new with a system log. Root restart starts new conversations.
    /// Services and Docker state are not restored. Run usage includes all work across recovery.
    Resume(RunResumeArgs),

    /// List one page of a run's saved workspace checkpoints as JSON.
    ///
    /// Each entry holds the graph state and the workspace as saved before its named node or outer
    /// parallel/map group. Select its checkpointId with `zeroshot resume RUN_ID --from-checkpoint ID`.
    /// Graph selection keeps current files; add --discard-workspace-changes to restore files too.
    /// When nextAfter is present, pass it as --after to fetch the next page.
    /// Local reads exit 0 and include controller.state and controller.observedAt when an unfinished
    /// run's controller is unavailable, without changing recorded state.
    Checkpoints(RunCheckpointsArgs),

    /// Download a retained workspace or selected checkpoint as a tar archive.
    ///
    /// Requires an advertised export capability on a named hosted target. The output must not
    /// exist, including symlinks. It is published privately only after the entire transfer succeeds.
    /// Ctrl-C cancels the download and removes its temporary file. Does not restart the run or extract files.
    ExportWorkspace(RunExportWorkspaceArgs),

    /// Delete a retained target workspace or a finished local run's checkpoints.
    ///
    /// Locally, frees space retained by failed runs across their recovery lineage without
    /// reading or changing the checkout, ledger or logs. Delivery recovery state is kept.
    /// Running runs must be force-stopped first; interrupted restores must be resumed first.
    /// Local checkpoints never expire automatically. Resume with --restart keeps the current checkout.
    DiscardWorkspace(RunSelectorArgs),

    /// Print the Zeroshot version.
    Version,
}

#[derive(Debug, Subcommand)]
#[command(after_long_help = r#"MANIFEST
The JSON manifest is strict and self-contained:

  {
    "schema": "zeroshot.stack/v1",
    "title": "Release checkout update",
    "delivery": "merge",
    "source": {"repository": "owner/repo", "branch": "main"},
    "profile": "org:software-change",
    "expiresAt": "<RFC3339 timestamp within 7 days>",
    "runs": {
      "backend": {"input": {"task": "Update the API."}},
      "integrate": {"needs": ["backend"], "input": {"task": "Run release tests."}}
    }
  }

Every run uses the same source and profile. Agent bindings must not declare `GH_TOKEN`; only the Git
delivery binding may declare it. `needs` gates readiness but does not pass output between runs.

DELIVERY
`delivery` is required and selects how every run lands:

  merge                  Each run merges into the base branch before the runs that need it start.
                         The profile must contain exactly one Git merge delivery node (merge@2 or
                         merge@3). A run may need several runs.
  stacked_pull_requests  Each run opens a pull request against the branch of the run before it, so
                         the stack arrives as a chain of pull requests and nothing is merged. The
                         profile must contain exactly one pull-request delivery node (pr@2).
                         Validation and submission turn the runs into one linear stack: each run
                         needs only the run before it, in dependency order with ties broken by run
                         name. `zeroshot stack validate` prints that order.

Platform assigns every run ID atomically at submission. After a node's dependencies succeed, Platform
materializes it against an exact source branch and revision, reported as `sourceBranch` and
`sourceRevision`. Once materialization completes, `readyAt` is set and the node's queue deadline is
the earlier of `expiresAt` and seven days after `readyAt`. `expiresAt` must be in the future and no
more than seven days away. Stacks cannot be edited or retried in place."#)]
enum StackCommand {
    /// Validate a stack manifest without contacting a target.
    Validate(StackFileArgs),

    /// Atomically submit every node in a stack manifest.
    Submit(StackSubmitArgs),

    /// Read a stack's aggregate status as JSON.
    Status(StackSelectorArgs),

    /// Poll a stack and stream changed snapshots as NDJSON.
    Watch(StackSelectorArgs),

    /// Force every nonterminal run in a stack to stop.
    ForceStop(StackSelectorArgs),
}

#[derive(Debug, Subcommand)]
enum TargetCommand {
    /// List local target names, origins and access kinds without login data.
    List(TargetListArgs),

    /// Remove a local target, its stored login and resume permissions.
    Remove(TargetRemoveArgs),

    /// Register a named target.
    Add(TargetAddArgs),

    /// Manage submissions waiting on this computer for a direct target.
    #[command(subcommand)]
    Queue(super::TargetQueueCommand),

    /// Authenticate with a hosted named target.
    ///
    /// On Linux, desktop sessions prefer Secret Service and headless sessions use a durable
    /// private file. Set ZEROSHOT_CREDENTIAL_STORE to auto, system, or file to override
    /// automatic selection.
    Login(TargetNameArgs),

    /// List the target's offered size identifiers and descriptions.
    ///
    /// Requested size identifiers are forwarded unchanged; the target decides admission.
    Sizes(TargetSizesArgs),

    /// Serve an unauthenticated direct target or connect an outbound registered runner.
    ///
    /// With --connect, trusted workloads run as the current user by default.
    /// Use --contained in the target image. Keep runner storage private.
    ///
    /// Direct listeners built with UI support also serve the profile editor and run history at /ui/.
    /// The UI shares this listener and stores profiles under --storage.
    ///
    /// Direct mode is unauthenticated. Bind or publish it only on trusted networks.
    Serve(Box<TargetServeArgs>),
}

#[derive(Debug, Subcommand)]
#[command(after_long_help = r#"CONNECTIONS
A runtime declares a connection key and the exact environment fields it needs. Zeroshot injects
only those fields; secret values never belong in runtime configuration.

`list` returns each key, scope, kind, and field names, never secret values. `set` creates or replaces
a complete static connection, so include every required field. Omit --target for local storage; use
--target NAME for hosted storage. Organization scope requires a hosted target.

Target-managed dynamic kinds are configured through the target rather than `connection set`; `list`
reports each connection's kind.

When a run reports `connection_unavailable`, list connections for the same target and scope, then
set the named key with every required field.

EXAMPLES
  zeroshot connection list
  zeroshot connection list --target prod --scope org
  zeroshot connection set openrouter --field OPENROUTER_API_KEY
  zeroshot connection set openrouter --target prod --field OPENROUTER_API_KEY"#)]
enum ConnectionCommand {
    /// List connection metadata without secret values.
    List(ConnectionRouteArgs),

    /// Create or replace one static connection.
    Set(ConnectionSetArgs),

    /// Delete one connection.
    Delete(ConnectionDeleteArgs),
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum ConnectionScopeArg {
    #[default]
    User,
    Org,
}

#[derive(Debug, Args)]
struct ConnectionRouteArgs {
    /// Use this named hosted target. If omitted, use local connections.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,

    /// Connection scope. Defaults to the authenticated owner's scope.
    #[arg(long, value_enum)]
    scope: Option<ConnectionScopeArg>,
}

#[derive(Debug, Args)]
#[command(
    group = ArgGroup::new("connection_input").args(["field", "json_stdin"]).required(true).multiple(false),
    after_long_help = r#"INPUT
Use --field ENV to prompt without echo; repeat it for every required field. Use --json-stdin to read
one non-empty JSON object mapping field names to secret values.

`set` replaces the complete stored static connection for KEY. Existing fields not supplied are
removed. Do not put secret values in shell arguments or runtime configuration."#
)]
struct ConnectionSetArgs {
    /// Unique connection key within the selected scope.
    #[arg(value_name = "KEY")]
    key: String,

    /// Prompt without echo for this environment field. Repeat for multiple fields.
    #[arg(long, value_name = "ENV", action = clap::ArgAction::Append)]
    field: Vec<String>,

    /// Read one JSON object of environment field names to secret values from standard input.
    #[arg(long)]
    json_stdin: bool,

    #[command(flatten)]
    route: ConnectionRouteArgs,
}

#[derive(Debug, Args)]
struct ConnectionDeleteArgs {
    /// Unique connection key within the selected scope.
    #[arg(value_name = "KEY")]
    key: String,

    #[command(flatten)]
    route: ConnectionRouteArgs,
}

#[derive(Debug, Subcommand)]
enum TemplateCommand {
    /// List built-in template names as JSON.
    List,

    /// Show a built-in graph as a tree in terminals, or JSON when piped.
    Show(TemplateShowArgs),
}

#[derive(Debug, Args)]
struct TargetAddArgs {
    /// Local name used to select this target.
    #[arg(value_name = "NAME")]
    name: String,

    /// Target origin URL.
    #[arg(long, value_name = "ORIGIN")]
    url: String,

    /// Queue replayable submissions locally when this direct target is offline.
    /// The queue stores workload input on disk. Inline secrets cannot be queued.
    #[arg(long, requires = "direct")]
    allow_offline: bool,

    /// Use unauthenticated direct access instead of hosted authentication.
    #[arg(long)]
    direct: bool,
}

#[derive(Debug, Args)]
struct TargetNameArgs {
    /// Local target name.
    #[arg(value_name = "NAME")]
    name: String,
}

#[derive(Debug, Args)]
struct TargetListArgs {
    /// Emit the target inventory as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct TargetRemoveArgs {
    /// Local target name. The built-in platform target cannot be removed.
    #[arg(value_name = "NAME")]
    name: String,

    /// Emit the removal receipt as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct TargetSizesArgs {
    /// Local target name.
    #[arg(value_name = "NAME")]
    name: String,

    /// Emit the complete advertised size catalog as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("enrollment").args(["enrollment_file", "enrollment_code"])))]
struct TargetServeArgs {
    #[command(flatten)]
    policy: super::RunnerPolicy,

    /// IP socket address on which the target listens.
    #[arg(
        long,
        value_name = "ADDRESS",
        required_unless_present = "connect",
        conflicts_with = "connect"
    )]
    listen: Option<SocketAddr>,

    /// Public HTTP(S) origin advertised to clients.
    ///
    /// Must match the browser's origin, including the published port, when using the UI.
    #[arg(
        long,
        value_name = "ORIGIN",
        required_unless_present = "connect",
        conflicts_with = "connect"
    )]
    public_origin: Option<String>,

    /// Connect out to a registration service over HTTPS. Opens no public listener.
    #[arg(long, value_name = "ORIGIN", conflicts_with = "bootstrap_key_file")]
    connect: Option<String>,

    /// Bind to this registered target UUID and use its local state directory unless --storage is set.
    #[arg(long, value_name = "UUID", requires = "connect")]
    registration: Option<uuid::Uuid>,

    /// One-use enrollment code. Shell history and process listings can expose it. Use --enrollment-file to avoid this.
    #[arg(
        long,
        value_name = "CODE",
        requires = "connect",
        allow_hyphen_values = true
    )]
    enrollment_code: Option<crate::native_v2_cli::EnrollmentCode>,

    /// File containing a one-use enrollment code. Only needed on first connection.
    #[arg(long, value_name = "PATH", requires = "connect")]
    enrollment_file: Option<PathBuf>,

    /// Exchange a fresh enrollment code for this registration and replace its credential.
    #[arg(long, requires = "enrollment")]
    rotate: bool,

    /// Execute inside the Linux target image instead of as the current user.
    #[arg(long, requires = "connect")]
    contained: bool,

    /// Directory that stores target state, UI profiles, and run data. Required without --registration.
    #[arg(
        long,
        value_name = "DIRECTORY",
        required_unless_present = "registration"
    )]
    storage: Option<PathBuf>,

    /// Write private operator diagnostics as JSON lines to stdout.
    #[arg(long)]
    operator_diagnostics_json: bool,

    #[arg(long, value_name = "PATH", hide = true)]
    bootstrap_key_file: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum TemplateName {
    /// A single general-purpose worker.
    SingleWorker,

    /// A review, validation, and optional delivery workflow for code changes.
    SoftwareChange,

    /// Research with ten iterations by default and independent evidence gates.
    AutoResearch,

    /// Inspect an issue proposal and post a review report.
    IssueReview,

    /// Review a PR diff, conditionally reproduce behavior, and post a concise report.
    PrReview,

    /// Review a PR with parallel specialist reviewers, verify their findings, and post one report.
    CodeReview,

    /// Review a PR for concrete bugs, regressions and severe inefficiencies and post one report.
    CodeReviewFocused,
}

#[derive(Debug, Args)]
struct DeliveryArgs {
    /// Template delivery mode. Defaults to pull_request for software-change, comment for review templates, otherwise none.
    #[arg(long, value_name = "MODE", conflicts_with_all = ["push", "pr", "ship"])]
    delivery: Option<String>,

    /// Commit and push the run's working branch without opening a pull request: the checked-out branch locally, or the managed run branch with --worktree or on a target.
    #[arg(long, conflicts_with_all = ["pr", "ship"])]
    push: bool,

    /// Materialize pull-request delivery for the software-change template.
    #[arg(long, conflicts_with = "ship")]
    pr: bool,

    /// Materialize merge delivery for the software-change template.
    #[arg(long)]
    ship: bool,

    /// Do not route visible pull-request feedback through the autonomous repair loop.
    #[arg(long)]
    no_pr_feedback: bool,
}

impl DeliveryArgs {
    fn selection(&self) -> (Option<&str>, bool, bool, bool, bool) {
        (
            self.delivery.as_deref(),
            self.push,
            self.pr,
            self.ship,
            self.no_pr_feedback,
        )
    }
}

#[derive(Debug, Args)]
struct TemplateShowArgs {
    /// Built-in graph template to render.
    #[arg(value_enum, value_name = "TEMPLATE")]
    template: TemplateName,

    /// Write the complete graph as JSON even when stdout is a terminal.
    #[arg(long)]
    json: bool,

    #[command(flatten)]
    delivery: DeliveryArgs,
}

#[derive(Debug, Args)]
#[command(after_long_help = r#"RUNTIME CONFIGURATION
    The file is secret-free JSON. For example:

      {
        "harness": "codex",
        "provider": "openrouter",
        "nodes": {
          "worker": {
            "kind": "agent",
            "model": "provider-model-id",
            "connections": {"openrouter": ["OPENROUTER_API_KEY"]}
          }
        }
      }

    The host's adapter registry admits supported harness/provider pairs. See the Harness adapters
    documentation for available pairs. Official local builds include contributed opencode and hermes.
    Contributed adapters use the same feature contract; compatibility is community-maintained.
    Platform and the default target image enable only core harnesses. Gateway connections
    require GATEWAY_BASE_URL and GATEWAY_API_KEY. Codex uses Responses and Claude uses Messages.
    Pi, Copilot, OpenCode, and Hermes gateway lanes also carry GATEWAY_API, which names the protocol as
    openai-responses, openai-completions, or anthropic-messages.
    Declaring ANTHROPIC_BASE_URL with ANTHROPIC_API_KEY sends the pi/anthropic lane to a
    caller-owned Anthropic Messages endpoint.
    The codex/foundry and claude/foundry lanes require AZURE_FOUNDRY_API_KEY with either
    AZURE_FOUNDRY_RESOURCE or AZURE_FOUNDRY_BASE_URL; the model is the Foundry deployment name.
    Known-incompatible harness/provider pairs include
    codex/anthropic and claude/openai. Local copilot/github reuses native login; contained
    copilot/github uses a user-backed GitHub connection with COPILOT_GITHUB_TOKEN.
    Copilot's other lanes use native BYOK transports; its Bedrock lane uses AWS's Responses API. Pi has no permission
    control of its own, so its contained runs rely on the disposable capsule rather than a bypass
    argument. Use the provider's model ID. The adapter formats native arguments, such as OpenCode's
    <provider>/<model> locator. Zeroshot does not maintain or validate provider model catalogs.

    Size identifiers are target-owned strings. List offered sizes with `zeroshot target sizes NAME`.
    Runtime size overrides environment size. If both are omitted, the target uses its default.

    Every executable graph node needs a same-named binding. Agent bindings require kind and model.
    Optional fields are effort (low, medium, high, xhigh, or max when supported), sessionScope
    (execution or node_instance), and connections. Each connection key maps to the exact
    environment variable names required by that node; never put values in this file.

    The run-level harness and provider are the default lane. An agent binding may add
    "lane": {"harness": "claude", "provider": "anthropic"} to run that node on another accepted
    pair; git_delivery, comment_delivery and issue_delivery bindings cannot. --uniform-runtime-config applies one lane to every agent
    node. Named targets must advertise per-node lane support (openengine.node-runtime-lanes/v1), and
    targets advertise enabled pairs through openengine.runtime-harnesses/v1. A local run first checks
    that each registered lane's executable is on PATH.

    Use `zeroshot template show TEMPLATE` to inspect node names. With --push, --pr, or --ship, omit the
    template-owned delivery binding.

    --uniform-runtime-config requires harness, provider, and model. It accepts optional size,
    effort, sessionScope, connections, activeMemory, and globalAgents fields without nodes.
    Zeroshot expands that agent binding
    across every executable graph node and supplies graph-visible Git delivery bindings itself.
    Omitted connections reuse native local authentication when the selected adapter supports it;
    other local lanes and contained targets derive their canonical connection requirements.

ENVIRONMENT PREPARATION
    For Docker or Platform targets, pass --environment environment.json with a separate, flat JSON
    definition (not a profile field or an "environment" wrapper):

      {
        "setup": "apt-get update && apt-get install -y jq",
        "startup": "npm ci",
        "variables": {"CI": "true"}
      }

    Setup runs as root before checkout or workspace restore. Startup runs as the non-root
    workspace owner in the checkout before any agent starts. Workers and reviewers share the
    prepared workspace. Every attempt, including a resumed one, runs setup and startup again;
    startup must tolerate files an earlier attempt prepared.

    Install OS packages in setup, project dependencies in startup, and shared executable tools
    under $ZEROSHOT_TOOLS/bin (already on every hook and agent's PATH). Shell exports last only
    for that hook; use variables for public values shared with agents. Scripts and variables
    are public. If hooks need secrets, add e.g. "connections": {"package-registry": ["NPM_TOKEN"]}.
    Hook connections are separate from node connections.

    Hook failures stop the run before agents start and use no graph retry attempts.
    Inspect `zeroshot logs RUN_ID --target NAME` for preparation output.
    Omit both flags to allow host defaults; direct Docker defaults to the base environment.
    --no-environment sends {} to bypass host defaults. Linux/macOS local hooks run as the invoking
    user in the selected workspace. Windows local runs reject hooks and hook connections.

    Installation, services, limits, and recovery:
    https://the-open-engine.github.io/zeroshot/current/guides/runtime-environments/

EXIT STATUS
    0  The run succeeded, --detach or Ctrl-C returned before it finished, or --validate-only
       accepted it.
    1  The run finished failed, or the command failed. A failed run's summary is printed on
       stderr. `zeroshot watch RUN_ID` waits for a detached run and exits the same way."#)]
struct RunArgs {
    /// Deliver this ordinary hosted run's requests exclusively to the authenticated calling run.
    #[arg(long, value_parser = ["invoker"], requires = "target")]
    requests: Option<String>,
    #[command(flatten)]
    controller: ControllerArgs,
    /// Human-readable title recorded with the run.
    #[arg(long, value_name = "TITLE")]
    title: String,

    /// Load a custom graph specification from this JSON file.
    #[arg(long, value_name = "FILE")]
    graph: Option<PathBuf>,

    /// Materialize and run this built-in graph template.
    #[arg(long, value_enum, value_name = "TEMPLATE")]
    template: Option<TemplateName>,

    /// Load graph input from JSON. With --task-from, supply only additional graph fields.
    #[arg(long, value_name = "FILE", required_unless_present = "task_from")]
    input: Option<PathBuf>,

    /// Read an issue or pull request into the task, url, context and issueNumber fields the graph declares.
    #[arg(long, value_name = "URL", required_unless_present = "input")]
    task_from: Option<String>,

    /// Read the URL using this connection at the selected target.
    #[arg(long, value_name = "KEY", requires = "task_from")]
    task_connection: Option<String>,

    /// Load an exact secret-free runtime plan from this JSON file.
    #[arg(long, value_name = "FILE")]
    runtime_config: Option<PathBuf>,

    /// Expand one secret-free agent runtime across every executable graph node.
    #[arg(long, value_name = "FILE")]
    uniform_runtime_config: Option<PathBuf>,

    /// Select a saved user:UUID or org:UUID environment at the named target.
    #[arg(long, value_name = "SCOPE:UUID", requires = "target", conflicts_with_all = ["environment", "no_environment", "validate_only"])]
    environment_ref: Option<crate::native_v2_cli::SavedEnvironment>,

    /// Load setup, startup, teardown, public variables, and hook connections from JSON.
    ///
    /// Teardown runs at the end of each attempt, before startup services stop, in local runs and
    /// on Docker targets; Zeroshot Platform refuses it for now.
    #[arg(long, value_name = "FILE", conflicts_with = "no_environment")]
    environment: Option<PathBuf>,

    /// Bind a local child environment to its JSON definition. Repeat for each alias.
    #[arg(long, value_name = "NAME=FILE", conflicts_with = "target")]
    bind_environment: Vec<String>,

    /// Send an empty environment ({}) to bypass the target's configured default.
    #[arg(long, conflicts_with = "environment")]
    no_environment: bool,

    /// Use a profile: NAME, local:NAME, user:NAME, or org:NAME.
    ///
    /// When no profile or inline graph/runtime is supplied, scoped defaults are checked.
    #[arg(long, value_name = "[SCOPE:]NAME")]
    profile: Option<String>,

    /// Run on this named target; if omitted, run locally.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,

    /// Working folder (default: invoking folder). File arguments stay relative to the invoking folder.
    #[arg(long, value_name = "FOLDER")]
    cwd: Option<PathBuf>,

    /// Execute without a Git source. Issue and comment delivery can use destination connections.
    #[arg(long)]
    workspace: bool,

    /// Workspace placement; defaults to in-place locally and managed on targets.
    #[arg(long, value_parser = ["in-place", "managed"], requires = "workspace")]
    workspace_placement: Option<String>,

    /// Seed from a target library path, USER:PATH or ORG:PATH (optionally #MEMBER). Repeatable.
    #[arg(long, value_name = "SCOPE:PATH", requires = "workspace")]
    workspace_seed: Vec<String>,

    /// Copy the selected local folder's contents into a disposable managed workspace.
    #[arg(long, requires = "workspace", conflicts_with = "target")]
    copy_workspace: bool,

    /// Run in a retained Git worktree on a new managed branch. Local runs only.
    #[arg(long, conflicts_with = "target")]
    worktree: bool,

    /// Start the worktree at local HEAD (default) or fetch the invoking branch's upstream.
    #[arg(long, value_enum, requires = "worktree", value_name = "BASE")]
    worktree_base: Option<super::LocalWorktreeBase>,

    /// Named connection for Git checkout and push.
    ///
    /// HTTPS uses GIT_USERNAME and GIT_PASSWORD; SSH uses GIT_SSH_PRIVATE_KEY and GIT_SSH_KNOWN_HOSTS.
    #[arg(long, value_name = "KEY")]
    source_connection: Option<String>,

    /// Forge provider ID for the selected Git remote (for example source.github or source.gitlab).
    #[arg(long, value_name = "PROVIDER", requires = "source_base_url")]
    source_provider: Option<String>,

    /// Public HTTPS base URL of the forge instance, including any installation path.
    #[arg(long, value_name = "URL", requires = "source_provider")]
    source_base_url: Option<String>,

    /// Repository in GitHub owner/name form or a credential-free HTTPS/SSH Git URL. Requires --target.
    #[arg(long, value_name = "REPOSITORY")]
    repository: Option<String>,

    /// Source branch to resolve for the named run. Requires --target.
    #[arg(long, value_name = "BRANCH")]
    branch: Option<String>,

    /// Exact source commit SHA. Requires --target.
    #[arg(long, value_name = "SHA")]
    revision: Option<String>,

    /// Stable idempotency key for safely retrying submission.
    #[arg(long, value_name = "KEY")]
    submission_key: Option<String>,

    /// Return after submission instead of following NDJSON run events.
    #[arg(short = 'd', long)]
    detach: bool,

    /// Validate and materialize the run without submitting it or running preparation scripts.
    ///
    /// Checks structure and known static target restrictions. Remote profiles, script bindings
    /// and explicit postmortem runtimes on named targets require target access. This does not
    /// check installed dependencies or connections. Success does not guarantee authentication
    /// or final admission.
    #[arg(long)]
    validate_only: bool,

    /// Send the GH_TOKEN from this shell with the submission.
    ///
    /// Without this flag the target uses its own stored GitHub connection, and a GH_TOKEN in
    /// this shell is not sent. Fails when GH_TOKEN is unset.
    #[arg(long, requires = "target")]
    forward_gh_token: bool,

    #[command(flatten)]
    delivery: DeliveryArgs,
}

#[derive(Debug, Args)]
struct StackFileArgs {
    /// Stack manifest JSON file.
    #[arg(value_name = "FILE")]
    file: PathBuf,
}

#[derive(Debug, Args)]
struct StackSubmitArgs {
    /// Stack manifest JSON file.
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// Submit to this named hosted target.
    #[arg(long, value_name = "NAME")]
    target: String,

    /// Stable idempotency key for safely retrying the atomic submission.
    #[arg(long, value_name = "KEY")]
    submission_key: String,

    /// Return after atomic submission instead of polling stack status.
    #[arg(short = 'd', long)]
    detach: bool,
    /// Send the GH_TOKEN from this shell with the stack submission.
    ///
    /// Without this flag the target uses its own stored GitHub connection, and a GH_TOKEN in
    /// this shell is not sent. Fails when GH_TOKEN is unset.
    #[arg(long)]
    forward_gh_token: bool,
}

#[derive(Debug, Args)]
struct StackSelectorArgs {
    /// Immutable stack ID.
    #[arg(value_name = "STACK_ID")]
    stack_id: String,

    /// Use this named hosted target.
    #[arg(long, value_name = "NAME")]
    target: String,
}

#[derive(Debug, Args)]
struct TargetRouteArgs {
    /// Use this named target. If omitted, use the local controller.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,
}

#[derive(Debug, Args)]
struct RunListArgs {
    #[command(flatten)]
    route: TargetRouteArgs,
    /// Maximum hosted runs in this page (1–50; default 20). Hosted targets only.
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(1..=50))]
    limit: Option<u32>,
    /// Continue a hosted listing using its opaque nextCursor. Hosted targets only.
    #[arg(long, value_name = "CURSOR", allow_hyphen_values = true)]
    cursor: Option<String>,
}

#[derive(Debug, Args)]
struct RunSelectorArgs {
    #[arg(skip)]
    part: Option<String>,
    /// Public run ID.
    #[arg(value_name = "RUN_ID")]
    run_id: String,

    /// Use this named target. If omitted, use the local controller.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,
}

#[derive(Debug, Args)]
struct ControllerArgs {
    /// Local controller launch policy (default: detached). On Windows, contained keeps caller Job policy; host
    /// closure promises neither termination nor survival. Use force-stop for explicit cleanup.
    /// Linux/macOS retain their usual launch behavior. Independent of --detach observation.
    #[arg(long, value_enum, value_name = "MODE", conflicts_with = "target")]
    controller: Option<super::local::LocalControllerMode>,
}

#[derive(Debug, Args)]
struct LocalLaunchArgs {
    #[command(flatten)]
    run: RunSelectorArgs,
    #[command(flatten)]
    controller: ControllerArgs,
}

#[derive(Debug, Args)]
struct RunResumeArgs {
    /// Continue all current suspended waits due at scan time, locally or on a direct target.
    /// Print one JSON action per attempt and a summary; exit 1 if any attempt fails.
    #[arg(long, conflicts_with_all = ["run_id", "api_require_operation_key", "operation_key", "runtime_config", "uniform_runtime_config", "from_checkpoint", "restart", "discard_workspace_changes"])]
    due: bool,
    /// Public run ID, or omit with --due.
    #[arg(value_name = "RUN_ID", required_unless_present = "due")]
    run_id: Option<String>,
    #[arg(skip)]
    part: Option<String>,
    /// Use this named target. If omitted, use local state.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,
    #[arg(skip)]
    api_observed_part: Option<String>,
    /// Refuse hosted v2 recovery when the SDK has no caller-retained key.
    #[arg(long, hide = true)]
    api_require_operation_key: bool,
    /// Hosted v2 operation identity. Reuse it with the identical request after a lost response.
    #[arg(long, value_name = "KEY")]
    operation_key: Option<String>,
    /// Replace the saved runtime with this exact runtime plan.
    #[arg(long, value_name = "FILE", conflicts_with = "uniform_runtime_config")]
    runtime_config: Option<PathBuf>,
    /// Apply this runtime configuration to the unchanged graph.
    #[arg(long, value_name = "FILE")]
    uniform_runtime_config: Option<PathBuf>,
    #[command(flatten)]
    controller: ControllerArgs,

    /// Continue from this checkpoint's saved graph boundary, keeping current files unless
    /// discard is explicit.
    #[arg(long, value_name = "ID", conflicts_with = "restart")]
    from_checkpoint: Option<String>,
    /// Begin at the original graph entry, keeping current files unless discard is explicit.
    #[arg(long)]
    restart: bool,
    /// Restore selected checkpoint files, or original prepared files with --restart.
    ///
    /// Omission keeps the exact current workspace. Local restoration replaces tracked, staged,
    /// untracked and ignored files and the index while keeping attached HEAD and branch tips.
    #[arg(long)]
    discard_workspace_changes: bool,
    /// Send the GH_TOKEN from this shell with the resume.
    ///
    /// Without this flag the target uses its own stored GitHub connection, and a GH_TOKEN in
    /// this shell is not sent. Fails when GH_TOKEN is unset.
    #[arg(long, requires = "target")]
    forward_gh_token: bool,
}

#[derive(Debug, Args)]
struct RunExportWorkspaceArgs {
    /// Public run ID.
    #[arg(value_name = "RUN_ID")]
    run_id: String,
    /// Named hosted target, using its existing login or ZEROSHOT_API_KEY authentication.
    #[arg(long, value_name = "NAME")]
    target: String,
    /// Export this entry checkpoint instead of the latest retained workspace.
    #[arg(long, value_name = "CHECKPOINT_ID")]
    from_checkpoint: Option<String>,
    /// Explicit destination path for the raw tar archive; must not exist.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("text_source").required(true).args(["text", "text_file", "text_stdin"])))]
// Clap lists required groups before positionals, but the run ID comes first.
#[command(
    override_usage = "zeroshot steer [OPTIONS] <RUN_ID> <TEXT|--text-file <FILE>|--text-stdin>"
)]
struct RunSteerArgs {
    #[command(flatten)]
    run: RunSelectorArgs,
    /// Direction, as given. Do not put secrets in a steer.
    #[arg(value_name = "TEXT")]
    text: Option<String>,
    /// Read UTF-8 direction from this file.
    #[arg(long, value_name = "FILE")]
    text_file: Option<PathBuf>,
    /// Read UTF-8 direction from standard input.
    #[arg(long)]
    text_stdin: bool,
    /// Direct human guidance to this exact agent node name, including future instances.
    #[arg(long, value_name = "NAME", conflicts_with = "networks")]
    node: Option<String>,
    /// Broadcast to this authorized graph-local network; repeat for several networks.
    #[arg(long = "network", value_name = "NAME")]
    networks: Vec<String>,
    /// Once per recipient node instance, or standing across fresh conversations.
    /// Defaults to once for network messages and standing for human direction.
    #[arg(long, value_parser = ["once", "standing"])]
    mode: Option<String>,
}

#[derive(Debug, Args)]
#[command(
    subcommand_negates_reqs = true,
    args_conflicts_with_subcommands = true,
    subcommand_precedence_over_arg = true
)]
struct RunVectorsArgs {
    #[arg(skip)]
    part: Option<String>,
    /// Public run ID.
    #[arg(value_name = "RUN_ID")]
    run_id: Option<String>,
    /// Use this named target. If omitted, use the local controller.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,
    /// List entries strictly after this vector ID.
    #[arg(long, value_name = "ID")]
    after: Option<String>,
    /// Maximum entries to return, from 1 to 100. Defaults to 50.
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(1..=100))]
    limit: Option<u32>,
    #[command(subcommand)]
    command: Option<RunVectorCommand>,
}
#[derive(Debug, Subcommand)]
enum RunVectorCommand {
    /// Read one vector entry in full.
    Show {
        #[command(flatten)]
        run: RunSelectorArgs,
        /// Opaque vector ID returned by vectors.
        id: String,
    },
}

#[derive(Debug, Args)]
struct RunCheckpointsArgs {
    #[command(flatten)]
    run: RunSelectorArgs,

    /// List checkpoints strictly after this checkpoint ID.
    #[arg(long, value_name = "ID")]
    after: Option<String>,

    /// Maximum checkpoints to return, from 1 to 100. Defaults to 50.
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(1..=100))]
    limit: Option<u32>,
}

#[derive(Debug, Args)]
#[command(after_long_help = r#"EXIT STATUS
  0  The run succeeded or suspended, or Ctrl-C detached before it finished.
  1  The run finished failed, or observation failed. A failed run prints the same failure summary
     on stderr as a foreground `zeroshot run`, also when --after starts past its terminal event.
     An unavailable local controller replays recorded events, then names `zeroshot resume RUN_ID`
     and `zeroshot force-stop RUN_ID`. Inspection leaves durable state unchanged."#)]
struct RunWatchArgs {
    /// Keep watching the same run across suspensions and answers.
    #[arg(long)]
    follow: bool,

    #[command(flatten)]
    run: RunSelectorArgs,

    /// Resume strictly after this durable cursor.
    #[arg(long, value_name = "CURSOR")]
    after: Option<String>,
}

#[derive(Debug, Args)]
#[command(after_long_help = r#"EXIT STATUS
  0  The log stream ended or Ctrl-C detached, whatever the run's result. Read the result with
     `zeroshot watch` or `zeroshot status`.
  1  The command failed, for example because the run was not found or its logs could not be
     read. An unavailable local controller replays recorded logs, then names `zeroshot resume RUN_ID`
     and `zeroshot force-stop RUN_ID`. Inspection leaves durable state unchanged."#)]
struct RunLogsArgs {
    /// Print a fixed snapshot and exit, even while the run is active.
    #[arg(long)]
    no_follow: bool,

    /// Print the latest N matching retained records (1-10000), then follow.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=10000))]
    tail: Option<u32>,

    #[command(flatten)]
    run: RunSelectorArgs,

    /// Resume strictly after this durable cursor.
    #[arg(long, value_name = "CURSOR")]
    after: Option<String>,

    /// Return records only for this opaque execution selector.
    #[arg(long, value_name = "EXECUTION_REF")]
    execution: Option<String>,
}

#[derive(Debug, Args)]
struct RunHistoryArgs {
    #[command(flatten)]
    run: RunSelectorArgs,

    /// Read strictly after this history cursor. Pass the page's nextCursor unchanged.
    #[arg(long, value_name = "CURSOR", conflicts_with = "definition")]
    after: Option<String>,

    /// Export the frozen admitted graph, runtime and initial input instead of history events.
    #[arg(long)]
    definition: bool,
}

#[derive(Debug, Args)]
struct AttachArgs {
    #[arg(skip)]
    part: Option<String>,
    /// Public run ID.
    #[arg(value_name = "RUN_ID")]
    run_id: String,

    /// Execution reference emitted by the run.
    #[arg(value_name = "EXECUTION_REF")]
    execution: String,

    /// Use this named target. If omitted, use the local controller.
    #[arg(long, value_name = "NAME")]
    target: Option<String>,
}

#[path = "parser/convert.rs"]
mod convert;
#[path = "parser/profiles.rs"]
mod profiles;
use profiles::{ProfileCommand, ProfileNameArgs, ProfileScopeArg};
pub use convert::parse_native_v2_args;

#[derive(Debug, Args)]
struct RunAnswerArgs {
    /// Select the question by its request ID. Reuse that ID to retry the same answer safely.
    #[arg(long, value_name = "ID", allow_hyphen_values = true)]
    request_id: Option<String>,
    #[command(flatten)]
    run: LocalLaunchArgs,
    /// JSON answer file, containing signals and output. No standard-input form.
    #[arg(long, value_name = "FILE")]
    input: PathBuf,
    /// Forward GH_TOKEN with a named-target continuation.
    #[arg(long = "forward-gh-token")]
    forward_github_token: bool,
}
#[derive(Debug, Args)]
struct InboxArgs {
    #[command(subcommand)]
    command: InboxCommand,
}
#[derive(Debug, Subcommand)]
enum InboxCommand {
    /// List one JSON page in run ID order. Expired requests remain until continued or stopped.
    List {
        #[command(flatten)]
        route: TargetRouteArgs,
        #[arg(long, value_name = "RUN_ID")]
        after: Option<String>,
        #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
    },
    /// Show a question's declaration, deadline, state, accepted answer and answerer.
    Show {
        #[command(flatten)]
        run: RunSelectorArgs,
        /// Read a particular question by its stable request ID.
        #[arg(long, value_name = "ID", allow_hyphen_values = true)]
        request_id: Option<String>,
    },
}
