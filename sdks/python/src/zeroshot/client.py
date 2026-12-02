"""Async client for local, direct, and named hosted Zeroshot targets."""

from __future__ import annotations

import asyncio
import json
import os
import tempfile
import uuid
from collections.abc import AsyncGenerator, AsyncIterator, Mapping
from contextlib import aclosing
from dataclasses import dataclass
from pathlib import Path
from typing import Literal, TypedDict, Unpack, overload

from ._binary import resolve_binary
from ._process import NativeProcess, _RunFailed
from ._projection import (
    _file_response,
    _inbox,
    _inbox_request,
    _log_event,
    _named_target,
    _stack_status,
    _status,
    _steer,
    _summary,
    _vector,
    _vectors,
)
from .checkpoints import CheckpointsPage, _checkpoints
from .errors import ClientClosedError, InvalidRequestError, ProtocolError, TargetError
from .run_errors import RunSuspendedError, RunWaitTimeout
from .runs import (
    InboxPage,
    InboxRequest,
    LogEvent,
    RunRequest,
    RunResult,
    RunStatus,
    RunSteer,
    RunSummary,
    RunVector,
    RunVectorsPage,
)
from .runtime import (
    DirectTarget,
    GraphSpec,
    HostedTarget,
    LocalTarget,
    Preset,
    RuntimePlan,
    Target,
    UniformRuntime,
)
from .stack_errors import StackWaitTimeout
from .stacks import StackRequest, StackStatus
from .targets import NamedTarget, TargetRemoveResult
from .values import JsonValue

_Runtime = UniformRuntime | RuntimePlan
_Graph = Preset | GraphSpec

_OPERATING_ENVIRONMENT = (
    "HOME",
    "LANG",
    "LC_ALL",
    "PATH",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "USERPROFILE",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
)


@dataclass(frozen=True, slots=True)
class _Submission:
    title: str
    graph: _Graph
    initial_input: JsonValue
    runtime: _Runtime
    cwd: str | Path | None
    worktree: bool
    worktree_base: Literal["local", "remote"] | None
    repository: str | None
    source_connection: str | None
    branch: str | None
    revision: str | None
    submission_key: str
    workspace: bool
    workspace_placement: Literal["in-place", "managed"] | None
    workspace_seeds: tuple[str, ...]
    copy_workspace: bool


class _SubmitOptions(TypedDict, total=False):
    title: str | None
    preset: Preset | None
    runtime: _Runtime | None
    cwd: str | Path | None
    worktree: bool
    worktree_base: Literal["local", "remote"] | None
    repository: str | None
    source_connection: str | None
    branch: str | None
    revision: str | None
    submission_key: str | None
    workspace: bool
    workspace_placement: Literal["in-place", "managed"] | None
    workspace_seeds: tuple[str, ...]
    copy_workspace: bool


class _RunOptions(_SubmitOptions, total=False):
    wait_timeout: float | None


