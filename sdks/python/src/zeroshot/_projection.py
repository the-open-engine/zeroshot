"""Strict projections from native JSON into public immutable read models."""

from __future__ import annotations

from collections.abc import Mapping
from typing import Literal, TypeAlias, TypedDict, cast

from .errors import ProtocolError
from .runs import (
    ActiveExecution,
    AnsweredBy,
    ControllerObservation,
    ExhaustedLoop,
    FailureContext,
    FailureDiagnostic,
    HumanRequest,
    InboxEntry,
    InboxPage,
    InboxRequest,
    LogEvent,
    RunResult,
    RunStatus,
    RunSteer,
    RunSummary,
    RunVector,
    RunVectorsPage,
)
from .source import DeliveryStatus, ResolvedGitRemote, ResolvedSource, SourceForgeIdentity
from .stacks import StackRunStatus, StackStatus
from .targets import NamedTarget
from .values import JsonValue

_Phase: TypeAlias = Literal["queued", "admitted", "running", "stopping", "suspended", "finished"]
_Level: TypeAlias = Literal["debug", "info", "error"]
_MAX_JAVASCRIPT_SAFE_INTEGER = 9_007_199_254_740_991


def _run_mapping(value: object, label: str) -> Mapping[str, object]:
    root = _mapping(value, label)
    if {
        "partId",
        "currentPartId",
        "successorPartId",
        "resumedFromPartId",
        "parts",
        "ledgerRanges",
    }.intersection(root):
        raise ProtocolError(
            "Zeroshot emitted an incompatible v4 run response; upgrade the executable"
        )
    return root


def _named_target(value: object) -> NamedTarget:
    root = _mapping(value, "named target")
    return NamedTarget(
        name=_string(root, "name", "named target"),
        origin=_string(root, "origin", "named target"),
        kind=cast(
            Literal["hosted", "direct"],
            _enum_string(root, "kind", {"hosted", "direct"}, "named target"),
        ),
    )


def _status(value: object, *, watch: bool = False) -> RunStatus:
    root = _run_mapping(value, "run status")
    run_id = _string(root, "runId", "run status")
    native_status = _mapping(root.get("status"), "run status.status")
    phase = cast(
        _Phase,
        _enum_string(
            native_status,
            "phase",
            {"queued", "admitted", "running", "stopping", "suspended", "finished"},
            "run status.status",
        ),
    )
    active = tuple(
        ActiveExecution(
            execution=_string(item, "execution", "active execution"),
            node=_string(item, "node", "active execution"),
            map_indices=_map_indices(item),
            started_at=_optional_timestamp(item, "startedAt", "active execution"),
            provider_retry_at=_optional_timestamp(item, "providerRetryAt", "active execution"),
        )
        for item in _mapping_list(
            native_status.get("activeExecutions", []),
            "run status.status.activeExecutions",
        )
    )
    result = None
    graph_result = None
    if phase in {"running", "stopping"} and native_status.get("graphResult") is not None:
        graph_result = _terminal_result(
            run_id,
            native_status["graphResult"],
            None,
        )
    if phase == "finished":
        result = _terminal_result(
            run_id,
            native_status.get("terminalResult"),
            native_status.get("metadata"),
        )
    return RunStatus(
        run_id=run_id,
        title=_string(root, "title", "run status"),
        source=_source(root.get("source")),
        workspace=cast(JsonValue, root.get("workspace")),
        size=_string(root, "size", "run status"),
        cursor=_cursor(root),
        recorded_at=_optional_timestamp(root, "recordedAt", "watch event"),
        phase=phase,
        active_executions=active,
        steers=tuple(_steer(item) for item in _mapping_list(root.get("steers", []), "steers")),
        omitted_steers=_steer_count(root, "omittedSteers", default=0),
        result=result,
        graph_result=graph_result,
        delivery_status=_delivery_status(root.get("deliveryStatus")),
        controller=_controller(root.get("controller")),
        **_suspension(native_status, phase),
    )


