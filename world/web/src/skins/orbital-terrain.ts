/** Continuous geological canyon terrain renderer for the Orbital theme. */
import type { ViewportLayer } from '../native-ground';
import type { ScreenCamera } from '../skin-types.js';
import { visibleTileBounds } from '../iso-kit.js';
import { clamp01, clampByte, fastHash, fbm3, fbm3Grad, lerp, qnoise, qnoiseGrad, smoothstep, type NoiseGrad } from '../terrain-noise.js';
import { fillTileFromCoarse, finishTerrainTile, paintPaddedTerrain, sampleCoarseField } from '../terrain-surface.js';

import { SUN_X, SUN_Y } from '../lighting/geometry';

const TOPO: NoiseGrad = [0, 0, 0];
const RIDGE: NoiseGrad = [0, 0, 0];


function shadeCanyonPixel(
  wx: number,
  wy: number,
  h: number,
  macroLit: number,
  out: [number, number, number],
) {
  // Rotate and warp ridge field by macro topography so canyon escarpments wind organically with zero axis alignment.
  const rx = (0.8 * wx - 0.6 * wy) * 0.095 + (h - 0.5) * 1.9 + 14.3;
  const ry = (0.6 * wx + 0.8 * wy) * 0.095 - (h - 0.5) * 1.6 - 8.9;
  qnoiseGrad(rx, ry, RIDGE);

  const rDelta = RIDGE[0] - 0.5;
  const ridgeVal = 1 - Math.abs(rDelta) * 2;
  const ridgeSign = rDelta >= 0 ? -2 : 2;
  const rgx = (0.8 * RIDGE[1] + 0.6 * RIDGE[2]) * 0.095;
  const rgy = (-0.6 * RIDGE[1] + 0.8 * RIDGE[2]) * 0.095;

  const strataPhase = h * 20.5;
  const strataEdge = Math.cos(strataPhase);
  const terraced = clamp01(h * 0.78 + ridgeVal * ridgeVal * 0.22 + Math.sin(strataPhase) * 0.018);
  const ridgeLit = (-rgx * SUN_X - rgy * SUN_Y) * ridgeSign * ridgeVal * 7.5;
  const rawLit = macroLit * (1 + strataEdge * 0.42) + ridgeLit;
  const lit = rawLit < -1 ? -1 : rawLit > 1 ? 1 : rawLit;

  const uWind = wx * 0.86 - wy * 0.51;
  const vWind = wx * 0.51 + wy * 0.86;
  const dune = qnoise(uWind * 0.14 + 2.1, vWind * 0.48 - 4.4);
  const grit = (qnoise(wx * 2.4 + 3.1, wy * 2.4 - 2.4) - 0.5) * 11
    + (qnoise(wx * 5.8 - 1.7, wy * 5.8 + 4.3) - 0.5) * 6;

  const blend = clamp01(terraced * 0.76 + dune * 0.24);
  let r: number, g: number, b: number;
  if (blend < 0.5) {
    const t = blend * 2;
    r = lerp(55, 81, t); g = lerp(39, 57, t); b = lerp(34, 43, t);
  } else {
    const t = (blend - 0.5) * 2;
    r = lerp(81, 110, t); g = lerp(57, 77, t); b = lerp(43, 55, t);
  }

  // Hue-shifted Mars sun: warm rust-ochre sunlit mesa rims, cool deep dusty-umber lee scarps.
  const rimGlint = Math.max(0, lit) * Math.max(0, strataEdge) * 6.5;
  const lr = lit >= 0 ? lit * 18.0 + rimGlint : lit * 13.0;
  const lg = lit >= 0 ? lit * 12.5 + rimGlint * 0.72 : lit * 9.5;
  const lb = lit >= 0 ? lit * 6.5 + rimGlint * 0.45 : lit * 5.5;
  out[0] = clampByte(r + lr + grit);
  out[1] = clampByte(g + lg + grit * 0.78);
  out[2] = clampByte(b + lb + grit * 0.62);
}

/** Pure continuous geological sandstone/basalt canyon RGB sampler at world coordinates `(wx, wy)`. */
export function sampleCanyonRgb(wx: number, wy: number, out: [number, number, number]) {
  fbm3Grad(wx * 0.058 - 3.2, wy * 0.058 + 5.7, TOPO);
  const macroLit = (-TOPO[1] * SUN_X - TOPO[2] * SUN_Y) * 1.65;
  shadeCanyonPixel(wx, wy, TOPO[0], macroLit, out);
}

interface CanyonPaths {
  fissures: Path2D;
  ridges: Path2D;
  hollows: Path2D;
}

