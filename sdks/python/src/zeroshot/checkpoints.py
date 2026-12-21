"""Run-scoped checkpoint inventory exposed by the native recovery adapter."""

from dataclasses import dataclass
from itertools import pairwise

from ._projection import _mapping, _positive_javascript_safe_integer, _string
from .errors import ProtocolError


@dataclass(frozen=True, slots=True, kw_only=True)
class Checkpoint:
    """A surviving entry checkpoint; IDs are opaque and never reused.

    Args:
        id: Stable checkpoint identity.
        sequence: Increasing sequence in its inventory.
        node: Entry node or atomic group.
        map_indices: Mapped occurrence.
        loop_iterations: Enclosing loop iterations.
        created_at: Recording time in Unix milliseconds.
    """

    id: str
    sequence: int
    node: str
    map_indices: tuple[int, ...]
    loop_iterations: tuple[int, ...]
    created_at: int


@dataclass(frozen=True, slots=True, kw_only=True)
class CheckpointsPage:
    """One ordered page; v1 inventories retain their legacy per-part meaning.

    Args:
        run_id: Logical public run ID.
        checkpoints: Retained checkpoints in increasing sequence order.
        next_after: Cursor for the next page, if any.
    """

    run_id: str
    checkpoints: tuple[Checkpoint, ...]
    next_after: str | None


def _indices(value: object) -> tuple[int, ...]:
    if not isinstance(value, list) or any(
        type(index) is not int or not 0 <= index <= 9_007_199_254_740_991 for index in value
    ):
        raise ProtocolError("Malformed checkpoint occurrence")
    return tuple(value)


def _checkpoints(value: object) -> CheckpointsPage:
    root = _mapping(value, "checkpoints")
    entries = root.get("checkpoints")
    if not isinstance(entries, list) or len(entries) > 100:
        raise ProtocolError("Malformed checkpoint page")
    result = []
    for entry in entries:
        row = _mapping(entry, "checkpoint")
        result.append(
            Checkpoint(
                id=_string(row, "checkpointId", "checkpoint"),
                sequence=_positive_javascript_safe_integer(row, "sequence", "checkpoint"),
                node=_string(row, "node", "checkpoint"),
                map_indices=_indices(row.get("mapIndices")),
                loop_iterations=_indices(row.get("loopIterations")),
                created_at=_positive_javascript_safe_integer(row, "createdAt", "checkpoint"),
            )
        )
    if any(a.sequence >= b.sequence for a, b in pairwise(result)):
        raise ProtocolError("Checkpoint page is not ordered")
    after = root.get("nextAfter")
    if after is not None and (not isinstance(after, str) or not result or after != result[-1].id):
        raise ProtocolError("Malformed checkpoint continuation")
    return CheckpointsPage(
        run_id=_string(root, "runId", "checkpoints"),
        checkpoints=tuple(result),
        next_after=after,
    )
