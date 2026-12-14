/** Pure Voronoi-clamped organic settlement clearing geometry scaled by settlement maturity (zero DOM side effects). */
import { strSeed, townCoreR, vnoise } from './math.js';
import type { Compound } from './world-types.js';
import type { SettlementClearing } from './terrain-types.js';
import { PLOT_RADIUS } from './layers/profiles/zoom';

export type { SettlementClearing };

export const CLEARING_SAMPLES = 28;
export const FOREST_CORRIDOR_HALF = 2.8;

interface FootprintItem {
  x: number;
  y: number;
  r: number;
}

interface ClearingMargins {
  baseR: number;
  corePad: number;
  districtPad: number;
  itemPad: number;
  floorPad: number;
}

function clearingMargins(maturity: number): ClearingMargins {
  const t = Math.min(1, Math.max(0, maturity / 0.95));
  const coreR = townCoreR(maturity);
  return {
    baseR: Math.max(coreR + 0.55 + t * 1.65, 1.85 + t * 1.45),
    corePad: 0.35 + t * 0.7,
    districtPad: 0.25 + t * 0.55,
    itemPad: 0.45 + t * 1.15,
    floorPad: 0.28 + t * 0.62,
  };
}

function pushItems(list: Array<{ x: number; y: number }>, r: number, out: FootprintItem[]) {
  for (const item of list) out.push({ x: item.x, y: item.y, r });
}

/**
 * What the forest is cleared for: the hall, the folders, the workflow stations and the pipeline in its sockets.
 * Work that comes and goes by the hour (building sites, camps, queues, runs, the agents' bench) keeps the trees off
 * only the ground it stands on, so it never reshapes the forest's edge or the coast around the town.
 */
function collectTownFootprints(comp: Compound, margins: ClearingMargins): FootprintItem[] {
  const coreR = townCoreR(comp.maturity);
  const out: FootprintItem[] = [{ x: comp.cx, y: comp.cy, r: Math.max(coreR + margins.corePad, 1.5) }];
  for (const d of comp.districts) out.push({ x: d.x, y: d.y, r: d.radius + margins.districtPad });
  pushItems(comp.stations, 1.4, out);
  if (comp.profiles) pushItems(comp.profiles, PLOT_RADIUS, out);
  const p = comp.pipeline;
  if (p?.backlogDepot) out.push({ x: p.backlogDepot.x, y: p.backlogDepot.y, r: 1.5 });
  if (p?.prYard) out.push({ x: p.prYard.x, y: p.prYard.y, r: 1.7 });
  if (p?.mergeGate) out.push({ x: p.mergeGate.x, y: p.mergeGate.y, r: 1.4 });
  if (p?.releaseBeacon) out.push({ x: p.releaseBeacon.x, y: p.releaseBeacon.y, r: 1.0 });
  if (p?.scrapyard) out.push({ x: p.scrapyard.x, y: p.scrapyard.y, r: 1.1 });
  return out;
}

function directionalEnvelope(comp: Compound, items: FootprintItem[], margins: ClearingMargins) {
  const step = (Math.PI * 2) / CLEARING_SAMPLES;
  const seed = (strSeed(comp.f.factory || String(comp.townId)) % 997) * 0.13;
  const radii = new Array<number>(CLEARING_SAMPLES);
  const floor = new Array<number>(CLEARING_SAMPLES).fill(margins.baseR);
  for (let i = 0; i < CLEARING_SAMPLES; i++) {
    const ang = i * step;
    const ux = Math.cos(ang), uy = Math.sin(ang);
    let r = margins.baseR;
    for (const item of items) {
      const dx = item.x - comp.cx, dy = item.y - comp.cy;
      const dist = Math.hypot(dx, dy);
      if (dist < 0.01) { r = Math.max(r, item.r + margins.itemPad * 0.85); continue; }
      const cosA = (dx * ux + dy * uy) / dist;
      if (cosA <= 0) continue;
      const reach = (dist + item.r + margins.itemPad) * Math.pow(cosA, 1.45);
      if (reach > r) r = reach;
      if (cosA > 0.88) floor[i] = Math.max(floor[i], dist + item.r + margins.floorPad);
    }
    const wobble = (vnoise(ux * 1.9 + seed, uy * 1.9 - seed) - 0.5) * 0.5;
    radii[i] = Math.max(floor[i], r + wobble);
  }
  return { radii, floor };
}

function smoothRadii(radii: number[], passes: number) {
  let cur = radii;
  const n = cur.length;
  for (let p = 0; p < passes; p++) {
    const next = new Array<number>(n);
    for (let i = 0; i < n; i++) {
      next[i] = cur[(i - 1 + n) % n] * 0.22 + cur[i] * 0.56 + cur[(i + 1) % n] * 0.22;
    }
    cur = next;
  }
  return cur;
}

