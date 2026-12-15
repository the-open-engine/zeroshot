/** Continuous high-resolution AoE settlement ground succession and cached Path2D clearings for StarCraft and Blueprint skins. */
import { P } from './iso-primitives.js';
import { isRepo } from './selectors.js';
import { clearingFraction, clearingRadiusAt } from './settlement-clearing.js';
import type { SettlementClearing } from './settlement-clearing.js';
import { clamp01, clampByte, fbm2, lerp, qnoise, smoothstep } from './terrain-noise.js';
import type { Compound } from './world-types.js';

const pathCache = new WeakMap<SettlementClearing, Map<number, Path2D>>();

/** How far past a clearing's widest radius its woods and patch reach, in tiles. */
export const WOOD_PAD = 5;

export interface AoeTileSampleOpts {
  maturity: number;
  isFactory: boolean;
  ruin: number;
  others: SettlementClearing[];
}

function blendRgb(a: [number, number, number], b: [number, number, number], t: number, grain: number): [number, number, number] {
  const k = clamp01(t);
  return [
    clampByte(lerp(a[0], b[0], k) + grain),
    clampByte(lerp(a[1], b[1], k) + grain),
    clampByte(lerp(a[2], b[2], k) + grain),
  ];
}

function projectRing(clearing: SettlementClearing, scale: number): [number, number][] {
  const { cx, cy, pts } = clearing;
  return pts.map(([wx, wy]) => P(cx + (wx - cx) * scale, cy + (wy - cy) * scale));
}

function traceSmoothClosed(target: CanvasRenderingContext2D | Path2D, ring: [number, number][]) {
  const n = ring.length;
  if (n < 3) return;
  const last = ring[n - 1], first = ring[0];
  target.moveTo((last[0] + first[0]) * 0.5, (last[1] + first[1]) * 0.5);
  for (let i = 0; i < n; i++) {
    const cur = ring[i];
    const next = ring[(i + 1) % n];
    target.quadraticCurveTo(cur[0], cur[1], (cur[0] + next[0]) * 0.5, (cur[1] + next[1]) * 0.5);
  }
  target.closePath();
}

function cachedPath(clearing: SettlementClearing, scale: number): Path2D | null {
  if (typeof Path2D === 'undefined') return null;
  let byScale = pathCache.get(clearing);
  if (!byScale) { byScale = new Map(); pathCache.set(clearing, byScale); }
  let path = byScale.get(scale);
  if (!path) {
    path = new Path2D();
    traceSmoothClosed(path, projectRing(clearing, scale));
    byScale.set(scale, path);
  }
  return path;
}

function fillClearing(ctx: CanvasRenderingContext2D, clearing: SettlementClearing, scale: number, style: string) {
  ctx.fillStyle = style;
  const path = cachedPath(clearing, scale);
  if (path) { ctx.fill(path); return; }
  ctx.beginPath();
  traceSmoothClosed(ctx, projectRing(clearing, scale));
  ctx.fill();
}

function strokeClearing(
  ctx: CanvasRenderingContext2D,
  clearing: SettlementClearing,
  scale: number,
  opts: { color: string; width: number; dash?: number[] },
) {
  ctx.strokeStyle = opts.color;
  ctx.lineWidth = opts.width;
  if (opts.dash) ctx.setLineDash(opts.dash);
  const path = cachedPath(clearing, scale);
  if (path) { ctx.stroke(path); }
  else {
    ctx.beginPath();
    traceSmoothClosed(ctx, projectRing(clearing, scale));
    ctx.stroke();
  }
  if (opts.dash) ctx.setLineDash([]);
}

function insideAnotherClearing(others: SettlementClearing[], self: SettlementClearing, wx: number, wy: number) {
  for (const other of others) {
    if (other !== self && clearingFraction(other, wx, wy) < 1.02) return true;
  }
  return false;
}

