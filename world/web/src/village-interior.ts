import { grouping, baseName } from './village-grouping.js';
/** Pure isometric floorplan partitioning and interior crate layout (zero DOM side effects). */
import { type TownId } from './repository-bindings.js';
import type { Building } from './layout/types.js';
import type { ViewRect } from './view-cull.js';
import type { FloorRect, InteriorRoom, Lot, QuarterNode, QuarterZone, Tiles, VillageTile, Ward } from './village-types.js';
import { P } from './iso-primitives.js';
import { locWeight, strSeed } from './math.js';
import { agentsForWard } from './village-agents.js';

export interface WeightedSlot {
  id: string;
  weight: number;
}

export function rectCenter(r: FloorRect): [number, number] {
  return [(r.x0 + r.x1) * 0.5, (r.y0 + r.y1) * 0.5];
}

export function rectHalfRadius(r: FloorRect) {
  return Math.max(0.008, Math.min(r.x1 - r.x0, r.y1 - r.y0) * 0.5);
}

export function rectScreenWidth(r: FloorRect, camScale: number) {
  return ((r.x1 - r.x0) + (r.y1 - r.y0)) * 32 * camScale;
}

export function rectInView(view: ViewRect, r: FloorRect) {
  const [cx, cy] = rectCenter(r);
  const [sx, sy] = P(cx, cy);
  const hw = ((r.x1 - r.x0) + (r.y1 - r.y0)) * 18 + 20;
  const hh = ((r.x1 - r.x0) + (r.y1 - r.y0)) * 10 + 24;
  return sx + hw >= view.x0 && sx - hw <= view.x1 && sy + hh >= view.y0 && sy - hh <= view.y1;
}

function balancedSplitIndex(items: WeightedSlot[], total: number) {
  let acc = 0;
  let split = 1;
  let bestDiff = Infinity;
  for (let i = 0; i < items.length - 1; i++) {
    acc += Math.max(0.1, items[i].weight);
    const diff = Math.abs(acc / total - 0.5);
    if (diff < bestDiff) { bestDiff = diff; split = i + 1; }
  }
  return split;
}

/** Deterministic balanced binary floorplan split strictly inside `rect` with non-overlapping aisles. */
export function subdivideFloorRect(rect: FloorRect, items: WeightedSlot[], gapFrac = 0.045): FloorRect[] {
  if (!items.length) return [];
  if (items.length === 1) return [rect];
  const total = items.reduce((s, it) => s + Math.max(0.1, it.weight), 0);
  const split = balancedSplitIndex(items, total);
  const leftItems = items.slice(0, split);
  const rightItems = items.slice(split);
  const leftW = leftItems.reduce((s, it) => s + Math.max(0.1, it.weight), 0);
  const frac = Math.max(0.32, Math.min(0.68, leftW / total));
  const w = rect.x1 - rect.x0;
  const h = rect.y1 - rect.y0;
  if (w >= h) {
    const gap = Math.min(w * 0.14, Math.max(w * gapFrac, 0.002));
    const cut = rect.x0 + w * frac;
    const a: FloorRect = { x0: rect.x0, y0: rect.y0, x1: cut - gap * 0.5, y1: rect.y1 };
    const b: FloorRect = { x0: cut + gap * 0.5, y0: rect.y0, x1: rect.x1, y1: rect.y1 };
    return [...subdivideFloorRect(a, leftItems, gapFrac), ...subdivideFloorRect(b, rightItems, gapFrac)];
  }
  const gap = Math.min(h * 0.14, Math.max(h * gapFrac, 0.002));
  const cut = rect.y0 + h * frac;
  const a: FloorRect = { x0: rect.x0, y0: rect.y0, x1: rect.x1, y1: cut - gap * 0.5 };
  const b: FloorRect = { x0: rect.x0, y0: cut + gap * 0.5, x1: rect.x1, y1: rect.y1 };
  return [...subdivideFloorRect(a, leftItems, gapFrac), ...subdivideFloorRect(b, rightItems, gapFrac)];
}

export interface CrateSlot {
  wx: number;
  wy: number;
  boxRx: number;
  boxRy: number;
  worldR: number;
  worldScale: number;
}