def _summary(status: RunStatus) -> RunSummary:
    failure = status.result.failure if status.result is not None else None
    return RunSummary(
        run_id=status.run_id,
        title=status.title,
        source=status.source,
        size=status.size,
        cursor=status.cursor,
        phase=status.phase,
        force_stop_requested=status.phase == "stopping" or failure == "force_stopped",
        graph_result=status.graph_result,
        delivery_status=status.delivery_status,
        controller=status.controller,
        suspend_requested=status.suspend_requested,
        reason=status.reason,
        node=status.node,
        created_at=status.created_at,
        due_at=status.due_at,
        request=status.request,
        inbox_wait=status.inbox_wait,
        workspace=status.workspace,
    )


def _delivery_status(value: object) -> DeliveryStatus | None:
    if value is None:
        return None
    kind = "run status.deliveryStatus"
    root = _mapping(value, kind)
    state = _enum_string(root, "state", {"pushed", "open", "conflict", "closed", "merged"}, kind)
    checks = None
    if "checks" in root:
        checks = _enum_string(root, "checks", {"not_required", "pending", "passed", "failed"}, kind)
    queue = None
    if "mergeQueue" in root:
        queue = _enum_string(root, "mergeQueue", {"queued", "inactive"}, kind)
    return DeliveryStatus(
        state=cast(Literal["pushed", "open", "conflict", "closed", "merged"], state),
        repository=_string(root, "repository", kind),
        head_branch=_string(root, "headBranch", kind),
        head_revision=_string(root, "headRevision", kind),
        observed_at=_positive_javascript_safe_integer(root, "observedAt", kind),
        provider=_string(root, "provider", kind) if "provider" in root else None,
        pull_request_id=_string(root, "pullRequestId", kind) if "pullRequestId" in root else None,
        url=_string(root, "url", kind) if "url" in root else None,
        checks=cast(Literal["not_required", "pending", "passed", "failed"] | None, checks),
        merge_queue=cast(Literal["queued", "inactive"] | None, queue),
    )


def _controller(value: object) -> ControllerObservation | None:
    if value is None:
        return None
    root = _mapping(value, "run status.controller")
    return ControllerObservation(
        state=cast(
            Literal["lost", "unknown"],
            _enum_string(root, "state", {"lost", "unknown"}, "run status.controller"),
        ),
        observed_at=_positive_javascript_safe_integer(root, "observedAt", "run status.controller"),
    )


def _log_event(value: object) -> LogEvent:
    root = _run_mapping(value, "log event")
    record = _mapping(root.get("record"), "log event.record")
    execution = root.get("execution")
    if execution is not None and not isinstance(execution, str):
        raise ProtocolError("Zeroshot emitted a non-string log execution selector")
    return LogEvent(
        run_id=_string(root, "runId", "log event"),
        cursor=_string(root, "cursor", "log event"),
        timestamp=_positive_javascript_safe_integer(root, "timestamp", "log event"),
        execution=execution,
        level=cast(
            _Level,
            _enum_string(record, "level", {"debug", "info", "error"}, "log event.record"),
        ),
        target=_string(record, "target", "log event.record"),
        message=_string(record, "message", "log event.record"),
        map_indices=_map_indices(root),
    )


def _source(value: object) -> ResolvedSource | None:
    if value is None:
        return None
    source = _mapping(value, "run status.source")
    return ResolvedSource(
        repository=_string(source, "repository", "run status.source"),
        branch=_string(source, "branch", "run status.source"),
        revision=_string(source, "revision", "run status.source"),
        remote=_remote(source.get("remote")),
    )


def _remote(value: object) -> ResolvedGitRemote | None:
    if value is None:
        return None
    remote = _mapping(value, "run status.source.remote")
    forge_value = remote.get("forge")
    forge = None
    if forge_value is not None:
        identity = _mapping(forge_value, "run status.source.remote.forge")
        forge = SourceForgeIdentity(
            provider=_string(identity, "provider", "run status.source.remote.forge"),
            repository=_string(identity, "repository", "run status.source.remote.forge"),
        )
    connection = remote.get("connection")
    if connection is not None and not isinstance(connection, str):
        raise ProtocolError("Zeroshot emitted malformed run status.source.remote.connection")
    return ResolvedGitRemote(
        url=_string(remote, "url", "run status.source.remote"),
        forge=forge,
        connection=connection,
    )


