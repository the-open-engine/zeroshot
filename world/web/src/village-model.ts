import { factoryLabel } from './factory-types.js';
import { treeGrouping } from './village-layouts/tree';
import { baseName } from './village-grouping.js';
/** Real multi-building cluster identification & roof-cutaway interior model (zero DOM side effects). */
import type { Camera } from './camera.js';
import type { Building, District } from './layout/types.js';
import type { ViewRect } from './view-cull.js';
import type { Compound } from './world-types.js';
import { locWeight, townCoreR } from './math.js';
import { agentsForWard, compoundAgentFiles } from './village-agents.js';
import {
  activeFilesUnder, buildingBaseZ, buildingInnerFloor, populateInteriorRect,
  ROOM_OPEN_MIN_SCALE, ROOM_OPEN_PX, ROOM_OPEN_SPAN,
  type InteriorBuildEnv,
} from './village-interior.js';
import { pointInVillageView } from './village-pack.js';
import { findWardByPath, tierAt, tileLiveLots, tileNamedWards, unwrapDominantContainer, wardPresentAt } from './village-tree.js';
import type {
  CompoundVillageFrame, InteriorRoom, Lot, QuarterNode,
  QuarterOverflow, Tiles, VillagePage, VillageSnapshot, VillageTarget, VillageTile, Ward, XY,
} from './village-types.js';

export { tierAt, tileLiveLots, tileNamedWards, wardPresentAt };
export type {
  CompoundVillageFrame, Lot, QuarterNode,
  QuarterOverflow, Tiles, VillagePage, VillageSnapshot, VillageTarget, VillageTile, Ward, XY,
};

// A roof stays on until the building itself is large on screen, so zooming toward a town shows
// whole buildings and the cutaway starts only once the view is on one building. Each cutaway
// begins at its *_PX screen width, completes *_SPAN_PX later, and never opens below its scale.
const PREFETCH_PX = 125;
const OPEN_MIN_PX = 270;
const OPEN_SPAN_PX = 100;
const OPEN_MIN_SCALE = 2;
const BLDG_LABEL_SCALE = 1.25;
const BLDG_OPEN_PX = 220;
const BLDG_OPEN_SPAN_PX = 100;
const BLDG_OPEN_SCALE = 2;

function smoothstep(t: number) {
  const u = Math.max(0, Math.min(1, t));
  return u * u * (3 - 2 * u);
}

function safeDistrictRadius(comp: Compound, d: District) {
  const desired = Math.max(1.3, d.radius * 1.18);
  const tcClear = Math.hypot(d.x - comp.cx, d.y - comp.cy) - townCoreR(comp.maturity) - 0.5;
  let limit = Math.min(desired, Math.max(0.95, tcClear));
  for (const o of comp.districts) {
    if (o.name === d.name) continue;
    const clear = Math.hypot(d.x - o.x, d.y - o.y) - o.radius - 0.35;
    if (clear < limit) limit = clear;
  }
  return Math.max(0.9, limit);
}

export function districtZoomRadius(comp: Compound, d: District) {
  return Math.max(1.45, safeDistrictRadius(comp, d) + 0.15);
}

/** Minimum camera scale guaranteed to open a district into its cutaway or quarters. */
export function districtZoomMinScale(comp: Compound, d: District) {
  const fitR = safeDistrictRadius(comp, d);
  const open = districtOpening(districtShellGeometry(d, fitR), fitR, 1);
  return Math.min(7.2, Math.max(open.minScale + 0.52, (open.px + open.span + 12) / open.width));
}

/** Minimum camera scale guaranteed to open a real building or interior room into its contents. */
export function wardZoomMinScale(node: Pick<QuarterNode, 'worldR' | 'depth' | 'interior'>) {
  if (node.interior?.style === 'building') {
    const span = Math.max(0.15, (node.interior.rx + node.interior.ry) * 64);
    return Math.min(160, Math.max(BLDG_OPEN_SCALE + 0.45, (BLDG_OPEN_PX + BLDG_OPEN_SPAN_PX + 12) / span));
  }
  if (node.interior?.style === 'room') {
    const span = Math.max(0.04, (node.interior.rx + node.interior.ry) * 64);
    return Math.min(160, Math.max(ROOM_OPEN_MIN_SCALE + 0.25, (ROOM_OPEN_PX + ROOM_OPEN_SPAN + 10) / span));
  }
  const effR = Math.max(node.worldR, 0.34);
  return Math.min(160, Math.max(2.8, 200 / (effR * 120)));
}

