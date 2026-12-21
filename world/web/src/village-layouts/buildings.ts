import type { Building } from '../layout/types';
import {
  amphitheaterAngle,
  buildingClearance,
  buildDistrictSubBuildings,
  buildModuleBuilding,
  moduleFootprintRadius,
} from '../archetypes';
import { GroundSpace } from '../ground-space';
import { P } from '../iso-primitives';
import { baseName } from '../village-grouping';
import { tierAt } from '../village-tree';
import { descendants, groupPresent, headLocEstimate, lotLocAt, lotStateIndex, wardAt, type LayoutDistrict, type TreeGroup } from './tree';
import type { Lot } from '../village-types';

function units(group: TreeGroup) {
  const main = group.lots.find(l => l.path === group.ward.file);
  return [
    ...(main ? [{ lot: main, group, main: true }] : []),
    ...group.groups.map(g => ({ lot: g.lots.find(l => l.path === g.ward.file) ?? (g.ward.cluster ? g.ward.landmarks[0] : undefined) ?? descendants(g)[0], group: g, main: false })),
    ...group.lots.filter(l => l !== main).map(lot => ({ lot, group: undefined, main: false })),
  ];
}

type Unit = ReturnType<typeof units>[number];
interface PlacedUnit {
  unit: Unit;
  dx: number;
  dy: number;
  rx: number;
  ry: number;
  weight: number;
  first: boolean;
  path: string;
  label: string;
  /** Silhouette from the shared archetype builders; position, town style and module are filled per epoch. */
  look: Building;
  isMain: boolean;
}
interface StaticDistrictPlan { units: PlacedUnit[]; radius: number; captionHeight: number }

const districtPlans = new WeakMap<LayoutDistrict, StaticDistrictPlan>();

/**
 * Lines a building is sized by: its cluster's or file's lines, or, in an importers layout, how many modules
 * lean on it. A cluster counts its files' lines as they stand now (`wardAt`), not the tree's bucket summary.
 */
function sizeLoc(layout: LayoutDistrict, lot: Lot, group: TreeGroup | undefined) {
  const loc = (group ? wardAt(group, Infinity).loc : lot.loc) ?? 0;
  return layout.measure === 'importers' ? Math.max(loc, (lot.importers ?? 0) * 900) : loc;
}

/**
 * Footprint magnitude for one unit under the layout's active measure: importers count directly in dependency
 * layouts; otherwise a cluster uses its live total LOC and a standalone file uses its own LOC.
 */
function footprintLoc(layout: LayoutDistrict, unit: Unit & { lot: Lot }) {
  if (layout.measure === 'importers') return (unit.lot.importers ?? 0) * 900;
  return (unit.group && !unit.main ? wardAt(unit.group, Infinity).loc : unit.lot.loc) ?? 0;
}

function ringAngle(index: number, total: number) {
  const rank = index - 1;
  const rest = Math.max(1, total - 1);
  if (rank < 6) return amphitheaterAngle(rank, Math.min(6, rest));
  if (rank < 15) return amphitheaterAngle(rank - 6, Math.min(9, rest - 6));
  return amphitheaterAngle(rank - 15, Math.max(1, rest - 15));
}

function unitOrder(layout: LayoutDistrict, all: Unit[]) {
  const valid = all.filter((u): u is Unit & { lot: Lot } => Boolean(u.lot));
  const head = valid.filter(u => u.main);
  const rest = valid
    .filter(u => !u.main)
    .sort((a, b) => {
      const diff = footprintLoc(layout, b) - footprintLoc(layout, a);
      if (diff !== 0) return diff;
      return (a.group?.ward.path ?? a.lot.path).localeCompare(b.group?.ward.path ?? b.lot.path);
    });
  return [...head, ...rest];
}

/** Reserve one unit's ground (absent files too, so another file's creation cannot reshuffle existing buildings). */
function placeUnit(
  layout: LayoutDistrict,
  ground: GroundSpace,
  unit: Unit & { lot: Lot },
  slot: { index: number; total: number },
) {
  const { lot, group, main } = unit;
  const { index, total } = slot;
  const fpLoc = footprintLoc(layout, unit);
  const weight = Math.log2(1 + fpLoc);
  const isMain = main || index === 0;
  const rx = moduleFootprintRadius(fpLoc, Boolean(group?.ward.cluster));
  const ry = rx * 0.86;
  const path = group?.ward.path ?? lot.path;
  const look = buildModuleBuilding({ path, rx, ry, loc: sizeLoc(layout, lot, group), files: group?.ward.count, isMain });
  const r = buildingClearance(look.rx, look.ry, look.peakZ, 0.14);
  const angle = index === 0 ? 0 : ringAngle(index, total);
  const distance = main || total === 1 || index === 0 ? 0 : 0.72 + Math.sqrt(index) * 0.56;
  const at = ground.place({ x: Math.cos(angle) * distance, y: Math.sin(angle) * distance }, r, angle);
  const placed: PlacedUnit = { unit, dx: at.x, dy: at.y, rx: look.rx, ry: look.ry, weight, first: index === 0, path, label: baseName(path), look, isMain };
  return { placed, reach: Math.hypot(at.x, at.y) + r };
}

