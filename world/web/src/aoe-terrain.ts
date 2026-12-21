/** Continuous painterly AoE sunlit meadow, hue-shifted hillshading, crisp coastal bluffs, and ocean tile renderer. */
import type { ScreenCamera } from './skin-types.js';
import { visibleTileBounds } from './iso-kit.js';
import { clamp01, clampByte, fastHash, fbm3Grad, lerp, qnoise, smoothstep, type NoiseGrad } from './terrain-noise.js';
import { buildTileRasterGeom, fillTileFromCoarse, fillTileRgb, finishTerrainTile, paintPaddedTerrain, sampleCoarseField } from './terrain-surface.js';
import { landElevationSlice, sliceCoastForBounds, writeOceanRgb, type CoastSlice, type WorldCoast } from './world-coast.js';

import { coastField } from './coast-field';
import { paintNativeGround, type ViewportLayer } from './native-ground';
import { CPU_SHADER, type TileShader } from './ground/shader';
import { SUN_X, SUN_Y } from './lighting/geometry';

const TOPO: NoiseGrad = [0, 0, 0];


function writeMeadowRgb(wx: number, wy: number, out: [number, number, number]) {
  fbm3Grad(wx * 0.052 + 4.3, wy * 0.052 - 7.1, TOPO);
  const h = TOPO[0];
  const rawLit = (-TOPO[1] * SUN_X - TOPO[2] * SUN_Y) * 2.35;
  const lit = rawLit < -1 ? -1 : rawLit > 1 ? 1 : rawLit;
  const bio = qnoise(wx * 0.088 - 11.4 + (h - 0.5) * 0.65, wy * 0.088 + 6.2);
  const upland = clamp01(bio * 0.66 + h * 0.42 - 0.06);

  let r: number, g: number, b: number;
  if (upland < 0.5) {
    const t = upland * 2;
    r = lerp(78, 105, t); g = lerp(122, 148, t); b = lerp(61, 73, t);
  } else {
    const t = (upland - 0.5) * 2;
    r = lerp(105, 136, t); g = lerp(148, 169, t); b = lerp(73, 83, t);
  }
  const clump = (qnoise(wx * 0.84 + 1.9, wy * 0.84 - 3.4) - 0.5) * 9.5;
  const blade = (qnoise(wx * 2.9 - 5.1, wy * 2.9 + 2.8) - 0.5) * 7.2;
  const turf = clump + blade;
  // Hue-shifted sunlight: warm golden-yellow sunlit crests, cool sky-tinted emerald lee slopes.
  const shadeR = lit >= 0 ? lit * 16.5 : lit * 13.5;
  const shadeG = lit >= 0 ? lit * 15.0 : lit * 8.5;
  const shadeB = lit >= 0 ? lit * 2.5 : lit * 1.0;
  out[0] = clampByte(r + shadeR + turf * 0.9);
  out[1] = clampByte(g + shadeG + turf);
  out[2] = clampByte(b + shadeB + turf * 0.65);
}

const TMP_MEADOW: [number, number, number] = [0, 0, 0];

function writeShoreRgb(wx: number, wy: number, elev: number, coastLit: number, out: [number, number, number]) {
  const beachVar = qnoise(wx * 0.11 + 5.1, wy * 0.11 - 6.3);
  const sandEdge = lerp(0.24, 0.78, beachVar);
  const micro = (qnoise(wx * 2.4 + 2.3, wy * 2.4 - 1.4) - 0.5) * 13;
  const wet = smoothstep(0.0, 0.16, elev);
  // Steeper headlands expose warm slate-limestone coastal rock; coves keep bright cream-gold sand.
  const rocky = 1 - smoothstep(0.18, 0.48, beachVar);
  const dryR = lerp(220, 164, rocky * 0.62);
  const dryG = lerp(205, 158, rocky * 0.62);
  const dryB = lerp(160, 136, rocky * 0.62);
  const sandR = lerp(158, dryR, wet) + micro * 0.92 + coastLit * 12;
  const sandG = lerp(144, dryG, wet) + micro * 0.86 + coastLit * 10;
  const sandB = lerp(110, dryB, wet) + micro * 0.68 + coastLit * 5;

  if (elev <= sandEdge * 0.78) {
    out[0] = clampByte(sandR);
    out[1] = clampByte(sandG);
    out[2] = clampByte(sandB);
    return;
  }
  writeMeadowRgb(wx, wy, TMP_MEADOW);
  const edgeWobble = micro * 0.02;
  const bluffT = smoothstep(sandEdge * 0.78, sandEdge + 0.52, elev + edgeWobble);
  const grassT = smoothstep(sandEdge + 0.30, 2.05, elev + edgeWobble * 0.65);
  // Subtle sculpted coastal turf escarpment catching ENE sun / casting SW shadow along the bluff rim.
  const bluffLip = bluffT * (1 - grassT) * coastLit * 16;
  const dr = lerp(sandR, 142, bluffT) + bluffLip;
  const dg = lerp(sandG, 164, bluffT) + bluffLip * 0.9;
  const db = lerp(sandB, 88, bluffT) + bluffLip * 0.35;
  out[0] = clampByte(lerp(dr, TMP_MEADOW[0], grassT));
  out[1] = clampByte(lerp(dg, TMP_MEADOW[1], grassT));
  out[2] = clampByte(lerp(db, TMP_MEADOW[2], grassT));
}

