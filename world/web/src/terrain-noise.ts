/** Pure, allocation-free quintic noise, rotated fBM with analytic gradients, and color helpers (zero DOM). */

export type NoiseGrad = [number, number, number];

export function clamp01(v: number) {
  return v <= 0 ? 0 : v >= 1 ? 1 : v;
}

export function clampByte(v: number) {
  return v <= 0 ? 0 : v >= 255 ? 255 : (v + 0.5) | 0;
}

export function lerp(a: number, b: number, t: number) {
  return a + (b - a) * t;
}

export function smoothstep(edge0: number, edge1: number, x: number) {
  const t = clamp01((x - edge0) / (edge1 - edge0));
  return t * t * (3 - 2 * t);
}

/** Fast deterministic integer lattice hash in [0, 1) using pure 32-bit mixing (no trig). */
export function fastHash(ix: number, iy: number) {
  let h = (Math.imul(ix | 0, 374761393) + Math.imul(iy | 0, 668265263)) | 0;
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  return ((h ^ (h >>> 16)) >>> 0) * 2.3283064365386963e-10;
}

// 256-period permutation + float value LUT for fast lattice noise without per-corner trig.
const PERM = new Uint8Array(512);
const VAL = new Float32Array(256);
(() => {
  const base = new Uint8Array(256);
  for (let i = 0; i < 256; i++) {
    base[i] = i;
    VAL[i] = fastHash(i + 17, i * 3 - 29);
  }
  for (let i = 255; i > 0; i--) {
    const j = Math.floor(fastHash(i * 7 + 5, i * 13 - 11) * (i + 1));
    const tmp = base[i]; base[i] = base[j]; base[j] = tmp;
  }
  for (let i = 0; i < 512; i++) PERM[i] = base[i & 255];
})();

/** Quintic 2D value noise writing [value, dVal/dx, dVal/dy] into `out` (zero allocation). */
export function qnoiseGrad(x: number, y: number, out: NoiseGrad) {
  const ix = Math.floor(x);
  const iy = Math.floor(y);
  const fx = x - ix;
  const fy = y - iy;
  const u = fx * fx * fx * (fx * (fx * 6 - 15) + 10);
  const v = fy * fy * fy * (fy * (fy * 6 - 15) + 10);
  const du = 30 * fx * fx * (fx - 1) * (fx - 1);
  const dv = 30 * fy * fy * (fy - 1) * (fy - 1);
  const xi = ix & 255;
  const yi = iy & 255;
  const p0 = PERM[yi];
  const p1 = PERM[yi + 1];
  const a = VAL[PERM[xi + p0]];
  const b = VAL[PERM[xi + 1 + p0]];
  const c = VAL[PERM[xi + p1]];
  const d = VAL[PERM[xi + 1 + p1]];
  const k1 = b - a;
  const k2 = c - a;
  const k3 = a - b - c + d;
  out[0] = a + k1 * u + k2 * v + k3 * u * v;
  out[1] = (k1 + k3 * v) * du;
  out[2] = (k2 + k3 * u) * dv;
}

const Q_SCRATCH: NoiseGrad = [0, 0, 0];

/** C2-continuous quintic 2D value noise in [0, 1]. */
export function qnoise(x: number, y: number) {
  qnoiseGrad(x, y, Q_SCRATCH);
  return Q_SCRATCH[0];
}

/** 2-octave domain-rotated fBM in [0, 1] eliminating cardinal axis alignment. */
export function fbm2(x: number, y: number) {
  const n0 = qnoise(x, y);
  const x1 = (0.8 * x - 0.6 * y) * 2.03 + 17.3;
  const y1 = (0.6 * x + 0.8 * y) * 2.03 - 9.7;
  return (n0 * 2 + qnoise(x1, y1)) / 3;
}

/** 3-octave domain-rotated fBM in [0, 1]. */
export function fbm3(x: number, y: number) {
  const x2 = (0.28 * x - 0.96 * y) * 4.12 - 23.1;
  const y2 = (0.96 * x + 0.28 * y) * 4.12 + 31.4;
  return (fbm2(x, y) * 6 + qnoise(x2, y2)) / 7;
}

const SCRATCH: NoiseGrad = [0, 0, 0];

/**
 * 3-octave domain-rotated fBM writing [value, dVal/dx, dVal/dy] into `out`.
 * Uses exact chain-rule rotated derivatives so directional hillshading has zero grid creases.
 */
export function fbm3Grad(x: number, y: number, out: NoiseGrad) {
  qnoiseGrad(x, y, SCRATCH);
  let val = SCRATCH[0] * (4 / 7);
  let gx = SCRATCH[1] * (4 / 7);
  let gy = SCRATCH[2] * (4 / 7);

  const x1 = (0.8 * x - 0.6 * y) * 2.03 + 17.3;
  const y1 = (0.6 * x + 0.8 * y) * 2.03 - 9.7;
  qnoiseGrad(x1, y1, SCRATCH);
  const w1 = 2 / 7;
  val += SCRATCH[0] * w1;
  gx += (0.8 * SCRATCH[1] + 0.6 * SCRATCH[2]) * 2.03 * w1;
  gy += (-0.6 * SCRATCH[1] + 0.8 * SCRATCH[2]) * 2.03 * w1;

  const x2 = (0.28 * x - 0.96 * y) * 4.12 - 23.1;
  const y2 = (0.96 * x + 0.28 * y) * 4.12 + 31.4;
  qnoiseGrad(x2, y2, SCRATCH);
  const w2 = 1 / 7;
  val += SCRATCH[0] * w2;
  gx += (0.28 * SCRATCH[1] + 0.96 * SCRATCH[2]) * 4.12 * w2;
  gy += (-0.96 * SCRATCH[1] + 0.28 * SCRATCH[2]) * 4.12 * w2;

  out[0] = val;
  out[1] = gx;
  out[2] = gy;
}