/** Positions and silhouettes never change over history; compute GroundSpace placement once per district. */
function planDistrict(layout: LayoutDistrict): StaticDistrictPlan {
  const cached = districtPlans.get(layout);
  if (cached) return cached;
  const ground = new GroundSpace();
  const placed: PlacedUnit[] = [];
  let radius = 0.38;
  const ordered = unitOrder(layout, units(layout.group));
  for (const [index, unit] of ordered.entries()) {
    const at = placeUnit(layout, ground, unit, { index, total: ordered.length });
    radius = Math.max(radius, at.reach);
    placed.push(at.placed);
  }
  // Anchor above the complete skyline even before the tallest building exists.
  const captionHeight = placed.reduce((h, p) => Math.max(h, -P(p.dx, p.dy, p.look.peakZ)[1]), 20);
  const plan = { units: placed, radius, captionHeight };
  districtPlans.set(layout, plan);
  return plan;
}

function districtWindow(layout: LayoutDistrict, epoch: number) {
  let from = -Infinity, until = Infinity;
  const lots = layout.lots;
  for (let i = 0; i < lots.length; i++) {
    const states = lots[i].states;
    const idx = lotStateIndex(lots[i], epoch);
    if (idx > 0 && states[idx - 1][0] > from) from = states[idx - 1][0];
    if (idx < states.length && states[idx][0] < until) until = states[idx][0];
  }
  return { from, until };
}

type BuiltDistrict = { layout: LayoutDistrict; subs: Building[]; radius: number; weight: number; masonry: number; arch: Building['arch'] };
interface BuiltCache { px: number; py: number; townStyle: string; from: number; until: number; built: BuiltDistrict }
const liveBuilt = new WeakMap<LayoutDistrict, { px: number; py: number; townStyle: string; built: BuiltDistrict }>();
const epochBuilt = new WeakMap<LayoutDistrict, BuiltCache>();

/**
 * A cluster house rises to its head height as its files' LOC grows, from half of it. Footprints stay at their head
 * size: street ends dock on them, so changing them would re-route the town at every size tier of every file.
 */
function growth(loc: number, group: TreeGroup, epoch: number) {
  if (epoch === Infinity) return 1;
  const head = headLocEstimate(group);
  return head > 0 ? Math.sqrt(Math.min(1, Math.max(0.25, loc / head))) : 1;
}

function materializeUnit(p: PlacedUnit, px: number, py: number, epoch: number, townStyle: string): Building | null {
  const { lot, group } = p.unit;
  if (group ? !groupPresent(group, epoch) : tierAt(lot, epoch) < 0) return null;
  const ward = group && group.ward.id >= 0 ? wardAt(group, epoch) : undefined;
  const loc = lotLocAt(lot, epoch);
  const tall = ward ? p.look.tall * growth(ward.loc ?? 0, group!, epoch) : p.look.tall;
  return {
    ...p.look, x: px + p.dx, y: py + p.dy, townStyle, isMain: p.isMain, tall, peakZ: p.look.peakZ - p.look.tall + tall,
    module: { path: p.path, label: ward?.bundleLabel ?? p.label, loc, files: ward?.alive ?? 1 },
    layoutUnit: { ward, lot: ward ? undefined : { ...lot, loc } },
  };
}

function samePlacement(cached: { px: number; py: number; townStyle: string } | undefined, px: number, py: number, townStyle: string) {
  return Boolean(cached && cached.px === px && cached.py === py && cached.townStyle === townStyle);
}

function cachedBuiltDistrict(layout: LayoutDistrict, px: number, py: number, epoch: number, townStyle: string) {
  if (epoch === Infinity) {
    const cached = liveBuilt.get(layout);
    return samePlacement(cached, px, py, townStyle) ? cached!.built : undefined;
  }
  const cached = epochBuilt.get(layout);
  if (!samePlacement(cached, px, py, townStyle)) return undefined;
  return epoch >= cached!.from && epoch < cached!.until ? cached!.built : undefined;
}

export function layoutBuildings(layout: LayoutDistrict, px: number, py: number, epoch = Infinity, townStyle = 'guildhall'): BuiltDistrict {
  const hit = cachedBuiltDistrict(layout, px, py, epoch, townStyle);
  if (hit) return hit;
  const plan = planDistrict(layout);
  const subs: Building[] = [];
  for (let i = 0; i < plan.units.length; i++) {
    const b = materializeUnit(plan.units[i], px, py, epoch, townStyle);
    if (b) subs.push(b);
  }
  const built: BuiltDistrict = {
    layout: { ...layout, captionHeight: plan.captionHeight, group: { ...layout.group, ward: wardAt(layout.group, epoch) } },
    subs, radius: plan.radius, weight: 0.5, masonry: subs[0]?.masonry ?? 0.5, arch: subs[0]?.arch ?? 'foundry',
  };
  if (epoch === Infinity) liveBuilt.set(layout, { px, py, townStyle, built });
  else epochBuilt.set(layout, { px, py, townStyle, ...districtWindow(layout, epoch), built });
  return built;
}

export function buildLayoutBuildings(opts: Parameters<typeof buildDistrictSubBuildings>[0] & { layout?: LayoutDistrict; epoch?: number }) {
  return opts.layout ? layoutBuildings(opts.layout, opts.px, opts.py, opts.epoch, opts.townStyle) : { ...buildDistrictSubBuildings(opts), layout: undefined };
}
