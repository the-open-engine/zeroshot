/**
 * The one place that decides how skins draw their terrain and the World skin its town ground. Frames ask for the current
 * ground and draw with it. A ground never declines to draw, so no caller keeps a second way to paint.
 */
import { coastContentKey, drawNativeContours, drawNativeTerrain, paintAoeTerrain, terrainMaterialKey } from '../aoe-terrain';
import { drawNativeCanyon } from '../skins/orbital-terrain';
import { drawAoeClearing, drawNativeTowns } from '../ground-patch';
import { createRenderer, nativeViewport, releaseRenderer, rendererName, type GlRenderer } from '../native-ground';
import type { SettlementClearing } from '../settlement-clearing';
import type { NativeTerrain } from '../skin-types';
import { drawTerrainTiles, type TerrainPainter } from '../terrain-tiles';
import type { WorldCoast } from '../world-coast';
import type { RenderEnv, TerrainCache, World } from '../world-types';
import { chooseGround, readGroundSetting, type GroundChoice, type GroundPurpose, type GroundSetting } from './choose';
import { CPU_SHADER, type TileShader } from './shader';

export type { GroundChoice, GroundPurpose, GroundSetting } from './choose';

export interface Ground {
  readonly choice: GroundChoice;
  /** Shades tiles for skins that paint World terrain into the tile cache. */
  readonly tileShader: TileShader;
  drawTerrain(env: RenderEnv, cache: TerrainCache, coast?: WorldCoast | null, interactive?: boolean): boolean;
  /** Use a skin's shader when available and its painted tiles elsewhere. */
  drawSkinTerrain(env: RenderEnv, cache: TerrainCache, skin: SkinTerrain): boolean;
  drawTowns(env: RenderEnv, world: World, clearings: SettlementClearing[], interactive?: boolean): boolean;
  /** True once the GPU has taken one of its surfaces back. The next frame then chooses again. */
  lost(): boolean;
  release(): void;
}

export interface SkinTerrain {
  coast?: WorldCoast | null;
  native?: NativeTerrain;
  interactive: boolean;
  paintTile: TerrainPainter;
}

function canRefine(env: RenderEnv, active: boolean) {
  return (active || env.state.tlPlaying) && !env.capture && !env.cam.poseOwnedByExport && !env.state.tlRecording;
}

const drawSkinTiles: Ground['drawSkinTerrain'] = (env, cache, { coast, native, paintTile, interactive }) => {
  const progressive = native && canRefine(env, interactive || !!cache.preview);
  const canyon = native === 'canyon';
  return drawTerrainTiles(env.ctx, env.cam, cache, paintTile, {
    material: canyon ? 'canyon' : tile => terrainMaterialKey(tile, coast, false),
    previewKey: progressive ? (canyon ? 'canyon' : coastContentKey(coast)) : undefined,
    interactive,
  });
};

const isLost = (...surfaces: (GlRenderer | null)[]) => surfaces.some(r => r?.gl.isContextLost());

function tiledGround(choice: GroundChoice, shared: GlRenderer | null): Ground {
  const refiningTowns = new WeakSet<CanvasRenderingContext2D>();
  const shader: TileShader = shared ? { kind: 'webgl', renderer: shared } : CPU_SHADER;
  return {
    choice,
    tileShader: shader,
    drawTerrain: (env, cache, coast, interactive) => drawTerrainTiles(env.ctx, env.cam, cache,
      (ctx, cam, w, h) => paintAoeTerrain(ctx, cam, w, h, { coast, shader }),
      {
        material: tile => terrainMaterialKey(tile, coast), interactive,
        previewKey: canRefine(env, !!interactive || !!cache.preview) ? coastContentKey(coast) : undefined,
        // World also paints a town tile on the same frame.
        refineBudget: 1,
      }),
    drawSkinTerrain: drawSkinTiles,
    drawTowns: (env, world, clearings, interactive = false) => {
      const progressive = canRefine(env, interactive || refiningTowns.has(env.ctx));
      const budget = progressive ? { remaining: interactive ? 0 : 1, interactive } : undefined;
      let settled = true;
      for (const comp of world.compounds) {
        if (!drawAoeClearing(env.ctx, comp, clearings, env.cam, shader, budget)) settled = false;
      }
      if (settled) refiningTowns.delete(env.ctx);
      else refiningTowns.add(env.ctx);
      return settled;
    },
    lost: () => isLost(shared),
    release: () => releaseRenderer(shared),
  };
}

