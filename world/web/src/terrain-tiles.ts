/** Native-resolution tiles, anchored to the map so pans, zooms and returning to a date can reuse them. */
import type { ScreenCamera } from './skin-types.js';
import type { ViewRect } from './view-cull.js';
import type { TerrainCache } from './world-types.js';

export type TerrainPainter = (ctx: CanvasRenderingContext2D, cam: ScreenCamera, width: number, height: number) => void;
export const TILE_PX = 256;
/** Cap synchronous CPU tile rasters per frame during active zoom/pan so custom skins stay responsive at high DPR. */
export const INTERACTIVE_TILE_BUDGET = 3;
// A 256px canyon tile takes about 4 ms to rasterize on a laptop. Leave room for actors and input.
const REFINE_TILE_BUDGET = 2;
const PREVIEW_LONG_EDGE = 192;

interface TileOptions {
  bounds?: ViewRect;
  material?: string | ((tile: ScreenCamera) => string);
  interactive?: boolean;
  /** Content identity for the preview while full-resolution tiles are pending. */
  previewKey?: string;
  /** Transparent town layers share a paint allowance and must never erase the map below. */
  overlayBudget?: TileBudget;
  refineBudget?: number;
}

export interface TileBudget { remaining: number; interactive: boolean }

export function createTerrainCache(createCanvas: () => HTMLCanvasElement): TerrainCache {
  return { tiles: new Map(), createCanvas };
}

