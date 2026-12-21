/** Settlement visibility rules: explicit hiding plus collapsing idle auto-discovered repos. */
import { type TownId, townIdOf } from './repository-bindings.js';
import type { Factory } from './factory-types.js';
import type { AppState } from './world-types.js';

type VisibilityState = Pick<
  AppState,
  'capabilities' | 'factories' | 'onlyWorked24h' | 'hiddenTargets' | 'shownAutoTargets'
>;

export function settlementTargetKey(f: Pick<Factory, 'factory' | 'kind' | 'repoRoot'> | undefined): string {
  if (!f) return '';
  if (f.kind === 'repo' && f.repoRoot) return f.repoRoot;
  return f.repoRoot || f.factory;
}

export function settlementMatchesSet(set: Set<string>, f: Pick<Factory, 'factory' | 'repoRoot'> | undefined): boolean {
  if (!f || !set.size) return false;
  if (f.repoRoot && set.has(f.repoRoot)) return true;
  return Boolean(f.factory && set.has(f.factory));
}

export function isSettlementHidden(
  state: Pick<AppState, 'hiddenTargets'>,
  f: Pick<Factory, 'factory' | 'repoRoot'> | undefined,
): boolean {
  return settlementMatchesSet(state.hiddenTargets, f);
}

export function isShownAuto(
  state: Pick<AppState, 'shownAutoTargets'>,
  f: Pick<Factory, 'factory' | 'repoRoot'> | undefined,
): boolean {
  return settlementMatchesSet(state.shownAutoTargets, f);
}

export function shouldCollapseDiscovered(
  state: VisibilityState,
  isActiveFn: (s: AppState, f: Factory) => boolean,
): boolean {
  if (!state.capabilities.localActions || state.onlyWorked24h) return false;
  return (state.factories || []).some((item) => {
    if (!item || item.error || isSettlementHidden(state, item)) return false;
    return !item.auto || isShownAuto(state, item) || isActiveFn(state as AppState, item);
  });
}

export function isCollapsedDiscovered(
  state: AppState,
  f: Factory | undefined,
  isActiveFn: (s: AppState, f: Factory) => boolean,
): boolean {
  if (!f || !f.auto || isSettlementHidden(state, f) || isShownAuto(state, f)) return false;
  if (isActiveFn(state, f)) return false;
  return shouldCollapseDiscovered(state, isActiveFn);
}

export function isExcludedFromMap(
  state: AppState,
  f: Factory | undefined,
  isActiveFn: (s: AppState, f: Factory) => boolean,
): boolean {
  return isSettlementHidden(state, f) || isCollapsedDiscovered(state, f, isActiveFn);
}

export function excludedTownIds(
  state: AppState,
  isActiveFn: (s: AppState, f: Factory) => boolean,
): { discovered: TownId[]; hidden: TownId[] } {
  const discovered: TownId[] = [];
  const hidden: TownId[] = [];
  (state.factories || []).forEach((f) => {
    const townId = townIdOf(f);
    if (!f) return;
    if (isSettlementHidden(state, f)) hidden.push(townId);
    else if (isCollapsedDiscovered(state, f, isActiveFn)) discovered.push(townId);
  });
  return { discovered, hidden };
}
