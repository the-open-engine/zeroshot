/** Topbar menu/filter state controller (rendered by React Topbar). */
import { factoryById } from './repository-bindings.js';
import type { HudStore } from './hud/hud-store';
import { isVisible } from './selectors.js';
import type { TopbarActions } from './ui-types.js';
import type { AppState } from './world-types.js';

export function createTopbar(state: AppState, hud: HudStore, actions: TopbarActions) {
  function closeMenus() {
    if (state.activePop === null) return;
    state.activePop = null;
    hud.notifySync();
  }

  function toggleMenu(which: string | null) {
    if (!which || state.activePop === which) {
      closeMenus();
      return;
    }
    state.activePop = which;
    hud.notifySync();
  }

  function showBar() {
    hud.notifyLive();
  }

  function pruneHiddenSelection() {
    if (state.focusTownId !== '' && !isVisible(state, factoryById(state.factories, state.focusTownId))) state.focusTownId = '';
    if (state.inspect && state.inspect.townId != null && state.inspect.townId !== '' && !isVisible(state, factoryById(state.factories, state.inspect.townId))) {
      actions.closeInspect();
    }
  }

  return {
    filters: actions.filters,
    closeMenus,
    toggleMenu,
    showBar,
    pruneHiddenSelection,
    updateNav: () => hud.notifyLive(),
    updateFilters: () => hud.notifyLive(),
    syncEmptyState: () => hud.notifyLive(),
  };
}