class Client:
    """Submit and observe Zeroshot graph runs and hosted stacks.

    Args:
        target: Local target by default, an unauthenticated direct target, or a named hosted target.
        preset: Default executable-owned graph preset. None selects software-change.
        runtime: Default runtime. None requires a runtime on each string submission.
        environment: Submission environment values. None reads the ambient environment; an
            explicit mapping replaces ambient credential variables. Native saved connections and
            local harness login still apply.
        forward_github_token: Send the submission environment's GH_TOKEN to a direct or hosted
            target. Without it, the target resolves GitHub access from its own stored connection
            and GH_TOKEN is not sent. Requires GH_TOKEN in the submission environment.

    Raises:
        InvalidRequestError: If forward_github_token is set for a local target.

    The SDK never guesses a harness, provider, or model. Closing the client detaches observation
    and never stops runs.
    """

    def __init__(
        self,
        *,
        target: Target | None = None,
        preset: Preset | None = None,
        runtime: _Runtime | None = None,
        environment: Mapping[str, str] | None = None,
        forward_github_token: bool = False,
    ) -> None:
        self.target = target or LocalTarget()
        if forward_github_token and isinstance(self.target, LocalTarget):
            raise InvalidRequestError(
                "forward_github_token requires a direct or hosted target",
                code="target.named_required",
            )
        self.forward_github_token = forward_github_token
        self.preset = preset or Preset("software-change")
        self.runtime = runtime
        self._provided_environment = environment
        self._closed = False
        self._opened = False
        self._workspace: Path | None = None
        self._direct_directory: tempfile.TemporaryDirectory[str] | None = None
        self._direct_ready = False
        self._direct_lock = asyncio.Lock()

    async def __aenter__(self) -> Client:
        """Open the client and capture a default working folder.

        Returns:
            This client.

        Raises:
            ClientClosedError: If this client was already closed.
        """
        self._ensure_open()
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: object,
    ) -> None:
        """Close client-owned routing state without stopping durable runs."""
        await self.aclose()

    async def aclose(self) -> None:
        """Release client-owned routing state without stopping submitted runs."""
        if self._closed:
            return
        self._closed = True
        if self._direct_directory is not None:
            self._direct_directory.cleanup()
            self._direct_directory = None
        self._direct_ready = False

    @overload
    async def run(
        self,
        task: str,
        **options: Unpack[_RunOptions],
    ) -> RunResult: ...

    @overload
    async def run(
        self,
        task: RunRequest,
        *,
        wait_timeout: float | None = None,
    ) -> RunResult: ...

    async def run(
        self,
        task: str | RunRequest,
        **options: Unpack[_RunOptions],
    ) -> RunResult:
        """Submit one graph run and wait for its terminal result.

        Args:
            task: Task text for a built-in preset, or a complete RunRequest.
            options: Typed keyword options. title, preset, runtime, cwd, worktree, worktree_base,
                repository, source_connection, branch, revision, submission_key, workspace,
                workspace_placement, workspace_seeds, and copy_workspace apply to
                string submissions. worktree defaults to False; worktree_base accepts local or
                remote. See RunRequest for local-only worktree and cleanup semantics.
                wait_timeout is a non-negative observation deadline in seconds; omit it to wait
                indefinitely.

        Returns:
            The terminal result. Graph failure remains data until raise_for_failure() is called.

        Raises:
            InvalidRequestError: If a string submission has no effective preset or runtime,
                or Zeroshot rejects the request.
            RunWaitTimeout: If observation expires; its run attribute can resume waiting.
            RunSuspendedError: If the attempt suspends; carries its run handle and status.
            TargetError: If the sidecar or selected target is unavailable.
            ProtocolError: If native output is malformed or incompatible.

        Cancellation detaches observation and leaves the durable run active.
        """
        submitted = await self._submit(task, _overrides(options, _RunOptions.__annotations__))
        return await submitted.wait(wait_timeout=options.get("wait_timeout"))

    @overload
    async def submit(
        self,
        task: str,
        **options: Unpack[_SubmitOptions],
    ) -> Run: ...

    @overload
    async def submit(self, task: RunRequest) -> Run: ...

    async def submit(
        self,
        task: str | RunRequest,
        **options: Unpack[_SubmitOptions],
    ) -> Run:
        """Preflight in Zeroshot, submit one durable run, and return its handle.

        Args:
            task: Task text for a built-in preset, or a complete RunRequest.
            options: Typed keyword options for string submissions: title, preset, runtime,
                cwd, worktree, worktree_base, repository, source_connection, branch, revision,
                submission_key, workspace, workspace_placement, workspace_seeds, and
                copy_workspace. worktree defaults to False; worktree_base accepts local or
                remote. See RunRequest for local-only worktree and cleanup semantics.

        Returns:
            A durable run handle bound to this client's target.

        Raises:
            InvalidRequestError: If required selection is absent or native preflight rejects it.
            TargetError: If native execution or target submission fails.
            ProtocolError: If native output is malformed.

        Exact RunRequest values cannot be combined with string-submission overrides. Preflight
        completes before local controller startup or direct-target contact.
        """
        return await self._submit(task, _overrides(options, _SubmitOptions.__annotations__))

    async def submit_stack(self, request: StackRequest) -> Stack:
        """Validate and atomically submit one stack of runs to a hosted target.

        Args:
            request: Immutable stack metadata, profile selector, delivery mode, and static run DAG.

        Returns:
            A durable stack handle bound to this client's hosted target.

        Raises:
            InvalidRequestError: If this client does not use HostedTarget or validation fails.
            TargetError: If the named target is unavailable or submission fails.
            ProtocolError: If native output is malformed.
        """
        self._require_hosted_target()
        submission_key = (
            request.submission_key if request.submission_key is not None else _submission_key()
        )
        with tempfile.TemporaryDirectory(prefix="zeroshot-python-stack-") as directory:
            manifest = _write_json(Path(directory) / "stack.json", request.to_dict())
            await self._native(static=True).json(["stack", "validate", str(manifest)])
            await self._ready()
            value = await self._native().json(
                [
                    "stack",
                    "submit",
                    str(manifest),
                    *self._route_arguments(),
                    *self._forwarding_arguments(),
                    "--submission-key",
                    submission_key,
                    "--detach",
                ]
            )
        status = _stack_status(value)
        return Stack(self, status.stack_id)

    def get_stack(self, stack_id: str) -> Stack:
        """Reconstruct a durable hosted stack handle without target I/O.

        Args:
            stack_id: Opaque server-assigned stack identity.

        Returns:
            A handle resolved lazily against this client's named hosted target.

        Raises:
            ClientClosedError: If this client is closed.
            InvalidRequestError: If this client does not use HostedTarget.
        """
        self._require_hosted_target()
        return Stack(self, stack_id)

    async def _submit(self, request: str | RunRequest, overrides: _SubmitOptions) -> Run:
        self._ensure_open()
        selected = self._submission(request, overrides)
        with tempfile.TemporaryDirectory(prefix="zeroshot-python-run-") as directory:
            arguments = self._submission_arguments(selected, Path(directory))
            await self._native(static=True).json([*arguments[:-1], "--validate-only"])
            await self._ready()
            receipt = None
            async for value in self._native().json_lines(arguments):
                if isinstance(value.get("runId"), str):
                    receipt = value
        return Run._from_receipt(self, receipt)

    def get_run(self, run_id: str, *, part_id: str | None = None) -> Run:
        """Reconstruct a durable handle without target I/O.

        Args:
            run_id: Stable public run identity. A saved part ID resolves on status lookup.
            part_id: Select a single admitted part. Omit to follow the run across continuations.

        Returns:
            A handle resolved lazily against this client's target.

        Raises:
            ClientClosedError: If this client is closed.
        """
        if self._closed:
            raise ClientClosedError("the Zeroshot client is closed")
        return Run(self, run_id, part_id=part_id)

    async def list_runs(self) -> tuple[RunSummary, ...]:
        """Return summaries for runs retained by this client's target."""
        await self._ready()
        value = await self._native().json(["list", *self._route_arguments()])
        if not isinstance(value, dict) or not isinstance(value.get("runs"), list):
            raise ProtocolError("Zeroshot returned a malformed run inventory")
        return tuple(_summary(_status(item)) for item in value["runs"])

    async def stage_file(
        self,
        source: str | Path,
        *,
        operation: str | None = None,
        run_id: str | None = None,
    ) -> dict[str, JsonValue]:
        """Upload a private file or folder for a filepath input or answer.

        Args:
            source: Local path relative to the captured client workspace, independent of run cwd.
            operation: Stable upload retry key; omit to generate one in the CLI.
            run_id: Upload identity from a previous receipt, for an interrupted upload retry.

        Returns:
            The CLI staged receipt. Put this object directly in a declared filepath field.
            Admission always copies accepted inputs, including for local in-place runs.

        Raises:
            InvalidRequestError: If native file validation rejects the request.
            TargetError: If transfer, target access, or file capability discovery fails.
            ProtocolError: If the CLI receipt is malformed.

        Cancellation reaps the CLI child. Retry an uncertain upload with the same two identities.
        """
        arguments = ["file", "stage"]
        if operation is not None:
            arguments.extend(["--operation", operation])
        if run_id is not None:
            arguments.extend(["--run-id", run_id])
        return await self._file_command(
            [*arguments, *self._route_arguments(), "--", str(source)], "staged"
        )

    async def upload_file(
        self,
        source: str | Path,
        path: str,
        *,
        scope: Literal["user", "org"] = "user",
        operation: str | None = None,
    ) -> dict[str, JsonValue]:
        """Replace a reusable library file or folder with the local source's current bytes.

        Args:
            source: Local path relative to the captured client workspace.
            path: Complete target-relative library name.
            scope: User or organization library.
            operation: Stable retry key; conflicting reuse is refused by the native store.

        Returns:
            The unchanged CLI replaced receipt, including its address and operation key.
        """
        arguments = ["file", "upload", "--scope", scope, *self._route_arguments()]
        if operation is not None:
            arguments.extend(["--operation", operation])
        return await self._file_command([*arguments, "--", str(source), path], "replaced")

    async def list_files(
        self,
        path: str | None = None,
        *,
        scope: Literal["user", "org"] | None = None,
        run_id: str | None = None,
        member: str | None = None,
    ) -> dict[str, JsonValue]:
        """List library/publication names, or the members of one selected file or folder.

        Args:
            path: Select one complete named tree; omit to list names.
            scope: Library scope, defaulting to user. Cannot be combined with run_id.
            run_id: Producing physical part ID for read-only managed publications.
            member: File or subtree within path. Requires path.

        Returns:
            The CLI list or members receipt. Missing or cleaned paths raise the native error;
            live local outputs are outside the managed run namespace.
        """
        arguments = ["file", "list", *_file_scope(scope, run_id), *self._route_arguments()]
        if member is not None:
            arguments.extend(["--member", member])
        if path is not None:
            arguments.extend(["--", path])
        return await self._file_command(arguments, "list" if path is None else "members")

    async def download_file(
        self,
        path: str,
        output: str | Path,
        *,
        scope: Literal["user", "org"] | None = None,
        run_id: str | None = None,
        member: str = "",
    ) -> dict[str, JsonValue]:
        """Download a selected file or folder to an absent local destination.

        Args:
            path: Target-relative library or managed publication path.
            output: New local destination, relative to the captured client workspace.
            scope: Library scope, defaulting to user. Cannot be combined with run_id.
            run_id: The publication receipt's address.scope.runId, including after continuation.
            member: File or subtree within the selected tree; empty selects the whole tree.

        Returns:
            The CLI output-path receipt, after native framing and digest validation. File bytes
            stream through the CLI's bounded transfer, never through Python JSON or run status.
        """
        return await self._file_command(
            [
                "file",
                "download",
                *_file_scope(scope, run_id),
                *self._route_arguments(),
                "--member",
                member,
                "--",
                path,
                str(output),
            ],
            "download",
        )

    async def remove_file(
        self, path: str, *, scope: Literal["user", "org"] = "user"
    ) -> dict[str, JsonValue]:
        """Remove one reusable library name and return the CLI removed receipt.

        Args:
            path: Complete target-relative library name. Run publications are read-only.
            scope: User or organization library. Accepted input pins remain independently owned.

        Returns:
            The CLI removed receipt, including whether a name was removed.
        """
        return await self._file_command(
            ["file", "remove", "--scope", scope, *self._route_arguments(), "--", path], "removed"
        )

    async def cleanup(self, *, all: bool = False) -> dict[str, JsonValue]:
        """Explicitly reclaim eligible retained data on the selected supporting target.

        Args:
            all: Remove the 60-day age filter. Pending work remains protected. Libraries, live
                local outputs, logs and ledgers are outside cleanup's scope.

        Returns:
            The CLI cleaned receipt with publications and checkpointLineages removed.
        """
        return await self._file_command(
            ["cleanup", *(["--all"] if all else []), *self._route_arguments()], "cleaned"
        )

    async def _file_command(self, arguments: list[str], kind: str) -> dict[str, JsonValue]:
        await self._ready()
        return _file_response(await self._native().json(arguments), kind)

    async def list_presets(self) -> tuple[str, ...]:
        """Return built-in preset names read dynamically from the bundled executable."""
        value = await self._native(static=True).json(["template", "list"])
        if not isinstance(value, list) or not all(isinstance(name, str) for name in value):
            raise ProtocolError("Zeroshot returned a malformed template catalog")
        return tuple(value)

    async def list_targets(self) -> tuple[NamedTarget, ...]:
        """List local registrations, including platform, without contacting any target.

        This reads the user's registry independently of this client's run target.
        """
        value = await self._native(static=True, local_registry=True).json(
            ["target", "list", "--json"]
        )
        if not isinstance(value, list):
            raise ProtocolError("Zeroshot returned a malformed target inventory")
        return tuple(_named_target(item) for item in value)

    async def remove_target(self, name: str) -> TargetRemoveResult:
        """Remove a local registration, its stored login and resume permissions.

        Args:
            name: Exact local target name.

        Returns:
            The native removal receipt.

        Raises:
            InvalidRequestError: If the name is unknown or is the built-in platform target.
            TargetError: If local storage cleanup fails.
            ProtocolError: If the native receipt is malformed.
        """
        value = await self._native(static=True, local_registry=True).json(
            ["target", "remove", "--json", "--", name]
        )
        if (
            not isinstance(value, dict)
            or value.get("name") != name
            or value.get("removed") is not True
        ):
            raise ProtocolError("Zeroshot returned a malformed target removal receipt")
        return TargetRemoveResult(name=name, removed=True)

    async def get_preset(self, name: str, *, delivery: str | None = None) -> GraphSpec:
        """Read one built-in preset from the bundled executable.

        Args:
            name: Exact native preset name.
            delivery: Native delivery selector. None uses the executable-owned template default.

        Returns:
            The GraphSpec emitted by Zeroshot, copied without changes.

        Raises:
            InvalidRequestError: If Zeroshot rejects the name or delivery combination.
            ProtocolError: If Zeroshot emits a malformed graph document.
        """
        arguments = ["template", "show", name]
        if delivery is not None:
            arguments.extend(["--delivery", delivery])
        value = await self._native(static=True).json(arguments)
        if not isinstance(value, dict):
            raise ProtocolError("Zeroshot returned a malformed GraphSpec")
        return GraphSpec.from_dict(value)

    def _submission(self, request: str | RunRequest, overrides: _SubmitOptions) -> _Submission:
        if isinstance(request, RunRequest):
            return _exact_submission(request, overrides)
        selected_preset = overrides.get("preset") or self.preset
        if selected_preset is None:
            raise InvalidRequestError("a preset is required", code="template.required")
        selected_runtime = overrides.get("runtime") or self.runtime
        if selected_runtime is None:
            raise InvalidRequestError(
                "a runtime is required; configure Client.runtime or pass runtime=",
                code="runtime.required",
            )
        title = overrides.get("title")
        submission_key = overrides.get("submission_key")
        return _Submission(
            title=title if title is not None else "Zeroshot run",
            graph=selected_preset,
            initial_input={"task": request},
            runtime=selected_runtime,
            cwd=overrides.get("cwd"),
            worktree=overrides.get("worktree", False),
            worktree_base=overrides.get("worktree_base"),
            repository=overrides.get("repository"),
            source_connection=overrides.get("source_connection"),
            branch=overrides.get("branch"),
            revision=overrides.get("revision"),
            submission_key=(submission_key if submission_key is not None else _submission_key()),
            workspace=overrides.get("workspace", False),
            workspace_placement=overrides.get("workspace_placement"),
            workspace_seeds=overrides.get("workspace_seeds", ()),
            copy_workspace=overrides.get("copy_workspace", False),
        )

    def _submission_arguments(self, submission: _Submission, root: Path) -> list[str]:
        input_path = _write_json(root / "input.json", submission.initial_input)
        arguments = ["run", "--title", submission.title, "--input", str(input_path)]
        self._append_graph(arguments, submission.graph, root)
        self._append_runtime(arguments, submission.runtime, root)
        if submission.cwd is not None:
            arguments.extend(["--cwd", str(submission.cwd)])
        if submission.workspace:
            arguments.append("--workspace")
        if submission.workspace_placement is not None:
            arguments.extend(["--workspace-placement", submission.workspace_placement])
        for seed in submission.workspace_seeds:
            arguments.extend(["--workspace-seed", seed])
        if submission.copy_workspace:
            arguments.append("--copy-workspace")
        if submission.worktree:
            arguments.append("--worktree")
        if submission.worktree_base is not None:
            arguments.extend(["--worktree-base", submission.worktree_base])
        if submission.source_connection is not None:
            arguments.extend(["--source-connection", submission.source_connection])
        if submission.repository is not None:
            arguments.extend(["--repository", submission.repository])
        if submission.branch is not None:
            arguments.extend(["--branch", submission.branch])
        if submission.revision is not None:
            arguments.extend(["--revision", submission.revision])
        arguments.extend(["--submission-key", submission.submission_key])
        return [
            *arguments,
            *self._route_arguments(),
            *self._controller_arguments(),
            *self._forwarding_arguments(),
            "--detach",
        ]

    @staticmethod
    def _append_graph(arguments: list[str], selected: _Graph, root: Path) -> None:
        if isinstance(selected, GraphSpec):
            graph_path = _write_json(root / "graph.json", selected.to_dict())
            arguments.extend(["--graph", str(graph_path)])
            return
        arguments.extend(["--template", selected.name])
        if selected.delivery is not None:
            arguments.extend(["--delivery", selected.delivery])
        if selected.pull_request_feedback == "ignore":
            arguments.append("--no-pr-feedback")
        elif selected.pull_request_feedback != "consider":
            raise InvalidRequestError(
                "pull_request_feedback must be consider or ignore",
                code="template.feedback.invalid",
            )

    @staticmethod
    def _append_runtime(arguments: list[str], selected: _Runtime, root: Path) -> None:
        runtime_path = _write_json(root / "runtime.json", selected.to_dict())
        option = (
            "--uniform-runtime-config"
            if isinstance(selected, UniformRuntime)
            else "--runtime-config"
        )
        arguments.extend([option, str(runtime_path)])

    async def _ready(self) -> None:
        self._ensure_open()
        if isinstance(self.target, DirectTarget):
            await self._ensure_direct_target()

    async def _ensure_direct_target(self) -> None:
        if self._direct_ready:
            return
        async with self._direct_lock:
            if self._direct_ready:
                return
            target = self.target
            if not isinstance(target, DirectTarget):
                return
            if self._direct_directory is None:
                self._direct_directory = tempfile.TemporaryDirectory(
                    prefix="zeroshot-python-target-"
                )
            native = self._native(static=True)
            await native.check(["target", "add", "python-sdk", "--url", target.origin, "--direct"])
            self._direct_ready = True

    def _ensure_open(self) -> None:
        if self._closed:
            raise ClientClosedError("the Zeroshot client is closed")
        if self._opened:
            return
        workspace = None
        if isinstance(self.target, (LocalTarget, DirectTarget)):
            workspace = self.target.workspace
        self._workspace = (
            Path.cwd().resolve() if workspace is None else Path(workspace).expanduser().resolve()
        )
        self._opened = True

    def _native(self, *, static: bool = False, local_registry: bool = False) -> NativeProcess:
        if self._closed:
            raise ClientClosedError("the Zeroshot client is closed")
        if not static and isinstance(self.target, DirectTarget) and not self._direct_ready:
            raise RuntimeError("direct target routing has not been prepared")
        environment, secrets = self._environment(local_registry=local_registry)
        return NativeProcess(
            resolve_binary(),
            cwd=self._workspace or Path.cwd(),
            environment=environment,
            secrets=secrets,
        )

    def _environment(
        self, *, local_registry: bool = False
    ) -> tuple[dict[str, str], tuple[str, ...]]:
        if self._provided_environment is None:
            environment = dict(os.environ)
            secrets = _ambient_secrets(environment)
        else:
            environment = {
                name: value
                for name in _OPERATING_ENVIRONMENT
                if (value := os.environ.get(name)) is not None
            }
            environment.update(self._provided_environment)
            secrets = tuple(self._provided_environment.values())
        if isinstance(self.target, LocalTarget) and self.target.state_dir is not None:
            environment["ZEROSHOT_STATE_DIR"] = str(
                Path(self.target.state_dir).expanduser().absolute()
            )
        if (
            not local_registry
            and isinstance(self.target, DirectTarget)
            and self._direct_directory is not None
        ):
            environment["ZEROSHOT_CONFIG_DIR"] = str(Path(self._direct_directory.name).resolve())
        environment["ZEROSHOT_ERROR_FORMAT"] = "json"
        return environment, secrets

    def _route_arguments(self) -> list[str]:
        if isinstance(self.target, DirectTarget):
            return ["--target", "python-sdk"]
        if isinstance(self.target, HostedTarget):
            return ["--target", self.target.name]
        return []

    def _forwarding_arguments(self) -> list[str]:
        return ["--forward-gh-token"] if self.forward_github_token else []

    def _controller_arguments(self) -> list[str]:
        if isinstance(self.target, LocalTarget):
            return ["--controller", self.target.controller]
        return []

    def _require_hosted_target(self) -> HostedTarget:
        self._ensure_open()
        if not isinstance(self.target, HostedTarget):
            raise InvalidRequestError(
                "stacks require a named hosted target",
                code="target.hosted_required",
            )
        return self.target

    async def _stack_status(self, stack_id: str) -> StackStatus:
        self._require_hosted_target()
        await self._ready()
        value = await self._native().json(["stack", "status", stack_id, *self._route_arguments()])
        return _stack_status(value)

    async def _stack_watch(self, stack_id: str) -> AsyncGenerator[StackStatus, None]:
        self._require_hosted_target()
        await self._ready()
        stream = self._native().json_lines(["stack", "watch", stack_id, *self._route_arguments()])
        unsuccessful_terminal_yielded = False
        try:
            async with aclosing(stream) as values:
                async for value in values:
                    status = _stack_status(value)
                    unsuccessful_terminal_yielded = unsuccessful_terminal_yielded or (
                        status.terminal and not status.succeeded
                    )
                    yield status
        except TargetError:
            if not unsuccessful_terminal_yielded:
                raise

    async def _stack_force_stop(self, stack_id: str) -> StackStatus:
        self._require_hosted_target()
        await self._ready()
        value = await self._native().json(
            ["stack", "force-stop", stack_id, *self._route_arguments()]
        )
        return _stack_status(value)

    async def inbox(self, after: str | None = None, limit: int = 50) -> InboxPage:
        """Read open requests in running and suspended runs.

        Args:
            after: Opaque cursor returned by the previous page, or None for the first page.
            limit: Maximum entries, from 1 through 100.

        Returns:
            The request page and its next cursor.

        Raises:
            ValueError: If limit is outside 1 through 100.
        """
        if type(limit) is not int or not 1 <= limit <= 100:
            raise ValueError("limit must be from 1 through 100")
        await self._ready()
        arguments = ["inbox", "list", "--limit", str(limit)]
        if after is not None:
            arguments.extend(["--after", after])
        return _inbox(await self._native().json([*arguments, *self._route_arguments()]))

    async def _status(self, run_id: str, part_id: str | None) -> RunStatus:
        await self._ready()
        value = await self._native().json(
            ["status", run_id, *_part_arguments(part_id), *self._route_arguments()]
        )
        return _status(value)

    async def _matches_run(self, selected: str, reported: object, part_id: str | None) -> bool:
        if selected == reported:
            return True
        if not isinstance(reported, str):
            return False
        # A saved physical ID can resolve to its logical run. Confirm this with the target.
        return (await self._status(selected, part_id)).run_id == reported

    async def _watch(
        self, run_id: str, after: str | None, part_id: str | None, *, follow: bool = False
    ) -> AsyncGenerator[RunStatus, None]:
        await self._ready()
        arguments = ["watch", run_id, *_part_arguments(part_id)]
        if follow:
            arguments.append("--follow")
        if after is not None:
            arguments.extend(["--after", after])
        stream = self._native().json_lines([*arguments, *self._route_arguments()])
        try:
            async with aclosing(stream) as values:
                async for value in values:
                    yield _status(value, watch=True)
        except _RunFailed as error:
            # Failed results stay opt-in exceptions through RunResult.raise_for_failure().
            if not await self._matches_run(run_id, error.run_id, part_id):
                raise ProtocolError("Zeroshot reported failure for a different run") from error

    async def _logs(
        self,
        run_id: str,
        after: str | None,
        execution: str | None,
        part_id: str | None,
    ) -> AsyncGenerator[LogEvent, None]:
        await self._ready()
        arguments = ["logs", run_id, *_part_arguments(part_id)]
        if after is not None:
            arguments.extend(["--after", after])
        if execution is not None:
            arguments.extend(["--execution", execution])
        stream = self._native().json_lines([*arguments, *self._route_arguments()])
        async with aclosing(stream) as values:
            async for value in values:
                yield _log_event(value)

    async def _force_stop(self, run_id: str, part_id: str | None) -> RunStatus:
        await self._ready()
        value = await self._native().json(
            ["force-stop", run_id, *_part_arguments(part_id), *self._route_arguments()]
        )
        return _status(value)

    async def _discard_workspace(self, run_id: str, part_id: str | None) -> bool:
        await self._ready()
        value = await self._native().json(
            ["discard-workspace", run_id, *_part_arguments(part_id), *self._route_arguments()]
        )
        if not isinstance(value, dict) or not await self._matches_run(
            run_id, value.get("runId"), part_id
        ):
            raise ProtocolError("discard-workspace returned an invalid discarded result")
        discarded = value.get("discarded")
        if not isinstance(discarded, bool):
            raise ProtocolError("discard-workspace returned an invalid discarded result")
        return discarded


