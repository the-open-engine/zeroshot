import type { LayoutTree, Lot, Tiles, Ward } from '../village-types';
export type { LayoutTree };
export { treeGrouping } from '../village-grouping';
import { baseName } from '../village-grouping';
import { tierAt } from '../village-tree';

export interface TreeGroup { ward: Ward; groups: TreeGroup[]; lots: Lot[] }
export interface LayoutDistrict { captionHeight?: number; definition: import('./index').VillageLayout; measure: 'loc' | 'importers'; group: TreeGroup; parents: Map<string, string>; lots: Lot[] }

// The server's Live marker for working-tree states, the largest Date.
const LIVE_MS = 8_640_000_000_000_000;
const overlays = new WeakMap<Tiles, boolean>();
export function hasLiveOverlay(tiles: Tiles) {
  let known = overlays.get(tiles);
  if (known === undefined) {
    known = [...tiles.values()].some(tile => tile.lots.some(lot => lot.states.at(-1)?.[0] === LIVE_MS));
    overlays.set(tiles, known);
  }
  return known;
}

const histories = new WeakMap<Tiles, boolean>();
/**
 * Whether an atlas carries file history. The server first publishes a head-only atlas that dates every file at 0
 * (or Live), so a replay would show every file from the first commit; the history replay replaces it.
 */
export function hasFileHistory(tiles: Tiles) {
  let known = histories.get(tiles);
  if (known === undefined) {
    known = [...tiles.values()].some(tile => tile.lots.some(lot => lot.states.some(([at]) => at > 0 && at < LIVE_MS)));
    histories.set(tiles, known);
  }
  return known;
}

const groupCache = new WeakMap<LayoutTree, TreeGroup>();
export function treeGroups(tree: LayoutTree): TreeGroup {
  const cached = groupCache.get(tree);
  if (cached) return cached;
  function visit(ward: Ward, seen: Set<number>): TreeGroup {
    const result: TreeGroup = { ward, groups: [], lots: [] };
    if (seen.has(ward.id)) return result;
    seen.add(ward.id);
    const tile = tree.tiles.get(ward.id);
    if (!tile) return result;
    result.lots.push(...tile.lots);
    for (const child of tile.wards) {
      const branch = visit(child, seen);
      if (!child.path || child.path === ward.path) {
        result.groups.push(...branch.groups); result.lots.push(...branch.lots);
      } else result.groups.push(branch);
    }
    return result;
  }
  const root = visit(tree.root, new Set());
  groupCache.set(tree, root);
  return root;
}

const contents = new WeakMap<TreeGroup, Lot[]>();
export function descendants(group: TreeGroup): Lot[] {
  const cached = contents.get(group);
  if (cached) return cached;
  const lots: Lot[] = [];
  const collect = (g: TreeGroup) => {
    for (let i = 0; i < g.lots.length; i++) lots.push(g.lots[i]);
    for (let i = 0; i < g.groups.length; i++) collect(g.groups[i]);
  };
  collect(group);
  contents.set(group, lots);
  return lots;
}

export function treeParents(root: TreeGroup) {
  const parents = new Map<string, string>();
  function visit(group: TreeGroup, parent: string) {
    parents.set(group.ward.path, parent);
    for (const lot of group.lots) if (lot.path !== group.ward.path) parents.set(lot.path, group.ward.path);
    for (const child of group.groups) visit(child, group.ward.path);
  }
  visit(root, '');
  return parents;
}

// History stores size tiers. Use midpoints of the bands in core's village/history.rs
// (12, 40, 100, 300, 900, 2400), and the lower bound of the open-ended top band.
const TIER_LOC = [6, 26, 70, 200, 600, 1650, 2400];

