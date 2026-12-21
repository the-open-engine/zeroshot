/** Pure static-layout cache: where every town, its plots and the forest stand, shared by every snapshot and replay. */
import { compareTownIds, townIdOf, type TownId, factoryById } from '../repository-bindings.js';
import type { AppState, FreeRepo, LayoutCache, StaticSlot } from '../world-types.js';
import type { Bounds } from '../camera.js';
import { folderPlots, type Factory, type Relation } from '../factory-types.js';
import type { MapBounds, Position } from './types.js';
import { expeditionSites } from '../expedition-sites';
import { growBox } from '../agent-seats.js';
import { placeDistrictPlots } from './compound.js';
import { highwayBearings } from './roads.js';
import { endpointTownId, roadIdOf } from '../road-relations.js';
import { placeSettlementCells } from '../town-placement.js';
import { hash2, townApexZ, townCoreR, townMaturity, vnoise } from '../math.js';
import { computeDepths, isRepo, isVisible } from '../selectors.js';
interface LayoutInputs { factories: Factory[]; projectTowns: TownId[]; metaTowns: TownId[]; visRels: Relation[]; freeRepos: FreeRepo[] }
export function createLayoutCache(): LayoutCache {
  return { current: null, seats: new Map() };
}
// The immutable tree is shared by every snapshot of this revision. Serializing
// every lot, history and subtree on each layout lookup dwarfs the actual map.
const treeKeys = new WeakMap<object, number>();
let nextTreeKey = 0;
const folderKeys = new WeakMap<NonNullable<Factory['folders']>, string>();
function folderLayoutKey(f: Factory) {
  if (f.layoutTree) {
    if (!treeKeys.has(f.layoutTree)) treeKeys.set(f.layoutTree, ++nextTreeKey);
    return [f.layoutDefinition?.id, treeKeys.get(f.layoutTree)].join('/');
  }
  const folders = folderPlots(f);
  let key = folderKeys.get(folders);
  if (key === undefined) {
    key = JSON.stringify(folders.map(fl => [fl.name, fl.loc, fl.files, fl.stack, fl.sharedPlot, fl.children?.map(c => [c.path, c.loc, c.files]) || null, ...(fl.layout ? [fl.layout] : [])]));
    folderKeys.set(folders, key);
  }
  return key;
}

function layoutCacheKey(opts: LayoutInputs) {
  const { factories, projectTowns, metaTowns, visRels, freeRepos } = opts;
  return JSON.stringify([
    projectTowns.map(townId => {
      const f = factoryById(factories, townId);
      return [townId, f.factory, f.settlement?.totalLoc || 0, folderLayoutKey(f), isRepo(f)];
    }), metaTowns, visRels.map(roadIdOf), freeRepos.map(r => r.name),
  ]);
}

function generateRawTrees(bounds: MapBounds) {
  const rawTrees = [];
  const midX = (bounds.minX + bounds.maxX) / 2, midY = (bounds.minY + bounds.maxY) / 2;
  const radiusX = (bounds.maxX - bounds.minX) / 2 + 8, radiusY = (bounds.maxY - bounds.minY) / 2 + 8;
  for (let tx = Math.floor(bounds.minX) - 7; tx <= Math.ceil(bounds.maxX) + 7; tx++) {
    for (let ty = Math.floor(bounds.minY) - 7; ty <= Math.ceil(bounds.maxY) + 7; ty++) {
      const n = vnoise(tx * 0.24 + 5.1, ty * 0.24 - 2.7);
      const r = hash2(tx + 9.3, ty + 2.1);
      const edge = Math.hypot((tx - midX) / radiusX, (ty - midY) / radiusY);
      const density = Math.min(1, Math.max(0, (1.17 - edge) * 4 + n - 0.5));
      if (r > (0.025 + n * n * 0.38) * density) continue;
      const x = tx + (hash2(tx + 37, ty) - 0.5) * 0.84;
      const y = ty + (hash2(tx, ty + 73) - 0.5) * 0.84;
      rawTrees.push(Object.assign([x, y, r > 0.11 ? 1 : 0], { seedId: `grid:${tx},${ty}` }));
    }
  }
  return rawTrees;
}

/** How far past its buildings' radius a folder's plot reaches. */
export const PLOT_PAD = 0.8;
/** A town's hall and core at `maturity`: the box every town, live or replayed, laid out or sketched, grows from. */
export function townCoreBounds(cx: number, cy: number, maturity: number): Bounds & { topZ: number } {
  const half = Math.max(3.2, townCoreR(maturity) + 1.2);
  return { x1: cx - half, y1: cy - half, x2: cx + half, y2: cy + half, topZ: Math.max(84, townApexZ(maturity) + 46) };
}
function buildStaticSlot(f: Factory, townId: TownId, center: Position, highways: number[]) {
  const cx = center.x;
  const cy = center.y;
  const liveMat = townMaturity(f.settlement?.totalLoc || 0);
  const liveCoreR = townCoreR(liveMat);
  const folders = folderPlots(f);
  const sites = placeDistrictPlots({
    cx, cy, rawFolders: folders.filter(fl => fl.sharedPlot === undefined), seedName: String(townId),
    maturity: liveMat, highways,
  });
  let nextSite = 0;
  // Keep the physical site's idx for placement and styling across renames.
  const allSlots = folders.map(fl => ({ ...sites[fl.sharedPlot ?? nextSite++], fl }));
  const liveBounds = townCoreBounds(cx, cy, liveMat);
  for (const sl of sites) growBox(liveBounds, sl.x, sl.y, sl.maxR + PLOT_PAD);
  return { cx, cy, liveMat, liveCoreR, allSlots, siteCount: sites.length, liveBounds, highways };
}