/** Pure continuous AoE terrain color sampler at world coordinates `(wx, wy)` and optional coastal elevation. */
export function sampleAoeTerrainRgb(wx: number, wy: number, elev: number, out: [number, number, number], coastLit = 0) {
  if (elev >= 2.2) { writeMeadowRgb(wx, wy, out); return; }
  if (elev < 0) { writeOceanRgb(wx, wy, elev, out, coastLit); return; }
  writeShoreRgb(wx, wy, elev, coastLit, out);
}

const RIPPLE_THRESHOLD = 0.977;

interface DetailPaths {
  dark: Path2D;
  lit: Path2D;
  flowers: Path2D;
  ripples: Path2D;
}

function addGrassTuft(sx: number, sy: number, h: number, paths: DetailPaths) {
  const lean = (h - 0.5) * 2.4;
  const s = 0.78 + h * 0.42;
  paths.dark.moveTo(sx - 2.1 * s, sy + 0.5); paths.dark.quadraticCurveTo(sx - 3.0 * s, sy - 2.2 * s, sx - 3.6 * s + lean, sy - 4.1 * s);
  paths.dark.moveTo(sx + 0.4 * s, sy + 0.7); paths.dark.quadraticCurveTo(sx + 0.9 * s, sy - 2.0 * s, sx + 1.5 * s + lean, sy - 3.8 * s);
  paths.lit.moveTo(sx - 0.7 * s, sy + 0.4); paths.lit.quadraticCurveTo(sx - 0.1 * s, sy - 2.5 * s, sx + 0.5 * s + lean, sy - 4.6 * s);
  paths.lit.moveTo(sx + 1.9 * s, sy + 0.3); paths.lit.quadraticCurveTo(sx + 2.8 * s, sy - 1.6 * s, sx + 3.8 * s + lean, sy - 3.2 * s);
  if (h > 0.925) {
    paths.flowers.moveTo(sx + 3.2, sy - 2.1);
    paths.flowers.arc(sx + 2.2, sy - 2.1, 0.92, 0, Math.PI * 2);
  }
}

// A tapered face gives the wave a lit side. Nearby marks share a wind direction across tile boundaries.
function rippleFace(path: Path2D, x: number, y: number, length: number, slope: number) {
  const rise = length * slope;
  const arc = length * 0.15;
  path.moveTo(x, y);
  path.quadraticCurveTo(x + length * 0.45, y + rise * 0.45 - arc, x + length, y + rise);
  path.quadraticCurveTo(x + length * 0.62, y + rise * 0.62 + arc * 0.18, x, y);
  path.closePath();
}

function addRippleGroup(path: Path2D, wx: number, wy: number) {
  const wind = qnoise(wx * 0.13 + 2.3, wy * 0.14);
  if (wind < 0.4) return;
  const x = (wx - wy) * 32, y = (wx + wy) * 16;
  const length = 19 + fastHash(Math.floor(wx) + 7, Math.floor(wy) + 61) * 17;
  const slope = -0.38 + wind * 0.5;
  rippleFace(path, x, y, length, slope);
  if (wind > 0.58) rippleFace(path, x - length * 0.32, y + length * 0.26, length * 0.56, slope);
}

function sampleDetailCell(
  x: number,
  y: number,
  kind: 'sea' | 'land' | CoastSlice,
  drawGrass: boolean,
  paths: DetailPaths,
) {
  const r = fastHash(x * 3 + 11, y * 3 - 7);
  const canDrawGrass = drawGrass && kind !== 'sea';
  if (r < (canDrawGrass ? 0.68 : RIPPLE_THRESHOLD)) return;
  const jx = x + 0.12 + fastHash(x + 29, y - 13) * 0.76;
  const jy = y + 0.12 + fastHash(y + 41, x + 5) * 0.76;
  const elev = kind === 'land' ? 10 : kind === 'sea' ? -12 : landElevationSlice(kind, jx, jy);
  if (elev >= 1.85 && drawGrass) {
    addGrassTuft((jx - jy) * 32, (jx + jy) * 16, fastHash(x - 19, y + 37), paths);
  } else if (elev < -2 && r >= RIPPLE_THRESHOLD) {
    addRippleGroup(paths.ripples, jx, jy);
  }
}