function sampleCanyonCell(x: number, y: number, paths: CanyonPaths) {
  const r = fastHash(x * 5 + 17, y * 5 - 11);
  if (r < 0.78) return;
  const jx = x + 0.12 + fastHash(x + 31, y - 7) * 0.76;
  const jy = y + 0.12 + fastHash(y + 19, x + 23) * 0.76;
  const sx = (jx - jy) * 32;
  const sy = (jx + jy) * 16;
  if (r > 0.945) {
    const rad = 3.2 + fastHash(x - 9, y + 41) * 4.2;
    paths.hollows.moveTo(sx + rad, sy);
    paths.hollows.ellipse(sx, sy, rad, rad * 0.48, 0, 0, Math.PI * 2);
  } else if (r > 0.87) {
    const len = 6 + fastHash(x + 43, y - 19) * 9;
    const bend = (fastHash(y - 29, x + 13) - 0.5) * 4;
    paths.fissures.moveTo(sx - len * 0.5, sy - 1);
    paths.fissures.lineTo(sx, sy + bend * 0.5);
    paths.fissures.lineTo(sx + len * 0.5, sy + 1.5);
  } else {
    const len = 7 + fastHash(x - 13, y - 37) * 9;
    paths.ridges.moveTo(sx - len * 0.5, sy + 0.8);
    paths.ridges.lineTo(sx + len * 0.5, sy - 1.2);
  }
}

// Paths use map coordinates. Only a change in the visible cells needs a new set.
let lastDetails: { bounds: ReturnType<typeof visibleTileBounds>; paths: CanyonPaths } | undefined;

function canyonDetails(cam: ScreenCamera) {
  const b = visibleTileBounds(cam);
  if (lastDetails) {
    const prev = lastDetails.bounds;
    if (b.x0 === prev.x0 && b.x1 === prev.x1 && b.y0 === prev.y0 && b.y1 === prev.y1) return lastDetails.paths;
  }
  const paths: CanyonPaths = { fissures: new Path2D(), ridges: new Path2D(), hollows: new Path2D() };
  for (let y = b.y0; y <= b.y1; y++) {
    for (let x = b.x0; x <= b.x1; x++) sampleCanyonCell(x, y, paths);
  }
  lastDetails = { bounds: b, paths };
  return paths;
}

function paintCanyonDetails(tctx: CanvasRenderingContext2D, cam: ScreenCamera) {
  const dScale = cam.scale * cam.dpr;
  if (typeof Path2D === 'undefined' || dScale < 0.42) return;
  const paths = canyonDetails(cam);
  const fade = smoothstep(0.42, 0.95, dScale);
  const zoomDamp = 1 / Math.max(1, Math.sqrt(dScale * 0.55));
  tctx.save();
  tctx.lineCap = 'round';
  tctx.fillStyle = `rgba(26,16,12,${(0.24 * fade).toFixed(3)})`; tctx.fill(paths.hollows);
  tctx.lineWidth = 0.85 * zoomDamp;
  tctx.strokeStyle = `rgba(22,13,10,${(0.32 * fade).toFixed(3)})`; tctx.stroke(paths.fissures);
  tctx.strokeStyle = `rgba(164,122,86,${(0.20 * fade).toFixed(3)})`; tctx.stroke(paths.ridges);
  tctx.restore();
}

export function drawNativeCanyon(ctx: CanvasRenderingContext2D, cam: ScreenCamera, view: ViewportLayer, interactive: boolean) {
  // The canyon is anchored to world coordinates and independent of the replay's coastline.
  const settled = view(ctx, cam, 'canyon', draw => draw({ kind: 'canyon' }), interactive);
  if (!interactive) {
    finishTerrainTile(ctx, cam, Math.round(cam.w * cam.dpr), Math.round(cam.h * cam.dpr), 0.12);
    paintCanyonDetails(ctx, cam);
  }
  return settled;
}

/** Paint one native-resolution canyon tile using coarse-to-fine macro topography. */
export function paintOrbitalTerrain(
  tctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  width: number,
  height: number,
) {
  const gradScale = Math.max(2.5, (cam.scale * cam.dpr) * 8.5);
  paintPaddedTerrain(tctx, cam, { width, height, fallback: '#4a3529', grainAlpha: 0.12 }, (data, geom) => {
    const coarse = sampleCoarseField(geom, 8, (wx, wy) => fbm3(wx * 0.058 - 3.2, wy * 0.058 + 5.7));
    fillTileFromCoarse(data, geom, coarse, (wx, wy, h, grad, rgb) => {
      const macroLit = (-grad[0] * 0.78 + grad[1] * 0.62) * gradScale;
      shadeCanyonPixel(wx, wy, h, macroLit, rgb);
    });
  });
  paintCanyonDetails(tctx, cam);
}