def _terminal_result(run_id: str, value: object, metadata: object = None) -> RunResult:
    receipt = None
    artifacts: dict[str, JsonValue] = {}
    if metadata is not None:
        fields = _mapping(metadata, "run status.status.metadata")
        artifacts = _published_files(fields.get("artifacts", {}))
        if fields.get("deliveryReceipt") is not None:
            receipt = cast(JsonValue, dict(_mapping(fields["deliveryReceipt"], "delivery receipt")))
    terminal = _mapping(value, "run status.status.terminalResult")
    kind = _enum_string(
        terminal,
        "status",
        {"succeeded", "failed"},
        "run status.status.terminalResult",
    )
    if kind == "succeeded":
        if "output" not in terminal:
            raise ProtocolError("Zeroshot omitted terminal success output")
        return RunResult(
            run_id=run_id,
            succeeded=True,
            delivery_receipt=receipt,
            output=cast(JsonValue, terminal["output"]),
            artifacts=artifacts,
        )
    return RunResult(
        run_id=run_id,
        succeeded=False,
        delivery_receipt=receipt,
        failure=_string(terminal, "reason", "run status.status.terminalResult"),
        context=_failure_context(terminal.get("context")),
        artifacts=artifacts,
    )


def _map_indices(value: Mapping[str, object]) -> tuple[int, ...]:
    indices = value.get("mapIndices", [])
    if not isinstance(indices, list) or any(
        type(index) is not int or not 0 <= index <= 2**53 - 1 for index in indices
    ):
        raise ProtocolError("Zeroshot emitted malformed mapIndices")
    return tuple(indices)


def _completed_iterations(value: Mapping[str, object]) -> int:
    count = value.get("completedIterations")
    if type(count) is not int or not 1 <= count <= 2**53 - 1:
        raise ProtocolError("Zeroshot emitted malformed completedIterations")
    return count


def _failure_context(value: object) -> FailureContext | None:
    if value is None:
        return None
    context = _mapping(value, "failure context")
    primary = context.get("primary")
    incomplete = context.get("incomplete", False)
    if not isinstance(incomplete, bool):
        raise ProtocolError("Zeroshot emitted malformed failure context.incomplete")
    return FailureContext(
        primary=_failure_diagnostic(primary) if primary is not None else None,
        recorded=tuple(
            _failure_diagnostic(item)
            for item in _mapping_list(context.get("recorded", []), "failure context.recorded")
        ),
        verifiers=tuple(
            _failure_diagnostic(item)
            for item in _mapping_list(context.get("verifiers", []), "failure context.verifiers")
        ),
        exhausted_loops=tuple(
            ExhaustedLoop(
                node=_string(item, "node", "exhausted loop"),
                completed_iterations=_completed_iterations(item),
                map_indices=_map_indices(item),
            )
            for item in _mapping_list(
                context.get("exhaustedLoops", []), "failure context.exhaustedLoops"
            )
        ),
        incomplete=incomplete,
    )


def _failure_diagnostic(value: object) -> FailureDiagnostic:
    diagnostic = _mapping(value, "failure diagnostic")
    execution = diagnostic.get("execution")
    active = None
    if execution is not None:
        identity = _mapping(execution, "failure diagnostic.execution")
        active = ActiveExecution(
            execution=_string(identity, "execution", "failure diagnostic.execution"),
            node=_string(identity, "node", "failure diagnostic.execution"),
            map_indices=_map_indices(identity),
            started_at=_optional_timestamp(identity, "startedAt", "failure diagnostic.execution"),
        )
    cursor = diagnostic.get("cursor")
    if cursor is not None and not isinstance(cursor, str):
        raise ProtocolError("Zeroshot emitted malformed failure diagnostic.cursor")
    return FailureDiagnostic(
        message=_string(diagnostic, "message", "failure diagnostic"),
        execution=active,
        cursor=cursor,
    )


