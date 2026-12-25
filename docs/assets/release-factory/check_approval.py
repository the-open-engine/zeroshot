#!/usr/bin/env python3
"""Deterministic gate checking whether release owner approval was granted."""

import json
import sys


def main() -> None:
    payload = json.load(sys.stdin)
    status = (payload.get("approvalStatus") or "").strip().lower()
    ready = "no" if status == "revise" else "yes"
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