export function expandBounds(box: MapBounds, b: Bounds) {
  box.minX = Math.min(box.minX, b.x1); box.maxX = Math.max(box.maxX, b.x2);
  box.minY = Math.min(box.minY, b.y1); box.maxY = Math.max(box.maxY, b.y2);
  if (b.topZ) box.topZ = Math.max(box.topZ, b.topZ);
}
/**
 * Room per regional cell, sized for the largest configured target. Maturity is rounded up to quarter steps, so a
 * repository growing or shrinking a little, or an auto-discovered one coming or going, keeps every town in place.
 */
function worldCellStep(factories: Factory[], projectTowns: TownId[]) {
  const maxMat = projectTowns.reduce((mx, townId) => {
    const f = factoryById(factories, townId);
    return f.auto ? mx : Math.max(mx, townMaturity(f.settlement?.totalLoc || 0));
  }, 0);
  const extraCell = Math.max(0, Math.ceil(maxMat * 4) / 4 - 1.05) * 17;
  return { x: 39 + extraCell, y: 35 + extraCell * 0.9 };
}
export function getStaticWorldLayout(cacheBox: LayoutCache | null, opts: LayoutInputs) {
  opts = { ...opts, projectTowns: [...opts.projectTowns].sort() };
  const { factories, projectTowns, visRels, freeRepos } = opts;
  const key = layoutCacheKey(opts);
  if (cacheBox?.current?.key === key) {
    // Backfilled dates and activity update labels without regenerating terrain.
    for (const [townId, slot] of cacheBox.current.slotsByTown) {
      const plots = folderPlots(factoryById(factories, townId));
      slot.allSlots.forEach((district, i) => { district.fl = plots[i]; });
    }
    return cacheBox.current;
  }
  const cellStep = worldCellStep(factories, projectTowns);
  const layout = placeSettlementCells(projectTowns, visRels, factories);
  const slotsByTown = new Map<TownId, StaticSlot>();
  const baseBounds = { minX: -10, maxX: 12, minY: -10, maxY: 12, topZ: 90 };
  // Stateless: every town sits where its cell says, so a reload, a restart and a long-open tab draw the same map.
  // Town centres first, so each town can keep its highways' ways in clear before its quarters are placed.
  const centers = new Map<TownId, Position>();
  projectTowns.forEach((townId, gridSlot) => {
    const cell = layout.cells.get(townId) || { gx: gridSlot, gy: 0 };
    centers.set(townId, { x: cell.gx * cellStep.x + (cell.gy % 2 ? 4.2 : 0), y: cell.gy * cellStep.y });
  });
  const bearings = highwayBearings(factories, centers, visRels, layout.roads);
  for (const townId of projectTowns) {
    const slot = buildStaticSlot(factoryById(factories, townId), townId, centers.get(townId)!, bearings.get(townId) ?? []);
    expandBounds(baseBounds, slot.liveBounds);
    slotsByTown.set(townId, slot);
  }
  const treeBounds = freeRepos.length ? { ...baseBounds, maxX: baseBounds.maxX + 18 } : baseBounds;
  const built = { key, cellX: cellStep.x, cellY: cellStep.y, layout, slotsByTown, rawTrees: generateRawTrees(treeBounds), baseBounds };
  if (cacheBox) cacheBox.current = built;
  return built;
}
export function worldScope(state: AppState, cache: LayoutCache | null) {
  const factories = state.factories;
  const depths = computeDepths(factories);
  const allProjectTowns: TownId[] = [];
  const projectTowns: TownId[] = [];
  const metaTowns: TownId[] = [];
  factories.forEach(f => {
    const townId = townIdOf(f);
    if (depths.get(townId) === 0) allProjectTowns.push(townId);
    if (isVisible(state, f)) (depths.get(townId) === 0 ? projectTowns : metaTowns).push(townId);
  });
  allProjectTowns.sort();
  projectTowns.sort();
  metaTowns.sort((a, b) => depths.get(a)! - depths.get(b)! || compareTownIds(a, b));
  const visible = new Set(projectTowns);
  const visRels = (state.relations || []).filter(r => visible.has(endpointTownId(factories, r, 'from')) && visible.has(endpointTownId(factories, r, 'to')));
  // Visibility changes the camera and the drawn villages, while the complete
  // repository graph anchors each village at the same spot.
  const sites = expeditionSites(state);
  const stLayout = getStaticWorldLayout(cache, { factories, projectTowns: allProjectTowns, metaTowns, visRels: state.relations || [], freeRepos: sites.map(s => s.repo) });
  return { stLayout, sites, depths, allProjectTowns, projectTowns, metaTowns, visRels };
}
export type Scope = ReturnType<typeof worldScope>;
// Switching back should reuse each layout's own plots and street routes.
const dependencyCaches = new WeakMap<LayoutCache, LayoutCache>();
export function cacheForLayout(state: AppState, base: LayoutCache | null) {
  if (!base || state.releaseReplay || state.villageLayout !== 'dependencies') return base;
  let cache = dependencyCaches.get(base);
  if (!cache) {
    cache = createLayoutCache();
    dependencyCaches.set(base, cache);
  }
  return cache;
}
