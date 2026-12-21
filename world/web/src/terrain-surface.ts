/** Zero-seam padded offscreen rasterizer, coarse-to-fine field grid, and seamless micro-grain overlay. */
import type { ScreenCamera } from './skin-types.js';
import { fastHash } from './terrain-noise.js';

export interface TileWorldBounds {
  minWx: number;
  maxWx: number;
  minWy: number;
  maxWy: number;
}

export interface TileRasterGeom {
  pw: number;
  ph: number;
  gw: number;
  gh: number;
  step: number;
  wx0: number;
  wy0: number;
  dwxCol: number;
  dwyCol: number;
  dwxRow: number;
  dwyRow: number;
  bounds: TileWorldBounds;
}

export interface CoarseField {
  cw: number;
  ch: number;
  ratio: number;
  values: Float32Array;
}

export type TilePixelWriter = (data: Uint8ClampedArray, geom: TileRasterGeom) => void;
export type TileRgbSampler = (wx: number, wy: number, out: [number, number, number]) => void;
export type CoarseRgbSampler = (
  wx: number,
  wy: number,
  val: number,
  grad: [number, number],
  out: [number, number, number],
) => void;

let scratchImg: ImageData | undefined;
let grainCanvas: HTMLCanvasElement | null = null;
const grainPatterns = new WeakMap<CanvasRenderingContext2D, CanvasPattern>();
let coarseBuf = new Float32Array(0);

/** Pre-baked 128x128 seamless organic micro-grain tile (divides 512 evenly so tile borders are zero-seam). */
function acquireGrainTile() {
  if (grainCanvas) return grainCanvas;
  const size = 128;
  grainCanvas = document.createElement('canvas');
  grainCanvas.width = size;
  grainCanvas.height = size;
  const gctx = grainCanvas.getContext('2d')!;
  const img = gctx.createImageData(size, size);
  const d = img.data;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const h = (fastHash(x, y) * 0.55 + fastHash((x + 1) & 127, y) * 0.25 + fastHash(x, (y + 1) & 127) * 0.20) - 0.5;
      const o = (y * size + x) * 4;
      if (h >= 0) {
        d[o] = 255; d[o + 1] = 248; d[o + 2] = 224; d[o + 3] = Math.round(h * 110);
      } else {
        d[o] = 18; d[o + 1] = 24; d[o + 2] = 14; d[o + 3] = Math.round(-h * 115);
      }
    }
  }
  gctx.putImageData(img, 0, 0);
  return grainCanvas;
}

/**
 * Evaluate a smooth scalar field on a tile-boundary-aligned coarse grid (`ratio` fine pixels per cell).
 * Adjacent tiles sample identical world nodes along their shared 0 and TILE_PX borders for zero seams.
 */
export function sampleCoarseField(
  geom: TileRasterGeom,
  ratio: number,
  evalAt: (wx: number, wy: number) => number,
): CoarseField {
  const cw = Math.ceil(geom.gw / ratio) + 3;
  const ch = Math.ceil(geom.gh / ratio) + 3;
  const need = cw * ch;
  if (coarseBuf.length < need) coarseBuf = new Float32Array(need);
  // Node (1, 1) sits at tile pixel (0, 0); fine sample (0, 0) sits at (-step*0.5, -step*0.5).
  const shift = 0.5 - ratio;
  const cWx0 = geom.wx0 + shift * geom.dwxCol + shift * geom.dwxRow;
  const cWy0 = geom.wy0 + shift * geom.dwyCol + shift * geom.dwyRow;
  const cDwxCol = geom.dwxCol * ratio;
  const cDwyCol = geom.dwyCol * ratio;
  const cDwxRow = geom.dwxRow * ratio;
  const cDwyRow = geom.dwyRow * ratio;
  let rowWx = cWx0, rowWy = cWy0, idx = 0;
  for (let cv = 0; cv < ch; cv++) {
    let wx = rowWx, wy = rowWy;
    for (let cu = 0; cu < cw; cu++) {
      coarseBuf[idx++] = evalAt(wx, wy);
      wx += cDwxCol; wy += cDwyCol;
    }
    rowWx += cDwxRow; rowWy += cDwyRow;
  }
  return { cw, ch, ratio, values: coarseBuf };
}

/** Fill every pixel of a padded terrain tile by stepping `(wx, wy)` linearly across rows and columns. */
export function fillTileRgb(data: Uint8ClampedArray, geom: TileRasterGeom, sample: TileRgbSampler) {
  const { pw, ph, wx0, wy0, dwxCol, dwyCol, dwxRow, dwyRow } = geom;
  const rgb: [number, number, number] = [0, 0, 0];
  let rowWx = wx0, rowWy = wy0, o = 0;
  for (let sv = 0; sv < ph; sv++) {
    let wx = rowWx, wy = rowWy;
    for (let su = 0; su < pw; su++) {
      sample(wx, wy, rgb);
      data[o++] = rgb[0]; data[o++] = rgb[1]; data[o++] = rgb[2]; data[o++] = 255;
      wx += dwxCol; wy += dwyCol;
    }
    rowWx += dwxRow; rowWy += dwyRow;
  }
}

