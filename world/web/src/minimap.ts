/** Minimap renderer returning explicit projection state (no DOM expando properties). */
import { type TownId } from './repository-bindings.js';
import type { MapBounds } from './layout/types.js';
import type { Camera } from './camera.js';
import type { SkinTokens } from './skin-types.js';
import type { AppState, RepoRoad, World } from './world-types.js';
import { classifyMinimapRadar, paintRadarRing } from './minimap-radar';
import { PALETTES } from './constants.js';
import { P } from './iso-primitives.js';
import { weatherHex } from './math.js';
import { buildTileRasterGeom, sampleCoarseField, sampleBilinearCoarse } from './terrain-surface';
import { landElevation, type WorldCoast } from './world-coast.js';

function isoBounds(b: MapBounds) {
  const corners = [P(b.minX, b.minY), P(b.maxX, b.minY), P(b.maxX, b.maxY), P(b.minX, b.maxY)];
  return {
    minX: Math.min(...corners.map(p => p[0])) - 90,
    maxX: Math.max(...corners.map(p => p[0])) + 90,
    minY: Math.min(...corners.map(p => p[1])) - 60,
    maxY: Math.max(...corners.map(p => p[1])) + 60,
  };
}

export function shouldShowMinimap(world: World | null, cam: Camera) {
  if (!world || (world.townSiteCount ?? world.compounds.length) < 4 || !cam.w || !cam.h || cam.scale <= 0) return false;
  const iso = isoBounds(world.bounds);
  const worldW = Math.max(1, iso.maxX - iso.minX);
  const worldH = Math.max(1, iso.maxY - iso.minY);
  const visW = cam.w / cam.scale;
  const visH = cam.h / cam.scale;
  return visW < worldW * 0.85 || visH < worldH * 0.85;
}

export function computeMinimapProj(b: MapBounds, width: number, height: number) {
  const { minX, maxX, minY, maxY } = isoBounds(b);
  const s = Math.min((width - 14) / (maxX - minX), (height - 14) / (maxY - minY));
  return { s, ox: width * 0.5 - ((minX + maxX) * 0.5) * s, oy: height * 0.5 - ((minY + maxY) * 0.5) * s };
}

function drawMinimapRoads(mctx: CanvasRenderingContext2D, roads: RepoRoad[], mp: (x: number, y: number) => number[], dpr: number, mm: Readonly<Record<string, string>>) {
  for (const road of roads || []) {
    if (!road.onGround) continue;
    mctx.save();
    if ((road.ruin || 0) >= 0.5) mctx.setLineDash([3 * dpr, 2.5 * dpr]);
    const isMajor = road.kind === 'submodule' || road.grade >= 2;
    mctx.strokeStyle = road.kind === 'submodule' ? mm.roadSub : road.grade >= 2 ? mm.roadHigh : mm.roadLow;
    mctx.lineWidth = (isMajor ? 1.5 : 1.0) * dpr;
    mctx.beginPath();
    road.pts.forEach(([x, y], i) => {
      const [px, py] = mp(x, y);
      if (i) mctx.lineTo(px, py);
      else mctx.moveTo(px, py);
    });
    mctx.stroke();
    mctx.restore();
  }
}

const DEFAULT_MM = {
  bg: '#5a8243',
  roadSub: 'rgba(215,230,245,.82)',
  roadHigh: 'rgba(244,236,214,.74)',
  roadLow: 'rgba(226,214,182,.48)',
  viewport: '#fcfaf5',
  ruinTint: '#b5bab6',
};

const coastBitmaps = new WeakMap<WorldCoast, { key: string; canvas: HTMLCanvasElement }>();

function minimapCoastRgb(elev: number): [number, number, number] {
  if (elev >= 1.1) return [96, 138, 70];
  if (elev >= 0) return [198, 185, 144];
  if (elev > -1.8) return [52, 124, 152];
  return [26, 74, 110];
}

function drawMinimapCoast(
  mctx: CanvasRenderingContext2D,
  coast: WorldCoast,
  proj: { s: number; ox: number; oy: number },
  size: { width: number; height: number },
) {
  if (typeof document === 'undefined' || typeof ImageData === 'undefined') return false;
  const { width, height } = size;
  const key = `${coast.key}:${width}x${height}:${proj.s}:${proj.ox}:${proj.oy}`;
  const cached = coastBitmaps.get(coast);
  let canvas = cached?.key === key ? cached.canvas : undefined;
  if (!canvas) {
    canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext('2d')!;
    const img = ctx.createImageData(width, height);
    const view = { x: proj.ox, y: proj.oy, scale: proj.s, dpr: 1, w: width, h: height };
    const geom = buildTileRasterGeom(view, width, height, 1);
    const field = sampleCoarseField(geom, 3, (x, y) => landElevation(coast, x, y));
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const elev = sampleBilinearCoarse(field, x + 1, y + 1);
        const [r, g, b] = minimapCoastRgb(elev);
        const i = (y * width + x) * 4;
        img.data[i] = r; img.data[i+1] = g; img.data[i+2] = b; img.data[i+3] = 255;
      }
    }
    ctx.putImageData(img, 0, 0);
    coastBitmaps.set(coast, { key, canvas });
  }
  mctx.drawImage(canvas, 0, 0);
  return true;
}

function paintMinimapBackdrop(
  mctx: CanvasRenderingContext2D,
  world: World,
  proj: { s: number; ox: number; oy: number },
  spec: { width: number; height: number; bg: string },
) {
  if (spec.bg === DEFAULT_MM.bg && world.coast && drawMinimapCoast(mctx, world.coast, proj, spec)) return;
  mctx.fillStyle = spec.bg;
  mctx.fillRect(0, 0, spec.width, spec.height);
}