def _cursor(value: Mapping[str, object]) -> str:
    for name in ("cursor", "atCursor"):
        candidate = value.get(name)
        if isinstance(candidate, str):
            return candidate
    raise ProtocolError("Zeroshot omitted the run status cursor")


def _mapping(value: object, kind: str) -> Mapping[str, object]:
    if not isinstance(value, dict) or not all(isinstance(key, str) for key in value):
        raise ProtocolError(f"Zeroshot emitted malformed {kind}")
    return value


def _mapping_list(value: object, kind: str) -> tuple[Mapping[str, object], ...]:
    if not isinstance(value, list):
        raise ProtocolError(f"Zeroshot emitted malformed {kind}")
    return tuple(_mapping(item, kind) for item in value)


def _string(value: Mapping[str, object], name: str, kind: str) -> str:
    selected = value.get(name)
    if not isinstance(selected, str):
        raise ProtocolError(f"Zeroshot emitted malformed {kind}.{name}")
    return selected


def _optional_timestamp(value: Mapping[str, object], name: str, kind: str) -> int | None:
    if value.get(name) is None:
        return None
    return _positive_javascript_safe_integer(value, name, kind)


def _positive_javascript_safe_integer(
    value: Mapping[str, object],
    name: str,
    kind: str,
) -> int:
    selected = value.get(name)
    if type(selected) is not int or not 1 <= selected <= _MAX_JAVASCRIPT_SAFE_INTEGER:
        raise ProtocolError(f"Zeroshot emitted malformed {kind}.{name}")
    return selected


def _enum_string(
    value: Mapping[str, object],
    name: str,
    allowed: set[str],
    kind: str,
) -> str:
    selected = _string(value, name, kind)
    if selected not in allowed:
        raise ProtocolError(f"Zeroshot emitted unsupported {kind}.{name} {selected!r}")
    return selected


def _stack_status(value: object) -> StackStatus:
    kind = "stack status"
    root = _mapping(value, kind)
    runs = tuple(
        _stack_run_status(item) for item in _mapping_list(root.get("runs"), f"{kind}.runs")
    )
    return StackStatus(
        stack_id=_string(root, "stackId", kind),
        title=_string(root, "title", kind),
        state=cast(
            Literal["queued", "running", "succeeded", "failed", "cancelled", "expired"],
            _enum_string(
                root,
                "state",
                {"queued", "running", "succeeded", "failed", "cancelled", "expired"},
                kind,
            ),
        ),
        repository=_string(root, "repository", kind),
        branch=_string(root, "branch", kind),
        submitted_at=_string(root, "submittedAt", kind),
        expires_at=_string(root, "expiresAt", kind),
        runs=runs,
    )


def _stack_run_status(value: Mapping[str, object]) -> StackRunStatus:
    kind = "stack status.runs"
    return StackRunStatus(
        name=_string(value, "name", kind),
        run_id=_string(value, "runId", kind),
        state=cast(
            Literal[
                "blocked",
                "materializing",
                "queued",
                "provisioning",
                "running",
                "cancelling",
                "succeeded",
                "failed",
                "cancelled",
                "expired",
            ],
            _enum_string(
                value,
                "state",
                {
                    "blocked",
                    "materializing",
                    "queued",
                    "provisioning",
                    "running",
                    "cancelling",
                    "succeeded",
                    "failed",
                    "cancelled",
                    "expired",
                },
                kind,
            ),
        ),
        needs=_string_list(value, "needs", kind),
        source_branch=_nullable_string(value, "sourceBranch", kind),
        source_revision=_nullable_string(value, "sourceRevision", kind),
        ready_at=_nullable_string(value, "readyAt", kind),
        queue_expires_at=_nullable_string(value, "queueExpiresAt", kind),
        terminal_at=_nullable_string(value, "terminalAt", kind),
        waiting_reason=_nullable_string(value, "waitingReason", kind),
        error_code=_nullable_string(value, "errorCode", kind),
    )


