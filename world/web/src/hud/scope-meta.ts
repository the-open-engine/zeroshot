/** Pure row metadata formatting, sorting, and stable identity helpers for the settlement scope switcher. */
import { factoryLabel } from '../factory-types.js';
import { type TownId, factoryById } from '../repository-bindings.js';
import type { Factory } from '../factory-types';
import { isActive } from '../selectors';
import { settlementIdentity } from '../settlement-identity';
import type { AppState } from '../world-types';

export { settlementIdentity };

export function scopeRowMeta(_state: AppState, f: Factory): [string, string] {
  if (f.error) return ['error', 'bad'];
  const commits = f.settlement?.totalCommits ?? 0;
  return [commits ? commits.toLocaleString() + (commits === 1 ? ' commit' : ' commits') : '', ''];
}

function rowPriority(state: AppState, f: Factory | undefined): number {
  if (!f) return 4;
  if (isActive(state, f)) return 0;
  if (f.error || f.stalled || f.lastRunFailed) return 1;
  if (f.paused) return 2;
  return 3;
}

export function sortScopeTowns(state: AppState, indices: TownId[]): TownId[] {
  return [...indices].sort((a, b) => {
    const fa = factoryById(state.factories, a);
    const fb = factoryById(state.factories, b);
    const diff = rowPriority(state, fa) - rowPriority(state, fb);
    if (diff !== 0) return diff;
    return factoryLabel(fa).localeCompare(factoryLabel(fb), undefined, { sensitivity: 'base' });
  });
}

export function compactPath(path: string | undefined): string {
  if (!path) return '';
  return path.replace(/^\/(?:Users|home)\/[^/]+/, '~');
}