class Stack:
    """Durable hosted stack handle bound to one Client target.

    A "stacked_pull_requests" stack is complete once every pull request is open; Zeroshot never
    merges, retargets, or restacks them. Merge them from the bottom up: GitHub moves a child pull
    request onto the base branch when its merged parent's branch is deleted. A squash-merged parent
    leaves the child to rebase onto the base branch, and changes pushed to a parent pull request
    during review are not restacked, so rebase the pull requests above it by hand.
    """

    __slots__ = ("_client", "_id")

    def __init__(self, client: Client, stack_id: str) -> None:
        self._client = client
        self._id = stack_id

    @property
    def id(self) -> str:
        """Return the opaque server-assigned stack identity."""
        return self._id

    async def status(self) -> StackStatus:
        """Read the stack's current aggregate status."""
        return await self._client._stack_status(self.id)

    def watch(self) -> AsyncIterator[StackStatus]:
        """Poll and yield changed aggregate snapshots until the stack is terminal.

        Cancelling or closing the iterator detaches observation and leaves runs active.
        """
        return self._client._stack_watch(self.id)

    async def wait(self, *, wait_timeout: float | None = None) -> StackStatus:
        """Wait for a terminal aggregate status without controlling stack lifetime.

        Args:
            wait_timeout: Non-negative observation deadline in seconds. None waits indefinitely.

        Raises:
            ValueError: If wait_timeout is negative.
            StackWaitTimeout: If observation expires; it carries this durable handle.
            TargetError: If the selected target is unavailable.
            ProtocolError: If native output is malformed.
        """
        if wait_timeout is not None and wait_timeout < 0:
            raise ValueError("wait_timeout must be non-negative")

        async def observe() -> StackStatus:
            current = await self.status()
            if current.terminal:
                return current
            stream = self._client._stack_watch(self.id)
            async with aclosing(stream) as statuses:
                async for status in statuses:
                    if status.terminal:
                        return status
            current = await self.status()
            if current.terminal:
                return current
            raise ProtocolError("Zeroshot stack watch closed before a terminal status")

        if wait_timeout is None:
            return await observe()
        try:
            async with asyncio.timeout(wait_timeout):
                return await observe()
        except TimeoutError as error:
            raise StackWaitTimeout(self, wait_timeout) from error

    async def force_stop(self) -> StackStatus:
        """Force every nonterminal run to stop and wait for aggregate termination."""
        status = await self._client._stack_force_stop(self.id)
        if status.terminal:
            return status
        return await self.wait()


