"""Launch an ordinary child from an authenticated hosted parent, then let its graph wait.

Run this inside the recipient parent's agent. The child sends its questions exclusively to that
parent. Use builtin.request.inbox@1 in a later parent node, or inspect its inbox directly.
"""

from __future__ import annotations

import argparse
import asyncio
import json
from pathlib import Path

from zeroshot import Client, GraphSpec, HostedTarget, RunRequest, RuntimePlan


async def main() -> None:
    """Submit a child and print its logical run ID without waiting for an answer."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", default="platform")
    parser.add_argument("--graph", type=Path, required=True)
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--submission-key", required=True)
    args = parser.parse_args()
    async with Client(target=HostedTarget(args.target)) as client:
        child = await client.submit(
            RunRequest(
                title="Private child",
                graph=GraphSpec.from_dict(json.loads(args.graph.read_text())),
                runtime=RuntimePlan.from_dict(json.loads(args.runtime.read_text())),
                initial_input=json.loads(args.input.read_text()),
                submission_key=args.submission_key,
                workspace=True,
                requests="invoker",
            )
        )
        print(child.id)


if __name__ == "__main__":
    asyncio.run(main())