function cityCobbleRgba(
  wx: number,
  wy: number,
  p: { civ: number; ruin: number; macro: number; micro: number; feather: number },
): [number, number, number, number] {
  const stoneT = clamp01((p.civ - 0.56) / 0.34);
  // Silky weathered travertine & compacted limestone terrace (zero low-res grid blocks; crisp stone joints render as vectors).
  const mottle = fbm2(wx * 0.58 + 4.1, wy * 0.58 - 3.3);
  const wear = (qnoise(wx * 1.45 - 2.4, wy * 1.45 + 5.1) - 0.5) * 11;
  const gravel = (qnoise(wx * 3.8 + 2.1, wy * 3.8 - 1.7) - 0.5) * 7.5 + p.micro * 8.5;
  const tone = lerp(p.macro, mottle, 0.52);

  const baseR = lerp(176, 198, tone) + wear + gravel;
  const baseG = lerp(170, 191, tone) + wear * 0.92 + gravel * 0.92;
  const baseB = lerp(147, 166, tone) + wear * 0.74 + gravel * 0.74;
  const ruinBase: [number, number, number] = [
    138 + wear * 0.65 + gravel * 0.6,
    147 + wear * 0.62 + gravel * 0.6,
    141 + wear * 0.6 + gravel * 0.55,
  ];
  let [r, g, b] = blendRgb([baseR, baseG, baseB], ruinBase, p.ruin * 1.12, 0);

  if (p.ruin >= 0.3) {
    const mossField = fbm2(wx * 0.44 - 2.1, wy * 0.44 + 4.3);
    const moss = smoothstep(0.58 - p.ruin * 0.22, 0.76 - p.ruin * 0.18, mossField);
    if (moss > 0.01) {
      r = clampByte(lerp(r, 92, moss * 0.72));
      g = clampByte(lerp(g, 128, moss * 0.72));
      b = clampByte(lerp(b, 78, moss * 0.72));
    }
  }
  return [r, g, b, clampByte((144 + stoneT * 52) * p.feather)];
}

function townEarthRgba(
  p: { civ: number; ruin: number; macro: number; micro: number; feather: number },
): [number, number, number, number] {
  const earthT = clamp01((p.civ - 0.26) / 0.42);
  const base: [number, number, number] = [
    lerp(164, 192, p.macro),
    lerp(154, 174, p.macro),
    lerp(106, 126, p.macro),
  ];
  const [r, g, b] = blendRgb(base, [120, 140, 112], p.ruin * 1.08, p.micro * 13);
  return [r, g, b, clampByte((94 + earthT * 68) * p.feather)];
}

function pastureRgba(
  p: { civ: number; ruin: number; macro: number; micro: number; feather: number },
): [number, number, number, number] | null {
  const campT = clamp01((p.civ - 0.04) / 0.36);
  const a = clampByte((22 + campT * 68) * p.feather);
  if (a < 6) return null;
  const meadow: [number, number, number] = [
    lerp(156, 182, p.macro),
    lerp(188, 206, p.macro),
    lerp(92, 106, p.macro),
  ];
  const [r, g, b] = blendRgb(meadow, [128, 146, 122], p.ruin * 1.12, p.micro * 9);
  return [r, g, b, a];
}

function mixRgba(
  a: [number, number, number, number],
  b: [number, number, number, number],
  t: number,
): [number, number, number, number] {
  const k = clamp01(t);
  return [
    clampByte(lerp(a[0], b[0], k)),
    clampByte(lerp(a[1], b[1], k)),
    clampByte(lerp(a[2], b[2], k)),
    clampByte(lerp(a[3], b[3], k)),
  ];
}

