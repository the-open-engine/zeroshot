"""Immutable credential-free source provenance models."""

from dataclasses import dataclass
from typing import Literal


@dataclass(frozen=True, slots=True, kw_only=True)
class DeliveryStatus:
    """Last confirmed Git publication or review observation for an exact revision.

    Args:
        repository: Repository identifier used by the delivery adapter.
        head_branch: Published branch.
        head_revision: Exact Git revision observed on that branch.
        state: Publication or review state at the time of observation.
        observed_at: Unix epoch milliseconds when delivery observed these facts.
        provider: Source provider identifier when known.
        pull_request_id: Forge review identifier, including a GitLab merge request ID.
        url: Canonical review URL when available.
        checks: Delivery gate result. Pending can include policy waits.
        merge_queue: Confirmed queue membership, or None when unknown or unsupported.
    """

    repository: str
    head_branch: str
    head_revision: str
    state: Literal["pushed", "open", "conflict", "closed", "merged"]
    observed_at: int
    provider: str | None = None
    pull_request_id: str | None = None
    url: str | None = None
    checks: Literal["not_required", "pending", "passed", "failed"] | None = None
    merge_queue: Literal["queued", "inactive"] | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class SourceForgeIdentity:
    """Repository identity owned by one source-code adapter.

    Args:
        provider: Opaque registered source provider identifier.
        repository: Opaque repository identity interpreted by that provider.
    """

    provider: str
    repository: str


@dataclass(frozen=True, slots=True, kw_only=True)
class ResolvedGitRemote:
    """Credential-free Git transport metadata.

    Args:
        url: Authored HTTPS or SSH remote locator, with its original path and username.
        forge: Optional canonical identity for PR and merge operations.
        connection: Optional named connection authorized only for Git source transport.
    """

    url: str
    forge: SourceForgeIdentity | None = None
    connection: str | None = None


@dataclass(frozen=True, slots=True, kw_only=True)
class ResolvedSource:
    """Immutable committed Git source snapshot.

    Args:
        repository: Native repository identity.
        branch: Selected source branch.
        revision: Exact forty- or sixty-four-character Git object ID.
        remote: Generic transport metadata; None preserves a legacy GitHub source.
    """

    repository: str
    branch: str
    revision: str
    remote: ResolvedGitRemote | None = None
