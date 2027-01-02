"""Immutable run request, observation, and result models."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Literal

from .runtime import GraphSpec, RuntimePlan
from .source import DeliveryStatus, ResolvedSource
from .values import JsonValue


@dataclass(frozen=True, slots=True, kw_only=True)
class RunRequest:
    """Inputs for one custom Zeroshot graph run.

    Args:
        bind_environments: Local pairs of launch aliases and environment definition file paths.
        requests: Set to "invoker" to route questions exclusively to the authenticated calling
            run on a supporting hosted target. None preserves ordinary routing.
        title: Human-readable persisted run title.
        graph: Opaque GraphSpec passed to Zeroshot without changes.
        initial_input: Closed JSON input that Zeroshot validates against the graph.
        runtime: Opaque RuntimePlan passed to Zeroshot without changes.
        cwd: Working folder relative to the captured client workspace; None uses that workspace.
        worktree: Create a retained Git worktree for local execution; False runs in place.
            Only committed files are included; dependencies are not copied or installed.
            Remove the retained worktree explicitly with Git when finished.
        worktree_base: Requires worktree. None or local starts at the invoking checkout's HEAD;
            remote fetches its branch's upstream and requires one. Direct/hosted targets reject
            enabled worktrees in native preflight.
        repository: Source override as a Git clone URL or GitHub owner/name shorthand.
        source_connection: Explicit source-only named connection key.
        branch: Named-target source branch override.
        revision: Named-target exact source commit override.
        submission_key: Stable idempotency key; None generates one before native preflight.
        workspace: Execute without a Git source or delivery. Omission keeps repository mode.
        workspace_placement: In-place locally or managed on targets by default. Seeds and
            copy_workspace select managed placement. In-place uses the exact cwd folder.
        workspace_seeds: Target library selections, user:PATH or org:PATH with optional #MEMBER.
            Requires workspace. Native admission freezes the selected current bytes.
        copy_workspace: Freeze the local cwd contents into a disposable managed workspace.
            Requires workspace and cannot be used with a target or seeds.
    """

    title: str
    graph: GraphSpec
    initial_input: JsonValue
    runtime: RuntimePlan
    cwd: str | Path | None = None
    worktree: bool = False
    worktree_base: Literal["local", "remote"] | None = None
    repository: str | None = None
    source_connection: str | None = None
    branch: str | None = None
    revision: str | None = None
    submission_key: str | None = None
    workspace: bool = False
    workspace_placement: Literal["in-place", "managed"] | None = None
    workspace_seeds: tuple[str, ...] = ()
    copy_workspace: bool = False
    requests: Literal["invoker"] | None = None
    bind_environments: tuple[tuple[str, str | Path], ...] = ()


@dataclass(frozen=True, slots=True, kw_only=True)
class ActiveExecution:
    """One graph-visible active execution.

    Args:
        execution: Opaque selector accepted by log filtering.
        node: Executable graph node name.
        map_indices: Zero-based map path, outermost first; empty outside maps.
        started_at: Ledger recording time of NodeStarted in Unix milliseconds, or None when
            unknown. This is not a precise provider start measurement.
        provider_retry_at: Scheduled end of an in-place provider wait in Unix milliseconds.
    """

    execution: str
    node: str
    map_indices: tuple[int, ...] = ()
    started_at: int | None = None
    provider_retry_at: int | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class FailureDiagnostic:
    """One producer-redacted failure record retained with the run.

    Worker refusal messages distinguish authentication required, model unavailable, and stopped
    nodes. Messages pass through unchanged; this record also carries runtime failure diagnostics.

    Args:
        message: Bounded secret-safe explanation.
        execution: Associated executable graph node, or None for a run-wide record.
        cursor: Cursor of the original diagnostic log, when durably recorded.
    """

    message: str
    execution: ActiveExecution | None = None
    cursor: str | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class ExhaustedLoop:
    """A reducer-confirmed exhausted loop visit.

    Args:
        node: Graph loop name.
        completed_iterations: Completed rounds, independent of execution retries.
        map_indices: Zero-based map path, outermost first.
    """

    node: str
    completed_iterations: int
    map_indices: tuple[int, ...] = ()


@dataclass(frozen=True, slots=True, kw_only=True)
class FailureContext:
    """Recorded failure evidence without inferring causality from log order.

    Args:
        primary: Explicitly identified runtime failure, when available.
        recorded: Recent failure records, which may include recovered or voided attempts.
        verifiers: Latest recorded graph-defined results per verifier and map path.
        exhausted_loops: Reducer-confirmed exhausted loop visits.
        incomplete: Whether additional failure evidence may be missing from this summary.
    """

    primary: FailureDiagnostic | None = None
    recorded: tuple[FailureDiagnostic, ...] = ()
    verifiers: tuple[FailureDiagnostic, ...] = ()
    exhausted_loops: tuple[ExhaustedLoop, ...] = ()
    incomplete: bool = False


@dataclass(frozen=True, slots=True, kw_only=True)
class RunResult:
    """Terminal outcome from Client.run(), Run.wait(), or Run.force_stop().

    Args:
        run_id: Public durable run identity.
        succeeded: Whether the graph completed successfully.
        output: Successful graph-authored output, which may be JSON null.
        delivery_receipt: Native delivery evidence, independent of output; None when unavailable.
        failure: Stable nonempty failure reason when succeeded is false.
        context: Structured safe failure evidence, or None for older run data.
        artifacts: Named explicit publications, with the unchanged CLI managed or live local
            references. Retained managed addresses belong to the original public run.
    """

    run_id: str
    succeeded: bool
    output: JsonValue = None
    delivery_receipt: JsonValue = None
    failure: str | None = None
    context: FailureContext | None = None
    artifacts: dict[str, JsonValue] = field(default_factory=dict)

    def raise_for_failure(self) -> None:
        """Raise RunFailedError for a failed graph result; otherwise return None."""
        if not self.succeeded:
            from .run_errors import RunFailedError

            raise RunFailedError(self)


@dataclass(frozen=True, slots=True, kw_only=True)
class ControllerObservation:
    """Local controller availability, separate from durable run status.

    Args:
        state: lost when absence is confirmed, otherwise unknown.
        observed_at: Time of this check as Unix epoch milliseconds, not the death time.
    """

    state: Literal["lost", "unknown"]
    observed_at: int


@dataclass(frozen=True, slots=True, kw_only=True)
class _RunObservation:
    run_id: str
    title: str
    source: ResolvedSource | None
    size: str
    cursor: str
    phase: Literal["queued", "admitted", "running", "stopping", "suspended", "finished"]
    graph_result: RunResult | None = None
    controller: ControllerObservation | None = None
    suspend_requested: bool = False
    reason: Literal["command", "wait", "request", "inbox", "handoff"] | None = None
    node: str | None = None
    created_at: int | None = None
    due_at: int | None = None
    request: HumanRequest | None = None
    inbox_wait: JsonValue = None
    child_run_id: str | None = None
    handoff_children: tuple[str, ...] = ()
    workspace: JsonValue = None
    delivery_status: DeliveryStatus | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class RunStatus(_RunObservation):
    """Current durable projection for one run.

    Args:
        run_id: Public durable run identity.
        title: Immutable persisted title.
        source: Immutable Git source snapshot, or None when unavailable for a local run.
        size: Opaque size identifier accepted by the target.
        cursor: Opaque durable status cursor.
        phase: queued, admitted, running, stopping, suspended, or finished.
        active_executions: Every currently active graph execution.
        result: Terminal result only when phase is finished.
        graph_result: Recorded graph result while running or stopping, before finalization ends.
        delivery_status: Last observed delivery facts, including during a repair.
        controller: Availability observation, omitted for responding controllers and ended runs.
        suspend_requested: Whether a running run has a durable suspension request.
        reason: Why an ended attempt suspended.
        node: Node held back by suspension.
        created_at: Suspension time in Unix epoch milliseconds.
        due_at: Earliest continuation time for a suspended wait, in epoch milliseconds.
        request: Human request contract when suspended for a request.
        child_run_id: Public ID of the handoff child.
        handoff_children: Other pending handoff children.
        inbox_wait: Original occurrence, optional child filter, warm cutoff and inbox deadline.
        steers: Human and peer messages with recorded receiving executions.
        omitted_steers: Older directions omitted by the bounded status listing.
        recorded_at: Ledger recording time of the event producing a watch notification, in Unix
            milliseconds. None for status responses and old events without timing. Imported
            history carries its import time, not the original execution time. Cursor defines order.
        workspace: Native placement and selected folder metadata, or None in repository mode.
    """

    active_executions: tuple[ActiveExecution, ...] = ()
    result: RunResult | None = None
    steers: tuple[RunSteer, ...] = ()
    omitted_steers: int = 0
    recorded_at: int | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class RunSummary(_RunObservation):
    """Inventory projection returned by Client.list_runs().

    Args:
        run_id: Public durable run identity.
        title: Immutable persisted title.
        source: Immutable Git source snapshot, or None when unavailable for a local run.
        size: Opaque size identifier accepted by the target.
        cursor: Opaque durable status cursor.
        phase: queued, admitted, running, stopping, suspended, or finished.
        force_stop_requested: Whether the current projection reflects a force-stop request.
        graph_result: Recorded graph result while running or stopping, before finalization ends.
        delivery_status: Last observed delivery facts, including during a repair.
        controller: Availability observation, omitted for responding controllers and ended runs.
        suspend_requested: Whether a running run has a durable suspension request.
        reason: Why an ended attempt suspended.
        node: Node held back by suspension.
        created_at: Suspension time in Unix epoch milliseconds.
        due_at: Earliest continuation time for a suspended wait, in epoch milliseconds.
        request: Human request contract when suspended for a request.
        child_run_id: Public ID of the handoff child.
        handoff_children: Other pending handoff children.
        inbox_wait: Original occurrence, optional child filter, warm cutoff and inbox deadline.
        workspace: Native workspace selection, or None in repository mode.
    """

    force_stop_requested: bool


@dataclass(frozen=True, slots=True, kw_only=True)
class LogEvent:
    """One safe durable native log record.

    Args:
        run_id: Public durable run identity.
        cursor: Opaque durable log cursor.
        timestamp: Producer-captured Unix epoch milliseconds, preserved by replay.
        execution: Opaque execution selector, or None for run-wide records.
        level: Native debug, info, or error level.
        map_indices: Zero-based map path, outermost first; empty outside maps.
        target: Bounded native log target.
        message: Bounded secret-safe message.
    """

    run_id: str
    cursor: str
    timestamp: int
    execution: str | None
    level: Literal["debug", "info", "error"]
    target: str
    message: str
    map_indices: tuple[int, ...] = ()


@dataclass(frozen=True, slots=True, kw_only=True)
class RunSteer:
    """A steering message with recorded receiving executions.

    Args:
        id: Vector entry identity, usable with Run.vector().
        created_at: Recording time in Unix epoch milliseconds.
        text_bytes: Full UTF-8 text length.
        excerpt: First 1,024 bytes, cut at a character boundary.
        received_executions: Total recorded receiving executions.
        executions: Up to 64 most recent execution references.
        executions_omitted: Whether earlier receiving executions were omitted.
        mode: Once per node instance or standing guidance for each provider conversation.
        network: Network names and originating node, instance and execution.
            None for human direction.
    """

    id: str
    created_at: int
    text_bytes: int
    excerpt: str
    received_executions: int
    executions: tuple[str, ...]
    executions_omitted: bool = False
    mode: Literal["once", "standing"] = "standing"
    network: dict[str, JsonValue] | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class RunVector:
    """One immutable entry in the run's ordered vector record.

    Args:
        id: Opaque ordered entry identity, preserved by continuation.
        run_id: Stable public run identity.
        created_at: Entry time in Unix epoch milliseconds.
        kind: Entry kind.
        content: Complete kind-specific JSON fields.
    """

    run_id: str
    id: str
    created_at: int
    kind: str
    content: JsonValue


@dataclass(frozen=True, slots=True, kw_only=True)
class RunVectorsPage:
    """A bounded page of the vector record.

    Args:
        run_id: Run whose record was read.
        vectors: Ordered bounded summaries; use Run.vector() for complete content.
        next_after: Cursor for the next page, or None at the end.
    """

    run_id: str
    vectors: tuple[RunVector, ...]
    next_after: str | None


@dataclass(frozen=True, slots=True, kw_only=True)
class HumanRequest:
    """A host-run question and its declared answer contract.

    Args:
        id: Opaque request vector identity.
        text: Question supplied by the graph.
        signals: Declared signals and their allowed labels.
        output: Closed record payload schema.
        expires_at: Exclusive answer deadline in Unix epoch milliseconds.
        artifacts: Explicit attachments on an authorized inbox read; omitted on status views.
        values: Exact prepared input selections beside text; filepath strings grant no file access.
    """

    id: str
    text: str
    signals: JsonValue
    output: JsonValue
    expires_at: int
    artifacts: dict[str, JsonValue] = field(default_factory=dict)
    values: dict[str, JsonValue] = field(default_factory=dict)


@dataclass(frozen=True, slots=True, kw_only=True)
class InboxEntry:
    """One bounded request summary.

    Args:
        run_id: Logical run that owns the question.
        node: Request verifier name.
        created_at: Creation time in Unix epoch milliseconds.
        expires_at: Exclusive answer deadline in Unix epoch milliseconds.
        state: Pending or expired; reading never applies expiry.
        request_id: Question identifier, or None when using a legacy target.
    """

    run_id: str
    node: str
    created_at: int
    expires_at: int
    state: Literal["pending", "expired"]
    request_id: str


@dataclass(frozen=True, slots=True, kw_only=True)
class InboxPage:
    """One request page in logical run and request ID order.

    Args:
        requests: Open questions, including branches with working siblings.
        next_after: Opaque cursor for the next page, or None at the end.
    """

    requests: tuple[InboxEntry, ...]
    next_after: str | None


@dataclass(frozen=True, slots=True, kw_only=True)
class AnsweredBy:
    """Host-attested identity. Display unfamiliar kinds by name.

    The optional ID is scoped to the kind. A run always identifies its logical run.
    """

    kind: str
    display_name: str
    id: str | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class InboxRequest:
    """The request made by a run, including its disposition.

    Args:
        run_id: Run that asked the question.
        node: Request verifier name.
        created_at: Creation time in Unix epoch milliseconds.
        request: Complete question and answer contract.
        state: Pending, answered, expired, or stopped.
        answer_unavailable: Legacy acceptance is known but its original public JSON is unavailable.
    """

    run_id: str
    node: str
    created_at: int
    request: HumanRequest
    state: Literal["pending", "answered", "expired", "stopped"]
    answer: JsonValue | None = None
    answered_by: AnsweredBy | None = None
    answered_at: int | None = None
    answer_unavailable: bool = False
