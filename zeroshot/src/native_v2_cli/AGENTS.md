# CLI and target contracts

- Define flags and help in the [Clap parser](parser.rs). Keep terminal rendering separate from
  structured output used by scripts and the SDK. Regenerate and check the CLI reference using the
  [documented commands](../../../CONTRIBUTING.md#generated-files).
- Resolve the source revision for repository-mode submissions to named targets. Managed file
  workspaces skip Git source selection. Keep target registration independent of a repository.
  Gate new operations on their advertised discovery capability. [Target contracts](../../../docs/reference/target-runtime.md)
- `ZEROSHOT_API_KEY` selects machine authentication for the entire command. Keep human login,
  target credentials and agent connections separate. Before reading credentials for a direct-target
  successor, match ordinary recovery requests to the exact recorded grant. With a replacement
  runtime, allow only recorded or caller-declared fields and require all original source fields.
  [Recovery authorization](../native_v2_target.rs) · [Target access](../../../docs/concepts/targets.md)
- For an ambiguous submission, reconcile with its existing submission key. Preserve the original
  run ID and authority-side state guards on controls. Address answers by request ID and recovery by
  checkpoint ID. Reject retired physical selectors. Reconnect from the opaque durable cursor.
  Local `history` and `history --definition` read stored data
  without starting a controller. [Inspection tests](../../tests/native_v2_cli_portable/inspection/)
- Preserve the [two-executable archive layout](../../../docs/zeroshot-distribution.md#targets).
  Verify archive and managed skill assets against the same release manifest before replacement.
  Preserve locally edited skills and respect `ZEROSHOT_SKIP_SKILLS=1`.
  [Updater](update.rs) · [Installation contract](../../../docs/reference/installation.md)
