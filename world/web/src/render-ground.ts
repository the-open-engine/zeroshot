/** Terrain cache, settlement plazas, and organic/regional roads. */
import type { ScreenCamera } from './skin-types.js';
import type { Compound, RenderEnv, RepoRoad, TerrainCache, TerrainPass, World } from './world-types.js';
import { paintAoeTerrain } from './aoe-terrain.js';
import { currentGround, type SkinTerrain } from './ground/index.js';
import { P } from './iso-primitives.js';
import { compoundLocalRoads, forEachGroundRoad } from './road-focus.js';
import { drawCompoundPads, drawPlazaCracks } from './render-plazas.js';
import {
  drawAoeJunctionPads,
  drawAoeOrganicRoad,
  drawAoeOrganicRoadEdge,
  drawAoeOrganicRoadFill,
  drawAoeRegionalRoad,
  drawAoeRegionalRoadBase,
} from './render-roads.js';
import { activeRelationFocus } from './selectors.js';
import type { WorldCoast } from './world-coast.js';

export { drawPlazaCracks };

/** PNG snapshots set `capture`, and a video owns the camera while it records. Both render each frame once. */
const groundFor = (env: RenderEnv) => currentGround(env.capture || env.state.cam.poseOwnedByExport ? 'capture' : 'screen');

export function drawWorldTerrain(env: RenderEnv, cache: TerrainCache, coast?: WorldCoast | null, interactive = false) {
  return groundFor(env).drawTerrain(env, cache, coast, interactive);
}

export function drawSkinTerrain(env: RenderEnv, cache: TerrainCache, skin: SkinTerrain) {
  return groundFor(env).drawSkinTerrain(env, cache, skin);
}

export function drawAoeTerrainPass(cache: TerrainPass, cam: ScreenCamera, coast?: WorldCoast | null) {
  paintAoeTerrain(cache.tctx, cam, cache.tc.width, cache.tc.height, { coast, shader: currentGround().tileShader });
}

export function drawOrganicRoad(ctx: CanvasRenderingContext2D, pts: number[][], grade: number, ruin = 0) {
  drawAoeOrganicRoad(ctx, pts, grade, ruin);
}

export function drawRegionalRoad(ctx: CanvasRenderingContext2D, road: RepoRoad, highlight: boolean, dimmed: boolean) {
  drawAoeRegionalRoad(ctx, road, highlight, dimmed);
}

function drawWarmRoadGlow(ctx: CanvasRenderingContext2D, pts: number[][], heat: number) {
  if (!pts || pts.length < 2 || heat < 0.35) return;
  ctx.save();
  ctx.strokeStyle = `rgba(245,176,65,${(heat * 0.32).toFixed(2)})`;
  ctx.lineWidth = 7.5;
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';
  ctx.beginPath();
  pts.forEach((pt, i) => { const [px, py] = P(pt[0], pt[1]); if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py); });
  ctx.stroke();
  ctx.restore();
}

function drawCompoundRoadEdges(ctx: CanvasRenderingContext2D, comp: Compound) {
  for (const r of compoundLocalRoads(comp)) drawAoeOrganicRoadEdge(ctx, r.pts, r.grade ?? 0, r.ruin ?? 0);
  drawAoeJunctionPads(ctx, comp.junctions, comp.ruin || 0, 'edge');
}

function drawCompoundRoadFills(ctx: CanvasRenderingContext2D, comp: Compound) {
  for (const r of compoundLocalRoads(comp)) drawAoeOrganicRoadFill(ctx, r.pts, r.grade ?? 0, r.ruin ?? 0);
  drawAoeJunctionPads(ctx, comp.junctions, comp.ruin || 0, 'fill');
  for (const d of comp.districts) {
    drawWarmRoadGlow(ctx, d.renderRoad ?? d.road, comp.pipeline?.districtHeat?.get(d.name) || 0);
  }
}

function drawTownGround(env: RenderEnv, world: World, interactive = false) {
  const clearings = world.compounds.map(c => c.clearing).filter((c): c is NonNullable<Compound['clearing']> => Boolean(c));
  return groundFor(env).drawTowns(env, world, clearings, interactive);
}

export function drawGroundLayers(env: RenderEnv, world: World | null = env.state.world, interactive = false) {
  const { ctx, state } = env;
  if (!world) return true;
  const focus = activeRelationFocus(state);
  const settled = drawTownGround(env, world, interactive);
  // Pass 1: paint verges and earth borders first so every T-junction fuses seamlessly.
  for (const comp of world.compounds) if (comp.snap.founded) drawCompoundRoadEdges(ctx, comp);
  for (const n of world.freeNodes) n.districts.forEach(d => drawAoeOrganicRoadEdge(ctx, d.road, 0, 0));
  forEachGroundRoad(world.repoRoads, focus, (road, style) => drawAoeRegionalRoadBase(ctx, road, style.dimmed));
  // Pass 2: paint local surfaces by ascending grade, then regional arteries cleanly on top.
  for (const comp of world.compounds) if (comp.snap.founded) drawCompoundRoadFills(ctx, comp);
  for (const n of world.freeNodes) n.districts.forEach(d => drawAoeOrganicRoadFill(ctx, d.road, 0, 0));
  // Joining highways go down first, so the trunk they join stays one unbroken road over their ends.
  const branchesFirst = [...world.repoRoads.filter(r => r.joins), ...world.repoRoads.filter(r => !r.joins)];
  forEachGroundRoad(branchesFirst, focus, (road, style) => drawAoeRegionalRoad(ctx, road, style.highlight, style.dimmed, true));
  for (const comp of world.compounds) drawCompoundPads(ctx, comp);
  return settled;
}
