/** Escaped map badges derived solely from the published snapshot. */
import { githubPrUrl, prCaption, type BranchStatus } from './branch-status';
import { esc } from './format';

const DEFAULT_BRANCH_RE = /^(main|master)$/i;

function prLinksHtml(value: BranchStatus) {
  return (value.pullRequests || []).slice(0, 2).map(pr => {
    const url = githubPrUrl(pr.url);
    const label = esc(prCaption(pr, value.prStatus));
    return url ? `<a class="pr-badge" href="${esc(url)}" target="_blank" rel="noopener noreferrer">${label}</a>` : label;
  }).join('');
}

function pillBranchName(value: BranchStatus) {
  const name = value.branch?.trim();
  if (!name) return '';
  if (!value.worktree && DEFAULT_BRANCH_RE.test(name)) return '';
  return name;
}

export function branchLabel(value: BranchStatus) {
  const name = pillBranchName(value);
  const prs = prLinksHtml(value);
  if (!name && !prs) return '';
  const caption = name ? `<span class="sub branch-caption">${esc(name)}</span>` : '';
  return `<span class="branch-label">${caption}${prs}</span>`;
}

export function settlementLabel(value: BranchStatus & { branches?: BranchStatus[] }) {
  const branches = (value.branches || [value]).filter(b => b.pullRequests?.length);
  if (!branches.length) return '';
  return branches.slice(0, 2).map(b => `<span class="branch-label">${prLinksHtml(b)}</span>`).join('');
}
