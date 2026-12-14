/** Native-resolution tiles, anchored to the map so pans, zooms and returning to a date can reuse them. */
import type { ScreenCamera } from './skin-types.js';
import type { ViewRect } from './view-cull.js';
import type { TerrainCache } from './world-types.js';

export type TerrainPainter = (ctx: CanvasRenderingContext2D, cam: ScreenCamera, width: number, height: number) => void;
export const TILE_PX = 256;
interface TileOptions {
  bounds?: ViewRect;
  material?: string | ((tile: ScreenCamera) => string);
}

export function createTerrainCache(createCanvas: () => HTMLCanvasElement): TerrainCache {
  return { tiles: new Map(), createCanvas };
}

export function clearTerrainTiles(cache: TerrainCache) {
  cache.tiles.clear();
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

function imageFor(cache: TerrainCache, key: string, tile: ScreenCamera, paint: TerrainPainter, limit: number) {
  let image = cache.tiles.get(key);
  if (image) {
    cache.tiles.delete(key);
  } else {
    image = cache.createCanvas();
    image.width = image.height = TILE_PX;
    paint(image.getContext('2d')!, tile, TILE_PX, TILE_PX);
  }
  cache.tiles.set(key, image);
  while (cache.tiles.size > limit) cache.tiles.delete(cache.tiles.keys().next().value!);
  return image;
}

/** Paint only visible tiles. Shared, integer device-pixel edges meet exactly at any pan offset. */
export function drawTerrainTiles(ctx: CanvasRenderingContext2D, cam: ScreenCamera, cache: TerrainCache, paint: TerrainPainter, options: TileOptions = {}) {
  const scale = cam.scale * cam.dpr;
  const level = tileLevel(scale);
  const span = TILE_PX / level;
  const stride = TILE_PX * (scale / level);
  const grid = tileRange(cam, span, options.bounds);
  if (!grid) return;
  const limit = Math.max(48, 2 * (Math.ceil(cam.w * cam.dpr / stride) + 1) * (Math.ceil(cam.h * cam.dpr / stride) + 1));
  const edgeX = (i: number) => Math.round(cam.x * cam.dpr + i * stride);
  const edgeY = (j: number) => Math.round(cam.y * cam.dpr + j * stride);
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  for (let i = grid.i0; i < grid.i1; i++) {
    for (let j = grid.j0; j < grid.j1; j++) {
      const tile = { x: -i * TILE_PX, y: -j * TILE_PX, w: TILE_PX, h: TILE_PX, dpr: 1, scale: level };
      const material = typeof options.material === 'function' ? options.material(tile) : options.material ?? '';
      const image = imageFor(cache, `${level}:${i}:${j}:${material}`, tile, paint, limit);
      const x = edgeX(i), y = edgeY(j);
      ctx.drawImage(image, x, y, edgeX(i + 1) - x, edgeY(j + 1) - y);
    }
  }
  ctx.setTransform(scale, 0, 0, scale, cam.dpr * cam.x, cam.dpr * cam.y);
}
