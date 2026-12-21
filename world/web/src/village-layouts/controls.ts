/** User-facing layout choices and availability, evaluated only on HUD updates. */
import type { AppState } from '../world-types';
import { townIdOf } from '../repository-bindings';
import { isMeta, isVisible } from '../selectors';

export const LAYOUT_OPTIONS = [
  { value: 'folders', label: 'Folders' },
  { value: 'dependencies', label: 'Dependencies' },
] as const;
export type LayoutChoice = typeof LAYOUT_OPTIONS[number]['value'];
export const parseVillageLayout = (raw: string): LayoutChoice => raw === 'dependencies' ? raw : 'folders';

export function dependenciesUnavailable(state: AppState): string | undefined {
  if (!state.capabilities.village) return 'Dependencies are unavailable from this map source.';
  if (state.releaseReplay) return 'Dependencies are unavailable in last release replay.';
  const towns = state.factories.filter(f => isVisible(state, f) && !isMeta(f));
  if (!towns.length) return 'No towns are visible on the map.';
  const reasons = towns.map(f => state.villageLayoutErrors?.get(townIdOf(f)));
  return reasons.every(Boolean) ? [...new Set(reasons)].join(' · ') : undefined;
}

export function layoutProgress(state: AppState) {
  if (state.villageLayout !== 'dependencies' || state.releaseReplay || !state.capabilities.village) return;
  const towns = state.factories.filter(f => isVisible(state, f) && !isMeta(f));
  const ready = towns.filter(f => state.villageTrees?.get(townIdOf(f))?.grouping === 'dependencies').length;
  const failed = towns.filter(f => state.villageLayoutErrors?.has(townIdOf(f))).length;
  if (ready + failed < towns.length) return `Loading dependencies · ${ready} of ${towns.length} ready`;
  if (failed) return `${failed} ${failed === 1 ? 'repo uses' : 'repos use'} folders because dependency data is unavailable.`;
}