export function clearTerrainTiles(cache: TerrainCache) {
  cache.tiles.clear();
  cache.preview = undefined;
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

// Cover newly exposed ground in one small raster, then reuse it across the full-density passes.
function drawPreview(ctx: CanvasRenderingContext2D, cam: ScreenCamera, cache: TerrainCache, paint: TerrainPainter, options: TileOptions) {
  const pose = [cam.x, cam.y, cam.scale, cam.w, cam.h, options.previewKey].join(',');
  const canvas = cache.preview?.canvas ?? cache.createCanvas();
  const dpr = (options.overlayBudget ? 112 : PREVIEW_LONG_EDGE) / Math.max(cam.w, cam.h);
  if (cache.preview?.pose !== pose) {
    canvas.width = Math.max(1, Math.ceil(cam.w * dpr));
    canvas.height = Math.max(1, Math.ceil(cam.h * dpr));
    const tile = { x: cam.x * dpr, y: cam.y * dpr, scale: cam.scale * dpr, dpr: 1, w: canvas.width, h: canvas.height };
    paint(canvas.getContext('2d')!, tile, tile.w, tile.h);
    cache.preview = { canvas, pose };
  }
  ctx.drawImage(canvas, 0, 0, canvas.width * cam.dpr / dpr, canvas.height * cam.dpr / dpr);
}

function drawCachedUnderlay(
  ctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  cache: TerrainCache,
  underlay: { level: number; bounds?: ViewRect; material?: TileOptions['material'] },
) {
  const scale = cam.scale * cam.dpr;
  const span = TILE_PX / underlay.level;
  const stride = TILE_PX * (scale / underlay.level);
  const grid = tileRange(cam, span, underlay.bounds);
  if (!grid) return;
  const prefix = `${underlay.level}:`;
  const edgeX = (i: number) => Math.round(cam.x * cam.dpr + i * stride);
  const edgeY = (j: number) => Math.round(cam.y * cam.dpr + j * stride);
  for (const [key, image] of cache.tiles) {
    if (!key.startsWith(prefix)) continue;
    const rest = key.slice(prefix.length);
    const sep1 = rest.indexOf(':');
    const sep2 = sep1 < 0 ? -1 : rest.indexOf(':', sep1 + 1);
    if (sep2 < 0) continue;
    const i = Number(rest.slice(0, sep1));
    const j = Number(rest.slice(sep1 + 1, sep2));
    if (i < grid.i0 || i >= grid.i1 || j < grid.j0 || j >= grid.j1) continue;
    const tile = { x: -i * TILE_PX, y: -j * TILE_PX, w: TILE_PX, h: TILE_PX, dpr: 1, scale: underlay.level };
    const expected = typeof underlay.material === 'function' ? underlay.material(tile) : underlay.material ?? '';
    if (rest.slice(sep2 + 1) !== expected) continue;
    const x = edgeX(i), y = edgeY(j);
    ctx.drawImage(image, x, y, edgeX(i + 1) - x, edgeY(j + 1) - y);
  }
}

function takeTile(
  cache: TerrainCache,
  key: string,
  source: { tile: ScreenCamera; paint: TerrainPainter },
  budget: { remaining: number },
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
  return image;
}

/**
 * Paint only visible tiles. Shared, integer device-pixel edges meet exactly at any pan offset.
 * During active zoom/pan (`interactive`), clears stale frame pixels, reprojects cached settled tiles,
 * and caps fresh CPU paints per frame, returning `false` so the caller schedules a crisp settle pass.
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
  const interactive = options.overlayBudget?.interactive ?? Boolean(options.interactive);
  const level = chooseTileLevel(scale, targetLevel, cache, interactive);
  const span = TILE_PX / level;
  const stride = TILE_PX * (scale / level);
  const grid = tileRange(cam, span, options.bounds);
  if (!grid) {
    if (!interactive) cache.settledLevel = targetLevel;
    return true;
  }
  const limit = options.bounds
    ? 2 * (grid.i1 - grid.i0) * (grid.j1 - grid.j0)
    : Math.max(48, 2 * (Math.ceil(cam.w * cam.dpr / stride) + 1) * (Math.ceil(cam.h * cam.dpr / stride) + 1));
  const refining = options.previewKey !== undefined;
  const budget = options.overlayBudget ?? { remaining: interactive ? INTERACTIVE_TILE_BUDGET : Infinity };
  if (refining && !options.overlayBudget) budget.remaining = interactive ? 0 : (options.refineBudget ?? REFINE_TILE_BUDGET);
  const edgeX = (i: number) => Math.round(cam.x * cam.dpr + i * stride);
  const edgeY = (j: number) => Math.round(cam.y * cam.dpr + j * stride);
  let missed = false;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  if (options.overlayBudget) ctx.beginPath();
  else if (interactive || refining) {
    // Wipe previous actors even where full-density tiles have yet to arrive.
    if (refining) drawPreview(ctx, cam, cache, paint, options);
    else ctx.clearRect(0, 0, Math.ceil(cam.w * cam.dpr), Math.ceil(cam.h * cam.dpr));
    if (cache.settledLevel && cache.settledLevel !== level) {
      drawCachedUnderlay(ctx, cam, cache, { level: cache.settledLevel, bounds: options.bounds, material: options.material });
    }
  }
  for (let i = grid.i0; i < grid.i1; i++) {
    for (let j = grid.j0; j < grid.j1; j++) {
      const tile = { x: -i * TILE_PX, y: -j * TILE_PX, w: TILE_PX, h: TILE_PX, dpr: 1, scale: level };
      const material = typeof options.material === 'function' ? options.material(tile) : options.material ?? '';
      const image = takeTile(cache, `${level}:${i}:${j}:${material}`, { tile, paint }, budget);
      const x = edgeX(i), y = edgeY(j);
      if (!image) {
        missed = true;
        if (options.overlayBudget) ctx.rect(x, y, edgeX(i + 1) - x, edgeY(j + 1) - y);
        continue;
      }
      ctx.drawImage(image, x, y, edgeX(i + 1) - x, edgeY(j + 1) - y);
    }
  }
  if (missed && options.overlayBudget) {
    // Apply the translucent preview only in holes, never twice over the same ground.
    ctx.save();
    ctx.clip();
    drawPreview(ctx, cam, cache, paint, options);
    ctx.restore();
  }
  // Zooming in shrinks the limit. Touch every visible tile before evicting older entries.
  while (cache.tiles.size > limit) cache.tiles.delete(cache.tiles.keys().next().value!);
  ctx.setTransform(scale, 0, 0, scale, cam.dpr * cam.x, cam.dpr * cam.y);
  const settled = level === targetLevel && !missed;
  if (settled) cache.preview = undefined;
  if (settled && !interactive) cache.settledLevel = targetLevel;
  return settled;
}