function viewportGround(choice: GroundChoice, shared: GlRenderer, terrain: GlRenderer, towns: GlRenderer): Ground {
  const terrainView = nativeViewport(terrain, false), townView = nativeViewport(towns, true);
  return {
    choice,
    tileShader: { kind: 'webgl', renderer: shared },
    drawTerrain: (env, _cache, coast, interactive) => drawNativeTerrain(env.ctx, env.cam, coast, terrainView, interactive),
    drawSkinTerrain: (env, cache, skin) => {
      if (skin.native === 'canyon') return drawNativeCanyon(env.ctx, env.cam, terrainView, skin.interactive);
      if (skin.native === 'contours') return drawNativeContours(env.ctx, env.cam, skin.coast, terrainView, skin.interactive);
      return drawSkinTiles(env, cache, skin);
    },
    drawTowns: (env, world, clearings, interactive) => drawNativeTowns(env.ctx, env.cam, world, clearings, townView, interactive),
    lost: () => isLost(shared, terrain, towns),
    release: () => [shared, terrain, towns].forEach(releaseRenderer),
  };
}

/** A tiled ground keeps the shared surface only when it shades with WebGL. */
function tiles(choice: GroundChoice, shared: GlRenderer | null) {
  if (choice.shader === 'webgl') return tiledGround(choice, shared);
  releaseRenderer(shared);
  return tiledGround(choice, null);
}

/** Probe the browser, choose, and create only the surfaces the choice uses. */
export function buildGround(setting: GroundSetting, purpose: GroundPurpose = 'screen'): Ground {
  const shared = createRenderer();
  const probe = { webgl2: Boolean(shared), renderer: shared ? rendererName(shared.gl) : undefined };
  const choice = chooseGround(setting, probe, purpose);
  if (!shared || choice.composer === 'tiles') return tiles(choice, shared);
  const terrain = createRenderer(true), towns = createRenderer(true);
  if (terrain && towns) return viewportGround(choice, shared, terrain, towns);
  releaseRenderer(terrain);
  releaseRenderer(towns);
  return tiles(chooseGround(setting, { ...probe, viewportSurfaces: false }, purpose), shared);
}

let override: GroundSetting | undefined;
const grounds: Partial<Record<GroundPurpose, Ground>> = {};

function savedSetting() {
  if (typeof location === 'undefined') return 'auto';
  let saved: string | null = null;
  try { saved = localStorage.getItem('zw.ground'); } catch { /* Storage can be disabled. */ }
  return readGroundSetting(location.search, saved);
}

/** Pages and their tests read the choice from `<html data-ground="tiles webgl">`. */
function publish(choice: GroundChoice) {
  if (typeof document === 'undefined') return;
  document.documentElement.dataset.ground = `${choice.composer} ${choice.shader}`;
  document.documentElement.dataset.groundReason = choice.reason;
}

/** The screen's ground, or the one captures use. A capture shares the screen's ground when that is a viewport. */
export function currentGround(purpose: GroundPurpose = 'screen'): Ground {
  if (purpose === 'capture' && currentGround().choice.composer === 'viewport') return currentGround();
  let ground = grounds[purpose];
  if (!ground || ground.lost()) {
    ground?.release();
    ground = grounds[purpose] = buildGround(override ?? savedSetting(), purpose);
    if (purpose === 'screen') publish(ground.choice);
  }
  return ground;
}

/** Choose again with `setting` for this page's screen, ahead of `?ground=` and the saved one. */
export function setGround(setting: GroundSetting) {
  override = readGroundSetting('', setting);
  grounds.screen?.release();
  delete grounds.screen;
  return currentGround().choice;
}