function settledInteriorRgba(
  wx: number,
  wy: number,
  p: { dist: number; edgeR: number; d: number; macro: number; civ: number; ruin: number },
): [number, number, number, number] | null {
  const feather = smoothstep(0.15, -2.15, p.d);
  if (feather < 0.02) return null;
  const micro = (qnoise(wx * 1.65 + 5.1, wy * 1.65 - 3.9) - 0.5) * 0.7
    + (qnoise(wx * 4.1 - 2.7, wy * 4.1 + 1.8) - 0.5) * 0.3;
  const frac = p.dist / Math.max(0.01, p.edgeR);
  const jitterFrac = frac + (p.macro - 0.5) * 0.22;

  const pasture = pastureRgba({ civ: p.civ, ruin: p.ruin, macro: p.macro, micro, feather });
  let cur: [number, number, number, number] = pasture ?? [164, 192, 98, 0];

  if (p.civ >= 0.26) {
    const earthFrac = 0.56 + clamp01((p.civ - 0.26) / 0.44) * 0.28;
    const earthBlend = smoothstep(earthFrac + 0.16, earthFrac - 0.14, jitterFrac);
    if (earthBlend > 0.01) {
      cur = mixRgba(cur, townEarthRgba({ civ: p.civ, ruin: p.ruin, macro: p.macro, micro, feather }), earthBlend);
    }
  }
  if (p.civ >= 0.56) {
    const stoneFrac = 0.54 + clamp01((p.civ - 0.56) / 0.36) * 0.24;
    const stoneBlend = smoothstep(stoneFrac + 0.14, stoneFrac - 0.14, jitterFrac);
    if (stoneBlend > 0.01) {
      cur = mixRgba(cur, cityCobbleRgba(wx, wy, { civ: p.civ, ruin: p.ruin, macro: p.macro, micro, feather }), stoneBlend);
    }
  }
  return cur[3] < 5 ? null : cur;
}

/** How far past the edge a town's woods reach; none below this grade. */
const woodReach = (civ: number) => (civ < 0.12 ? -Infinity : 1.4 + clamp01((civ - 0.12) / 0.52) * 3.1);
/** The most the edge noise below moves the edge, in tiles: both noises lie in [0, 1]. */
const EDGE_NOISE = 0.5 * 1.85 + 0.5 * 0.55;

function woodlandFloorRgba(wx: number, wy: number, d: number, civ: number): [number, number, number, number] | null {
  const reach = woodReach(civ);
  if (d > reach) return null;
  const grove = fbm2(wx * 0.21 + 3.4, wy * 0.21 - 4.1);
  const groveMask = smoothstep(0.35, 0.76, grove);
  if (groveMask < 0.02) return null;
  const ring = smoothstep(0.08, 1.05, d) * (1 - smoothstep(reach * 0.42, reach, d));
  const dapple = 0.58 + qnoise(wx * 1.45 - 1.4, wy * 1.45 + 6.2) * 0.28 + qnoise(wx * 3.4 + 2.7, wy * 3.4 - 4.1) * 0.14;
  const scale = clamp01((civ - 0.12) / 0.42);
  const a = clampByte(ring * groveMask * dapple * (34 + scale * 32));
  if (a < 4) return null;
  return [36, 70, 32, a];
}

/** Pure continuous color sampler for AoE settlement ground at world coordinates `(wx, wy)`. */
export function sampleAoeGroundPoint(
  clearing: SettlementClearing,
  wx: number,
  wy: number,
  opts: AoeTileSampleOpts,
): [number, number, number, number] | null {
  const dx = wx - clearing.cx, dy = wy - clearing.cy;
  const dist = Math.sqrt(dx * dx + dy * dy);
  if (dist > clearing.maxR + WOOD_PAD) return null;
  const edgeR = dist < 1e-4 ? clearing.radii[0] : clearingRadiusAt(clearing, Math.atan2(dy, dx));
  const civ = opts.isFactory ? Math.max(opts.maturity, opts.maturity + 0.12) : opts.maturity;
  // Past the noisiest edge and the woods' reach nothing is painted: skip the noise there.
  const nearest = dist - edgeR - EDGE_NOISE - 1e-6;
  if (nearest >= 0.15 && nearest > woodReach(civ)) return null;
  const macro = fbm2(wx * 0.24 + 3.1, wy * 0.24 - 1.7);
  const fineEdge = (qnoise(wx * 0.68 - 2.3, wy * 0.68 + 4.2) - 0.5) * 0.55;
  const d = dist - edgeR + (macro - 0.5) * 1.85 + fineEdge;
  if (d < 0.15) {
    return settledInteriorRgba(wx, wy, { dist, edgeR, d, macro, civ, ruin: opts.ruin });
  }
  if (d >= 0.05 && !insideAnotherClearing(opts.others, clearing, wx, wy)) {
    return woodlandFloorRgba(wx, wy, d, civ);
  }
  return null;
}

