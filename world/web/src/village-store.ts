import { reconcileLayoutSelection } from './village-layouts/selection';
import { prepareProjection } from './village-layouts/projection';
import { isVisible, isMeta } from './selectors';
import { villageLayouts, usesFolderSnapshot } from './village-layouts';
import { townIdOf } from './repository-bindings';
import type { AppState } from './world-types';
import { hasFileHistory, type LayoutTree } from './village-layouts/tree';
/** Lazy per-repo village cache bound to the single World Map render loop. */
import { type TownId } from './repository-bindings.js';
import type { WorldTransport } from './types.js';
import type { CompoundVillageFrame, VillageSnapshot, VillageTile, Ward } from './village-model.js';
import { findWardByPath } from './village-tree.js';
import { VillageStream, type VillageTarget } from './village-stream.js';

const MAX_REPOS = 24;

function streamKey(target: string | VillageTarget) {
  const t = typeof target === 'string' ? { factory: target } : target;
  const repository = t.repoRoot ? [t.repoId ?? '', t.repoRoot] : [t.repoId || t.factory];
  return JSON.stringify([repository, t.grouping ?? 'folders']);
}

function missingTiles(root: Ward, tiles: Map<number, VillageTile>) {
  const missing: number[] = [], pending = new Set([root.id]);
  for (const id of pending) {
    const tile = tiles.get(id);
    if (!tile) { missing.push(id); continue; }
    tile.wards.forEach(ward => pending.add(ward.id));
  }
  return missing;
}

/** The stream's atlas once every reachable tile has arrived and it carries file history; until then, ask for what it lacks. */
function readyAtlas(stream: VillageStream, root: Ward, grouping: string): LayoutTree | undefined {
  const missing = missingTiles(root, stream.tiles);
  if (missing.length) { stream.request(missing); return undefined; }
  // A head-only atlas would show every file from the first commit in a replay, so the town keeps folders until history arrives.
  if (!hasFileHistory(stream.tiles)) { stream.awaitHistory(); return undefined; }
  return { grouping, root, tiles: new Map(stream.tiles), version: stream.version };
}

function targetCompound(state: AppState, target: string | VillageTarget) {
  return state.world?.compounds.find(c => typeof target === 'string' ? c.f.factory === target
    : c.f.factory === target.factory && c.f.repoRoot === target.repoRoot);
}

export class VillageStore {
  private readonly streams = new Map<string, VillageStream>();
  private layoutStreams = new Set<string>();
  private pendingSelection?: string;
  frames = new Map<TownId, CompoundVillageFrame>();

  constructor(
    private transport: WorldTransport,
    private redraw: () => void,
  ) {}

  available() {
    return Boolean(this.transport.fetchVillage && this.transport.capabilities.village);
  }

  private streamOf(target: string | VillageTarget) {
    const stream = this.streams.get(streamKey(target));
    if (stream && typeof target !== 'string') stream.target.factory = target.factory;
    return stream;
  }

  snapshot(repo: string | VillageTarget, now: number, instant: boolean): VillageSnapshot | undefined {
    const stream = this.streamOf(repo);
    if (!stream?.root) return undefined;
    return {
      root: stream.root,
      tiles: stream.tiles,
      opacity: id => stream.opacity(id, now, instant),
    };
  }

  tileOf(repo: string | VillageTarget, id: number): VillageTile | undefined {
    const stream = this.streamOf(repo);
    if (!stream) return undefined;
    const tile = stream.tiles.get(id);
    if (!tile) stream.request([id]);
    return tile;
  }

  wardByPath(repo: string | VillageTarget, dirPath: string): { ward: Ward; tile?: VillageTile } | null | undefined {
    this.ensure(repo);
    const stream = this.streamOf(repo);
    if (!stream?.root) return undefined;
    const missing: number[] = [];
    const ward = findWardByPath(stream.root, stream.tiles, dirPath, missing, { exact: typeof repo !== 'string' && Boolean(repo.grouping && repo.grouping !== 'folders') });
    if (!ward) {
      stream.request(missing);
      return missing.length ? undefined : null;
    }
    return { ward, tile: this.tileOf(repo, ward.id) };
  }

  ensure(repo: string | VillageTarget) {
    if (!this.available()) return;
    const key = streamKey(repo);
    const stream = this.streamOf(repo);
    if (stream) {
      // Re-insert so the least recently shown village is evicted first; the
      // server rebuilds an evicted village from its whole history.
      this.streams.delete(key);
      this.streams.set(key, stream);
      if (!stream.root) void stream.refresh();
      return;
    }
    this.trimStreams(this.layoutStreams.has(key) ? MAX_REPOS : MAX_REPOS - 1);
    const created = new VillageStream(repo, this.transport.fetchVillage!.bind(this.transport), this.redraw);
    this.streams.set(key, created);
    void created.refresh();
  }