function voronoiCaps(comp: Compound, neighbors: Compound[]) {
  const step = (Math.PI * 2) / CLEARING_SAMPLES;
  const caps = new Array<number>(CLEARING_SAMPLES).fill(Infinity);
  for (const other of neighbors) {
    if (other.townId === comp.townId || !other.snap.founded) continue;
    const dx = other.cx - comp.cx, dy = other.cy - comp.cy;
    const dist = Math.hypot(dx, dy);
    if (dist < 1 || dist > 90) continue;
    const unx = dx / dist, uny = dy / dist;
    const limit = Math.max(2.0, dist * 0.5 - FOREST_CORRIDOR_HALF);
    for (let i = 0; i < CLEARING_SAMPLES; i++) {
      const ang = i * step;
      const proj = Math.cos(ang) * unx + Math.sin(ang) * uny;
      if (proj > 0.05) caps[i] = Math.min(caps[i], limit / proj);
    }
  }
  return caps;
}

function applyVoronoiClamp(radii: number[], caps: number[]) {
  const clamped = radii.map((r, i) => Math.min(r, caps[i]));
  const smoothed = smoothRadii(clamped, 1);
  return smoothed.map((r, i) => Math.min(r, caps[i]));
}

const clearingCache = new Map<string, SettlementClearing>();
const MAX_CLEARING_CACHE = 160;

function clearingKey(comp: Compound, items: FootprintItem[], compounds: Compound[]) {
  let key = `${comp.townId}|${comp.f.factory}|${comp.cx}|${comp.cy}|${comp.maturity}`;
  for (let i = 0; i < items.length; i++) key += `;${items[i].x},${items[i].y},${items[i].r}`;
  key += '#';
  for (let i = 0; i < compounds.length; i++) {
    const o = compounds[i];
    if (o.townId === comp.townId || !o.snap.founded) continue;
    const dx = o.cx - comp.cx, dy = o.cy - comp.cy;
    if (dx * dx + dy * dy > 8100) continue;
    key += `${o.cx},${o.cy};`;
  }
  return key;
}

/** Precompute Voronoi-clamped organic clearings scaled by each settlement's maturity. */
export function computeSettlementClearings(compounds: Compound[]) {
  const step = (Math.PI * 2) / CLEARING_SAMPLES;
  for (const comp of compounds) {
    if (!comp.snap.founded) { comp.clearing = undefined; continue; }
    const margins = clearingMargins(comp.maturity);
    const items = collectTownFootprints(comp, margins);
    const key = clearingKey(comp, items, compounds);
    const hit = clearingCache.get(key);
    if (hit) {
      clearingCache.delete(key);
      clearingCache.set(key, hit);
      comp.clearing = hit;
      continue;
    }
    const { radii: raw, floor } = directionalEnvelope(comp, items, margins);
    const smooth = smoothRadii(raw, 2).map((r, i) => Math.max(r, floor[i]));
    const radii = applyVoronoiClamp(smooth, voronoiCaps(comp, compounds));
    const pts: [number, number][] = [];
    let maxR = 0;
    for (let i = 0; i < CLEARING_SAMPLES; i++) {
      const ang = i * step;
      const r = radii[i];
      if (r > maxR) maxR = r;
      pts.push([comp.cx + Math.cos(ang) * r, comp.cy + Math.sin(ang) * r]);
    }
    const clearing: SettlementClearing = { town: comp.townId, cx: comp.cx, cy: comp.cy, maturity: comp.maturity, pts, radii, maxR };
    clearingCache.set(key, clearing);
    if (clearingCache.size > MAX_CLEARING_CACHE) clearingCache.delete(clearingCache.keys().next().value!);
    comp.clearing = clearing;
  }
}

/** Interpolated clearing radius along a world-space polar angle. */
export function clearingRadiusAt(clearing: SettlementClearing, ang: number) {
  const n = clearing.radii.length;
  const tau = Math.PI * 2;
  const norm = ((ang % tau) + tau) % tau;
  const pos = (norm / tau) * n;
  const i0 = Math.floor(pos) % n;
  const i1 = (i0 + 1) % n;
  const frac = pos - Math.floor(pos);
  return clearing.radii[i0] * (1 - frac) + clearing.radii[i1] * frac;
}

/** Radial fraction of a world point relative to a clearing (< 1 inside, > 1 outside). */
export function clearingFraction(clearing: SettlementClearing, wx: number, wy: number) {
  const dx = wx - clearing.cx, dy = wy - clearing.cy;
  const limit = clearing.maxR * 1.75;
  const dist2 = dx * dx + dy * dy;
  if (dist2 > limit * limit) return Infinity;
  if (dist2 < 1e-8) return 0;
  return Math.sqrt(dist2) / Math.max(0.01, clearingRadiusAt(clearing, Math.atan2(dy, dx)));
}
