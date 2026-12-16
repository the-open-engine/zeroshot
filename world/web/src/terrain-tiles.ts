/** Native-resolution tiles, anchored to the map so pans, zooms and returning to a date can reuse them. */
import type { ScreenCamera } from './skin-types.js';
import type { ViewRect } from './view-cull.js';
import type { TerrainCache } from './world-types.js';

export type TerrainPainter = (ctx: CanvasRenderingContext2D, cam: ScreenCamera, width: number, height: number) => void;
export const TILE_PX = 256;
/** Cap synchronous CPU tile rasters per frame during active zoom/pan so custom skins stay responsive at high DPR. */
export const INTERACTIVE_TILE_BUDGET = 3;

interface TileOptions {
  bounds?: ViewRect;
  material?: string | ((tile: ScreenCamera) => string);
  interactive?: boolean;
}

export function createTerrainCache(createCanvas: () => HTMLCanvasElement): TerrainCache {
  return { tiles: new Map(), createCanvas };
}

export function clearTerrainTiles(cache: TerrainCache) {
  cache.tiles.clear();
  cache.settledLevel = undefined;
}

/** Round up so even the largest view in a reusable zoom bucket only shrinks the source. */
export function tileLevel(scale: number) {
  return Math.max(scale, 2 ** (Math.ceil(Math.log2(scale) * 4) / 4));
}

function tileRange(cam: ScreenCamera, span: number, bounds?: ViewRect) {
  const x0 = Math.max(-cam.x / cam.scale, bounds?.x0 ?? -Infinity);
  const y0 = Math.max(-cam.y / cam.scale, bounds?.y0 ?? -Infinity);
  const x1 = Math.min((cam.w - cam.x) / cam.scale, bounds?.x1 ?? Infinity);
  const y1 = Math.min((cam.h - cam.y) / cam.scale, bounds?.y1 ?? Infinity);
  if (x1 <= x0 || y1 <= y0) return null;
  return { i0: Math.floor(x0 / span), j0: Math.floor(y0 / span), i1: Math.ceil(x1 / span), j1: Math.ceil(y1 / span) };
}

function chooseTileLevel(scale: number, targetLevel: number, cache: TerrainCache, interactive: boolean) {
  if (!interactive || !cache.settledLevel) return targetLevel;
  const ratio = scale / cache.settledLevel;
  if (ratio >= 0.45 && ratio <= 4.5) return cache.settledLevel;
  return targetLevel;
}

function takeTile(
  cache: TerrainCache,
  key: string,
  source: { tile: ScreenCamera; paint: TerrainPainter },
  budget: { remaining: number; limit: number },
) {
  let image = cache.tiles.get(key);
  if (image) {
    cache.tiles.delete(key);
  } else {
    if (budget.remaining <= 0) return null;
    budget.remaining--;
    image = cache.createCanvas();
    image.width = image.height = TILE_PX;
    source.paint(image.getContext('2d')!, source.tile, TILE_PX, TILE_PX);
  }
  cache.tiles.set(key, image);
  while (cache.tiles.size > budget.limit) cache.tiles.delete(cache.tiles.keys().next().value!);
  return image;
}

/**
 * Paint only visible tiles. Shared, integer device-pixel edges meet exactly at any pan offset.
 * During active zoom/pan (`interactive`), reprojects the settled zoom level and caps fresh CPU paints
 * per frame, returning `false` so the caller schedules a crisp native-DPR settle pass once motion stops.
 */
export function drawTerrainTiles(
  ctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  cache: TerrainCache,
  paint: TerrainPainter,
  options: TileOptions = {},
): boolean {
  const scale = cam.scale * cam.dpr;
  const targetLevel = tileLevel(scale);
  const interactive = Boolean(options.interactive);
  const level = chooseTileLevel(scale, targetLevel, cache, interactive);
  const span = TILE_PX / level;
  const stride = TILE_PX * (scale / level);
  const grid = tileRange(cam, span, options.bounds);
  if (!grid) {
    if (!interactive) cache.settledLevel = targetLevel;
    return true;
  }
  const limit = Math.max(48, 2 * (Math.ceil(cam.w * cam.dpr / stride) + 1) * (Math.ceil(cam.h * cam.dpr / stride) + 1));
  const budget = { remaining: interactive ? INTERACTIVE_TILE_BUDGET : Infinity, limit };
  const edgeX = (i: number) => Math.round(cam.x * cam.dpr + i * stride);
  const edgeY = (j: number) => Math.round(cam.y * cam.dpr + j * stride);
  let missed = false;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  for (let i = grid.i0; i < grid.i1; i++) {
    for (let j = grid.j0; j < grid.j1; j++) {
      const tile = { x: -i * TILE_PX, y: -j * TILE_PX, w: TILE_PX, h: TILE_PX, dpr: 1, scale: level };
      const material = typeof options.material === 'function' ? options.material(tile) : options.material ?? '';
      const image = takeTile(cache, `${level}:${i}:${j}:${material}`, { tile, paint }, budget);
      if (!image) { missed = true; continue; }
      const x = edgeX(i), y = edgeY(j);
      ctx.drawImage(image, x, y, edgeX(i + 1) - x, edgeY(j + 1) - y);
    }
  }
  ctx.setTransform(scale, 0, 0, scale, cam.dpr * cam.x, cam.dpr * cam.y);
  const settled = level === targetLevel && !missed;
  if (settled && !interactive) cache.settledLevel = targetLevel;
  return settled;
}
