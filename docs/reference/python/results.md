---
description: "Python API reference for run results, summaries, statuses, stack statuses, log events, execution details, source identity and failure diagnostics."
---

# Result models

::: zeroshot
    options:
      members:
        - ActiveExecution
        - AnsweredBy
        - Checkpoint
        - CheckpointsPage
        - ControllerObservation
        - DeliveryStatus
        - ExhaustedLoop
        - FailureContext
        - FailureDiagnostic
        - LogEvent
        - NamedTarget
        - ResolvedGitRemote
        - ResolvedSource
        - RunResult
        - RunStatus
        - RunSteer
        - RunSummary
        - HumanRequest
        - InboxEntry
        - InboxPage
        - InboxRequest
        - RunVector
        - RunVectorsPage
        - SourceForgeIdentity
        - StackRunStatus
        - StackStatus
        - TargetRemoveResult
      show_if_no_docstring: false

`RunStatus.steers` contains recorded directions and their recorded receiving execution references.
Each `RunSteer` includes a vector ID, recording time, UTF-8 byte length, excerpt, total receiving
executions and the 64 most recent references. Its `mode` is `once` or `standing`; optional `network`
metadata retains destination names and the originating node, node instance and execution.
`RunStatus.omitted_steers` reports omitted older steers.
