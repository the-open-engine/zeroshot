"""Targets, graphs, and runtimes accepted by the Zeroshot Python SDK."""

from __future__ import annotations

from collections.abc import Mapping
from copy import deepcopy
from dataclasses import dataclass, field
from os import PathLike
from typing import Literal, TypeAlias

from .values import JsonValue


@dataclass(frozen=True, slots=True)
class LocalTarget:
    """Execute against the local Zeroshot controller.

    Args:
        workspace: Default working folder, used in place. None captures the current folder when
            the client opens; per-run cwd is relative to this folder.
        state_dir: Optional native controller state directory. Reuse it to observe local runs from
            later client instances; None uses the native package-owned default.
        controller: Local launch policy. On Windows, contained permits non-breakaway caller Jobs;
            their native policy governs host closure, promising neither termination nor survival.
            Explicit force_stop still cleans up descendants. Linux/macOS behavior is unchanged.
    """

    workspace: str | PathLike[str] | None = None
    state_dir: str | PathLike[str] | None = field(default=None, kw_only=True)
    controller: Literal["detached", "contained"] = field(default="detached", kw_only=True)

    def __post_init__(self) -> None:
        if self.controller not in ("detached", "contained"):
            raise ValueError("controller must be detached or contained")


@dataclass(frozen=True, slots=True)
class DirectTarget:
    """Connect to an unauthenticated Zeroshot target, including the Docker image.

    Args:
        origin: Target HTTP(S) origin. Native validation permits plain HTTP only on loopback.
        workspace: Git worktree used to select source and report dirty state. None captures the
            current directory when the client opens.
    """

    origin: str
    workspace: str | PathLike[str] | None = field(default=None, kw_only=True)


@dataclass(frozen=True, slots=True)
class HostedTarget:
    """Use a named direct or hosted target already configured through the CLI.

    Args:
        name: Exact local target name from ``Client.list_targets()`` or
            ``zeroshot target list``. The SDK reuses that target's stored origin and login.
    """

    name: str


Target: TypeAlias = LocalTarget | DirectTarget | HostedTarget


@dataclass(frozen=True, slots=True)
class Preset:
    """Select an executable-owned built-in graph template.

    Args:
        name: Exact name returned by Client.list_presets().
        delivery: Native delivery selector. None uses the executable-owned template default.
        pull_request_feedback: Whether pull-request feedback is considered or ignored for
            pull_request and merge delivery.
    """

    name: str
    delivery: str | None = field(default=None, kw_only=True)
    pull_request_feedback: str = field(default="consider", kw_only=True)


@dataclass(frozen=True, slots=True)
class _OpaqueDocument:
    document: Mapping[str, JsonValue]

    def __post_init__(self) -> None:
        object.__setattr__(self, "document", deepcopy(dict(self.document)))

    def to_dict(self) -> dict[str, JsonValue]:
        return deepcopy(dict(self.document))


@dataclass(frozen=True, slots=True)
class GraphSpec(_OpaqueDocument):
    """Opaque custom GraphSpec passed unchanged to Zeroshot.

    Args:
        document: JSON-compatible GraphSpec mapping. Python performs no semantic validation.
    """

    @classmethod
    def from_dict(cls, value: Mapping[str, JsonValue]) -> GraphSpec:
        """Construct an opaque GraphSpec without validating or traversing it."""
        return cls(value)

    def to_dict(self) -> dict[str, JsonValue]:
        """Return a defensive mutable copy suitable for native JSON encoding."""
        return _OpaqueDocument.to_dict(self)


@dataclass(frozen=True, slots=True, kw_only=True)
class UniformRuntime:
    """Apply one agent runtime to every executable graph node.

    Args:
        harness: Harness identifier enabled by the selected host.
        provider: Native provider name.
        model: Native model identifier.
        effort: Optional native reasoning effort.
        context_window: Optional caller-declared model context window. None keeps the provider's
            own default.
        max_tokens: Optional caller-declared model output limit. None keeps the provider's own
            default.
        size: Target size ID. None uses the environment size or the target default.
        max_concurrency: Optional run-wide owned execution limit. None uses the native default 64.
        workspace_checkpoints: Whether to capture workspace snapshots. Defaults to enabled.
            Named targets require advertised checkpoint opt-out support for False.
        session_scope: execution opens a fresh session for each execution; node_instance reuses a
            live session when that graph node instance runs again.
        connections: Connection keys mapped to the exact environment field names their agent nodes
            need. None selects the executable-owned provider defaults; an empty mapping declares no
            connections.
        mcp: Server keys mapped to exact tool names or "*" for all current and future tools.
        harness_config: Optional secret-free native args/options for each agent binding.
        active_memory: Optional native repository/graph recall and collection controls.
        global_agents: Optional native built-in global-agent settings, including postmortem.
    """

    harness: str
    provider: str
    model: str
    effort: str | None = None
    context_window: int | None = None
    max_tokens: int | None = None
    size: str | None = None
    workspace_checkpoints: bool = True
    session_scope: str = "execution"
    connections: Mapping[str, tuple[str, ...]] | None = None
    mcp: Mapping[str, tuple[str, ...] | Literal["*"]] | None = None
    active_memory: Mapping[str, JsonValue] | None = None
    global_agents: Mapping[str, JsonValue] | None = None
    harness_config: Mapping[str, JsonValue] | None = None
    max_concurrency: int | None = None

    def to_dict(self) -> dict[str, JsonValue]:
        """Encode the declarative uniform runtime consumed and validated by Zeroshot."""
        value: dict[str, JsonValue] = {
            "provider": self.provider,
            "model": self.model,
            "sessionScope": self.session_scope,
        }
        value["harness"] = self.harness
        if self.size is not None:
            value["size"] = self.size
        if self.max_concurrency is not None:
            value["maxConcurrency"] = self.max_concurrency
        if not self.workspace_checkpoints:
            value["workspaceCheckpoints"] = False
        if self.effort is not None:
            value["effort"] = self.effort
        if self.context_window is not None:
            value["contextWindow"] = self.context_window
        if self.max_tokens is not None:
            value["maxTokens"] = self.max_tokens
        if self.connections is not None:
            value["connections"] = {
                key: list(environment) for key, environment in self.connections.items()
            }
        if self.mcp is not None:
            value["mcp"] = {
                key: tools if isinstance(tools, str) else list[JsonValue](tools)
                for key, tools in self.mcp.items()
            }
        if self.harness_config is not None:
            value["harnessConfig"] = deepcopy(dict(self.harness_config))
        if self.active_memory is not None:
            value["activeMemory"] = deepcopy(dict(self.active_memory))
        if self.global_agents is not None:
            value["globalAgents"] = deepcopy(dict(self.global_agents))
        return value


@dataclass(frozen=True, slots=True)
class RuntimePlan(_OpaqueDocument):
    """Opaque native RuntimePlan passed unchanged to Zeroshot.

    Args:
        document: JSON-compatible RuntimePlan mapping. Python performs no semantic validation.
    """

    @classmethod
    def from_dict(cls, value: Mapping[str, JsonValue]) -> RuntimePlan:
        """Construct an opaque RuntimePlan without validating graph bindings."""
        return cls(value)

    def to_dict(self) -> dict[str, JsonValue]:
        """Return a defensive mutable copy suitable for native JSON encoding."""
        return _OpaqueDocument.to_dict(self)