function paintTileDetails(
  tctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  kind: 'sea' | 'land' | CoastSlice,
) {
  const dScale = cam.scale * cam.dpr;
  if (typeof Path2D === 'undefined' || dScale < 0.34) return;
  const b = visibleTileBounds(cam);
  const paths: DetailPaths = { dark: new Path2D(), lit: new Path2D(), flowers: new Path2D(), ripples: new Path2D() };
  const grassFade = smoothstep(0.46, 1.05, dScale);
  const drawGrass = grassFade > 0.02;

  for (let y = b.y0; y <= b.y1; y++) {
    for (let x = b.x0; x <= b.x1; x++) sampleDetailCell(x, y, kind, drawGrass, paths);
  }
  drawDetailPaths(tctx, dScale, paths);
}

function drawDetailPaths(tctx: CanvasRenderingContext2D, dScale: number, paths: DetailPaths) {
  const grassFade = smoothstep(0.46, 1.05, dScale);
  tctx.save();
  tctx.lineCap = 'round';
  const zoomDamp = 1 / Math.max(1, Math.sqrt(dScale * 0.55));
  if (grassFade > 0.02) {
    tctx.lineWidth = 0.88 * zoomDamp;
    tctx.strokeStyle = `rgba(48,84,42,${(0.24 * grassFade).toFixed(3)})`; tctx.stroke(paths.dark);
    tctx.strokeStyle = `rgba(186,216,114,${(0.34 * grassFade).toFixed(3)})`; tctx.stroke(paths.lit);
    tctx.fillStyle = `rgba(250,240,188,${(0.54 * grassFade).toFixed(3)})`; tctx.fill(paths.flowers);
  }
  tctx.fillStyle = `rgba(167,203,205,${0.31 * smoothstep(0.34, 0.8, dScale)})`;
  tctx.fill(paths.ripples);
  tctx.restore();
}

const detailBlocksByCoast = new WeakMap<WorldCoast, Map<string, DetailPaths>>();
const landDetailBlocks = new Map<string, DetailPaths>();

function detailsFor(coast: WorldCoast | null | undefined, x: number, y: number, grass: boolean) {
  let cache = coast ? detailBlocksByCoast.get(coast) : landDetailBlocks;
  if (!cache && coast) {
    cache = new Map<string, DetailPaths>();
    detailBlocksByCoast.set(coast, cache);
  }
  const key = `${x},${y},${grass ? 1 : 0}`;
  let paths = cache!.get(key);
  if (paths) return paths;
  const slice = coast ? sliceCoastForBounds(coast, { minWx: x, maxWx: x + 16, minWy: y, maxWy: y + 16 }) : 'land';
  paths = { dark: new Path2D(), lit: new Path2D(), flowers: new Path2D(), ripples: new Path2D() };
  for (let j = y; j < y + 16; j++) for (let i = x; i < x + 16; i++) sampleDetailCell(i, j, slice, grass, paths);
  if (cache!.size >= 512) cache!.delete(cache!.keys().next().value!);
  cache!.set(key, paths);
  return paths;
}

function drawViewportDetails(ctx: CanvasRenderingContext2D, cam: ScreenCamera, coast?: WorldCoast | null) {
  const scale = cam.scale * cam.dpr;
  if (scale < 0.34 || typeof Path2D === 'undefined') return;
  const b = visibleTileBounds(cam), grass = smoothstep(0.46, 1.05, scale) > 0.02;
  for (let y = Math.floor(b.y0 / 16) * 16; y <= b.y1; y += 16) {
    for (let x = Math.floor(b.x0 / 16) * 16; x <= b.x1; x += 16) {
      const sx = cam.x + (x - y) * 32 * cam.scale, sy = cam.y + (x + y) * 16 * cam.scale;
      const pad = 560 * cam.scale;
      if (sx + pad < 0 || sx - pad > cam.w || sy + pad < 0 || sy - 32 * cam.scale > cam.h) continue;
      drawDetailPaths(ctx, scale, detailsFor(coast, x, y, grass));
    }
  }
}

const coastContent = new WeakMap<WorldCoast, string>();

/** What the native terrain shows. A rebuilt world carries a new coast object for the same land. */
export function coastContentKey(coast?: WorldCoast | null) {
  if (!coast) return 'land';
  let key = coastContent.get(coast);
  if (key === undefined) {
    key = JSON.stringify([coast.lobes, coast.roadSegs]);
    coastContent.set(coast, key);
  }
  return key;
}