/** Pack file crates on a balanced isometric grid strictly inside `rect` with clean walking aisles. */
export function packCratesInRect(rect: FloorRect, tiers: number[]): CrateSlot[] {
  const n = tiers.length;
  if (!n) return [];
  const w = Math.max(1e-4, rect.x1 - rect.x0);
  const h = Math.max(1e-4, rect.y1 - rect.y0);
  const padX = w * 0.09, padY = h * 0.09;
  const ix0 = rect.x0 + padX, iy0 = rect.y0 + padY;
  const iw = Math.max(1e-4, w - padX * 2), ih = Math.max(1e-4, h - padY * 2);
  const cols = Math.max(1, Math.min(n, Math.round(Math.sqrt(n * (iw / ih)))));
  const rows = Math.ceil(n / cols);
  const cw = iw / cols, ch = ih / rows;
  const out: CrateSlot[] = [];
  for (let i = 0; i < n; i++) {
    const row = Math.floor(i / cols);
    const col = i % cols;
    const rowCount = row === rows - 1 ? n - row * cols : cols;
    const wx = ix0 + (cols - rowCount) * cw * 0.5 + (col + 0.5) * cw;
    const wy = iy0 + (row + 0.5) * ch;
    const scale = 0.62 + (Math.max(0, Math.min(6, tiers[i])) / 6) * 0.34;
    const maxSide = Math.min(cw, ch) * 0.36;
    const boxRx = Math.min(cw * 0.34, maxSide * 1.12) * scale;
    const boxRy = Math.min(ch * 0.34, maxSide * 1.12) * scale;
    const worldR = Math.hypot(boxRx, boxRy);
    out.push({ wx, wy, boxRx, boxRy, worldR, worldScale: Math.min(0.65, worldR * 1.4) });
  }
  return out;
}

export function buildingInnerFloor(sub: Pick<Building, 'x' | 'y' | 'rx' | 'ry'>): FloorRect {
  const padX = Math.max(0.04, sub.rx * 0.14);
  const padY = Math.max(0.04, sub.ry * 0.14);
  return { x0: sub.x - sub.rx + padX, y0: sub.y - sub.ry + padY, x1: sub.x + sub.rx - padX, y1: sub.y + sub.ry - padY };
}

export function buildingBaseZ(masonry: number) {
  return masonry >= 0.45 ? 3 : 0;
}

export interface InteriorBuildEnv {
  containment?: import('./village-grouping').Grouping;
  measure?: 'loc' | 'importers';
  townId: TownId;
  view: ViewRect;
  camScale: number;
  tiles: Tiles;
  epoch: number;
  floorZ: number;
  agents: Map<string, string[]>;
  missing: number[];
  zones: QuarterZone[];
  nodes: QuarterNode[];
  rooms: InteriorRoom[];
  setMaxDepth(depth: number): void;
  markTransitioning(): void;
  opacity(id: number): number;
  pushOverflow(pos: [number, number], hidden: number, opts: { alpha: number; depth: number; zoneR: number; ward: Ward }): void;
  tierAt(lot: Lot, epoch: number): number;
  resolveChildren(tile: VillageTile, parent: Ward, exclude?: Set<string>): { wards: Ward[]; lots: Lot[]; container: Ward };
}

// Rooms open proportionally later along with building roofs (village-model.ts), so a room never opens in the same zoom step as its building.
export const ROOM_OPEN_PX = 235;
export const ROOM_OPEN_SPAN = 66;
export const ROOM_OPEN_MIN_SCALE = 2.7;
const MAX_INTERIOR_DEPTH = 6;
const MAX_ROOMS_TOP = 6;
const MAX_ROOMS_SUB = 5;
const MAX_CRATES = 16;

function smoothstep(t: number) {
  const u = Math.max(0, Math.min(1, t));
  return u * u * (3 - 2 * u);
}

export function activeFilesUnder(byFile: Map<string, string[]>, dirPath: string, containment = grouping) {
  if (!byFile.size) return [];
  const out: string[] = [];
  for (const file of byFile.keys()) {
    if (containment.contains(dirPath, file)) out.push(file);
  }
  return out;
}