export function isRealMultiBuildingDistrict(d: District) {
  return d.subs.length >= 2 && d.subs.every(s => Boolean(s.module?.path));
}

interface BuildContext {
  comp: Compound;
  snap: VillageSnapshot;
  view: ViewRect;
  camScale: number;
  epoch: number;
  agents: Map<string, string[]>;
  frame: CompoundVillageFrame;
}

type VillageFocusOpts = boolean | { focused: boolean; rightInset?: number; inspectPath?: string };

function resolveChildrenFor(ctx: BuildContext, tile: VillageTile, parent: Ward, exclude?: Set<string>) {
  let raw = tileNamedWards(tile, parent.path, id => ctx.snap.tiles.get(id), ctx.epoch, ctx.frame.missing);
  if (exclude?.size) raw = raw.filter(w => !exclude.has(w.path));
  const { wards, container } = ctx.comp.f.layoutTree ? { wards: raw, container: parent } : unwrapDominantContainer(raw, parent, ctx.snap.tiles, ctx.epoch, ctx.frame.missing);
  const filteredWards = exclude?.size ? wards.filter(w => !exclude.has(w.path)) : wards;
  const cTile = ctx.snap.tiles.get(container.id) || tile;
  const lots = tileLiveLots(cTile, container.path, id => ctx.snap.tiles.get(id), ctx.epoch, ctx.frame.missing);
  return { wards: filteredWards, lots: ctx.comp.f.layoutTree ? lots.filter(l => !exclude?.has(l.path)) : lots, container };
}

function isTilePendingBuckets(ctx: BuildContext, tile: VillageTile, parent: Ward, exclude?: Set<string>) {
  const before = ctx.frame.missing.length;
  const { wards, lots } = resolveChildrenFor(ctx, tile, parent, exclude);
  return !wards.length && !lots.length && ctx.frame.missing.length > before;
}

function makeInteriorEnv(ctx: BuildContext, rooms: InteriorRoom[], floorZ: number): InteriorBuildEnv {
  return {
    townId: ctx.comp.townId,
    containment: treeGrouping(ctx.comp.f.layoutParents),
    measure: ctx.comp.f.layoutDefinition?.measure ?? 'loc',
    view: ctx.view,
    camScale: ctx.camScale,
    tiles: ctx.snap.tiles,
    epoch: ctx.epoch,
    floorZ,
    agents: ctx.agents,
    missing: ctx.frame.missing,
    zones: ctx.frame.zones,
    nodes: ctx.frame.nodes,
    rooms,
    setMaxDepth(depth: number) { ctx.frame.maxDepth = Math.max(ctx.frame.maxDepth ?? 0, depth); },
    markTransitioning() { ctx.frame.transitioning = true; },
    opacity(id: number) { return ctx.snap.opacity(id); },
    pushOverflow(pos, hidden, opts) {
      if (hidden <= 0) return;
      ctx.frame.overflows.push({
        townId: ctx.comp.townId, id: `more:${opts.ward.id}`, wx: pos[0], wy: pos[1],
        count: hidden, alpha: opts.alpha, depth: opts.depth, zoneR: opts.zoneR, ward: opts.ward,
      });
    },
    tierAt,
    resolveChildren: (tile, parent, exclude) => resolveChildrenFor(ctx, tile, parent, exclude),
  };
}

function openBuildingShell(
  ctx: BuildContext,
  opts: {
    key: string; sub: Building; ward: Ward; tile: VillageTile;
    cx: number; cy: number; rx: number; ry: number;
    cutaway: number; depth: number; exclude?: Set<string>;
  },
) {
  const { key, sub, ward, tile, cx, cy, rx, ry, cutaway, depth, exclude } = opts;
  const baseZ = buildingBaseZ(sub.masonry);
  const rooms: InteriorRoom[] = [];
  const path = ward.path || sub.module?.path || '';
  const label = sub.module?.label || baseName(path) || path;
  const hot = agentsForWard(ctx.agents, path, treeGrouping(ctx.comp.f.layoutParents)).length > 0;
  ctx.frame.maxDepth = Math.max(ctx.frame.maxDepth ?? 0, depth);
  ctx.frame.zones.push({ cx, cy, r: Math.max(rx, ry), alpha: cutaway, depth, path, label });
  const env = makeInteriorEnv(ctx, rooms, baseZ);
  const floor = buildingInnerFloor({ x: cx, y: cy, rx, ry });
  populateInteriorRect(env, tile, ward, floor, { depth, alpha: cutaway, exclude });
  ctx.frame.shells!.push({
    key, path, label, cx, cy, rx, ry, tall: sub.tall, baseZ,
    arch: sub.arch, townStyle: sub.townStyle, masonry: sub.masonry, roof: sub.roof,
    cutaway, hot, ruin: ctx.comp.ruin || 0, rooms,
  });
}

