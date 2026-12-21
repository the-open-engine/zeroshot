/**
 * Pure, stateless Isometric Canvas 2D Geometry Toolkit passed as `g` into every skin hook.
 *
 * All geometry primitives accept a single structured spec object (`{x, y, z, ...}`) for
 * readability, extensibility, and zero positional-argument confusion.
 */
import type { Position } from './layout/types.js';
import type { RoadFocus, RoadHighlight, RoadLayer, ScreenCamera } from './skin-types.js';
import type { Compound, RepoRoad, TerrainPass, World } from './world-types.js';

import { groundShadow, primitiveShadow, radialGlow, withGroundShadow } from './lighting/index';
import type { ShadowSpec } from './lighting/geometry';
import { forEachGroundRoad } from './road-focus.js';
import { faceAt, poly as polyImpl } from './iso-primitives.js';

type ProjectPoint = (x: number, y: number, z?: number) => number[];
interface IsoHelpers { P: ProjectPoint; shade(color: string, delta: number): string }
interface IsoPoint extends Position { z?: number; color: string }
interface IsoEllipse extends IsoPoint { rx: number; ry: number }
interface IsoBox extends IsoEllipse { h: number; shadow?: number | false; stroke?: string | null }
function boxImpl(ctx: CanvasRenderingContext2D, helpers: IsoHelpers, spec: IsoBox) {
  return slopedBoxImpl(ctx, helpers, {...spec, topRx: spec.rx, topRy: spec.ry});
}

function slopedBoxImpl(ctx: CanvasRenderingContext2D, helpers: IsoHelpers, spec: IsoBox & { topRx: number; topRy: number }) {
  const {P, shade} = helpers;
  const {x, y, z = 0, rx, ry, topRx, topRy, h, color, stroke = null} = spec;
  primitiveShadow(ctx, spec, h);
  const tl = P(x - topRx, y - topRy, z + h), tr = P(x + topRx, y - topRy, z + h);
  const br = P(x + topRx, y + topRy, z + h), bl = P(x - topRx, y + topRy, z + h);
  const blb = P(x - rx, y + ry, z), brb = P(x + rx, y + ry, z), trb = P(x + rx, y - ry, z);
  polyImpl(ctx, [bl, br, brb, blb], shade(color, -20), stroke, 0.75);
  polyImpl(ctx, [br, tr, trb, brb], shade(color, -5), stroke, 0.75);
  polyImpl(ctx, [tl, tr, br, bl], shade(color, 12), stroke, 0.75);
}

function hexPrismImpl(ctx: CanvasRenderingContext2D, helpers: IsoHelpers, spec: IsoBox) {
  const {P, shade} = helpers;
  const {x, y, z = 0, rx, ry, h, color, stroke = null} = spec;
  primitiveShadow(ctx, spec, h);
  const bot = [], top = [];
  for (let i = 0; i < 6; i++) {
    const a = (i / 6) * Math.PI * 2 + Math.PI / 6;
    const dx = Math.cos(a) * rx, dy = Math.sin(a) * ry;
    bot.push(P(x + dx, y + dy, z));
    top.push(P(x + dx, y + dy, z + h));
  }
  for (const [i, j, delta] of [[0, 1, -18], [1, 2, -26], [5, 0, -6]]) {
    polyImpl(ctx, [top[i], top[j], bot[j], bot[i]], shade(color, delta), stroke, 0.7);
  }
  polyImpl(ctx, top, shade(color, 12), stroke, 0.75);
}

type GlowSpec = IsoEllipse & { alpha?: number };

// Legacy skin API: also used for opaque pads and status markers, so keep its solid fill.
function glowEllipseImpl(ctx: CanvasRenderingContext2D, P: ProjectPoint, spec: GlowSpec) {
  const {x, y, z = 0, rx, ry, color, alpha = 0.25} = spec;
  const [px, py] = P(x, y, z);
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.ellipse(px, py, Math.max(1, rx), Math.max(1, ry), 0, 0, Math.PI * 2);
  ctx.fill();
  ctx.restore();
}

function softGlowImpl(ctx: CanvasRenderingContext2D, P: ProjectPoint, spec: GlowSpec) {
  const [x, y] = P(spec.x, spec.y, spec.z ?? 0);
  radialGlow(ctx, {...spec, x, y});
}