  /** Full atlases belong to the active world; only optional zoom streams use the LRU budget. */
  private trimStreams(limit = MAX_REPOS) {
    const optional = [...this.streams].filter(([key]) => !this.layoutStreams.has(key));
    for (const [key, stream] of optional.slice(0, Math.max(0, optional.length - limit))) {
      stream.dispose();
      this.streams.delete(key);
    }
  }

  requestTiles(repo: string | VillageTarget, ids: number[], paths: string[] = []) {
    if (!ids.length && !paths.length) return;
    this.streamOf(repo)?.request(ids, paths);
  }

  /** Whether this repository's loaded village is still the server's temporary head-only atlas. */
  isTemporaryHead(repo: string | VillageTarget) {
    const stream = this.streamOf(repo);
    if (!stream?.root) return false;
    if (stream.version?.includes('-head-')) return true;
    // Scan tiles directly (never caching false on a mutable stream.tiles map while tiles stream in).
    let hasLots = false;
    for (const tile of stream.tiles.values()) {
      for (const lot of tile.lots) {
        hasLots = true;
        if (lot.states.some(([at]) => at > 0 && at < 8_640_000_000_000_000)) return false;
      }
    }
    return hasLots;
  }

  /** Schedule a root refresh so the history-backed village atlas replaces the fast head-only one. */
  awaitHistory(repo: string | VillageTarget, delayMs?: number) {
    this.streamOf(repo)?.awaitHistory(delayMs);
  }

  private retainLayouts(state: AppState) {
    const warming = state.activePop === 'skin' && state.villageLayout === 'folders';
    const layout = villageLayouts[warming ? 'dependencies' : state.villageLayout ?? 'folders'];
    const active = !usesFolderSnapshot(layout) && this.available() && !state.releaseReplay;
    this.layoutStreams = new Set(active ? state.factories.map(f => streamKey({ ...f, grouping: layout.grouping })) : []);
    this.trimStreams();
    return active ? layout : undefined;
  }

  private updateLayoutErrors(state: AppState) {
    state.villageLayoutErrors = new Map();
    for (const f of state.factories) {
      const id = townIdOf(f), stream = this.streamOf({ ...f, grouping: 'dependencies' });
      if (stream?.error && !state.villageTrees?.has(id)) state.villageLayoutErrors.set(id, stream.error);
    }
  }

  /** Hydrate a complete tree outside frames, keeping the last complete revision until ready. */
  prepareLayouts(state: AppState) {
    const layout = this.retainLayouts(state);
    this.updateLayoutErrors(state);
    if (!layout) return false;
    state.villageTrees ??= new Map();
    let changed = false;
    for (const f of state.factories) {
      if (!isVisible(state, f) || isMeta(f)) continue;
      const target = { ...f, grouping: layout.grouping };
      this.ensure(target);
      const stream = this.streamOf(target);
      if (!stream?.root) continue;
      const townId = townIdOf(f);
      if (state.villageTrees.get(townId)?.version === stream.version && state.villageTrees.get(townId)?.grouping === layout.grouping) continue;
      const tree = readyAtlas(stream, stream.root, layout.grouping);
      if (!tree) continue;
      prepareProjection(tree, layout, f.factory);
      state.villageTrees.set(townId, tree);
      changed = true;
    }
    return changed && layout.id === state.villageLayout;
  }

  reconcileSelection(state: AppState, previous: AppState['world']) {
    this.pendingSelection = reconcileLayoutSelection(state, previous, (target, path) => this.viewWard(state, target, path), this.pendingSelection);
  }

  viewTile(state: AppState, target: string | VillageTarget, id: number) {
    const comp = targetCompound(state, target);
    return comp?.f.layoutView?.tiles.get(id) ?? this.tileOf(this.targetFor(state, target), id);
  }

  /** Undefined means still loading or unavailable; null proves the group is absent. */
  viewWard(state: AppState, target: string | VillageTarget, path: string) {
    if (state.releaseReplay) return undefined;
    const tree = targetCompound(state, target)?.f.layoutView;
    if (!tree) return this.wardByPath(this.targetFor(state, target), path);
    const ward = findWardByPath(tree.root, tree.tiles, path, [], { exact: true });
    return ward ? { ward, tile: tree.tiles.get(ward.id) } : null;
  }

  targetFor(state: AppState, target: string | VillageTarget) {
    const comp = targetCompound(state, target);
    return comp?.f.layoutTree ? { ...(typeof target === 'string' ? { factory: target } : target), grouping: comp.f.layoutDefinition!.grouping } : target;
  }

  refreshLoaded(force = false) {
    if (!this.available()) return;
    for (const stream of this.streams.values()) void stream.refresh(force);
  }

  dispose() {
    for (const stream of this.streams.values()) stream.dispose();
    this.streams.clear();
    this.layoutStreams.clear();
    this.frames.clear();
  }
}
