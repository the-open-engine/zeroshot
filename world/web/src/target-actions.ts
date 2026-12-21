/** Target catalog, visibility toggles, suggestions, and folder-browse controller. */
import { type TownId, factoryById } from './repository-bindings.js';
import type { Factory } from './factory-types';
import type { BrowseFolderResult, RepoSuggestion } from './target-types';
import type { WorldTransport } from './types';
import type { AppState } from './world-types';
import { settlementTargetKey } from './target-visibility';

function commonRepoParent(state: AppState): string | undefined {
  for (const f of state.factories || []) {
    if (!f?.repoRoot) continue;
    const idx = Math.max(f.repoRoot.lastIndexOf('/'), f.repoRoot.lastIndexOf('\\'));
    if (idx > 0) return f.repoRoot.slice(0, idx);
  }
  return undefined;
}

function applyServerSets(state: AppState, res: { targets?: string[]; hidden?: string[] }) {
  if (Array.isArray(res.targets)) state.configuredTargets = new Set(res.targets);
  if (Array.isArray(res.hidden)) state.hiddenTargets = new Set(res.hidden);
}

function applyLocalVisibility(state: AppState, f: Factory, key: string, visible: boolean) {
  if (visible) {
    if (f.repoRoot) state.hiddenTargets.delete(f.repoRoot);
    state.hiddenTargets.delete(f.factory);
    if (f.auto) state.shownAutoTargets.add(key);
    return;
  }
  state.hiddenTargets.add(key);
  if (f.repoRoot) state.shownAutoTargets.delete(f.repoRoot);
  state.shownAutoTargets.delete(f.factory);
}

async function addPath(
  state: AppState,
  transport: WorldTransport,
  rawPath: string,
  onChanged: () => void,
) {
  if (!transport.addTarget) {
    return { ok: false, error: 'Adding repositories is unavailable in this view.' };
  }
  try {
    const res = await transport.addTarget(rawPath);
    applyServerSets(state, res);
    if (res.path) state.shownAutoTargets.add(res.path);
    onChanged();
    return { ok: true, name: res.name, path: res.path };
  } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : 'Could not add repository' };
  }
}

async function toggleVisibility(
  state: AppState,
  transport: WorldTransport,
  townId: TownId,
  visible: boolean,
  onChanged: () => void,
) {
  const f = factoryById(state.factories, townId);
  const key = settlementTargetKey(f);
  if (!f || !key) return;
  applyLocalVisibility(state, f, key, visible);
  onChanged();
  if (!state.targetsEditable || !transport.setTargetVisibility) return;
  try {
    const res = await transport.setTargetVisibility(key, visible, Boolean(visible && f.auto));
    applyServerSets(state, res);
    onChanged();
  } catch { /* Optimistic state already applied; next status refresh reconciles. */ }
}

async function removeConfigured(
  state: AppState,
  transport: WorldTransport,
  townId: TownId,
  onChanged: () => void,
) {
  const key = settlementTargetKey(factoryById(state.factories, townId));
  if (!key) return;
  state.hiddenTargets.add(key);
  state.configuredTargets.delete(key);
  onChanged();
  if (!state.targetsEditable || !transport.removeTarget) return;
  try {
    const res = await transport.removeTarget(key, true);
    applyServerSets(state, res);
    onChanged();
  } catch { /* Next snapshot reconciles. */ }
}

async function clearHidden(
  state: AppState,
  transport: WorldTransport,
  onChanged: () => void,
) {
  state.hiddenTargets.clear();
  onChanged();
  if (!state.targetsEditable || !transport.clearHiddenTargets) return;
  try {
    const res = await transport.clearHiddenTargets();
    applyServerSets(state, res);
    onChanged();
  } catch { /* Next snapshot reconciles. */ }
}

async function browseFolder(state: AppState, transport: WorldTransport): Promise<BrowseFolderResult> {
  if (!transport.browseTargetFolder) return { error: 'Folder picker is unavailable in this view.' };
  try {
    return await transport.browseTargetFolder(commonRepoParent(state));
  } catch (err) {
    return { error: err instanceof Error ? err.message : 'Could not open folder picker' };
  }
}

export function createTargetActions(
  state: AppState,
  transport: WorldTransport,
  onChanged: () => void,
) {
  let catalogLoaded = false;

  async function loadCatalog(force = false) {
    if (!transport.fetchTargets || !transport.capabilities.localActions || (catalogLoaded && !force)) return;
    try {
      const cat = await transport.fetchTargets();
      catalogLoaded = true;
      state.targetsEditable = Boolean(cat.editable);
      state.canBrowseTargets = Boolean(cat.canBrowse);
      state.configuredTargets = new Set(cat.targets || []);
      if (cat.editable) state.hiddenTargets = new Set(cat.hidden || []);
      onChanged();
    } catch { /* Older servers or read-only embeds omit /api/targets. */ }
  }

  async function suggestTargets(query: string): Promise<RepoSuggestion[]> {
    if (!transport.suggestTargets) return [];
    try { return await transport.suggestTargets(query); }
    catch { return []; }
  }

  return {
    loadCatalog,
    suggestTargets,
    setSettlementVisible: (townId: TownId, visible: boolean) => toggleVisibility(state, transport, townId, visible, onChanged),
    addTargetPath: (rawPath: string) => addPath(state, transport, rawPath, onChanged),
    removeTarget: (townId: TownId) => removeConfigured(state, transport, townId, onChanged),
    clearHiddenTargets: () => clearHidden(state, transport, onChanged),
    browseTargetFolder: () => browseFolder(state, transport),
  };
}

export type TargetActions = ReturnType<typeof createTargetActions>;
