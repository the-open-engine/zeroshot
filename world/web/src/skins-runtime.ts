/** SSOT visual theme runtime: on-demand artwork loading, skin switching, CSS tokens, and HudStore sync. */
import { PALETTES, TONE } from './constants.js';
import type { HudStore } from './hud/hud-store';
import { builtinSkins, userSkinEntries } from './skin-catalog';
import { applySkinCss, normalizeSkinId, pickInitialSkinId, resolveSkin, validateSkin } from './skin-contract.js';
import type { ResolvedSkin } from './skin-types.js';
import worldSkin from './skins/world';
import { browserStorage } from './store';
import type { SkinCatalogItem } from './types.js';
import type { SkinActions } from './ui-types.js';
import type { AppState } from './world-types.js';

const BASE_WORLD_TOKENS = worldSkin.tokens;

function persistSkinSelection(skinId: string) {
  try { window.localStorage.setItem('zs.skin', skinId); } catch {}
  try {
    const url = new URL(window.location.href);
    if (skinId === 'world') url.searchParams.delete('skin');
    else url.searchParams.set('skin', skinId);
    window.history.replaceState(null, '', url.pathname + url.search + url.hash);
  } catch {}
}

async function loadOneSkin(item: SkinCatalogItem, loadedSkins: Map<string, ResolvedSkin>, actions: SkinActions) {
  const builtin = builtinSkins.find((s) => s.id === item.id);
  const mod = builtin && 'load' in builtin ? await builtin.load() : await import(/* @vite-ignore */ item.url!);
  const raw = mod.default || mod;
  if (raw.id !== item.id || !validateSkin(raw).ok) return null;
  const resolved = resolveSkin(raw, BASE_WORLD_TOKENS, actions.baseHooks());
  item.name = resolved.name;
  item.tagline = resolved.tagline;
  loadedSkins.set(item.id, resolved);
  actions.onCatalogChanged?.();
  return resolved;
}

async function loadSkinModuleFromUrl(url: string, actions: SkinActions) {
  const mod = await import(/* @vite-ignore */ url);
  const raw = mod.default || mod;
  const valid = validateSkin(raw);
  if (!valid.ok) throw new Error(`Invalid custom skin: ${valid.errors.join(', ') || 'failed contract check'}`);
  return resolveSkin(raw, BASE_WORLD_TOKENS, actions.baseHooks());
}

/** Consumers receive display identity, never the mutable catalog or loader URLs. */
function skinChoices(catalog: SkinCatalogItem[], loaded: Map<string, ResolvedSkin>) {
  return catalog.map((item) => ({ id: item.id, name: loaded.get(item.id)?.name || item.name || item.id }));
}

function applySkinTokens(resolved: ResolvedSkin) {
  Object.assign(TONE, resolved.tokens.tone);
  PALETTES.roofs.splice(0, PALETTES.roofs.length, ...resolved.tokens.roofs);
  PALETTES.districtRoofs.splice(0, PALETTES.districtRoofs.length, ...resolved.tokens.districtRoofs);
}

export function createSkinRuntime(state: AppState, hud: HudStore, actions: SkinActions) {
  let activeSkin = resolveSkin(worldSkin, BASE_WORLD_TOKENS, actions.baseHooks());
  const loadedSkins = new Map<string, ResolvedSkin>([[worldSkin.id, activeSkin]]);
  const catalog: SkinCatalogItem[] = builtinSkins.map(({ id, name, tagline }) => ({
    id, name, tagline, builtin: true,
  }));
  let selectionVersion = 0;
  let requestedId: string = activeSkin.id;
  let cssApplied = false;
  let initialReady = true;
  let initialReadyPromise: Promise<void> = Promise.resolve();
  let pendingLoad: { id: string; promise: Promise<ResolvedSkin | null> } | null = null;

  function syncHud() {
    hud.skins = { catalog: [...catalog], loaded: loadedSkins, activeId: activeSkin.id };
    hud.notifySync();
  }

  function applyResolvedSkin(resolved: ResolvedSkin, persist = false) {
    document.documentElement.classList.add('skin-switching');
    activeSkin = resolved;
    state.activeSkin = resolved;
    cssApplied = true;
    initialReady = true;
    applySkinTokens(resolved);
    applySkinCss(document, resolved);
    void document.documentElement.offsetHeight;
    requestAnimationFrame(() => document.documentElement.classList.remove('skin-switching'));
    actions.clearTerrainCache();
    if (persist) persistSkinSelection(resolved.id);
    syncHud();
    actions.redraw();
  }

  async function selectSkin(rawId: string, persist = true) {
    const skinId = normalizeSkinId(rawId) || rawId;
    const entry = catalog.find((s) => s.id === skinId);
    if (!entry) return;
    if (cssApplied && activeSkin.id === skinId && requestedId === skinId) {
      if (persist) persistSkinSelection(skinId);
      return;
    }
    if (pendingLoad && pendingLoad.id === skinId && requestedId === skinId) {
      const resolved = await pendingLoad.promise;
      if (persist && resolved && activeSkin.id === skinId) persistSkinSelection(skinId);
      return;
    }
    const version = ++selectionVersion;
    requestedId = skinId;
    if (loadedSkins.has(skinId)) { applyResolvedSkin(loadedSkins.get(skinId)!, persist); return; }
    const load = loadOneSkin(entry, loadedSkins, actions);
    pendingLoad = { id: skinId, promise: load };
    try {
      const resolved = await load;
      if (resolved && selectionVersion === version) applyResolvedSkin(resolved, persist);
    } catch {
      // Keep the current theme when a module is unavailable. The next selection can retry.
    } finally {
      if (pendingLoad?.promise === load) pendingLoad = null;
      if (selectionVersion === version) requestedId = activeSkin.id;
    }
  }

  async function init() {
    const preferred = () => pickInitialSkinId(window.location.search, browserStorage(), catalog.map((s) => s.id));
    const initialId = preferred();
    const needsAsyncInitial = !loadedSkins.has(initialId) && catalog.some((s) => s.id === initialId);
    if (needsAsyncInitial) initialReady = false;
    const initial = selectSkin(initialId, false);
    const version = selectionVersion;
    if (needsAsyncInitial) {
      initialReadyPromise = initial.finally(() => {
        initialReady = true;
        if (!cssApplied) applyResolvedSkin(activeSkin, false);
      });
    }
    await initialReadyPromise;
    try {
      const { skins } = await actions.fetchSkins();
      catalog.push(...userSkinEntries(skins));
      actions.onCatalogChanged?.();
      syncHud();
      if (selectionVersion === version && activeSkin.id !== preferred()) await selectSkin(preferred(), false);
    } catch { /* Bundled skins stay available if the optional catalog is offline. */ }
  }

  async function loadSkinUrl(url: string) {
    const version = ++selectionVersion;
    const resolved = await loadSkinModuleFromUrl(url, actions);
    loadedSkins.set(resolved.id, resolved);
    if (selectionVersion === version) applyResolvedSkin(resolved, false);
    return resolved;
  }
  syncHud();
  return {
    init, selectSkin, loadSkinUrl,
    isInitialReady: () => initialReady,
    whenInitialReady: () => initialReadyPromise,
    cycleSkin() {
      if (catalog.length < 2) return;
      const idx = catalog.findIndex((s) => s.id === requestedId);
      void selectSkin(catalog[(idx + 1) % catalog.length].id, true);
    },
    getChoices: () => skinChoices(catalog, loadedSkins),
    getActiveSkin: () => activeSkin,
  };
}
