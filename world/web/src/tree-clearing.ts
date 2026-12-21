/** Clear trees from settlements and roads, bucketing obstacles on a grid so each tree only checks its neighbours. */
import { type TownId } from './repository-bindings.js';
import type { Compound, LayoutCache, StaticLayout, WorldTree } from './world-types';
import { GroundSpace } from './ground-space';
import type { Circle, Position } from './layout/types.js';
import { distPtSeg, hash2, townRx, townWallR, vnoise } from './math.js';
import { isRepo } from './selectors.js';
import { clearingFraction, clearingRadiusAt } from './settlement-clearing.js';
import type { SettlementClearing } from './settlement-clearing.js';
import { landElevation } from './world-coast.js';
import type { WorldCoast } from './world-coast.js';

const CELL = 4;
const ROAD_GAP = 0.85;

interface Obstacles { circles: Circle[]; segs: number[][] }

function cellKey(i: number, j: number) {
  return (i + 32768) * 65536 + (j + 32768);
}

function cover(grid: Map<number, Obstacles>, box: number[], add: (cell: Obstacles) => void) {
  const x0 = Math.floor(box[0] / CELL), y0 = Math.floor(box[1] / CELL);
  const x1 = Math.floor(box[2] / CELL), y1 = Math.floor(box[3] / CELL);
  for (let i = x0; i <= x1; i++) {
    for (let j = y0; j <= y1; j++) {
      const key = cellKey(i, j);
      let cell = grid.get(key);
      if (!cell) { cell = { circles: [], segs: [] }; grid.set(key, cell); }
      add(cell);
    }
  }
}

function obstacleGrid(circles: Circle[], segs: number[][]) {
  const grid = new Map<number, Obstacles>();
  for (let i = 0; i < circles.length; i++) {
    const c = circles[i];
    cover(grid, [c.x - c.r, c.y - c.r, c.x + c.r, c.y + c.r], cell => cell.circles.push(c));
  }
  for (let i = 0; i < segs.length; i++) {
    const s = segs[i];
    const box = [Math.min(s[0], s[2]) - ROAD_GAP, Math.min(s[1], s[3]) - ROAD_GAP, Math.max(s[0], s[2]) + ROAD_GAP, Math.max(s[1], s[3]) + ROAD_GAP];
    cover(grid, box, cell => cell.segs.push(s));
  }
  return grid;
}

export function vegetationClearing(circles: Circle[], segs: number[][]) {
  const grid = obstacleGrid(circles, segs);
  return (wx: number, wy: number) => {
    const near = grid.get(cellKey(Math.floor(wx / CELL), Math.floor(wy / CELL)));
    if (!near) return true;
    const cs = near.circles;
    for (let i = 0; i < cs.length; i++) {
      const dx = wx - cs[i].x, dy = wy - cs[i].y;
      if (dx * dx + dy * dy < cs[i].r * cs[i].r) return false;
    }
    const ss = near.segs;
    for (let i = 0; i < ss.length; i++) if (distPtSeg(wx, wy, ss[i]) < ROAD_GAP) return false;
    return true;
  };
}

export function clearTrees<T extends number[]>(trees: T[], circles: Circle[], segs: number[][]) {
  const clear = vegetationClearing(circles, segs);
  return trees.filter(([x, y]) => clear(x + 0.5, y + 0.5));
}

/** Smooth town square radius in isometric screen pixels so roads merge into a proportional plaza. */
export function townPlazaPx(m: number, isFactory: boolean) {
  const rx = townRx(m);
  if (isFactory || m >= 0.42) {
    return 64 * (rx + (isFactory ? 1.1 : 0.95) + Math.min(0.6, Math.max(0, m - 0.42) * 0.5));
  }
  if (m >= 0.24) {
    const t = (m - 0.24) / 0.18;
    return 64 * (rx + 0.62 + t * 0.33);
  }
  return 48 * (rx + 0.32);
}

function plazaClearRadius(c: Compound) {
  if (!c.snap.founded) return 1.2;
  const plazaPx = townPlazaPx(c.maturity, !isRepo(c.f));
  const wr = townWallR(c.maturity);
  const wallOuterPx = c.maturity >= 1.35 && wr > 0 ? 64 * (wr + 0.85) : 0;
  return Math.max(plazaPx, wallOuterPx) / (32 * Math.SQRT2) + 0.42;
}

interface TreeEnv {
  clearings: SettlementClearing[];
  coast: WorldCoast | null;
  clear: (wx: number, wy: number) => boolean;
  details: GroundSpace;
}

const BORDER_BANDS = [
  { offset: 0.95, baseProb: 0.22, groveWeight: 0.95 },
  { offset: 2.15, baseProb: 0.16, groveWeight: 0.85 },
  { offset: 3.45, baseProb: 0.09, groveWeight: 0.65 },
];

