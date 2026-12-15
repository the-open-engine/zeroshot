/** Camera-independent geographic measurements for the native terrain shader. No color pixels are cached here. */
import type { ScreenCamera } from './skin-types';
import { visibleTileBounds } from './iso-kit';
import { landElevationSlice, sliceCoastForBounds, type WorldCoast } from './world-coast';

const BLOCK = 16;
const LIMIT = 512;
const PAD = 24;

interface Region { x: number; y: number; width: number; height: number; step: number }
const fields = new WeakMap<WorldCoast, { key: string; grid: ReturnType<typeof sampleRegion> }>();
const blocks = new Map<string, Float32Array>();

function regionFor(coast: WorldCoast, cam: ScreenCamera): Region | null {
  const view = visibleTileBounds(cam);
  // Small worlds fit at the finest spacing. In large worlds retain a margin around the visible window.
  const extent = Math.max(coast.maxX - coast.minX, coast.maxY - coast.minY) + 2 * PAD;
  const whole = extent <= (LIMIT - 2 * BLOCK) * 0.5;
  const x0 = Math.max(coast.minX - PAD, whole ? -Infinity : view.x0 - 8);
  const y0 = Math.max(coast.minY - PAD, whole ? -Infinity : view.y0 - 8);
  const x1 = Math.min(coast.maxX + PAD, whole ? Infinity : view.x1 + 8);
  const y1 = Math.min(coast.maxY + PAD, whole ? Infinity : view.y1 + 8);
  if (x1 < x0 || y1 < y0) return null;
  const step = Math.max(0.5, 2 ** Math.ceil(Math.log2(Math.max(1, x1 - x0, y1 - y0) / (LIMIT - 2 * BLOCK))));
  const span = step * BLOCK;
  const x = Math.floor(x0 / span) * span, y = Math.floor(y0 / span) * span;
  const width = (Math.floor((x1 - x) / span) + 1) * BLOCK + 1;
  const height = (Math.floor((y1 - y) / span) + 1) * BLOCK + 1;
  return { x, y, width, height, step };
}

function sampleBlock(coast: WorldCoast, x: number, y: number, step: number, flatInland: boolean) {
  const slice = sliceCoastForBounds(coast, { minWx: x, minWy: y, maxWx: x + BLOCK * step, maxWy: y + BLOCK * step }, { flatInland });
  if (typeof slice === 'string') return slice === 'land' ? 12 : -16;
  const key = JSON.stringify([x, y, step, slice.lobes, slice.roadSegs]);
  let samples = blocks.get(key);
  if (samples) blocks.delete(key);
  else {
    samples = new Float32Array(BLOCK * BLOCK);
    for (let j = 0; j < BLOCK; j++) for (let i = 0; i < BLOCK; i++) {
      samples[j * BLOCK + i] = landElevationSlice(slice, x + i * step, y + j * step);
    }
  }
  blocks.set(key, samples);
  if (blocks.size > 1024) blocks.delete(blocks.keys().next().value!);
  return samples;
}

function sampleRegion(coast: WorldCoast, region: Region, flatInland: boolean) {
  const { x, y, width, height, step } = region;
  const data = new Float32Array(width * height);
  for (let row = 0; row < height; row += BLOCK) for (let col = 0; col < width; col += BLOCK) {
    const block = sampleBlock(coast, x + col * step, y + row * step, step, flatInland);
    const length = Math.min(BLOCK, width - col);
    for (let j = 0; j < Math.min(BLOCK, height - row); j++) {
      const start = (row + j) * width + col;
      if (typeof block === 'number') data.fill(block, start, start + length);
      else data.set(block.subarray(j * BLOCK, j * BLOCK + length), start);
    }
  }
  return { ...region, data };
}

/** Pass `flatInland = false` for a shader that draws heights inland, where World only needs grass. */
export function coastField(coast: WorldCoast, cam: ScreenCamera, flatInland = true) {
  const region = regionFor(coast, cam);
  if (!region) return null;
  const key = JSON.stringify([region, flatInland]);
  const previous = fields.get(coast);
  if (previous?.key === key) return previous.grid;
  const grid = sampleRegion(coast, region, flatInland);
  fields.set(coast, { key, grid });
  return grid;
}
