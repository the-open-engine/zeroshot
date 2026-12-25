#!/usr/bin/env python3
"""Deterministic gate checking whether release owner approval was granted."""

import json
import sys


def main() -> None:
    payload = json.load(sys.stdin)
    approval = payload.get("approval") or {}
    decision = approval.get("decision")
    ready = "no" if decision == "revise" else "yes"
    message = (
        "release owner requested revisions"
        if ready == "no"
        else "approval gate satisfied"
    )
    print(
        json.dumps(
            {
                "output": None,
                "signals": {"ready": ready},
                "diagnostic": {"message": message},
            }
        )
    )


if __name__ == "__main__":
    main()
