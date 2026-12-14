import { grouping, baseName } from './village-grouping.js';
/** Pure village tile-tree queries with recursive bucket traversal (no DOM or network deps). */
import type { Lot, Tiles, VillageTile, Ward } from './village-types.js';

const WRAPPER_DIRS = new Set(['src', 'lib', 'pkg', 'app', 'internal', 'crates', 'packages']);

export function isWrapperDirectory(path: string) {
  return WRAPPER_DIRS.has(path);
}

export function tierAt(lot: Lot, epoch: number) {
  let lo = 0;
  let hi = lot.states.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (lot.states[mid][0] <= epoch) lo = mid + 1;
    else hi = mid;
  }
  return lo ? lot.states[lo - 1][1] : -1;
}

export function wardPresentAt(ward: Ward, epoch: number) {
  if (!ward.spans) return (ward.alive ?? ward.count) > 0;
  if (!Number.isFinite(epoch)) return ward.spans.some(([, end]) => end < 0);
  return ward.spans.some(([start, end]) => start <= epoch && (end < 0 || epoch < end));
}

function isBucketWard(w: Ward, parentPath: string) {
  return !w.path || w.path === parentPath;
}

function enqueueBucket(
  w: Ward,
  getTile: (id: number) => VillageTile | undefined,
  state: { stack: VillageTile[]; seen: Set<number>; missing?: number[] },
) {
  if (state.seen.has(w.id)) return;
  state.seen.add(w.id);
  const sub = getTile(w.id);
  if (sub) state.stack.push(sub);
  else state.missing?.push(w.id);
}

function collectTileUnits(
  tile: VillageTile,
  parentPath: string,
  getTile: (id: number) => VillageTile | undefined,
  epoch: number,
  missing?: number[],
) {
  const wards: Ward[] = [];
  const lots: Lot[] = [];
  const state = { stack: [tile], seen: new Set<number>(), missing };
  while (state.stack.length) {
    const cur = state.stack.pop()!;
    for (const l of cur.lots) if (tierAt(l, epoch) >= 0) lots.push(l);
    for (const w of cur.wards) {
      if (!wardPresentAt(w, epoch)) continue;
      if (!isBucketWard(w, parentPath)) wards.push(w);
      else enqueueBucket(w, getTile, state);
    }
  }
  return { wards, lots };
}

function wardMatches(ward: Ward, path: string, exact: boolean) {
  return exact ? path === ward.path : grouping.contains(path, ward.path);
}
function wardCanContain(ward: Ward, path: string, exact: boolean) {
  return exact || grouping.contains(ward.path, path);
}

/** Wide directories can span several sibling tiles with the same directory path. */
export function findWardByPath(
  root: Ward | undefined,
  tiles: Tiles,
  path: string,
  missing: number[],
  time?: number | { epoch?: number; exact: boolean },
): Ward | undefined {
  const { epoch, exact } = typeof time === 'object' ? time : { epoch: time, exact: false };
  const stack = root ? [root] : [];
  const seen = new Set<number>();
  const pending: number[] = [];
  let fallback: Ward | undefined;
  while (stack.length) {
    const ward = stack.pop()!;
    if (wardMatches(ward, path, exact)) {
      if (epoch === undefined || wardPresentAt(ward, epoch)) return ward;
      fallback ??= ward;
      continue;
    }
    if (!wardCanContain(ward, path, exact)) continue;
    if (seen.has(ward.id)) continue;
    seen.add(ward.id);
    const tile = tiles.get(ward.id);
    if (tile) stack.push(...tile.wards);
    else pending.push(ward.id);
  }
  missing.push(...pending);
  return fallback;
}

type TileQueryArgs = Parameters<typeof collectTileUnits>;
export const tileNamedWards = (...args: TileQueryArgs) => collectTileUnits(...args).wards;
export const tileLiveLots = (...args: TileQueryArgs) => collectTileUnits(...args).lots;

export function unwrapDominantContainer(
  wards: Ward[],
  parent: Ward,
  tiles: Tiles,
  epoch: number,
  missing: number[],
) {
  if (wards.length > 3) return { wards, container: parent };
  const total = wards.reduce((n, w) => n + (w.alive ?? w.count), 0);
  const main = wards.find(w => {
    const base = baseName(w.path) || '';
    return isWrapperDirectory(base) && (w.alive ?? w.count) * 10 >= total * 7;
  });
  if (!main) return { wards, container: parent };
  const tile = tiles.get(main.id);
  if (!tile) { missing.push(main.id); return { wards, container: parent }; }
  const inner = collectTileUnits(tile, main.path, id => tiles.get(id), epoch, missing);
  if (inner.wards.length) {
    return { wards: [...wards.filter(w => w.id !== main.id), ...inner.wards], container: main };
  }
  if (wards.length === 1 && inner.lots.length) return { wards: [], container: main };
  return { wards, container: parent };
}