function buildingTopZ(sub: Building) {
  return sub.peakZ || (buildingBaseZ(sub.masonry) + sub.tall + sub.roofH);
}

function buildingMetrics(sub: Building, ward: Ward | undefined) {
  const loc = ward?.loc ?? sub.module?.loc ?? 0;
  const files = ward ? (ward.alive ?? ward.count) : (sub.module?.files ?? 1);
  return { loc, files, weightLoc: loc || Math.max(40, files * 20) };
}

function emitBuildingMarker(ctx: BuildContext, sub: Building, ward: Ward | undefined, cutaway: number) {
  const path = sub.module!.path;
  const label = (sub.module?.label || baseName(path) || path) + (sub.layoutUnit ? '' : '/');
  const who = agentsForWard(ctx.agents, path, treeGrouping(ctx.comp.f.layoutParents));
  const { loc, files, weightLoc } = buildingMetrics(sub, ward);
  const worldR = Math.max(sub.rx, sub.ry);
  ctx.frame.nodes.push({
    townId: ctx.comp.townId, kind: sub.layoutUnit?.lot ? 'file' : 'ward', lot: sub.layoutUnit?.lot, interior: { style: 'building', rx: sub.rx, ry: sub.ry, floorZ: 0, topZ: buildingTopZ(sub) },
    id: ward ? `w:${ward.id}` : `b:${path}`,
    path, label, wx: sub.x, wy: sub.y, worldR, worldScale: Math.min(0.85, worldR * 1.1),
    loc, files,
    tier: Math.min(6, Math.floor(locWeight(weightLoc) * 6.5)),
    alpha: Math.max(0.05, 1 - cutaway * 1.4), depth: 0,
    hot: who.length > 0, agents: who, activeFiles: activeFilesUnder(ctx.agents, path, treeGrouping(ctx.comp.f.layoutParents)), ward,
  });
}

function tryOpenRealSub(
  ctx: BuildContext,
  opts: { d: District; sub: Building; idx: number; ward?: Ward; screenW: number; siblingPaths: Set<string>; ensureParentZone(): void },
) {
  const { d, sub, idx, ward, screenW, siblingPaths, ensureParentZone } = opts;
  if (!ward || ctx.camScale < BLDG_OPEN_SCALE || screenW < BLDG_OPEN_PX) return 0;
  const tile = ctx.snap.tiles.get(ward.id);
  if (!tile) { ctx.frame.missing.push(ward.id); return 0; }
  const exclude = new Set(siblingPaths);
  exclude.delete(sub.module!.path);
  if (isTilePendingBuckets(ctx, tile, ward, exclude)) return 0;
  const blend = ctx.snap.opacity(ward.id);
  if (blend < 1) ctx.frame.transitioning = true;
  const cutaway = smoothstep((screenW - BLDG_OPEN_PX) / BLDG_OPEN_SPAN_PX) * blend;
  if (cutaway < 0.04) return 0;
  ensureParentZone();
  const key = `${d.name}:${idx}`;
  ctx.frame.buildingCutaways!.set(key, cutaway);
  openBuildingShell(ctx, { key, sub, ward, tile, cx: sub.x, cy: sub.y, rx: sub.rx, ry: sub.ry, cutaway, depth: 1, exclude });
  return cutaway;
}

function buildingWard(ctx: BuildContext, sub: Building) {
  if (sub.layoutUnit?.lot) return undefined;
  return sub.layoutUnit?.ward ?? findWardByPath(ctx.snap.root, ctx.snap.tiles, sub.module!.path, ctx.frame.missing, { epoch: ctx.epoch, exact: Boolean(ctx.comp.f.layoutTree) });
}

function processOneRealSub(
  ctx: BuildContext,
  opts: { d: District; sub: Building; idx: number; focused: boolean; siblingPaths: Set<string>; ensureParentZone(): void },
) {
  const { d, sub, idx, focused, siblingPaths, ensureParentZone } = opts;
  if (!pointInVillageView(ctx.view, sub.x, sub.y, Math.hypot(sub.rx, sub.ry) + 0.35)) return;
  const screenW = (sub.rx + sub.ry) * 64 * ctx.camScale;
  if (screenW >= 65 || (focused && ctx.camScale >= 1.1)) ctx.frame.prefetch = true;
  const ward = buildingWard(ctx, sub);
  if (ward && !wardPresentAt(ward, ctx.epoch)) return;
  const cutaway = tryOpenRealSub(ctx, { d, sub, idx, ward, screenW, siblingPaths, ensureParentZone });
  if (ctx.camScale >= BLDG_LABEL_SCALE && cutaway < 0.55) emitBuildingMarker(ctx, sub, ward, cutaway);
}

