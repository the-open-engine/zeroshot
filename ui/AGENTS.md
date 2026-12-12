# Workspace UI

Keep draft edits in the browser. Use the [native services](README.md#ownership) for outcome and
data transformations and profile validation. Preserve typed bindings, node identities and explicit
runtime choices on save. Store canvas layout and selection separately from the graph.

For run history, use the [native history projection](../zeroshot/src/native_v2_observability/history/)
and the selected replay cursor. Keep the public run, opaque definition position and execution identity distinct; physical owners stay private.
Verify an intermediate cursor as well as the terminal view. [Run history client](src/run-history.ts)
Reset v5 lifecycle state at the observed definition position; continuation vectors are private.
Decode downloaded histories with the shared lossless JSON reader and use `RecordedValue` to
preserve exact integers and signed zero when displaying accepted answers. Disable heuristic JSON
string decoding for these already typed values, including nested leaves and collapsed paths.
Render accepted string leaves literally, including Markdown markers and whitespace on every text page.
Render question answers from their accepted receipt, never from hydrated execution outcomes;
cover the full Steps and Graph cards for completed and restored outcomes.

Follow the [design guide](DESIGN.md) for visual changes, the [bridge contract](README.md#platform-integration)
for embedded hosts and the [feature-enabled checks](README.md#verification) for verification.
