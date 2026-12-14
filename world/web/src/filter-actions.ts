/** Shared user filter and display transitions and persistence for every UI entry point. */
import { dependenciesUnavailable, type LayoutChoice } from './village-layouts/controls';
import type { LightingMode } from './lighting/mood';
import type { LabelMode } from './ui-types';
import type { AppState } from './world-types';
import type { PrefStore } from './store';

const LABEL_CYCLE: readonly LabelMode[] = ['minimal', 'all', 'off'];

export function resolvedLabelMode(state: Pick<AppState, 'labelMode' | 'showAllLabels'>): LabelMode {
  if (state.labelMode) return state.labelMode;
  return state.showAllLabels ? 'all' : 'minimal';
}

export function createFilterActions(
  state: AppState,
  prefs: PrefStore,
  changed: (layoutChanged?: boolean) => void,
  onDisplayChanged?: () => void,
) {
  function activity(live: boolean, recent: boolean) {
    state.onlyActive = live; state.onlyWorked24h = recent;
    prefs.writeBool('zf.onlyActive', live); prefs.writeBool('zf.onlyWorked24h', recent);
    changed();
  }
  function setFactories(enabled: boolean) {
    if (state.onlyFactories === enabled) return;
    state.onlyFactories = enabled; prefs.writeBool('zf.onlyFactories', enabled); changed();
  }
  function clear() {
    state.onlyActive = false; state.onlyWorked24h = false; state.onlyFactories = false;
    for (const key of ['zf.onlyActive', 'zf.onlyWorked24h', 'zf.onlyFactories']) prefs.writeBool(key, false);
    changed();
  }
  function setLabelMode(mode: LabelMode) {
    if (resolvedLabelMode(state) === mode) return;
    state.labelMode = mode;
    state.showAllLabels = mode === 'all';
    prefs.writeString('zf.labelMode', mode);
    prefs.writeBool('zf.showAllLabels', mode === 'all');
    (onDisplayChanged || changed)();
  }
  function toggleLabels() {
    const cur = resolvedLabelMode(state);
    setLabelMode(LABEL_CYCLE[(LABEL_CYCLE.indexOf(cur) + 1) % LABEL_CYCLE.length]);
  }
  function setVillageLayout(mode: LayoutChoice) {
    if ((state.villageLayout ?? 'folders') === mode || (mode === 'dependencies' && dependenciesUnavailable(state))) return;
    state.villageLayout = mode;
    prefs.writeString('zf.villageLayout', mode);
    if (state.inspect?.townId) state.focusTownId = state.inspect.townId;
    changed(true);
  }
  function setLightingMode(mode: LightingMode) {
    if ((state.lightingMode ?? 'day') === mode) return;
    state.lightingMode = mode;
    prefs.writeString('zf.lightingMode', mode);
    (onDisplayChanged || changed)();
  }
  function setTooltips(enabled: boolean) {
    if ((state.showTooltips !== false) === enabled) return;
    state.showTooltips = enabled;
    prefs.writeBool('zf.showTooltips', enabled);
    (onDisplayChanged || changed)();
  }
  return {
    setFactories, clear, setVillageLayout, setLightingMode, setLabelMode, toggleLabels, setTooltips,
    toggleTooltips: () => setTooltips(state.showTooltips === false),
    toggleFactories: () => setFactories(!state.onlyFactories),
    toggleActive: () => activity(!state.onlyActive, false),
    toggleWorked24h: () => activity(false, !state.onlyWorked24h),
  };
}
export type FilterActions = ReturnType<typeof createFilterActions>;