function processRealClusterDistrict(ctx: BuildContext, d: District, focused: boolean) {
  const siblingPaths = new Set(d.subs.map(s => s.module!.path));
  let parentZonePushed = false;
  const ensureParentZone = () => {
    if (parentZonePushed) return;
    parentZonePushed = true;
    ctx.frame.zones.push({ cx: d.x, cy: d.y, r: d.radius, alpha: 1, depth: 0, path: d.name, label: d.name });
  };
  for (let i = 0; i < d.subs.length; i++) {
    processOneRealSub(ctx, { d, sub: d.subs[i], idx: i, focused, siblingPaths, ensureParentZone });
  }
}

function fallbackDistrictBuilding(d: District, comp: Compound, box: { cx: number; cy: number; rx: number; ry: number }): Building {
  return {
    x: box.cx, y: box.cy, rx: box.rx, ry: box.ry, tall: 20, roofH: 10, shape: 'box', roofStyle: 'gableX',
    arch: d.arch, tier: 1, townStyle: comp.archStyle, seed: d.idx, chimney: false,
    stories: 1, masonry: d.masonry, fresh: d.fresh, roof: '#8e5242', isMain: true, peakZ: 30,
  };
}

function districtShellGeometry(d: District, fitR: number) {
  const s0 = d.subs[0];
  const singleReal = d.subs.length === 1 && Boolean(s0);
  return {
    s0,
    singleReal,
    cx: singleReal ? s0.x : d.x,
    cy: singleReal ? s0.y : d.y,
    rx: singleReal ? Math.max(0.42, s0.rx) : fitR * 0.72,
    ry: singleReal ? Math.max(0.38, s0.ry) : fitR * 0.72,
  };
}

function resolveOpenDistrictTile(ctx: BuildContext, d: District) {
  const ward = findWardByPath(ctx.snap.root, ctx.snap.tiles, d.name, ctx.frame.missing, { epoch: ctx.epoch, exact: Boolean(ctx.comp.f.layoutTree) });
  if (!ward || !wardPresentAt(ward, ctx.epoch)) return null;
  const tile = ctx.snap.tiles.get(ward.id);
  if (!tile) { ctx.frame.missing.push(ward.id); return null; }
  return isTilePendingBuckets(ctx, tile, ward) ? null : { ward, tile };
}

function districtScreenDiam(geo: ReturnType<typeof districtShellGeometry>, fitR: number, camScale: number) {
  const base = fitR * 90 * camScale;
  return geo.singleReal ? Math.max(base, (geo.s0.rx + geo.s0.ry) * 64 * camScale) : base;
}

/** Screen width and thresholds that open a district shell: a lone building opens by its own footprint, like a building in a cluster, not by its larger plot. */
function districtOpening(geo: ReturnType<typeof districtShellGeometry>, fitR: number, camScale: number) {
  return geo.singleReal
    ? { width: (geo.rx + geo.ry) * 64 * camScale, px: BLDG_OPEN_PX, span: BLDG_OPEN_SPAN_PX, minScale: BLDG_OPEN_SCALE }
    : { width: fitR * 90 * camScale, px: OPEN_MIN_PX, span: OPEN_SPAN_PX, minScale: OPEN_MIN_SCALE };
}

function districtCutawayAmount(ctx: BuildContext, wardId: number, screenW: number, open: { px: number; span: number } = { px: OPEN_MIN_PX, span: OPEN_SPAN_PX }) {
  const blend = ctx.snap.opacity(wardId);
  if (blend < 1) ctx.frame.transitioning = true;
  return smoothstep((screenW - open.px) / open.span) * blend;
}

