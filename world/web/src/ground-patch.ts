/** Town ground on the World skin: pixel patches painted from the clearing sampler, cached by local appearance and pixel density. */
import { outlineGrid, paintNativeGround, type ViewportLayer } from './native-ground';
import { CPU_SHADER, type TileShader } from './ground/shader';
import { P } from './iso-primitives.js';
import { isRepo } from './selectors.js';
import { sampleAoeGroundPoint, WOOD_PAD, type AoeTileSampleOpts } from './clearing-render.js';
import type { SettlementClearing } from './settlement-clearing.js';
import type { Compound, TerrainCache, World } from './world-types.js';
import type { ScreenCamera } from './skin-types.js';
import { createTerrainCache, drawTerrainTiles, type TileBudget } from './terrain-tiles.js';
import { cameraViewRect } from './view-cull.js';

interface Material { id: string; look: PatchLook; grid: ReturnType<typeof outlineGrid>; clearing: SettlementClearing; near: SettlementClearing[] }
const materials: Material[] = [];
const knownMaterials = new WeakMap<SettlementClearing, { material: Material; maturity: number; ruin: number; neighbours: SettlementClearing[] }>();
let materialId = 0;
type TownSurfaces = Map<string, TerrainCache>;
const surfaces = new WeakMap<CanvasRenderingContext2D, TownSurfaces>();

const LOOK_STEP = { radius: 0.05, grade: 0.02 };

interface Outline { cx: number; cy: number; radii: number[] }

/** What a patch's pixels depend on: its town's outline and grade, and the outlines of the towns that reach into its woods. */
export interface PatchLook { kind: 'repo' | 'factory'; maturity: number; ruin: number; outline: Outline; near: Outline[] }

const outlineOf = (c: SettlementClearing): Outline => ({ cx: c.cx, cy: c.cy, radii: c.radii.slice() });

/** The other clearings close enough to reach into this one's woods: no pixel of its patch depends on any other. */
export function nearClearings(clearing: SettlementClearing, others: SettlementClearing[]) {
  const reach = clearing.maxR + WOOD_PAD;
  return others.filter(o => o !== clearing && Math.hypot(o.cx - clearing.cx, o.cy - clearing.cy) < reach + o.maxR * 1.75);
}

export function patchLook(comp: Pick<Compound, 'maturity' | 'ruin' | 'f'>, clearing: SettlementClearing, near: SettlementClearing[]): PatchLook {
  return { kind: isRepo(comp.f) ? 'repo' : 'factory', maturity: comp.maturity, ruin: comp.ruin || 0, outline: outlineOf(clearing), near: near.map(outlineOf) };
}

const within = (a: number, b: number, step: number) => Math.abs(a - b) <= step;
const sameOutline = (a: Outline, b: Outline) => within(a.cx, b.cx, LOOK_STEP.radius) && within(a.cy, b.cy, LOOK_STEP.radius)
  && a.radii.length === b.radii.length && a.radii.every((r, i) => within(r, b.radii[i], LOOK_STEP.radius));

/** Whether a patch painted for one look can stand in for another: nothing in it has changed by more than a step. */
export function sameLook(a: PatchLook, b: PatchLook) {
  return a.kind === b.kind && within(a.maturity, b.maturity, LOOK_STEP.grade) && within(a.ruin, b.ruin, LOOK_STEP.grade)
    && sameOutline(a.outline, b.outline) && a.near.length === b.near.length && a.near.every((o, i) => sameOutline(o, b.near[i]));
}

function materialFor(comp: Compound, clearing: SettlementClearing, near: SettlementClearing[]) {
  const known = knownMaterials.get(clearing);
  const ruin = comp.ruin || 0;
  if (known && known.maturity === comp.maturity && known.ruin === ruin && near.length === known.neighbours.length
    && near.every((c, i) => c === known.neighbours[i])) return known.material;
  const look = patchLook(comp, clearing, near);
  const index = materials.findIndex(entry => sameLook(entry.look, look));
  const material = index >= 0 ? materials.splice(index, 1)[0] : { id: String(++materialId), look, grid: outlineGrid(clearing, near), clearing, near };
  materials.push(material);
  if (materials.length > 96) materials.shift();
  knownMaterials.set(clearing, { material, maturity: comp.maturity, ruin, neighbours: near });
  return material;
}

// Sample in screen space. Even at file-level zoom a town allocates only tiles touching the viewport.
function paintClearingTile(ctx: CanvasRenderingContext2D, tile: ScreenCamera, clearing: SettlementClearing, opts: AoeTileSampleOpts) {
  const image = ctx.createImageData(tile.w, tile.h);
  const dx = 1 / (64 * tile.scale);
  const x0 = (0.5 - tile.x) * dx;
  const [cx, cy] = P(clearing.cx, clearing.cy);
  const centerX = tile.x + cx * tile.scale, centerY = tile.y + cy * tile.scale;
  const radius = (clearing.maxR + WOOD_PAD) * tile.scale * 32 * Math.SQRT2;
  for (let y = 0; y < tile.h; y++) {
    // The outer woods project to an ellipse. All pixels outside its span are transparent.
    const v = 2 * (y + 0.5 - centerY) / radius;
    if (Math.abs(v) >= 1) continue;
    const halfSpan = radius * Math.sqrt(1 - v * v);
    const left = Math.max(0, Math.floor(centerX - halfSpan));
    const right = Math.min(tile.w, Math.ceil(centerX + halfSpan));
    const row = (y + 0.5 - tile.y) * dx * 2;
    let wx = x0 + left * dx + row, wy = row - x0 - left * dx;
    for (let x = left, o = (y * tile.w + left) * 4; x < right; x++, o += 4) {
      const rgba = sampleAoeGroundPoint(clearing, wx, wy, opts);
      if (rgba) image.data.set(rgba, o);
      wx += dx; wy -= dx;
    }
  }
  ctx.putImageData(image, 0, 0);
}

