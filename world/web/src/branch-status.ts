import type { PullRequest, BranchStatus } from './generated/snapshot';
export type { PullRequest, BranchStatus } from './generated/snapshot';

export function branchCaption(value: BranchStatus) {
  return [value.branch, value.worktree ? 'worktree' : '', value.dirty ? 'modified' : '',
    value.unpushed ? `${value.ahead || 0} unpushed` : value.upstreamKnown === false ? 'no upstream' : ''].filter(Boolean).join(' · ');
}
export function prCaption(pr: PullRequest, status?: string) {
  return `PR #${pr.number} · ${status === 'unavailable' ? 'Status unavailable' : pr.ci === 'unknown' ? 'No checks' : `CI ${pr.ci}`}`;
}
export function githubPrUrl(value?: string) {
  if (!value) return undefined;
  try {
    const url = new URL(value);
    return url.protocol === 'https:' && url.hostname === 'github.com' && !url.username && !url.password ? url.href : undefined;
  } catch { return undefined; }
}

/** Links to non-GitHub hosts (CI providers, artifact stores) accept plain web addresses without credentials. */
export function safeWebUrl(value?: string) {
  if (!value) return undefined;
  try {
    const url = new URL(value);
    return (url.protocol === 'https:' || url.protocol === 'http:') && !url.username && !url.password ? url.href : undefined;
  } catch { return undefined; }
}

export function firstPr(value?: BranchStatus & { prUrl?: string }) {
  return value?.prUrl || value?.pullRequests?.[0]?.url;
}