class Run:
    """Durable public run handle bound to one Client target."""

    __slots__ = ("_client", "_id", "_observed_part_id", "_part_id")

    def __init__(self, client: Client, run_id: str, *, part_id: str | None = None) -> None:
        self._client = client
        self._id = run_id
        self._part_id = part_id
        self._observed_part_id: str | None = None

    @classmethod
    def _from_receipt(cls, client: Client, value: object) -> Run:
        if (
            not isinstance(value, dict)
            or not isinstance(value.get("runId"), str)
            or not isinstance(value.get("currentPartId"), str)
        ):
            raise ProtocolError("Zeroshot emitted a malformed run receipt")
        run = cls(client, value["runId"])
        run._observed_part_id = value["currentPartId"]
        return run

    @property
    def part_id(self) -> str | None:
        """Return the selected historical part, or None when following the logical run."""
        return self._part_id

    @property
    def current_part_id(self) -> str | None:
        """Return the most recently observed head, or None before the first lookup."""
        return self._observed_part_id

    def _expected_part(self, part_id: str | None) -> str | None:
        if part_id is not None:
            if self.part_id is not None and self.part_id != part_id:
                raise ValueError("part_id conflicts with the selected part")
            return part_id
        if self.part_id is not None:
            return self.part_id
        return self._observed_part_id

    @property
    def id(self) -> str:
        """Return the opaque public Zeroshot run identity."""
        return self._id

    async def status(self) -> RunStatus:
        """Read the current durable run status.

        Returns:
            The latest target projection.

        Raises:
            RunNotFoundError: If the target no longer retains this run.
            TargetError: If the selected target is unavailable.
            ProtocolError: If native output is malformed.
        """
        status = await self._client._status(self.id, self.part_id)
        self._id = status.run_id
        self._observed_part_id = status.current_part_id
        return status

    async def watch(
        self, *, after: str | None = None, follow: bool = False
    ) -> AsyncGenerator[RunStatus, None]:
        """Watch run status until an actionable suspension or terminal result.

        Args:
            after: Last consumed opaque status cursor. None replays retained history.
            follow: Keep watching through suspensions and accepted continuations.

        Returns:
            An async iterator of immutable status snapshots.

        Cancelling or closing the iterator detaches observation and does not stop the run.
        """
        stream = self._client._watch(self.id, after, self.part_id, follow=follow)
        async with aclosing(stream) as statuses:
            async for status in statuses:
                if self.part_id is None and status.phase in {"suspended", "finished"}:
                    # Guard the next action with the actionable state shown to the caller.
                    self._observed_part_id = status.part_id
                yield status

    def logs(
        self,
        *,
        after: str | None = None,
        execution: str | None = None,
    ) -> AsyncIterator[LogEvent]:
        """Open the durable redacted log stream with resume and execution filters.

        Args:
            after: Last consumed opaque log cursor. None replays retained logs.
            execution: Opaque execution selector from RunStatus, or None for all records.

        Returns:
            An async iterator of safe native log records.

        Cancelling or closing the iterator detaches observation and does not stop the run.
        """
        return self._client._logs(self.id, after, execution, self.part_id)

    async def wait(self, *, wait_timeout: float | None = None) -> RunResult:
        """Wait for the durable terminal result without controlling run lifetime.

        Args:
            wait_timeout: Non-negative observation deadline in seconds. None waits indefinitely.

        Returns:
            The successful or failed terminal result.

        Raises:
            ValueError: If wait_timeout is negative.
            RunWaitTimeout: If the deadline expires. The exception carries this run handle.
            RunSuspendedError: If the attempt suspends; carries this handle and its status.
            RunNotFoundError: If the target no longer retains this run.
            TargetError: If observation fails.
            ProtocolError: If native output is malformed.

        Python task cancellation remains asyncio.CancelledError and leaves the run active.
        """
        if wait_timeout is not None and wait_timeout < 0:
            raise ValueError("wait_timeout must be non-negative")

        def outcome(status: RunStatus) -> RunResult | None:
            if status.phase == "suspended":
                raise RunSuspendedError(self, status)
            return status.result

        async def observe() -> RunResult:
            current = await self.status()
            if result := outcome(current):
                return result
            while True:
                stream = self._client._watch(self.id, current.cursor, self.part_id)
                async with aclosing(stream) as statuses:
                    async for event in statuses:
                        if event.phase not in {"suspended", "finished"}:
                            continue
                        # The part may have advanced while its boundary event was in flight.
                        latest = await self.status()
                        if result := outcome(event if event.part_id == latest.part_id else latest):
                            return result
                latest = await self.status()
                if result := outcome(latest):
                    return result
                if latest.part_id == current.part_id:
                    raise ProtocolError("Zeroshot watch closed before a terminal result")
                current = latest

        if wait_timeout is None:
            return await observe()
        try:
            async with asyncio.timeout(wait_timeout):
                return await observe()
        except TimeoutError as error:
            raise RunWaitTimeout(self, wait_timeout) from error

    async def suspend(self) -> RunStatus:
        """Request suspension and return the status immediately.

        Returns:
            The current durable status with the suspension request recorded.
        """
        await self._client._ready()
        value = await self._client._native().json(
            ["suspend", self.id, *_part_arguments(self.part_id), *self._client._route_arguments()]
        )
        status = _status(value)
        self._observed_part_id = status.current_part_id
        return status

    async def resume(
        self,
        *,
        runtime: _Runtime | None = None,
        part_id: str | None = None,
        from_checkpoint: str | None = None,
        restart: bool = False,
        operation_key: str | None = None,
    ) -> Run:
        """Continue a suspension or restart a failed attempt, optionally replacing its runtime.

        Args:
            part_id: Resume only if this explicitly selected part is still current.
            from_checkpoint: Restore this run-scoped checkpoint. Removed selections fail.
            restart: Restore the original prepared root on hosted v2.
            operation_key: Required on hosted v2. Generate and retain it before calling resume.
                Reuse with identical arguments after a lost reply; omission refuses before writing.
                A new key intentionally starts a new recovery operation.
            runtime: Complete replacement runtime. None retains the saved configuration.
                Native conversations use the harness's restoration and fresh-session fallback.

        Returns:
            A handle with the same logical ID and the newly admitted current part.
        """
        if restart and from_checkpoint is not None:
            raise ValueError("restart and from_checkpoint conflict")
        await self._client._ready()
        expected_part = self._expected_part(part_id)
        # Named targets may be direct or hosted v1/v2. Native discovery decides whether
        # this observed guard applies; an explicit pin applies on every transport.
        part_option = (
            "--api-observed-part"
            if isinstance(self._client.target, HostedTarget)
            and part_id is None
            and self.part_id is None
            else "--part"
        )
        arguments = [
            "resume",
            self.id,
            *([part_option, expected_part] if expected_part is not None else []),
            *self._client._route_arguments(),
            *self._client._controller_arguments(),
            *self._client._forwarding_arguments(),
            *(
                ["--api-require-operation-key"]
                if isinstance(self._client.target, HostedTarget)
                else []
            ),
            *(["--from-checkpoint", from_checkpoint] if from_checkpoint is not None else []),
            *(["--restart"] if restart else []),
            *(["--api-default"] if not restart and from_checkpoint is None else []),
            *(["--operation-key", operation_key] if operation_key is not None else []),
        ]
        with tempfile.TemporaryDirectory(prefix="zeroshot-resume-") as directory:
            if runtime is not None:
                self._client._append_runtime(arguments, runtime, Path(directory))
            value = await self._client._native().json(arguments)
        return Run._from_receipt(self._client, value)

    async def request(self, *, request_id: str | None = None) -> InboxRequest:
        """Read a question, including its current state and successor part.

        Args:
            request_id: Select a question when multiple branches are waiting.

        Returns:
            The complete inbox request.
        """
        await self._client._ready()
        request = _inbox_request(
            await self._client._native().json(
                [
                    "inbox",
                    "show",
                    self.id,
                    *_part_arguments(self.part_id),
                    *(["--request-id", request_id] if request_id is not None else []),
                    *self._client._route_arguments(),
                ]
            )
        )

        self._id = request.run_id
        if self.part_id is None:
            self._observed_part_id = request.part_id
        return request

    async def answer(
        self, answer: JsonValue, *, part_id: str | None = None, request_id: str | None = None
    ) -> Run:
        """Answer a request and continue its branch.

        Args:
            part_id: Require this part to be current. An addressed answer on a logical run
                follows the request across parts. A serial answer guards the observed part.
            request_id: Select the waiting branch by its inbox request ID.
            answer: Complete verifier result with signals and output matching the request.

        Returns:
            A handle with the same logical ID and the part processing the answer.
            Invalid, repeated and late answers raise the CLI error.
        """
        expected_part = (
            self.part_id
            if request_id is not None and part_id is None
            else self._expected_part(part_id)
        )
        await self._client._ready()
        with tempfile.TemporaryDirectory(prefix="zeroshot-python-answer-") as directory:
            path = _write_json(Path(directory) / "answer.json", answer)
            value = await self._client._native().json(
                [
                    "answer",
                    self.id,
                    *(["--request-id", request_id] if request_id is not None else []),
                    *_part_arguments(expected_part),
                    "--input",
                    str(path),
                    *self._client._route_arguments(),
                    *self._client._controller_arguments(),
                    *self._client._forwarding_arguments(),
                ]
            )
        return Run._from_receipt(self._client, value)

    async def steer(self, text: str, *, mode: Literal["once", "standing"] = "standing") -> RunSteer:
        """Record direction without continuing a suspended run.

        Args:
            text: Nonblank UTF-8 direction, at most 262,144 bytes. Do not include secrets.
            mode: Standing once per provider conversation, or once per node instance.

        Returns:
            The recorded steer, including its vector identity and receipt summary.

        Raises:
            ValueError: If mode is neither once nor standing.
            RunNotFoundError: If the run is no longer retained.
            TargetError: If the run refuses steering or transport fails.
            ProtocolError: If native output is malformed.
        """
        if mode not in ("once", "standing"):
            raise ValueError("mode must be once or standing")
        await self._client._ready()
        with tempfile.TemporaryDirectory(prefix="zeroshot-python-steer-") as directory:
            path = Path(directory) / "steer.txt"
            path.write_bytes(text.encode("utf-8"))
            value = await self._client._native().json(
                [
                    "steer",
                    self.id,
                    *_part_arguments(self.part_id),
                    "--text-file",
                    str(path),
                    "--mode",
                    mode,
                    *self._client._route_arguments(),
                ]
            )
        if not isinstance(value, dict) or not await self._client._matches_run(
            self.id, value.get("runId"), self.part_id
        ):
            raise ProtocolError("Zeroshot emitted malformed steer result")
        return _steer(value.get("steer"))

    async def checkpoints(self, *, after: str | None = None, limit: int = 50) -> CheckpointsPage:
        """Read an ordered checkpoint page using the deployed recovery capability.

        Args:
            after: Exclusive checkpoint ID. Removed selections fail without substitution.
            limit: Page size, from 1 through 100.

        Returns:
            A run-scoped inventory on hosted v2, or the legacy inventory on v1/local/direct.
        """
        if type(limit) is not int or not 1 <= limit <= 100:
            raise ValueError("limit must be from 1 through 100")
        await self._client._ready()
        arguments = ["checkpoints", self.id, *_part_arguments(self.part_id), "--limit", str(limit)]
        if after is not None:
            arguments.extend(["--after", after])
        page = _checkpoints(
            await self._client._native().json([*arguments, *self._client._route_arguments()])
        )
        if page.run_id != self.id:
            raise ProtocolError("Checkpoint page belongs to another logical run")
        return page

    async def export_workspace(
        self, output: str | Path, *, from_checkpoint: str | None = None
    ) -> Path:
        """Download a raw workspace tar through the independent hosted export capability.

        Args:
            output: Explicit absent destination. The native client stages it privately.
            from_checkpoint: Exact checkpoint ID, or None for the latest workspace.

        Returns:
            The downloaded path. No extraction or recovery operation is performed.
        """
        await self._client._ready()
        target = self._client.target
        if not isinstance(target, HostedTarget):
            raise ValueError("workspace export requires a named hosted target")
        arguments = ["export-workspace", self.id, "--target", target.name, "--output", str(output)]
        if from_checkpoint is not None:
            arguments.extend(["--from-checkpoint", from_checkpoint])
        value = await self._client._native().json(arguments)
        if not isinstance(value, dict) or value.get("output") != str(output):
            raise ProtocolError("Malformed workspace export receipt")
        return Path(output)

    async def vectors(self, *, after: str | None = None, limit: int = 50) -> RunVectorsPage:
        """Read one ordered page of the vector record.

        Args:
            after: Opaque entry cursor, or None for the first page.
            limit: Number of entries, from 1 through 100.

        Returns:
            Entries and the next cursor, if any.

        Raises:
            ValueError: If limit is outside 1 through 100.
        """
        if type(limit) is not int or not 1 <= limit <= 100:
            raise ValueError("limit must be from 1 through 100")
        await self._client._ready()
        arguments = ["vectors", self.id, *_part_arguments(self.part_id), "--limit", str(limit)]
        if after is not None:
            arguments.extend(["--after", after])
        return _vectors(
            await self._client._native().json([*arguments, *self._client._route_arguments()])
        )

    async def vector(self, id: str) -> RunVector:
        """Read a vector entry with its complete content.

        Args:
            id: Opaque entry identity.

        Returns:
            The durable entry.
        """
        await self._client._ready()
        return _vector(
            await self._client._native().json(
                [
                    "vectors",
                    "show",
                    self.id,
                    id,
                    *_part_arguments(self.part_id),
                    *self._client._route_arguments(),
                ]
            )
        )

    async def force_stop(self) -> RunResult:
        """Force-stop this run and wait for its durable terminal result.

        Returns:
            The terminal result. A stop before graph completion normally reports force_stopped.
            Stopping during the postmortem preserves the recorded graph result.

        Raises:
            InvalidRequestError: If a selected part has been superseded.
            RunNotFoundError: If the target no longer retains this run.
            TargetError: If mutation or observation fails.
            ProtocolError: If native output is malformed.
        """
        status = await self._client._force_stop(self.id, self.part_id)
        if status.result is not None:
            return status.result
        return await self.wait()

    async def discard_workspace(self) -> bool:
        """Delete this run's retained workspace or local recovery-lineage checkpoints.

        Local runs keep their checkout, ledger, logs and delivery recovery state. Running or
        resuming lineage members refuse deletion; an uncontinued suspension must be
        force-stopped first, and an interrupted restore must be completed. Restarting a local
        failed run through resume() still uses the current checkout.

        Returns:
            Whether retained workspace or checkpoint data was deleted.

        Raises:
            InvalidRequestError: If the workspace cannot be discarded in its current state.
            RunNotFoundError: If the target no longer retains this run.
            TargetError: If the operation fails.
            ProtocolError: If native output is malformed.
        """
        return await self._client._discard_workspace(self.id, self.part_id)