function processSingleOrFixtureDistrict(ctx: BuildContext, d: District, focused: boolean) {
  const fitR = safeDistrictRadius(ctx.comp, d);
  if (!pointInVillageView(ctx.view, d.x, d.y, fitR)) return;
  const geo = districtShellGeometry(d, fitR);
  const screenDiam = districtScreenDiam(geo, fitR, ctx.camScale);
  if (screenDiam < PREFETCH_PX && !(focused && ctx.camScale >= 1.15)) return;
  ctx.frame.prefetch = true;
  const open = districtOpening(geo, fitR, ctx.camScale);
  if (ctx.camScale < open.minScale || open.width < open.px) return;
  const resolved = resolveOpenDistrictTile(ctx, d);
  if (!resolved) return;
  const cutaway = districtCutawayAmount(ctx, resolved.ward.id, open.width, open);
  if (cutaway < 0.02) return;
  ctx.frame.districtUnfold.set(d.name, cutaway);
  ctx.frame.buildingCutaways!.set(`${d.name}:0`, cutaway);
  openBuildingShell(ctx, {
    key: `${d.name}:0`, sub: geo.s0 || fallbackDistrictBuilding(d, ctx.comp, geo),
    ward: resolved.ward, tile: resolved.tile, cx: geo.cx, cy: geo.cy, rx: geo.rx, ry: geo.ry, cutaway, depth: 0,
  });
}

function resolveRootTile(ctx: BuildContext) {
  const root = ctx.snap.root;
  if (!root) return null;
  const tile = ctx.snap.tiles.get(root.id);
  if (!tile) { ctx.frame.missing.push(root.id); return null; }
  return isTilePendingBuckets(ctx, tile, root) ? null : { root, tile };
}

function processRootOnlyCompound(ctx: BuildContext, focused: boolean) {
  const fitR = Math.max(1.25, townCoreR(ctx.comp.maturity));
  if (!pointInVillageView(ctx.view, ctx.comp.cx, ctx.comp.cy, fitR)) return;
  const screenDiam = fitR * 90 * ctx.camScale;
  if (screenDiam < PREFETCH_PX && !focused) return;
  ctx.frame.prefetch = true;
  if (ctx.camScale < OPEN_MIN_SCALE || screenDiam < OPEN_MIN_PX) return;
  const resolved = resolveRootTile(ctx);
  if (!resolved) return;
  const cutaway = districtCutawayAmount(ctx, resolved.root.id, screenDiam);
  if (cutaway < 0.02) return;
  const rx = fitR * 0.72;
  const ry = fitR * 0.72;
  const sub: Building = {
    x: ctx.comp.cx, y: ctx.comp.cy, rx, ry, tall: 24, roofH: 12, shape: 'box', roofStyle: 'hip',
    arch: 'foundry', tier: 1, townStyle: ctx.comp.archStyle, seed: ctx.comp.appearanceSeed, chimney: false,
    stories: 1, masonry: 0.6, fresh: false, roof: '#8e5242', isMain: true, peakZ: 36,
    module: { path: ctx.comp.f.factory, label: factoryLabel(ctx.comp.f), loc: 0 },
  };
  openBuildingShell(ctx, {
    key: `${ctx.comp.f.factory}:0`, sub, ward: resolved.root, tile: resolved.tile, cx: ctx.comp.cx, cy: ctx.comp.cy, rx, ry, cutaway, depth: 0,
  });
}

function canBuildVillageFrame(comp: Compound) {
  return Boolean(comp.snap.founded && !comp.f.error && comp.f.settlement?.head);
}

function isFocusedOpt(focus: VillageFocusOpts) {
  return typeof focus === 'boolean' ? focus : focus.focused;
}

export function buildCompoundVillageFrame(
  comp: Compound,
  snap: VillageSnapshot | undefined,
  view: ViewRect,
  cam: Camera,
  focus: VillageFocusOpts,
): CompoundVillageFrame {
  const focused = isFocusedOpt(focus);
  const frame: CompoundVillageFrame = {
    parents: comp.f.layoutParents, townId: comp.townId, repo: comp.f.factory, districtUnfold: new Map(),
    buildingCutaways: new Map(), shells: [],
    zones: [], nodes: [], roads: [], overflows: [], missing: [], maxDepth: 0, prefetch: false, transitioning: false,
  };
  if (!canBuildVillageFrame(comp)) return frame;
  const ctx: BuildContext = {
    comp, snap: snap || { tiles: new Map(), opacity: () => 1 }, view, camScale: cam.scale,
    epoch: comp.epochMs ?? Infinity, agents: compoundAgentFiles(comp), frame,
  };
  if (!comp.districts.length) { processRootOnlyCompound(ctx, focused); return frame; }
  for (const d of comp.districts) {
    if (d.layout || isRealMultiBuildingDistrict(d)) processRealClusterDistrict(ctx, d, focused);
    else processSingleOrFixtureDistrict(ctx, d, focused);
  }
  return frame;
}