def _string_list(value: Mapping[str, object], name: str, kind: str) -> tuple[str, ...]:
    selected = value.get(name)
    if not isinstance(selected, list) or not all(isinstance(item, str) for item in selected):
        raise ProtocolError(f"Zeroshot emitted malformed {kind}.{name}")
    return tuple(selected)


def _nullable_string(value: Mapping[str, object], name: str, kind: str) -> str | None:
    if name not in value:
        raise ProtocolError(f"Zeroshot omitted {kind}.{name}")
    selected = value[name]
    if selected is not None and not isinstance(selected, str):
        raise ProtocolError(f"Zeroshot emitted malformed {kind}.{name}")
    return selected


class _SuspensionFields(TypedDict, total=False):
    suspend_requested: bool
    reason: Literal["command", "wait", "request", "inbox", "handoff"]
    node: str
    created_at: int
    due_at: int | None
    request: HumanRequest | None
    inbox_wait: JsonValue
    child_run_id: str | None
    handoff_children: tuple[str, ...]


def _suspension(value: Mapping[str, object], phase: str) -> _SuspensionFields:
    requested = value.get("suspendRequested", False)
    if not isinstance(requested, bool):
        raise ProtocolError("Zeroshot emitted malformed suspendRequested")
    if phase != "suspended":
        return {"suspend_requested": requested}
    wait = value.get("wait")
    reason = cast(
        Literal["command", "wait", "request", "inbox", "handoff"],
        _enum_string(
            value, "reason", {"command", "wait", "request", "inbox", "handoff"}, "suspension"
        ),
    )
    if (reason == "handoff") != ("childRunId" in value):
        raise ProtocolError("Zeroshot emitted malformed suspension.childRunId")
    children = value.get("handoffChildren", [])
    if (
        (reason != "handoff" and "handoffChildren" in value)
        or not isinstance(children, list)
        or any(not isinstance(child, str) or not child for child in children)
    ):
        raise ProtocolError("Zeroshot emitted malformed suspension.handoffChildren")
    inbox = value.get("inbox")
    if (reason == "inbox") != (inbox is not None):
        raise ProtocolError("Zeroshot emitted malformed suspension.inbox")
    if inbox is not None:
        inbox_record = _mapping(inbox, "suspension.inbox")
        _string(inbox_record, "occurrenceId", "suspension.inbox")
        _positive_javascript_safe_integer(inbox_record, "warmUntil", "suspension.inbox")
        _positive_javascript_safe_integer(inbox_record, "dueAt", "suspension.inbox")
        if "fromRunId" in inbox_record:
            _string(inbox_record, "fromRunId", "suspension.inbox")
    request = value.get("request")
    if (reason == "request") != (request is not None):
        raise ProtocolError("Zeroshot emitted malformed suspension.request")
    if (reason == "wait") != (wait is not None):
        raise ProtocolError("Zeroshot emitted malformed suspension.wait")
    return {
        "suspend_requested": requested,
        "reason": reason,
        "inbox_wait": cast(JsonValue, inbox),
        "child_run_id": _string(value, "childRunId", "suspension") if reason == "handoff" else None,
        "handoff_children": tuple(children),
        "request": None if request is None else _human_request(request),
        "node": _string(value, "node", "suspension"),
        "created_at": _positive_javascript_safe_integer(value, "createdAt", "suspension"),
        "due_at": None
        if wait is None and inbox is None
        else _positive_javascript_safe_integer(
            _mapping(inbox if inbox is not None else wait, "suspension"), "dueAt", "suspension"
        ),
    }


def _vector(value: object) -> RunVector:
    entry = _run_mapping(value, "vector")
    return RunVector(
        id=_string(entry, "id", "vector"),
        run_id=_string(entry, "runId", "vector"),
        created_at=_positive_javascript_safe_integer(entry, "createdAt", "vector"),
        kind=_string(entry, "kind", "vector"),
        content=cast(JsonValue, dict(entry)),
    )


