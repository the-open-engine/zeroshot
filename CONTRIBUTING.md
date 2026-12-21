# Contributing

Look for issues labeled [good first issue](https://github.com/the-open-engine/zeroshot/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)
or [help wanted](https://github.com/the-open-engine/zeroshot/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22).
Use `#contributors` on [Discord](https://theopenengine.com/discord) to coordinate before starting.

## Setup

From the repository root, run `npm ci` with Node.js 24 and npm to install repository tooling and
Git hooks. On the 24.x line the UI requires [24.15.0 or newer](ui/package.json).

On Linux and macOS, `npm test` uses the [pinned Rust toolchain](rust-toolchain.toml) to build the
CLI, plus `python3`, Git, Bash, `curl`, `jq`, `sha256sum` and [GitHub CLI 2.48.0 or newer](https://github.com/cli/cli/releases/tag/v2.48.0).
GNU coreutils supplies `sha256sum` on macOS. The GitHub checks use a local server and need no login.

For SDK or docs work, create and activate a Python 3.12 virtual environment.

```bash
python3.12 -m venv .venv
. .venv/bin/activate
```

Run `python -m pip install -e 'sdks/python[dev]'` for SDK development or
`python -m pip install -r docs/requirements.lock` for the docs site.

The [repository index](AGENTS.md#where-to-look) lists component guides. To add an adapter, use
the [harness checklist](docs/project/harness-adapters.md#contribute-an-adapter) or the
[forge registration guide](docs/project/source-code-adapters.md#ownership-and-registration).

## Validation

Run the checks for the area you changed from the repository root.

- **Native Rust** — run `npm run rust:check` on Linux or macOS for the root Cargo workspace.
  Use a normal user account. Hosted allocation, worker containment and successful ownership transfer
  require Linux; macOS runs portable checks and unsupported-platform refusal checks. Exercise root-only
  Linux isolation tests separately, with one test thread.
  Formatting also reaches World, but World compilation, Clippy, tests and documentation
  need the [separate World Rust checks](world/README.md#check-the-rust-workspace).
  CI omits the root workspace test suite. Prepare [Restic for the native tests](zeroshot/AGENTS.md#rust-changes) first.
- **Repository tooling** — `npm run check` runs ESLint, tooling tests, distribution checks and the
  protocol generator check.
- **UI** — follow the [frontend and native UI checks](ui/README.md#verification). Default Cargo
  builds omit the `ui` feature.
- **Docker** — follow the build and smoke steps in the [`target-image` CI job](.github/workflows/ci.yml).
- **Docs** — `python -m mkdocs build --strict`. Use `python -m mkdocs serve` to preview.

For the Python SDK, use the active virtual environment.

```bash
cd sdks/python
python -m ruff check src tests examples
python -m ruff format --check src tests examples
pydoclint src/zeroshot
python -m mypy src examples
python -m pytest
```

### World replay

Build the [World player](world/README.md) before compiling the CLI with the `world` feature.
Native releases include both `ui` and `world`. The default development build requires neither web bundle.

## Generated files

For a wire change, regenerate the artifacts and Cluster API reference with the [testkit commands](crates/AGENTS.md).

After a Clap change, regenerate and check the CLI Markdown and HTML.

```bash
cargo run -p zeroshot --example generate_cli_docs -- --write
cargo run -p zeroshot --example generate_cli_docs -- --check
```

For a new public Python type, write its docstring and add its name to `members` on the matching
[API reference page](docs/reference/python/).

## Pull requests

Target `main`. Use Conventional Commits for the PR title and every non-merge commit in the PR.
Write the user-facing release note in the PR body's `## Summary` section. The aggregate check is
`CI / required`. [PR policy](.github/workflows/pr-policy.yml)

Leave Cargo and npm product versions at their development placeholders. When changing shipped
plugin contents, [bump the shared plugin version](plugins/AGENTS.md).