export function sampleBilinearCoarse(field: CoarseField, su: number, sv: number, grad?: [number, number]) {
  const { cw, ratio, values } = field;
  const invR = 1 / ratio;
  const fu = (su - 0.5) * invR + 1;
  const fv = (sv - 0.5) * invR + 1;
  const cu = Math.floor(fu), cv = Math.floor(fv);
  const tx = fu - cu, ty = fv - cv;
  const row0 = cv * cw, row1 = row0 + cw;
  const a = values[row0 + cu], b = values[row0 + cu + 1];
  const c = values[row1 + cu], d = values[row1 + cu + 1];
  const top = a + (b - a) * tx;
  const bot = c + (d - c) * tx;
  if (grad) {
    grad[0] = (b - a) * (1 - ty) + (d - c) * ty;
    grad[1] = bot - top;
  }
  return top + (bot - top) * ty;
}

/**
 * Fill a fine padded tile while bilinearly interpolating a precomputed coarse scalar field and its
 * screen-aligned `(dVal/du, dVal/dv)` gradient.
 */
export function fillTileFromCoarse(
  data: Uint8ClampedArray,
  geom: TileRasterGeom,
  field: CoarseField,
  sample: CoarseRgbSampler,
) {
  const grad: [number, number] = [0, 0];
  let su = 0, sv = 0;
  const pw = geom.pw;
  fillTileRgb(data, geom, (wx, wy, rgb) => {
    const val = sampleBilinearCoarse(field, su, sv, grad);
    sample(wx, wy, val, grad, rgb);
    su++;
    if (su === pw) { su = 0; sv++; }
  });
}

/**
 * Compute world-space stepping increments for a 1-sample-padded tile raster.
 * The extra samples align the scalar field and derivatives across neighbouring tiles.
 */
export function buildTileRasterGeom(cam: ScreenCamera, width: number, height: number, step = 4): TileRasterGeom {
  const gw = Math.max(1, Math.ceil(width / step));
  const gh = Math.max(1, Math.ceil(height / step));
  const pw = gw + 2;
  const ph = gh + 2;
  const invS = 1 / Math.max(1e-4, cam.scale * cam.dpr);
  const ox = cam.x * cam.dpr;
  const oy = cam.y * cam.dpr;
  const px0 = -step * 0.5;
  const py0 = -step * 0.5;
  const isoX0 = (px0 - ox) * invS;
  const isoY0 = (py0 - oy) * invS;
  const wx0 = isoX0 / 64 + isoY0 / 32;
  const wy0 = isoY0 / 32 - isoX0 / 64;
  const dIso = step * invS;
  const dwxCol = dIso / 64;
  const dwyCol = -dIso / 64;
  const dwxRow = dIso / 32;
  const dwyRow = dIso / 32;
  const maxU = pw - 1;
  const maxV = ph - 1;
  const c0x = wx0, c0y = wy0;
  const c1x = wx0 + maxU * dwxCol, c1y = wy0 + maxU * dwyCol;
  const c2x = wx0 + maxV * dwxRow, c2y = wy0 + maxV * dwyRow;
  const c3x = c1x + maxV * dwxRow, c3y = c1y + maxV * dwyRow;
  const bounds: TileWorldBounds = {
    minWx: Math.min(c0x, c1x, c2x, c3x),
    maxWx: Math.max(c0x, c1x, c2x, c3x),
    minWy: Math.min(c0y, c1y, c2y, c3y),
    maxWy: Math.max(c0y, c1y, c2y, c3y),
  };
  return { pw, ph, gw, gh, step, wx0, wy0, dwxCol, dwyCol, dwxRow, dwyRow, bounds };
}

/**
 * Rasterize a continuous terrain field onto `tctx` using a 1-sample-padded scratch buffer,
 * plus an optional 1:1 device-pixel tactile micro-grain pass, falling back cleanly when headless.
 */
export function paintPaddedTerrain(
  tctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  size: { width: number; height: number; fallback: string; grainAlpha?: number },
  write: TilePixelWriter,
) {
  const { width, height, fallback, grainAlpha = 0 } = size;
  if (typeof document === 'undefined' || typeof ImageData === 'undefined') {
    tctx.setTransform(1, 0, 0, 1, 0, 0);
    tctx.fillStyle = fallback;
    tctx.fillRect(0, 0, width, height);
    tctx.setTransform(cam.dpr * cam.scale, 0, 0, cam.dpr * cam.scale, cam.dpr * cam.x, cam.dpr * cam.y);
    return;
  }
  const geom = buildTileRasterGeom(cam, width, height, 1);
  if (scratchImg?.width !== geom.pw || scratchImg.height !== geom.ph) scratchImg = tctx.createImageData(geom.pw, geom.ph);
  write(scratchImg.data, geom);
  tctx.putImageData(scratchImg, -1, -1, 1, 1, width, height);
  finishTerrainTile(tctx, cam, width, height, grainAlpha);
}

export function finishTerrainTile(tctx: CanvasRenderingContext2D, cam: ScreenCamera, width: number, height: number, grainAlpha: number) {
  tctx.save();
  tctx.setTransform(1, 0, 0, 1, 0, 0);
  if (grainAlpha > 0) {
    let pat = grainPatterns.get(tctx);
    if (!pat) {
      pat = tctx.createPattern?.(acquireGrainTile(), 'repeat') ?? undefined;
      if (pat) grainPatterns.set(tctx, pat);
    }
    if (pat) {
      tctx.globalAlpha = grainAlpha;
      tctx.fillStyle = pat;
      tctx.fillRect(0, 0, width, height);
    }
  }
  tctx.restore();
  tctx.setTransform(cam.dpr * cam.scale, 0, 0, cam.dpr * cam.scale, cam.dpr * cam.x, cam.dpr * cam.y);
}