def _vectors(value: object) -> RunVectorsPage:
    page = _run_mapping(value, "vector page")
    return RunVectorsPage(
        run_id=_string(page, "runId", "vector page"),
        vectors=tuple(_vector(item) for item in _mapping_list(page.get("vectors"), "vectors")),
        next_after=_nullable_string(
            {"nextAfter": page.get("nextAfter")}, "nextAfter", "vector page"
        ),
    )


def _human_request(value: object) -> HumanRequest:
    request = _mapping(value, "request")
    return HumanRequest(
        id=_string(request, "id", "request"),
        text=_string(request, "text", "request"),
        signals=cast(JsonValue, dict(_mapping(request.get("signals"), "request.signals"))),
        output=cast(JsonValue, dict(_mapping(request.get("output"), "request.output"))),
        expires_at=_positive_javascript_safe_integer(request, "expiresAt", "request"),
        artifacts=_published_files(request.get("artifacts", {})),
        values=cast(
            dict[str, JsonValue], dict(_mapping(request.get("values", {}), "request.values"))
        ),
    )


def _published_files(value: object) -> dict[str, JsonValue]:
    files = _mapping(value, "published files")
    for reference in files.values():
        entry = _mapping(reference, "published file")
        kind = _enum_string(entry, "kind", {"local", "managed"}, "published file")
        if kind == "local":
            _string(entry, "root", "published file")
            _string(entry, "path", "published file")
        else:
            _string(entry, "target", "published file")
            address = _mapping(entry.get("address"), "published file.address")
            _string(address, "path", "published file.address")
            scope = _mapping(address.get("scope"), "published file.scope")
            if scope.get("kind") != "run":
                raise ProtocolError("Zeroshot emitted malformed published file scope")
            _string(scope, "runId", "published file.scope")
    return cast(dict[str, JsonValue], dict(files))


def _file_response(value: object, kind: str) -> dict[str, JsonValue]:
    response = _mapping(value, "file response")
    if kind == "download":
        _string(response, "output", "file response")
    else:
        if response.get("kind") != kind:
            raise ProtocolError("Zeroshot emitted an unexpected file response kind")
        if kind == "staged":
            _string(response, "runId", "file response")
            _string(response, "operation", "file response")
        elif kind == "replaced":
            _mapping(response.get("address"), "file response.address")
            _string(response, "operation", "file response")
        elif kind == "list":
            _mapping_list(response.get("paths"), "file response.paths")
        elif kind == "members":
            _mapping(response.get("selection"), "file response.selection")
            _mapping_list(response.get("entries"), "file response.entries")
        elif kind == "removed":
            if type(response.get("removed")) is not bool:
                raise ProtocolError("Zeroshot emitted malformed file response.removed")
        elif kind == "cleaned":
            for name in ("publications", "checkpointLineages"):
                if type(response.get(name)) is not int or cast(int, response[name]) < 0:
                    raise ProtocolError("Zeroshot emitted malformed file cleanup counts")
    return cast(dict[str, JsonValue], dict(response))


def _inbox(value: object) -> InboxPage:
    page = _mapping(value, "inbox")
    return InboxPage(
        requests=tuple(
            InboxEntry(
                request_id=_string(entry, "requestId", "inbox"),
                run_id=_string(entry, "runId", "inbox"),
                node=_string(entry, "node", "inbox"),
                created_at=_positive_javascript_safe_integer(entry, "createdAt", "inbox"),
                expires_at=_positive_javascript_safe_integer(entry, "expiresAt", "inbox"),
                state=cast(
                    Literal["pending", "expired"],
                    _enum_string(entry, "state", {"pending", "expired"}, "inbox"),
                ),
            )
            for entry in _mapping_list(page.get("requests"), "inbox.requests")
        ),
        next_after=_nullable_string({"nextAfter": page.get("nextAfter")}, "nextAfter", "inbox"),
    )