export function drawNativeTerrain(
  ctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  coast: WorldCoast | null | undefined,
  view: ViewportLayer,
  interactive = false,
) {
  const settled = view(ctx, cam, coastContentKey(coast), draw => {
    const grid = coast && coastField(coast, cam);
    if (grid) draw({ kind: 'geography', grid });
    else draw({ kind: coast ? 'sea' : 'land' });
  }, interactive);
  if (!interactive) {
    finishTerrainTile(ctx, cam, Math.round(cam.w * cam.dpr), Math.round(cam.h * cam.dpr), 0.09);
    drawViewportDetails(ctx, cam, coast);
  }
  return settled;
}

const OPEN_SEA = { x: 0, y: 0, step: 1, width: 1, height: 1, data: new Float32Array([-16]) };

export function drawNativeContours(
  ctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  coast: WorldCoast | null | undefined,
  view: ViewportLayer,
  interactive = false,
) {
  return view(ctx, cam, `contours ${coast ? coastContentKey(coast) : 'sea'}`, draw => {
    draw({ kind: 'contours', grid: (coast && coastField(coast, cam, false)) || OPEN_SEA });
  }, interactive);
}

const coastKeys = new WeakMap<WorldCoast, Map<string, string>>();

// Cache by the coast that can affect this tile, so a new town elsewhere leaves its pixels reusable.
export function terrainMaterialKey(cam: ScreenCamera, coast?: WorldCoast | null, flatInland = true) {
  if (!coast) return 'land';
  let keys = coastKeys.get(coast);
  if (!keys) { keys = new Map(); coastKeys.set(coast, keys); }
  const location = `${cam.scale}:${cam.x}:${cam.y}:${flatInland}`;
  const hit = keys.get(location);
  if (hit) return hit;
  const slice = sliceCoastForBounds(coast, buildTileRasterGeom(cam, cam.w, cam.h, 1).bounds, { flatInland });
  const key = typeof slice === 'string' ? slice : JSON.stringify([slice.lobes, slice.roadSegs]);
  if (keys.size >= 512) keys.delete(keys.keys().next().value!);
  keys.set(location, key);
  return key;
}

/** Paint one continuous sunlit AoE ground/coast/sea terrain tile into `tctx` for `cam`. */
export function paintAoeTerrain(
  tctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  width: number,
  height: number,
  { coast, shader = CPU_SHADER }: { coast?: WorldCoast | null; shader?: TileShader } = {},
) {
  const geom = buildTileRasterGeom(cam, width, height, 1);
  const tileKind = coast ? sliceCoastForBounds(coast, geom.bounds) : 'land';
  const coastGradNorm = Math.max(0.4, (cam.scale * cam.dpr) * 1.8);
  const coarse = typeof tileKind === 'object' ? sampleCoarseField(geom, 8, (wx, wy) => landElevationSlice(tileKind, wx, wy)) : null;
  if (shader.kind === 'webgl') {
    paintNativeGround(tctx, cam, coarse
      ? { kind: 'coast', grid: { width: coarse.cw, height: coarse.ch, data: coarse.values } }
      : { kind: tileKind === 'sea' ? 'sea' : 'land' }, shader.renderer);
    finishTerrainTile(tctx, cam, width, height, 0.09);
  } else {
    paintPaddedTerrain(tctx, cam, { width, height, fallback: coast ? '#1b4a6e' : '#6a944c', grainAlpha: 0.09 }, (data, geom) => {
      if (tileKind === 'sea') {
        fillTileRgb(data, geom, (wx, wy, rgb) => writeOceanRgb(wx, wy, -5, rgb));
        return;
      }
      if (!coarse) { fillTileRgb(data, geom, writeMeadowRgb); return; }
      fillTileFromCoarse(data, geom, coarse, (wx, wy, baseElev, grad, rgb) => {
        // The noise displacement is bounded by 0.16 elevation units.
        if (baseElev < -5.16) { writeOceanRgb(wx, wy, baseElev, rgb); return; }
        if (baseElev > 2.36) { writeMeadowRgb(wx, wy, rgb); return; }
        const detail = (qnoise(wx * 0.85 + 2.7, wy * 0.85 - 4.3) - 0.5) * 0.32;
        const rawCoastLit = (-grad[0] * 0.78 + grad[1] * 0.62) * coastGradNorm;
        const coastLit = rawCoastLit < -1 ? -1 : rawCoastLit > 1 ? 1 : rawCoastLit;
        sampleAoeTerrainRgb(wx, wy, baseElev + detail, rgb, coastLit);
      });
    });
  }
  paintTileDetails(tctx, cam, tileKind);
}