type CrystalSpec = IsoPoint & { r: number; h: number; glow?: string | null };

function crystalImpl(ctx: CanvasRenderingContext2D, helpers: IsoHelpers, spec: CrystalSpec) {
  const {P, shade} = helpers;
  const {x, y, z = 0, r, h, color, glow = null} = spec;
  primitiveShadow(ctx, {x, y, z, rx: r, ry: r}, h);
  const midZ = z + h * 0.42;
  const apex = P(x, y, z + h);
  const bL = P(x - r, y + r * 0.4, z), bC = P(x, y + r, z), bR = P(x + r, y - r * 0.3, z);
  const mL = P(x - r * 1.12, y + r * 0.45, midZ);
  const mC = P(x, y + r * 1.15, midZ);
  const mR = P(x + r * 1.12, y - r * 0.35, midZ);
  if (glow) softGlowImpl(ctx, P, {x, y, z: z + 1, rx: r * 36, ry: r * 18, color: glow, alpha: 0.28});
  polyImpl(ctx, [bL, bC, mC, mL], shade(color, -18));
  polyImpl(ctx, [bC, bR, mR, mC], shade(color, -4));
  polyImpl(ctx, [mL, mC, apex], shade(color, 14));
  polyImpl(ctx, [mC, mR, apex], shade(color, 32));
}

type RingSpec = IsoEllipse & { lw?: number; dash?: number[] | null };

function energyRingImpl(ctx: CanvasRenderingContext2D, P: ProjectPoint, spec: RingSpec) {
  const {x, y, z = 0, rx, ry, color, lw = 1.6, dash = null} = spec;
  const [px, py] = P(x, y, z);
  ctx.save();
  radialGlow(ctx, {x: px, y: py, rx: rx * 1.12, ry: ry * 1.12, color, alpha: 0.12});
  ctx.strokeStyle = color;
  ctx.lineWidth = lw;
  if (dash) ctx.setLineDash(dash);
  ctx.beginPath();
  ctx.ellipse(px, py, Math.max(1, rx), Math.max(1, ry), 0, 0, Math.PI * 2);
  ctx.stroke();
  ctx.restore();
}

type BeamSpec = { x1: number; y1: number; z1?: number; x2: number; y2: number; z2?: number; color: string; lw?: number; alpha?: number };

function beamImpl(ctx: CanvasRenderingContext2D, P: ProjectPoint, spec: BeamSpec) {
  const {x1, y1, z1 = 0, x2, y2, z2 = 0, color, lw = 2, alpha = 0.72} = spec;
  const [ax, ay] = P(x1, y1, z1), [bx, by] = P(x2, y2, z2);
  radialGlow(ctx, {x: ax, y: ay, rx: lw * 5, ry: lw * 5, color, alpha: alpha * 0.4});
  radialGlow(ctx, {x: bx, y: by, rx: lw * 5, ry: lw * 5, color, alpha: alpha * 0.4});
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.strokeStyle = color;
  ctx.lineWidth = lw;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(ax, ay);
  ctx.lineTo(bx, by);
  ctx.stroke();
  ctx.restore();
}

type SparkSpec = Position & { z?: number; t: number; seed?: number; color?: string; count?: number };

function sparkBurstImpl(ctx: CanvasRenderingContext2D, P: ProjectPoint, spec: SparkSpec) {
  const {x, y, z = 0, t, seed = 0, color = '#7ae8ff', count = 5} = spec;
  const [px, py] = P(x, y, z);
  ctx.save();
  ctx.strokeStyle = color;
  radialGlow(ctx, {x: px, y: py, rx: 12, ry: 9, color, alpha: 0.35});
  ctx.lineWidth = 1.25;
  ctx.lineCap = 'round';
  for (let i = 0; i < count; i++) {
    const phase = (t * 4.2 + seed * 0.37 + i * 0.29) % 1;
    const ang = (i / count) * Math.PI * 2 + seed * 1.1;
    const r0 = 1.5 + phase * 3.5, r1 = r0 + 4.5 * (1 - phase * 0.5);
    ctx.globalAlpha = (1 - phase) * 0.9;
    ctx.beginPath();
    ctx.moveTo(px + Math.cos(ang) * r0, py + Math.sin(ang) * r0 * 0.6 - phase * 3);
    ctx.lineTo(px + Math.cos(ang) * r1, py + Math.sin(ang) * r1 * 0.6 - phase * 5);
    ctx.stroke();
  }
  ctx.restore();
}