/** Pure tile-center color sampler for AoE terrain succession (exported for unit tests). */
export function sampleAoeGroundTile(
  clearing: SettlementClearing,
  tx: number,
  ty: number,
  opts: AoeTileSampleOpts,
): [number, number, number, number] | null {
  return sampleAoeGroundPoint(clearing, tx + 0.5, ty + 0.5, opts);
}

function civicProfile(comp: Compound) {
  const isFactory = !isRepo(comp.f);
  const civ = isFactory ? Math.max(comp.maturity, comp.maturity + 0.12) : comp.maturity;
  return { isFactory, civ, t: clamp01((civ - 0.08) / 0.72), ruined: (comp.ruin || 0) >= 0.5 };
}

function starcraftClearingStyle(comp: Compound) {
  const { isFactory, civ, t, ruined } = civicProfile(comp);
  const rgb = ruined ? '150,102,188' : isFactory ? '245,182,56' : '56,217,245';
  const fillRgb = ruined ? '38,24,52' : '16,26,38';
  return {
    civ, t,
    fill: `rgba(${fillRgb},${(0.16 + t * 0.26).toFixed(2)})`,
    core: `rgba(34,48,66,${(0.24 + t * 0.18).toFixed(2)})`,
    halo: `rgba(${rgb},${(0.04 + t * 0.08).toFixed(2)})`,
    border: `rgba(${rgb},${(0.20 + t * 0.24).toFixed(2)})`,
    innerBorder: `rgba(${rgb},${(0.14 + t * 0.16).toFixed(2)})`,
  };
}

/** Size-scaled orbital landing zone + fortified inner tarmac apron for the StarCraft skin. */
export function drawStarcraftClearing(ctx: CanvasRenderingContext2D, comp: Compound) {
  const clearing = comp.clearing;
  if (!clearing || !comp.snap.founded) return;
  const st = starcraftClearingStyle(comp);
  ctx.save();
  fillClearing(ctx, clearing, 1.0, st.fill);
  if (st.civ >= 0.55) {
    fillClearing(ctx, clearing, 0.58, st.core);
    strokeClearing(ctx, clearing, 0.58, { color: st.innerBorder, width: 1.5, dash: [8, 8] });
  }
  if (st.t > 0.18) strokeClearing(ctx, clearing, 1.015, { color: st.halo, width: 4 + st.t * 8 });
  strokeClearing(ctx, clearing, 1.0, { color: st.border, width: 1.4 + st.t * 1.2, dash: st.t < 0.25 ? [8, 10] : [16, 10] });
  ctx.restore();
}

function blueprintClearingStyle(comp: Compound) {
  const { isFactory, civ, t, ruined } = civicProfile(comp);
  const rgb = ruined ? '148,180,210' : isFactory ? '255,204,92' : '116,214,255';
  return {
    civ, t,
    fill: `rgba(${rgb},${(0.06 + t * 0.09).toFixed(3)})`,
    border: `rgba(${rgb},${(0.36 + t * 0.34).toFixed(2)})`,
    setback: `rgba(${rgb},${(0.22 + t * 0.22).toFixed(2)})`,
  };
}

/** Size-scaled architectural CAD property parcel + inner zoning setback for the Blueprint skin. */
export function drawBlueprintClearing(ctx: CanvasRenderingContext2D, comp: Compound) {
  const clearing = comp.clearing;
  if (!clearing || !comp.snap.founded) return;
  const st = blueprintClearingStyle(comp);
  ctx.save();
  fillClearing(ctx, clearing, 1.0, st.fill);
  if (st.civ >= 0.55) strokeClearing(ctx, clearing, 0.6, { color: st.setback, width: 1.4, dash: [8, 8] });
  strokeClearing(ctx, clearing, 1.0, { color: st.border, width: 1.6 + st.t * 1.2, dash: [20, 8, 4, 8] });
  ctx.restore();
}
