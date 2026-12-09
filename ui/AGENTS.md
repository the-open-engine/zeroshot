# Workspace UI

Keep draft edits in the browser. Use the [native services](README.md#ownership) for outcome and
data transformations and profile validation. Preserve typed bindings, node identities and explicit
runtime choices on save. Store canvas layout and selection separately from the graph.

For run history, use the [native history projection](../zeroshot/src/native_v2_observability/history/)
and the selected replay cursor. Keep the logical run, physical part and execution identity distinct.
Verify an intermediate cursor as well as the terminal view. [Run history client](src/run-history.ts)

Follow the [design guide](DESIGN.md) for visual changes, the [bridge contract](README.md#platform-integration)
for embedded hosts and the [feature-enabled checks](README.md#verification) for verification.
