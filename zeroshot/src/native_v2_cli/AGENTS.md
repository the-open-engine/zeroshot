# CLI and target contracts

- Define flags and help in the [Clap parser](parser.rs). Keep terminal rendering separate from
  structured output used by scripts and the SDK. Regenerate and check the CLI reference using the
  [documented commands](../../../CONTRIBUTING.md#generated-files).
- Run named-target CLI regressions with `cargo test -p zeroshot --lib native_v2_target::`
  and verify a nonzero test count. They live under `native_v2_cli::process`, not the binary test target.
- Resolve the source revision for repository-mode submissions to named targets. Managed file
  workspaces skip Git source selection. Keep target registration independent of a repository.
  Gate new operations on their advertised discovery capability. [Target contracts](../../../docs/reference/target-runtime.md)
- `ZEROSHOT_API_KEY` selects machine authentication for the entire command. Keep human login,
  target credentials and agent connections separate. Before reading credentials for a direct-target
  successor, match ordinary recovery requests to the exact recorded grant. With a replacement
  runtime, allow only recorded or caller-declared fields and require all original source fields.
  [Recovery authorization](../native_v2_target.rs) · [Target access](../../../docs/concepts/targets.md)
- Project direct discovery and the registered greeting from the target's filtered execution
  capabilities. Keep registration identity separate from mutable inventory. Queue frozen inputs
  and exact credential references only. Revalidate the original routes before materializing
  fresh values. [Queue](../native_v2_target/queue.rs) · [Resolution](execution/credential_routing.rs)
- Try the current user's saved login before requesting a device code. For an existing run, check
  access with `zeroshot status RUN_ID --target TARGET`. Request a login if the CLI reports
  `target login required` or the target rejects the saved refresh token. Diagnose network and
  permission errors separately.
- On headless Linux, use `ZEROSHOT_CREDENTIAL_STORE=file zeroshot target login TARGET` for a login
  that survives across shells. Before approval, tell the user the CLI stores the refresh token
  unencrypted in an owner-only file. Verify access from a fresh shell under the same Linux account.
- For an ambiguous submission, reconcile with its existing submission key. Preserve the original
  run ID and authority-side state guards on controls. Address answers by request ID and recovery by
  checkpoint ID. Reject retired physical selectors. Reconnect from the opaque durable cursor.
  Local `history` and `history --definition` read stored data
  without starting a controller. [Inspection tests](../../tests/native_v2_cli_portable/inspection/)
- Keep local control connections uninitialized until the caller sends its request. Send private
  force-stop on the accepted connection; handle Windows pipe contention within the existing
  connection deadline. [Control connection tests](local/inspection/request_tests.rs)
- Preserve the [two-executable archive layout](../../../docs/zeroshot-distribution.md#targets).
  Verify archive and managed skill assets against the same release manifest before replacement.
  Preserve locally edited skills and respect `ZEROSHOT_SKIP_SKILLS=1`.
  [Updater](update.rs) · [Installation contract](../../../docs/reference/installation.md)
