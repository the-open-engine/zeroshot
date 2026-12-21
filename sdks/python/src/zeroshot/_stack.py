"""Durable hosted stack handle and observation lifecycle."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator
from contextlib import aclosing
from typing import TYPE_CHECKING

from .errors import ProtocolError
from .stack_errors import StackWaitTimeout
from .stacks import StackStatus

if TYPE_CHECKING:
    from .client import Client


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