def _part_arguments(part_id: str | None) -> list[str]:
    return ["--part", part_id] if part_id is not None else []


def _file_scope(scope: str | None, run_id: str | None) -> list[str]:
    if scope is not None and run_id is not None:
        raise InvalidRequestError("scope and run_id cannot be combined")
    if run_id is not None:
        return ["--run", run_id]
    return ["--scope", scope] if scope is not None else []


def _submission_key() -> str:
    return f"python-{uuid.uuid4().hex}"


def _overrides(options: _SubmitOptions, allowed: Mapping[str, object]) -> _SubmitOptions:
    unknown = options.keys() - allowed.keys()
    if unknown:
        raise TypeError(f"unexpected keyword argument: {sorted(unknown)[0]}")
    return options


def _exact_submission(request: RunRequest, overrides: _SubmitOptions) -> _Submission:
    if any(
        value is not None
        for value in (
            overrides.get("title"),
            overrides.get("preset"),
            overrides.get("runtime"),
            overrides.get("cwd"),
            overrides.get("worktree"),
            overrides.get("worktree_base"),
            overrides.get("repository"),
            overrides.get("source_connection"),
            overrides.get("branch"),
            overrides.get("revision"),
            overrides.get("submission_key"),
            overrides.get("workspace"),
            overrides.get("workspace_placement"),
            overrides.get("workspace_seeds"),
            overrides.get("copy_workspace"),
        )
    ):
        raise TypeError("RunRequest cannot be combined with string-submission overrides")
    return _Submission(
        title=request.title,
        graph=request.graph,
        initial_input=request.initial_input,
        runtime=request.runtime,
        cwd=request.cwd,
        worktree=request.worktree,
        worktree_base=request.worktree_base,
        repository=request.repository,
        source_connection=request.source_connection,
        branch=request.branch,
        revision=request.revision,
        workspace=request.workspace,
        workspace_placement=request.workspace_placement,
        workspace_seeds=request.workspace_seeds,
        copy_workspace=request.copy_workspace,
        submission_key=(
            request.submission_key if request.submission_key is not None else _submission_key()
        ),
    )


def _write_json(path: Path, value: JsonValue) -> Path:
    path.write_text(json.dumps(value), encoding="utf-8")
    return path


def _ambient_secrets(environment: Mapping[str, str]) -> tuple[str, ...]:
    markers = ("KEY", "TOKEN", "SECRET", "PASSWORD")
    return tuple(
        value
        for name, value in environment.items()
        if any(marker in name.upper() for marker in markers)
    )