function minClearingFrac(clearings: SettlementClearing[], wx: number, wy: number) {
  let best = Infinity;
  for (const clearing of clearings) {
    const frac = clearingFraction(clearing, wx, wy);
    if (frac < best) best = frac;
  }
  return best;
}

function onDryLand(coast: WorldCoast | null, wx: number, wy: number) {
  return !coast || landElevation(coast, wx, wy) >= 2.2;
}

// The coastline is shared across replay dates. Only buildings and streets can displace these trees.
const inland = new WeakMap<StaticLayout, { coast: WorldCoast; trees: WorldTree[] }>();
function dryTrees(layout: StaticLayout, coast: WorldCoast | null) {
  if (!coast) return layout.rawTrees;
  const previous = inland.get(layout);
  if (previous?.coast === coast) return previous.trees;
  const trees = layout.rawTrees.filter(([x, y]) => onDryLand(coast, x + 0.5, y + 0.5));
  inland.set(layout, { coast, trees });
  return trees;
}

function keepRawTree(x: number, y: number, env: TreeEnv) {
  const wx = x + 0.5, wy = y + 0.5;
  if (!env.clear(wx, wy)) return false;
  if (env.details.circles.length && !env.details.clear({ x: wx, y: wy }, 0.32)) return false;
  const frac = minClearingFrac(env.clearings, wx, wy);
  if (frac < 0.92) return false;
  return frac >= 1.03 || hash2(x * 3.1 + 1.7, y * 3.1 - 2.3) <= 0.32;
}

function canPlaceBorderTree(wx: number, wy: number, env: TreeEnv, treeSpace: GroundSpace) {
  if (!onDryLand(env.coast, wx, wy)) return false;
  if (minClearingFrac(env.clearings, wx, wy) < 1.03) return false;
  if (!env.clear(wx, wy)) return false;
  if (env.details.circles.length && !env.details.clear({ x: wx, y: wy }, 0.36)) return false;
  return treeSpace.clear({ x: wx, y: wy }, 0.38);
}

function woodlandBandCount(maturity: number) {
  if (maturity < 0.12) return 0;
  if (maturity < 0.24) return 1;
  return maturity < 0.45 ? 2 : 3;
}

function addBandWoodland(
  clearing: SettlementClearing,
  band: { offset: number; baseProb: number; groveWeight: number; density: number },
  env: TreeEnv,
  treeSpace: GroundSpace,
  out: WorldTree[],
) {
  const steps = Math.max(24, Math.round((Math.PI * 2 * (clearing.maxR + band.offset)) / 1.45));
  const stepAng = (Math.PI * 2) / steps;
  for (let i = 0; i < steps; i++) {
    const jitterA = (hash2(i * 1.7 + clearing.cx, band.offset * 7.3 + clearing.cy) - 0.5) * stepAng * 0.72;
    const jitterR = (hash2(i * 2.3 - clearing.cy, band.offset * 11.1 + clearing.cx) - 0.5) * 0.85;
    const ang = i * stepAng + jitterA;
    const dist = clearingRadiusAt(clearing, ang) + band.offset + jitterR;
    const wx = clearing.cx + Math.cos(ang) * dist;
    const wy = clearing.cy + Math.sin(ang) * dist;
    const grove = vnoise(wx * 0.21 + 3.4, wy * 0.21 - 4.1);
    const roll = hash2(Math.round(wx * 10) + 17.3, Math.round(wy * 10) - 9.1);
    if (roll > (band.baseProb + grove * grove * band.groveWeight) * band.density) continue;
    if (!canPlaceBorderTree(wx, wy, env, treeSpace)) continue;
    treeSpace.add({ x: wx, y: wy, r: 0.38 });
    const variant = hash2(Math.round(wx * 13) - 5.2, Math.round(wy * 13) + 8.7) > 0.42 ? 1 : 0;
    const seedId = `[${clearing.cx},${clearing.cy},${band.offset},${i * 1.7}]`;
    out.push(Object.assign([wx - 0.5, wy - 0.5, variant], { seedId, town: clearing.town }));
  }
}

interface SettledTreesEntry {
  coast: WorldCoast | null;
  layout: StaticLayout;
  key: string;
  trees: WorldTree[];
  flora: Map<TownId, Compound['wildFlora']>;
  rubble: Map<TownId, Compound['rubble']>;
}

const liveTreesCache = new WeakMap<LayoutCache, SettledTreesEntry>();
const replayTreesCache = new WeakMap<LayoutCache, SettledTreesEntry>();

function mixNum(h: number, v: number) {
  return Math.imul(h ^ (Math.round(v * 1000) | 0), 0x9e3779b1) | 0;
}