function clearingBounds(clearing: SettlementClearing) {
  const [cx, cy] = P(clearing.cx, clearing.cy);
  const rx = (clearing.maxR + WOOD_PAD) * 32 * Math.SQRT2;
  return { x0: cx - rx, x1: cx + rx, y0: cy - rx / 2, y1: cy + rx / 2 };
}

interface NativeTown { material: Material; bounds: ReturnType<typeof clearingBounds> }
const townLayers = new WeakMap<World, { content: string; towns: NativeTown[] }>();

/**
 * The founded towns of one world and a key for what they look like. Materials keep their identity while a
 * town's look holds, so a rebuilt world whose towns did not change keeps the same key and the layer is reused.
 */
export function nativeTownLayer(world: World, clearings: SettlementClearing[]) {
  let layer = townLayers.get(world);
  if (layer) return layer;
  const towns: NativeTown[] = [];
  for (const comp of world.compounds) {
    const clearing = comp.clearing;
    if (!clearing || !comp.snap.founded) continue;
    towns.push({ material: materialFor(comp, clearing, nearClearings(clearing, clearings)), bounds: clearingBounds(clearing) });
  }
  const content = towns.map(({ material, bounds: b }) => `${material.id}@${b.x0},${b.y0},${b.x1},${b.y1}`).join('|');
  layer = { content, towns };
  townLayers.set(world, layer);
  return layer;
}

export function drawNativeTowns(
  ctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  world: World,
  clearings: SettlementClearing[],
  view: ViewportLayer,
  interactive = false,
) {
  const { content, towns } = nativeTownLayer(world, clearings);
  if (!towns.length) return true;
  const rect = cameraViewRect(cam);
  if (!towns.some(({ bounds: b }) => b.x1 >= rect.x0 && b.x0 <= rect.x1 && b.y1 >= rect.y0 && b.y0 <= rect.y1)) return true;
  return view(ctx, cam, content, draw => {
    for (const { material, bounds } of towns) {
      draw({
        kind: 'town', grid: material.grid, maturity: material.look.maturity + (material.look.kind === 'factory' ? 0.12 : 0),
        ruin: material.look.ruin
      }, bounds);
    }
  }, interactive);
}

/** Keep only visible layers. Each needs its own cache so overlapping towns cannot evict one another. */
export function drawTiledTowns(
  ctx: CanvasRenderingContext2D, cam: ScreenCamera, world: World,
  clearings: SettlementClearing[], shader: TileShader, budget?: TileBudget,
) {
  const visible: TownSurfaces = new Map();
  let settled = true;
  for (const comp of world.compounds) {
    if (!drawAoeClearing(ctx, comp, clearings, cam, shader, budget, visible)) settled = false;
  }
  surfaces.set(ctx, visible);
  return settled;
}

export function drawAoeClearing(
  ctx: CanvasRenderingContext2D, comp: Compound, allClearings: SettlementClearing[] = [],
  cam?: ScreenCamera, shader: TileShader = CPU_SHADER, overlayBudget?: TileBudget, visible?: TownSurfaces,
) {
  const clearing = comp.clearing;
  if (!clearing || !comp.snap.founded) return true;
  const [cx, cy] = P(clearing.cx, clearing.cy);
  if (!cam || typeof document === 'undefined') {
    ctx.fillStyle = (comp.ruin || 0) >= 0.45 ? 'rgba(146,160,140,.18)' : 'rgba(178,214,108,.18)';
    ctx.fillRect(cx - 16, cy - 8, 32, 16);
    return true;
  }
  const bounds = clearingBounds(clearing);
  const rect = cameraViewRect(cam);
  if (bounds.x1 <= rect.x0 || bounds.x0 >= rect.x1 || bounds.y1 <= rect.y0 || bounds.y0 >= rect.y1) return true;
  const near = nearClearings(clearing, allClearings);
  const material = materialFor(comp, clearing, near);
  const cache = surfaces.get(ctx)?.get(material.id) ?? createTerrainCache(() => document.createElement('canvas'));
  if (visible) visible.set(material.id, cache);
  else surfaces.set(ctx, new Map([[material.id, cache]]));
  const opts = { maturity: material.look.maturity, isFactory: material.look.kind === 'factory', ruin: material.look.ruin, others: material.near };
  return drawTerrainTiles(ctx, cam, cache, (target, tile) => {
    if (shader.kind === 'webgl') {
      paintNativeGround(target, tile, { kind: 'town', grid: material.grid, maturity: opts.maturity + (opts.isFactory ? 0.12 : 0), ruin: opts.ruin }, shader.renderer);
    } else paintClearingTile(target, tile, material.clearing, opts);
  }, { bounds, material: material.id, overlayBudget, previewKey: overlayBudget && material.id });
}
