# Harness adapters

Use the [host-selected registry](registry.rs) for descriptors, provider requirements, executable
lookup and adapter construction. A binding supplies its harness, provider and model. Treat the
model ID as opaque. Keep native configuration, credential translation and permission handling
in the selected adapter. [Adapter contract and contribution checklist](../../../docs/project/harness-adapters.md)

Read provider output while writing stdin. The JSONL guard bounds one unfinished record. Drain the
stream after a terminal event, accept a complete last record without a newline and preserve usage
and redacted diagnostics across cancellation. Keep protocol classification in the adapter that
knows the provider's typed events.

Handle provider continuation in the selected adapter. Keep structured-output correction separate
from graph retries and validate the corrected response locally. Test the affected [adapter](adapters/) and the shared
[conversation contract](conversation_tests.rs) when changing session or checkpoint behavior.