interface MinimapOptions {
  world: World | null; cam: Camera; width: number; height: number; visible: boolean;
  tokens?: SkinTokens['minimap']; nowMs?: number; reducedMotion?: boolean; merges?: TownId[];
  needsYouTowns?: ReadonlySet<TownId>;
}

function drawMinimapStatic(mctx: CanvasRenderingContext2D, opts: MinimapOptions) {
  const { world, cam, width, height, visible, tokens } = opts;
  if (!world || !visible || !width || !height) return null;
  const mm = { ...DEFAULT_MM, ...tokens };
  mctx.setTransform(1, 0, 0, 1, 0, 0);
  const proj = computeMinimapProj(world.bounds, width, height);
  paintMinimapBackdrop(mctx, world, proj, { width, height, bg: mm.bg });
  const mp = (x: number, y: number) => { const [px, py] = P(x, y); return [px * proj.s + proj.ox, py * proj.s + proj.oy]; };
  drawMinimapRoads(mctx, world.repoRoads, mp, cam.dpr, mm);
  for (const comp of world.compounds) {
    if (!comp.snap.founded) continue;
    const [x, y] = mp(comp.cx, comp.cy);
    const dotR = (2.4 + Math.min(1.85, comp.maturity) * 4.2) * cam.dpr;
    mctx.fillStyle = weatherHex(PALETTES.roofs[comp.appearanceSeed % PALETTES.roofs.length], comp.ruin || 0, mm.ruinTint || '#b5bab6', 0.85);
    mctx.beginPath(); mctx.arc(x, y, dotR, 0, 7); mctx.fill();
  }
  return proj;
}

function paintViewport(mctx: CanvasRenderingContext2D, cam: Camera, proj: NonNullable<AppState['minimapProj']>, color: string) {
  const vx1 = (0 - cam.x) / cam.scale * proj.s + proj.ox;
  const vy1 = (0 - cam.y) / cam.scale * proj.s + proj.oy;
  const vx2 = (cam.w - cam.x) / cam.scale * proj.s + proj.ox;
  const vy2 = (cam.h - cam.y) / cam.scale * proj.s + proj.oy;
  const rw = Math.max(6 * cam.dpr, vx2 - vx1);
  const rh = Math.max(4 * cam.dpr, vy2 - vy1);
  mctx.strokeStyle = color;
  mctx.lineWidth = 1.4 * cam.dpr;
  mctx.strokeRect((vx1 + vx2 - rw) * 0.5, (vy1 + vy2 - rh) * 0.5, rw, rh);
  return proj;
}

function paintMinimapOverlay(ctx: CanvasRenderingContext2D, opts: MinimapOptions, proj: NonNullable<AppState['minimapProj']>) {
  const { cam, world, tokens, nowMs = Date.now(), reducedMotion = false, merges = [], needsYouTowns } = opts;
  for (const comp of world!.compounds) {
    const kind = classifyMinimapRadar(comp, nowMs, merges.includes(comp.townId), needsYouTowns);
    if (!kind) continue;
    const [px, py] = P(comp.cx, comp.cy);
    paintRadarRing(ctx, { kind, x: px * proj.s + proj.ox, y: py * proj.s + proj.oy,
      radius: (2.4 + Math.min(1.85, comp.maturity) * 4.2) * cam.dpr, seed: comp.appearanceSeed },
    { nowMs, reducedMotion, dpr: cam.dpr, tokens });
  }
  paintViewport(ctx, cam, proj, tokens?.viewport || DEFAULT_MM.viewport);
}

export function drawMinimap(ctx: CanvasRenderingContext2D, opts: MinimapOptions) {
  const proj = drawMinimapStatic(ctx, opts);
  if (proj) paintMinimapOverlay(ctx, opts, proj);
  return proj;
}

/** Coast, roads and dots are rasterized only when the world, size or theme changes.
 * Camera moves and radar frames reuse that bitmap, on the existing throttled map clock. */
export function createMinimapPainter(ctx: CanvasRenderingContext2D, createCanvas = () => document.createElement('canvas')) {
  let previous: readonly unknown[] = [];
  let projection: AppState['minimapProj'] = null;
  let bitmap: HTMLCanvasElement | null = null;
  return (opts: MinimapOptions) => {
    const { cam, world, width, height, visible, tokens } = opts;
    if (!world || !visible || !width || !height) return null;
    const inputs = [world, width, height, tokens, cam.dpr];
    if (inputs.some((value, i) => value !== previous[i])) {
      bitmap ??= createCanvas();
      bitmap.width = width; bitmap.height = height;
      projection = drawMinimapStatic(bitmap.getContext('2d')!, opts);
      previous = inputs;
    }
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(bitmap!, 0, 0);
    if (projection) paintMinimapOverlay(ctx, opts, projection);
    return projection;
  };
}

export function minimapClickToCamera(proj: AppState['minimapProj'], clientX: number, clientY: number, rect: DOMRect, cam: Camera) {
  if (!proj || proj.s <= 0 || !rect.width || !rect.height) return null;
  const wx = (Math.max(0, Math.min(rect.width, clientX - rect.left)) * cam.dpr - proj.ox) / proj.s;
  const wy = (Math.max(0, Math.min(rect.height, clientY - rect.top)) * cam.dpr - proj.oy) / proj.s;
  return { x: cam.w * 0.5 - wx * cam.scale, y: cam.h * 0.5 - wy * cam.scale };
}
