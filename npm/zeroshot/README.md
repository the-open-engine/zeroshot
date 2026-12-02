# `@the-open-engine-company/zeroshot`

zeroshot is the open-source engine for building software factories for coding agents. Its workflow engine
orchestrates coding agents through implementation, independent code review, testing, repair
and delivery. Define your team's development and QA process as a reusable multi-agent graph;
the engine enforces its transitions and retry limits. It works with Codex, Claude Code,
GitHub Copilot, Pi and Antigravity.

This package is the installer for the canonical `zeroshot` executable and agent skills. The package selects the release
archive for the current Node platform and architecture, verifies it against that release's
`SHA256SUMS`, and installs the executable.

Read the [Zeroshot documentation](https://zeroshot.sh/docs/) for installation,
runtime configuration, targets, and CLI reference.

The product site is [zeroshot.sh](https://zeroshot.sh/?utm_source=npm&utm_medium=readme&utm_campaign=zeroshot).

The `zeroshot`, `zeroshot-memory-init`, `zeroshot-graph-design`, and `zeroshot-plan` managed skills
share one source each across hosts.
They install for Codex, GitHub Copilot, Pi, and Antigravity at
`$HOME/.agents/skills/<name>/SKILL.md`, and for Claude Code at
`${CLAUDE_CONFIG_DIR:-$HOME/.claude}/skills/<name>/SKILL.md`. Reinstalling updates an unchanged
managed copy. A conflicting or edited skill is preserved; installation fails with the exact path so
the conflict cannot pass unnoticed.

Set `ZEROSHOT_SKIP_SKILLS=1` to install or update only the executables:

```sh
ZEROSHOT_SKIP_SKILLS=1 npm install --global @the-open-engine-company/zeroshot
ZEROSHOT_SKIP_SKILLS=1 zeroshot update
```

Only the exact value `1` enables this opt-out. Export it in your shell configuration to keep later
installs and updates from recreating removed skills. Existing skills are left untouched, and skill
conflicts or unwritable destinations do not block executable installation. Unset it to restore
automatic skill installation.

With automatic skill installation enabled, `CLAUDE_CONFIG_DIR` must be absolute when set so the
managed skills have stable locations.

npm 7 and newer do not run uninstall lifecycle scripts. After uninstalling the package, remove the
managed skill directories above manually if their `SKILL.md` files are still unmodified managed copies.

Installation fails closed with `UNSUPPORTED_ZEROSHOT_HOST` when the host has no declared release target. Source compilation and cross-target substitution are not supported.

Supported hosts are Linux x64/arm64, macOS x64/arm64, and Windows x64.
