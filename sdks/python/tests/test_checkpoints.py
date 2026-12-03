from __future__ import annotations

import pytest

from zeroshot import ProtocolError
from zeroshot.checkpoints import _checkpoints


def row(sequence: int, identity: str = "C1") -> dict[str, object]:
    return {
        "checkpointId": identity,
        "sequence": sequence,
        "node": "work",
        "mapIndices": [],
        "loopIterations": [1],
        "createdAt": 1000,
    }


def test_run_scoped_page_retains_stable_ids_and_noncontiguous_sequences() -> None:
    page = _checkpoints({"runId": "R", "checkpoints": [row(1), row(4, "C4")], "nextAfter": "C4"})
    assert page.run_id == "R"
    assert [entry.id for entry in page.checkpoints] == ["C1", "C4"]
    assert page.next_after == "C4"


@pytest.mark.parametrize(
    "rows,after", [([row(4), row(1, "C4")], None), ([row(1)], "removed"), ([], "C1"), ([row(1)], 1)]
)
def test_rejects_ambiguous_inventory(rows: list[object], after: object) -> None:
    with pytest.raises(ProtocolError):
        _checkpoints({"runId": "R", "checkpoints": rows, "nextAfter": after})