function rankInteriorWards(agents: Map<string, string[]>, wards: Ward[], limit: number, containment = grouping) {
  return [...wards].sort((a, b) => {
    const aHot = Number(agentsForWard(agents, a.path, containment).length > 0);
    const bHot = Number(agentsForWard(agents, b.path, containment).length > 0);
    return (bHot - aHot) || ((b.loc ?? 0) - (a.loc ?? 0)) || ((b.alive ?? b.count) - (a.alive ?? a.count));
  }).slice(0, limit);
}

function rankInteriorLots(env: InteriorBuildEnv, lots: Lot[], limit: number) {
  if (env.measure === 'importers') return [...lots].sort((a, b) => (b.importers ?? 0) - (a.importers ?? 0) || a.path.localeCompare(b.path)).slice(0, limit);
  return [...lots].sort((a, b) => {
    const aHot = Number((env.agents.get(a.path)?.length || 0) > 0);
    const bHot = Number((env.agents.get(b.path)?.length || 0) > 0);
    return (bHot - aHot) || ((b.loc || 0) - (a.loc || 0)) || (env.tierAt(b, env.epoch) - env.tierAt(a, env.epoch));
  }).slice(0, limit);
}

function emitCrates(env: InteriorBuildEnv, rect: FloorRect, lots: Lot[], opts: { depth: number; alpha: number }) {
  const shown = rankInteriorLots(env, lots, MAX_CRATES);
  const tiers = shown.map(l => Math.max(0, env.tierAt(l, env.epoch)));
  const sizes = env.measure === 'importers' ? shown.map(l => Math.min(6, Math.log2(1 + (l.importers ?? 0)))) : tiers;
  const slots = packCratesInRect(rect, sizes);
  for (let i = 0; i < shown.length; i++) {
    const l = shown[i], slot = slots[i];
    const who = env.agents.get(l.path) || [];
    env.nodes.push({
      townId: env.townId, kind: 'file', interior: { style: 'crate', rx: slot.boxRx, ry: slot.boxRy, floorZ: env.floorZ }, id: `f:${l.path}`,
      path: l.path, label: baseName(l.path) || l.path,
      wx: slot.wx, wy: slot.wy, worldR: slot.worldR, worldScale: slot.worldScale,
      loc: l.loc || 0, files: 1, tier: tiers[i], alpha: opts.alpha, depth: opts.depth,
      hot: who.length > 0, agents: who, activeFiles: who.length ? [l.path] : [], lot: l,
    });
  }
  return lots.length - shown.length;
}

function tryExpandRoom(env: InteriorBuildEnv, w: Ward, sr: FloorRect, opts: { depth: number; alpha: number }) {
  const roomW = rectScreenWidth(sr, env.camScale);
  // The dependency tree is acyclic. Its rooms can keep opening while they fit.
  const capped = env.measure !== 'importers' && opts.depth >= MAX_INTERIOR_DEPTH;
  if (capped || env.camScale < ROOM_OPEN_MIN_SCALE || roomW < ROOM_OPEN_PX || !rectInView(env.view, sr)) return false;
  const subTile = env.tiles.get(w.id);
  if (!subTile) { env.missing.push(w.id); return false; }
  const blend = env.opacity(w.id);
  if (blend < 1) env.markTransitioning();
  const unfold = smoothstep((roomW - ROOM_OPEN_PX) / ROOM_OPEN_SPAN) * blend;
  if (unfold < 0.06) return false;
  const nextDepth = opts.depth + 1;
  const childAlpha = opts.alpha * unfold;
  const [wx, wy] = rectCenter(sr);
  env.setMaxDepth(nextDepth);
  env.zones.push({ cx: wx, cy: wy, r: rectHalfRadius(sr), alpha: childAlpha, depth: nextDepth, path: w.path, label: baseName(w.path) || w.path });
  const ix = (sr.x1 - sr.x0) * 0.045, iy = (sr.y1 - sr.y0) * 0.045;
  populateInteriorRect(env, subTile, w, { x0: sr.x0 + ix, y0: sr.y0 + iy, x1: sr.x1 - ix, y1: sr.y1 - iy }, { depth: nextDepth, alpha: childAlpha });
  return true;
}