function treesKey(list: Compound[], ground: GroundSpace, streets: number[][]) {
  let h1 = 2166136261 | 0, h2 = 0x811c9dc5 | 0;
  let head = `${list.length}:${ground.circles.length}:${streets.length}`;
  for (let i = 0; i < list.length; i++) {
    const c = list[i];
    head += `|${c.townId}:${c.clearing?.maxR ?? -1}:${c.maturity}:${c.wildFlora.length}:${c.rubble.length}`;
  }
  const circles = ground.circles;
  for (let i = 0; i < circles.length; i++) {
    const p = circles[i];
    h1 = mixNum(mixNum(mixNum(h1, p.x), p.y), p.r);
    h2 = (h2 + Math.imul(h1 ^ (h1 >>> 13), 0x85ebca6b)) | 0;
  }
  for (let i = 0; i < streets.length; i++) {
    const s = streets[i];
    h1 = mixNum(mixNum(mixNum(mixNum(h1, s[0]), s[1]), s[2]), s[3]);
    h2 = (h2 ^ Math.imul(h1 ^ (h1 >>> 16), 0xc2b2ae35)) | 0;
  }
  return `${head}#${h1}:${h2}`;
}

function reuseSettledTrees(list: Compound[], prev: SettledTreesEntry) {
  for (let i = 0; i < list.length; i++) {
    const c = list[i];
    c.wildFlora = prev.flora.get(c.townId) ?? c.wildFlora;
    c.rubble = prev.rubble.get(c.townId) ?? c.rubble;
  }
  return prev.trees;
}

function filterRuinDetails(list: Compound[], clear: (wx: number, wy: number) => boolean) {
  const details = new GroundSpace();
  const keep = (p: Position, r: number) => {
    if (!clear(p.x, p.y) || !details.clear(p, r)) return false;
    details.add({ x: p.x, y: p.y, r });
    return true;
  };
  const flora = new Map<TownId, Compound['wildFlora']>();
  const rubble = new Map<TownId, Compound['rubble']>();
  for (const c of list) {
    c.wildFlora = c.wildFlora.filter(p => keep(p, p.scale * 0.32));
    c.rubble = c.rubble.filter(p => keep(p, p.s));
    flora.set(c.townId, c.wildFlora);
    rubble.set(c.townId, c.rubble);
  }
  return { details, flora, rubble };
}

function collectWorldTrees(layout: StaticLayout, env: TreeEnv) {
  const treeSpace = new GroundSpace();
  const trees: WorldTree[] = [];
  for (const tree of dryTrees(layout, env.coast)) {
    if (!keepRawTree(tree[0], tree[1], env)) continue;
    treeSpace.add({ x: tree[0] + 0.5, y: tree[1] + 0.5, r: 0.42 });
    trees.push(tree);
  }
  for (const clearing of env.clearings) {
    const bands = woodlandBandCount(clearing.maturity);
    const density = Math.min(1, 0.5 + clearing.maturity * 0.75);
    for (let b = 0; b < bands; b++) addBandWoodland(clearing, { ...BORDER_BANDS[b], density }, env, treeSpace, trees);
  }
  return trees;
}

function settledTreesCache(cache: LayoutCache | null, live: boolean) {
  if (!cache) return null;
  return live ? liveTreesCache : replayTreesCache;
}

function cacheMatches(prev: SettledTreesEntry | undefined, coast: WorldCoast | null, layout: StaticLayout, key: string) {
  return Boolean(prev && prev.coast === coast && prev.layout === layout && prev.key === key);
}

/** Project each date's vegetation onto the same dry land used by the map and minimap. */
export function settleTrees(
  compounds: Map<TownId, Compound>,
  layout: StaticLayout,
  ground: GroundSpace,
  streets: number[][],
  opts: { coast: WorldCoast | null; cache?: LayoutCache | null; live?: boolean },
) {
  const { coast, cache = null, live = true } = opts;
  const list = [...compounds.values()];
  const store = settledTreesCache(cache, live);
  const key = store ? treesKey(list, ground, streets) : '';
  const prev = store?.get(cache!);
  if (cacheMatches(prev, coast, layout, key)) return reuseSettledTrees(list, prev!);
  const clearings = list.map(c => c.clearing).filter((c): c is SettlementClearing => Boolean(c));
  const circles = ground.circles.map(c => ({ ...c, r: c.r + 0.32 }));
  for (const c of list) circles.push({ x: c.cx, y: c.cy, r: plazaClearRadius(c) });
  const clear = vegetationClearing(circles, streets);
  const { details, flora, rubble } = filterRuinDetails(list, clear);
  const trees = collectWorldTrees(layout, { clearings, coast, clear, details });
  store?.set(cache!, { coast, layout, key, trees, flora, rubble });
  return trees;
}