def _inbox_request(value: object) -> InboxRequest:
    request = _run_mapping(value, "inbox request")
    answered = request.get("state") == "answered"
    unavailable = request.get("answerUnavailable", False)
    if not isinstance(unavailable, bool):
        raise ProtocolError("Zeroshot returned invalid answer availability")
    if answered and (("answer" not in request) != unavailable or "answeredBy" not in request):
        raise ProtocolError("Zeroshot omitted the accepted answer receipt")
    if not answered and (
        unavailable or any(key in request for key in ("answer", "answeredBy", "answeredAt"))
    ):
        raise ProtocolError("Zeroshot attributed an unanswered question")
    actor = _answered_by(request.get("answeredBy"))
    if unavailable and (actor is None or actor.kind != "unknown"):
        raise ProtocolError("Zeroshot returned invalid legacy answer availability")
    if answered and not unavailable:
        answer = _mapping(request.get("answer"), "accepted answer receipt")
        if set(answer) != {"signals", "output"} or actor is None:
            raise ProtocolError("Zeroshot omitted the accepted answer receipt")
        signals = _mapping(answer["signals"], "accepted answer receipt signals")
        if any(not isinstance(label, str) for label in signals.values()):
            raise ProtocolError("Zeroshot returned invalid accepted answer receipt signals")
        if actor.kind != "unknown" and request.get("answeredAt") is None:
            raise ProtocolError("Zeroshot omitted the accepted answer receipt time")
    return InboxRequest(
        run_id=_string(request, "runId", "inbox request"),
        node=_string(request, "node", "inbox request"),
        created_at=_positive_javascript_safe_integer(request, "createdAt", "inbox request"),
        request=_human_request(request.get("request")),
        state=cast(
            Literal["pending", "answered", "expired", "stopped"],
            _enum_string(
                request, "state", {"pending", "answered", "expired", "stopped"}, "inbox request"
            ),
        ),
        answer=cast(JsonValue | None, request.get("answer")),
        answer_unavailable=unavailable,
        answered_by=actor,
        answered_at=_optional_timestamp(request, "answeredAt", "inbox request"),
    )


def _steer_count(value: Mapping[str, object], name: str, *, default: int | None = None) -> int:
    count = value.get(name, default)
    if type(count) is not int or not 0 <= count <= _MAX_JAVASCRIPT_SAFE_INTEGER:
        raise ProtocolError(f"Zeroshot emitted malformed steer.{name}")
    return count


def _steer(value: object) -> RunSteer:
    entry = _mapping(value, "steer")
    omitted = entry.get("executionsOmitted", False)
    if type(omitted) is not bool:
        raise ProtocolError("Zeroshot emitted malformed steer.executionsOmitted")
    return RunSteer(
        id=_string(entry, "id", "steer"),
        created_at=_positive_javascript_safe_integer(entry, "createdAt", "steer"),
        text_bytes=_steer_count(entry, "textBytes"),
        excerpt=_string(entry, "excerpt", "steer"),
        received_executions=_steer_count(entry, "receivedExecutions"),
        executions=_string_list(entry, "executions", "steer"),
        executions_omitted=omitted,
        mode=cast(
            Literal["once", "standing"],
            _enum_string(
                {"mode": entry.get("mode", "standing")}, "mode", {"once", "standing"}, "steer"
            ),
        ),
        network=None
        if entry.get("network") is None
        else cast(dict[str, JsonValue], dict(_mapping(entry["network"], "steer.network"))),
    )


def _answered_by(value: object) -> AnsweredBy | None:
    if value is None:
        return None
    actor = _mapping(value, "answerer")
    kind = _string(actor, "kind", "answerer")
    identity = _nullable_string(actor, "id", "answerer") if "id" in actor else None
    if (
        not kind.strip()
        or (identity is not None and not identity.strip())
        or (kind == "run" and identity is None)
        or (kind == "unknown" and identity is not None)
    ):
        raise ProtocolError("Zeroshot returned invalid answerer identity")
    return AnsweredBy(
        kind=kind, id=identity, display_name=_string(actor, "displayName", "answerer")
    )