function roomLabel(ward: Ward) {
  if (ward.bundleLabel) return ward.bundleLabel;
  return (baseName(ward.path) || ward.path) + (ward.cluster || ward.file ? '' : '/');
}

function emitClosedRoomNode(env: InteriorBuildEnv, w: Ward, sr: FloorRect, opts: { depth: number; alpha: number; who: string[] }) {
  const [wx, wy] = rectCenter(sr);
  const halfR = rectHalfRadius(sr);
  const loc = w.loc ?? 0;
  const files = w.alive ?? w.count;
  const weightLoc = loc || Math.max(10, files * 8);
  const label = roomLabel(w);
  env.nodes.push({
    townId: env.townId, kind: 'ward', interior: { style: 'room', rx: (sr.x1 - sr.x0) * 0.5, ry: (sr.y1 - sr.y0) * 0.5, floorZ: env.floorZ },
    id: `w:${w.id}`, path: w.path, label,
    wx, wy, worldR: halfR, worldScale: Math.min(0.6, halfR * 1.1),
    loc, files, tier: Math.min(6, Math.floor(locWeight(weightLoc) * 6.5)),
    alpha: opts.alpha, depth: opts.depth, hot: opts.who.length > 0,
    agents: opts.who, activeFiles: activeFilesUnder(env.agents, w.path, env.containment), ward: w,
  });
}

function buildRoomSlots(wards: Ward[], lots: Lot[], hasLoose: boolean): WeightedSlot[] {
  const specs: WeightedSlot[] = wards.map(w => ({
    id: w.path,
    weight: 0.35 + locWeight(w.loc || Math.max(40, (w.alive ?? w.count) * 20)) * 0.65,
  }));
  if (hasLoose) {
    const looseLoc = lots.reduce((s, l) => s + (l.loc || 25), 0);
    specs.push({ id: '__loose__', weight: 0.30 + locWeight(looseLoc) * 0.45 });
  }
  return specs;
}

function roomWards(env: InteriorBuildEnv, wards: Ward[], depth: number) {
  const agents = env.measure === 'importers' ? new Map() : env.agents;
  return rankInteriorWards(agents, wards, depth >= 1 ? MAX_ROOMS_SUB : MAX_ROOMS_TOP, env.containment);
}

/** Populate an open building or interior room rectangle recursively with partition bays & file crates. */
export function populateInteriorRect(
  env: InteriorBuildEnv,
  tile: VillageTile,
  parent: Ward,
  rect: FloorRect,
  opts: { depth: number; alpha: number; exclude?: Set<string> },
) {
  const { wards, lots, container } = env.resolveChildren(tile, parent, opts.exclude);
  const [rcx, rcy] = rectCenter(rect);
  const zoneR = rectHalfRadius(rect);
  if (!wards.length) {
    const hidden = emitCrates(env, rect, lots, opts);
    env.pushOverflow([rcx, rcy], hidden, { alpha: opts.alpha, depth: opts.depth, zoneR, ward: container });
    return;
  }
  const shownWards = roomWards(env, wards, opts.depth);
  const hasLoose = lots.length > 0 && shownWards.length <= 4;
  const subRects = subdivideFloorRect(rect, buildRoomSlots(shownWards, lots, hasLoose), opts.depth >= 2 ? 0.04 : 0.055);
  for (let i = 0; i < shownWards.length; i++) {
    const w = shownWards[i], sr = subRects[i];
    const who = agentsForWard(env.agents, w.path, env.containment);
    const expanded = tryExpandRoom(env, w, sr, opts);
    const label = roomLabel(w);
    env.rooms.push({ ...sr, id: `rm:${w.id}`, path: w.path, label, depth: opts.depth, alpha: opts.alpha, hot: who.length > 0, expanded, files: w.alive ?? w.count, seed: strSeed(w.path) });
    if (!expanded) emitClosedRoomNode(env, w, sr, { ...opts, who });
  }
  if (hasLoose) emitCrates(env, subRects[shownWards.length], lots, opts);
  env.pushOverflow([rcx, rcy], wards.length - shownWards.length, { alpha: opts.alpha, depth: opts.depth, zoneR, ward: container });
}