/** Binary search for the number of state entries `<= epoch` (gives both commit count and active tier). */
export function lotStateIndex(lot: Lot, epoch: number) {
  const states = lot.states;
  let lo = 0, hi = states.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (states[mid][0] <= epoch) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export function lotLocFromTier(lot: Lot, tier: number, epoch: number) {
  if (tier < 0) return 0;
  return epoch === Infinity ? lot.loc ?? TIER_LOC[tier] : TIER_LOC[tier] ?? TIER_LOC[TIER_LOC.length - 1];
}

export function lotLocAt(lot: Lot, epoch: number) {
  return lotLocFromTier(lot, tierAt(lot, epoch), epoch);
}

const headEstimates = new WeakMap<TreeGroup, number>();
/** The group's head size on the same tier scale as historical LOC, so a ratio compares like with like. */
export function headLocEstimate(group: TreeGroup) {
  let loc = headEstimates.get(group);
  if (loc === undefined) {
    loc = 0;
    for (const lot of descendants(group)) loc += lotLocFromTier(lot, lot.states.at(-1)?.[1] ?? -1, Number.MAX_VALUE);
    headEstimates.set(group, loc);
  }
  return loc;
}

const ownLots = new WeakMap<TreeGroup, Lot | null>();
function ownLotOf(group: TreeGroup) {
  let own = ownLots.get(group);
  if (own === undefined) {
    own = (group.ward.file ? group.lots.find(l => l.path === group.ward.file) : undefined) ?? null;
    ownLots.set(group, own);
  }
  return own;
}

interface WardWindow { from: number; until: number; ward: Ward }
const liveWards = new WeakMap<TreeGroup, Ward>();
const epochWards = new WeakMap<TreeGroup, WardWindow>();

export function groupPresent(group: TreeGroup, epoch: number) {
  if (epoch === Infinity) {
    const cached = liveWards.get(group);
    if (cached) return !!cached.spans?.length;
  } else {
    const cached = epochWards.get(group);
    if (cached && epoch >= cached.from && epoch < cached.until) return !!cached.ward.spans?.length;
  }
  const own = ownLotOf(group);
  if (own) return tierAt(own, epoch) >= 0;
  const lots = descendants(group);
  for (let i = 0; i < lots.length; i++) if (tierAt(lots[i], epoch) >= 0) return true;
  return false;
}

export function summarizeLots(lots: Lot[], epoch: number) {
  let alive = 0, loc = 0, commits = 0, from = -Infinity, until = Infinity;
  for (let i = 0; i < lots.length; i++) {
    const l = lots[i], states = l.states;
    const idx = lotStateIndex(l, epoch);
    commits += idx;
    if (idx > 0) {
      const prev = states[idx - 1][0];
      if (prev > from) from = prev;
      const tier = states[idx - 1][1];
      if (tier >= 0) { alive++; loc += lotLocFromTier(l, tier, epoch); }
    }
    if (idx < states.length && states[idx][0] < until) until = states[idx][0];
  }
  return { alive, loc, commits, from, until };
}

// A bundle's path names its first and last members at HEAD. A replay may
// predate either member. Only inspect the bounded set of direct children.
function bundleLabelAt(group: TreeGroup, epoch: number) {
  const labels: string[] = [];
  for (const lot of group.lots) if (tierAt(lot, epoch) >= 0) labels.push(lot.path);
  for (const child of group.groups) {
    const ward = wardAt(child, epoch);
    if (ward.spans?.length) labels.push(ward.bundleLabel ?? ward.path);
  }
  if (!labels.length) return undefined;
  labels.sort();
  const first = baseName(labels[0]), last = baseName(labels[labels.length - 1]);
  return first === last ? first : `${first} … ${last}`;
}

function cacheWard(group: TreeGroup, epoch: number, stats: { alive: number; loc: number; from: number; until: number }) {
  const own = ownLotOf(group);
  const present = own ? tierAt(own, epoch) >= 0 : stats.alive > 0;
  const ward: Ward = { ...group.ward, estimatedLoc: epoch !== Infinity, landmarks: group.lots, alive: stats.alive, loc: stats.loc, spans: present ? [[0, -1]] : [] };
  if (ward.bundleLabel && epoch !== Infinity && stats.alive < ward.count) {
    ward.bundleLabel = bundleLabelAt(group, epoch);
  }
  if (epoch === Infinity) liveWards.set(group, ward);
  else epochWards.set(group, { from: stats.from, until: stats.until, ward });
  return ward;
}

export function wardAt(group: TreeGroup, epoch: number): Ward {
  if (epoch === Infinity) {
    const cached = liveWards.get(group);
    if (cached) return cached;
  } else {
    const cached = epochWards.get(group);
    if (cached && epoch >= cached.from && epoch < cached.until) return cached.ward;
  }
  return cacheWard(group, epoch, summarizeLots(descendants(group), epoch));
}

interface TreeWindow { from: number; until: number; tree: LayoutTree }
const liveTrees = new WeakMap<LayoutTree, LayoutTree>();
const epochTrees = new WeakMap<LayoutTree, TreeWindow>();

export function treeAt(tree: LayoutTree, epoch: number): LayoutTree {
  if (epoch === Infinity) {
    const cached = liveTrees.get(tree);
    if (cached) return cached;
  } else {
    const cached = epochTrees.get(tree);
    if (cached && epoch >= cached.from && epoch < cached.until) return cached.tree;
  }
  const wards = new Map<number, Ward>();
  function visit(group: TreeGroup): { alive: number; loc: number; from: number; until: number } {
    let { alive, loc, from, until } = summarizeLots(group.lots, epoch);
    for (let i = 0; i < group.groups.length; i++) {
      const sub = visit(group.groups[i]);
      alive += sub.alive;
      loc += sub.loc;
      if (sub.from > from) from = sub.from;
      if (sub.until < until) until = sub.until;
    }
    const stats = { alive, loc, from, until };
    wards.set(group.ward.id, cacheWard(group, epoch, stats));
    return stats;
  }
  const summary = visit(treeGroups(tree));
  const tiles = new Map<number, import('../village-types').VillageTile>();
  for (const [id, tile] of tree.tiles) {
    tiles.set(id, {
      ...tile,
      wards: tile.wards.map(w => wards.get(w.id) ?? w),
      lots: tile.lots.map(l => ({ ...l, loc: lotLocAt(l, epoch) })),
    });
  }
  const result = { ...tree, root: wards.get(tree.root.id)!, tiles };
  if (epoch === Infinity) liveTrees.set(tree, result);
  else epochTrees.set(tree, { from: summary.from, until: summary.until, tree: result });
  return result;
}