function strokeSeg(ctx: CanvasRenderingContext2D, a: number[], b: number[]) {
  ctx.beginPath();
  ctx.moveTo(a[0], a[1]);
  ctx.lineTo(b[0], b[1]);
  ctx.stroke();
}

type WireBoxSpec = Omit<IsoBox, 'color'> & {
  stroke: string;
  fill?: string | null;
  topFill?: string | null;
  leftFill?: string | null;
  rightFill?: string | null;
  solid?: boolean;
  lw?: number;
};

function wireBoxImpl(ctx: CanvasRenderingContext2D, P: ProjectPoint, spec: WireBoxSpec) {
  const {
    x, y, z = 0, rx, ry, h, stroke,
    fill = null, topFill = null, leftFill = null, rightFill = null,
    solid = false, lw = 1.1,
  } = spec;
  primitiveShadow(ctx, spec, h);
  const b = [P(x - rx, y - ry, z), P(x + rx, y - ry, z), P(x + rx, y + ry, z), P(x - rx, y + ry, z)];
  const t = [P(x - rx, y - ry, z + h), P(x + rx, y - ry, z + h), P(x + rx, y + ry, z + h), P(x - rx, y + ry, z + h)];
  const lf = leftFill ?? fill;
  const rf = rightFill ?? fill;
  const tf = topFill ?? fill;
  if (lf) polyImpl(ctx, [t[3], t[2], b[2], b[3]], lf);
  if (rf) polyImpl(ctx, [t[2], t[1], b[1], b[2]], rf);
  if (tf) polyImpl(ctx, [t[0], t[1], t[2], t[3]], tf);
  ctx.save();
  ctx.strokeStyle = stroke;
  ctx.lineWidth = lw;
  ctx.lineJoin = 'round';
  if (solid) {
    // Crisp architectural front & roof edges only (no cluttered back-face wireframe).
    ctx.beginPath();
    ctx.moveTo(t[0][0], t[0][1]);
    ctx.lineTo(t[1][0], t[1][1]);
    ctx.lineTo(t[2][0], t[2][1]);
    ctx.lineTo(t[3][0], t[3][1]);
    ctx.closePath();
    ctx.moveTo(b[3][0], b[3][1]);
    ctx.lineTo(b[2][0], b[2][1]);
    ctx.lineTo(b[1][0], b[1][1]);
    for (const idx of [1, 2, 3]) {
      ctx.moveTo(b[idx][0], b[idx][1]);
      ctx.lineTo(t[idx][0], t[idx][1]);
    }
    ctx.stroke();
  } else {
    for (let i = 0; i < 4; i++) {
      const nxt = (i + 1) % 4;
      strokeSeg(ctx, b[i], b[nxt]);
      strokeSeg(ctx, t[i], t[nxt]);
      strokeSeg(ctx, b[i], t[i]);
    }
  }
  ctx.restore();
}

type HazardBandSpec = { a: number[]; b: number[]; z0: number; z1: number; stripes?: number };

function hazardBandImpl(ctx: CanvasRenderingContext2D, spec: HazardBandSpec) {
  const {a, b, z0, z1, stripes = 4} = spec;
  for (let i = 0; i < stripes; i++) {
    const u0 = i / stripes, u1 = (i + 1) / stripes;
    const corners = [[u0, z0], [u1, z0], [u1, z1], [u0, z1]].map(([u, z]) => faceAt(a, b, u, z));
    polyImpl(ctx, corners, i % 2 === 0 ? '#e6a825' : '#232830');
  }
}

export function visibleTileBounds(cam: ScreenCamera) {
  const inv = (sx: number, sy: number) => {
    const wx = (sx - cam.x) / cam.scale, wy = (sy - cam.y) / cam.scale;
    return [(wx / 32 + wy / 16) / 2, (wy / 16 - wx / 32) / 2];
  };
  const pts = [inv(0, 0), inv(cam.w, 0), inv(cam.w, cam.h), inv(0, cam.h)];
  return {
    x0: Math.floor(Math.min(...pts.map(p => p[0]))) - 2,
    x1: Math.ceil(Math.max(...pts.map(p => p[0]))) + 2,
    y0: Math.floor(Math.min(...pts.map(p => p[1]))) - 2,
    y1: Math.ceil(Math.max(...pts.map(p => p[1]))) + 2,
    minWX: (0 - cam.x) / cam.scale - 40,
    maxWX: (cam.w - cam.x) / cam.scale + 40,
    minWY: (0 - cam.y) / cam.scale - 24,
    maxWY: (cam.h - cam.y) / cam.scale + 24,
  };
}

export function tracePolyline(ctx: CanvasRenderingContext2D, P: ProjectPoint, pts: number[][]) {
  ctx.beginPath();
  pts.forEach((pt, i) => {
    const [sx, sy] = P(pt[0], pt[1]);
    if (i) ctx.lineTo(sx, sy);
    else ctx.moveTo(sx, sy);
  });
}

export function beginTerrainPass(cache: TerrainPass, cam: ScreenCamera, fill: string) {
  const {tc, tctx} = cache;
  tctx.setTransform(1, 0, 0, 1, 0, 0);
  tctx.fillStyle = fill;
  tctx.fillRect(0, 0, tc.width, tc.height);
  tctx.setTransform(cam.dpr * cam.scale, 0, 0, cam.dpr * cam.scale, cam.dpr * cam.x, cam.dpr * cam.y);
  return {tctx, bounds: visibleTileBounds(cam)};
}

export function renderWorldGround(
  world: World | null,
  focus: RoadFocus,
  fns: {
    clearing?(comp: Compound): void;
    compoundRoads?(comp: Compound): void;
    regionalRoad(road: RepoRoad, options: RoadHighlight): void;
    compound(comp: Compound): void;
    organicRoad(layer: RoadLayer): void;
  },
) {
  if (!world) return;
  if (fns.clearing) for (const comp of world.compounds) fns.clearing(comp);
  if (fns.compoundRoads) for (const comp of world.compounds) fns.compoundRoads(comp);
  for (const n of world.freeNodes) n.districts.forEach(d => fns.organicRoad({pts: d.road, grade: 0, ruin: 0}));
  forEachGroundRoad(world.repoRoads || [], focus, fns.regionalRoad);
  for (const comp of world.compounds) fns.compound(comp);
}

export function createIsoKit<T extends IsoHelpers>(
  ctx: CanvasRenderingContext2D, cam: ScreenCamera, helpers: T,
) {
  const {P} = helpers;
  return Object.freeze({
    ctx,
    cam,
    ...helpers,
    groundShadow: (spec: ShadowSpec) => groundShadow(ctx, spec),
    withGroundShadow: <R>(spec: ShadowSpec, draw: () => R) => withGroundShadow(ctx, spec, draw),
    visibleTileBounds: () => visibleTileBounds(cam),
    beginTerrainPass: (cache: TerrainPass, fill: string) => beginTerrainPass(cache, cam, fill),
    renderWorldGround,
    tracePolyline: (pts: number[][]) => tracePolyline(ctx, P, pts),
    poly: (pts: number[][], fill: string | CanvasGradient | null, stroke: string | null = null, lw = 1) => polyImpl(ctx, pts, fill, stroke, lw),
    box: (spec: IsoBox) => boxImpl(ctx, helpers, spec),
    slopedBox: (spec: IsoBox & { topRx: number; topRy: number }) => slopedBoxImpl(ctx, helpers, spec),
    hexPrism: (spec: IsoBox) => hexPrismImpl(ctx, helpers, spec),
    crystal: (spec: CrystalSpec) => crystalImpl(ctx, helpers, spec),
    glowEllipse: (spec: GlowSpec) => glowEllipseImpl(ctx, P, spec),
    softGlow: (spec: GlowSpec) => softGlowImpl(ctx, P, spec),
    energyRing: (spec: RingSpec) => energyRingImpl(ctx, P, spec),
    beam: (spec: BeamSpec) => beamImpl(ctx, P, spec),
    sparkBurst: (spec: SparkSpec) => sparkBurstImpl(ctx, P, spec),
    wireBox: (spec: WireBoxSpec) => wireBoxImpl(ctx, P, spec),
    hazardBand: (spec: HazardBandSpec) => hazardBandImpl(ctx, spec),
  });
}
