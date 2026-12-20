/** Unified scene painter: depth-sorts and draws the map for World and any visual theme. */
import { type TownId } from './repository-bindings.js';
import { drawBuildEffect, drawDeliveryEffect } from './render-feedback';
import { collectLightSources, frameLighting, paintLighting, setLightingTheme, type LightSource } from './lighting/pass';
import { layers } from './layers/registry';
import { drawLayers, registerLayerHits } from './layers/runtime';
import type { Camp } from './layout/types.js';
import type { ResolvedSkin, ScreenCamera, SkinHooks, SkinTokens } from './skin-types.js';
import type { Compound, DrawItem, RenderEnv, TerrainCache, World } from './world-types.js';
import type { TerrainPainter } from './terrain-tiles.js';
import type { SkinGeometry } from './skin-geometry.js';
import { stepAgentMotion } from './agent-motion';
import { stepCrewMotion } from './crew-motion';
import { stepDroneMotion } from './drone-motion';
import { drawDistrictSprite } from './district-sprites';
import { drawBenchLog, drawCampfire, drawExternalBenchPad, drawExternalSeated, drawExternalWorker, drawRestingFigure } from './render-figures.js';
import { collectExternalTargets, drawWorktreeSoftOverlaps } from './render-agent-choreography';
import { pushLiveCrew, pushLiveDrones, pushLiveExternalAgents } from './render-live-actors';
import { pipelineCouriersFor } from './layers/pipeline/couriers';
import { drawMainHealthAtmosphere, drawPipelineCourier } from './layers/pipeline/render';
import { centralCutaway } from './layers/profiles/central';
import {
  drawAoeTerrainPass,
  drawGroundLayers,
  drawSkinTerrain,
  drawOrganicRoad,
  drawRegionalRoad,
  drawWorldTerrain,
} from './render-ground.js';
import { drawBarn, drawCart, drawCategoryStack, drawCrate, drawEpicMonument, drawExpeditionTent, drawMetaTower } from './render-props.js';
import { drawRubbleStone, drawRuinCrows, drawRuinMist, drawWildFlora } from './render-ruins.js';
import { drawBuildingLifecycle, drawConstructionSite, drawCrewWorker, drawMultiDirArcs, drawSecondaryScaffold, hasBuildAnimations, milestoneComplete, milestoneKey, siteEffectKey } from './render-sites.js';
import { drawStation } from './render-stations.js';
import { pushTownWalls } from './render-town-walls.js';
import { drawTownCenter, drawTownSelection } from './render-town.js';
import { activeRelationFocus } from './road-focus.js';
import { drawTreeSprite } from './tree-sprites.js';
import { boundsInView, cameraViewRect, COMPOUND_PAD, NODE_PAD, pointInView, TREE_PAD, type ViewRect } from './view-cull.js';
import { drawVillageGrounds, prepareVillageFrames, pushVillageActors, registerVillageHits } from './village-render.js';
import type { CompoundVillageFrame } from './village-model.js';
import type { VillageStore } from './village-store.js';
import { registerWorldHits } from './world-hits.js';

export const AOE_BASE_HOOKS = Object.freeze<SkinHooks<BaseGeometry>>({
  layers: Object.freeze(Object.fromEntries(layers().map(layer => [layer.id, layer.draw]))),
  drawBuildEffect: (g, effect) => drawBuildEffect(g._env, effect),
  drawDeliveryEffect: (g, event) => drawDeliveryEffect(g._env, event),
  drawTerrain: (g, cache) => drawAoeTerrainPass(cache, g.cam),
  drawGroundLayers: (g, world) => drawGroundLayers(g._env, world),
  drawOrganicRoad: (g, item) => drawOrganicRoad(g._env.ctx, item.pts, item.grade, item.ruin || 0),
  drawRegionalRoad: (g, road, opts) => drawRegionalRoad(g._env.ctx, road, opts?.highlight, opts?.dimmed),
  drawTree: (g, item) => drawTreeSprite(g._env, item),
  drawWildFlora: (g, fl) => drawWildFlora(g._env.ctx, fl),
  drawRubbleStone: (g, rb) => drawRubbleStone(g._env.ctx, rb),
  pushTownWalls: (g, comp, things) => pushTownWalls(g._env, comp, things),
  drawTownCenter: (g, comp, t) => drawTownCenter(g._env, comp, t),
  drawDistrictStructure: (g, opts) => drawDistrictSprite(g._env, opts),
  drawStation: (g, st, townId, t) => drawStation(g._env, st, townId, t),
  drawMetaTower: (g, m, t) => drawMetaTower(g._env, m, t),
  drawConstructionSite: (g, site, comp, t) => drawConstructionSite(g._env, site, comp, t),
  drawSecondaryScaffold: (g, sc) => drawSecondaryScaffold(g._env.ctx, sc),
  drawCampfire: (g, cp, t) => drawCampfire(g._env.ctx, cp, t, g._env.reducedMotion),
  drawBenchLog: (g, pts, stone) => drawBenchLog(g._env.ctx, pts, stone),
  drawRestingFigure: (g, seat, t) => drawRestingFigure(g._env, seat, t),
  drawCrewWorker: (g, worker, t) => drawCrewWorker(g._env, worker, t),
  drawExternalWorker: (g, item, t) => drawExternalWorker(g._env, item, t),
  drawExternalSeated: (g, seat, t) => drawExternalSeated(g._env, seat, t),
  drawExternalBenchPad: (g, b, t) => drawExternalBenchPad(g._env.ctx, b, t, g._env.reducedMotion),
  drawEpicMonument: (g, ep) => drawEpicMonument(g._env, ep),
  drawCart: (g, c) => drawCart(g._env, c),
  drawBarn: (g, barn) => drawBarn(g._env, barn),
  drawCategoryStack: (g, st, townId) => drawCategoryStack(g._env, st, townId),
  drawCrate: (g, item) => drawCrate(g._env, item),
  drawExpeditionTent: (g, item, t) => drawExpeditionTent(g._env, item, t),
  drawMainHealthAtmosphere: (g, comp, t) => drawMainHealthAtmosphere(g._env, comp, t),
  drawPipelineCourier: (g, courier, t) => drawPipelineCourier(g._env, courier, t),
  drawRuinMist: (g, comp, t) => drawRuinMist(g._env.ctx, comp, t, g._env.reducedMotion),
  drawRuinCrows: (g, comp, t) => drawRuinCrows(g._env.ctx, comp, t, g._env.reducedMotion),
});

type BaseGeometry = Pick<SkinGeometry, '_env' | 'ctx' | 'cam'> & { tokens?: SkinTokens };
type IsoKitBuilder = (env: RenderEnv) => SkinGeometry;

/** Adapt a skin's terrain hook to the tile cache: each tile hands the hook its own camera and canvas. */
function skinTerrainPainter(env: RenderEnv, hook: SkinHooks['drawTerrain'], buildIsoKit: IsoKitBuilder): TerrainPainter {
  return (tctx, cam, width, height) => hook(buildIsoKit({ ...env, ctx: tctx, cam: { ...env.cam, ...cam } }), { tc: { width, height }, tctx });
}

function pushBenchSegments<G>(H: SkinHooks<G>, g: G, pts: number[][], opts: { stone: boolean; fallback: number[]; dBias: number }, things: DrawItem[]) {
  const { stone, fallback, dBias } = opts;
  if (pts.length <= 1) {
    const p = pts[0] || fallback;
    things.push({ d: p[0] + p[1] - dBias, draw: () => H.drawBenchLog(g, pts, stone) });
    return;
  }
  for (let i = 0; i < pts.length - 1; i++) {
    const seg = [pts[i], pts[i + 1]];
    const dVal = (seg[0][0] + seg[1][0]) * 0.5 + (seg[0][1] + seg[1][1]) * 0.5 - dBias;
    things.push({ d: dVal, draw: () => H.drawBenchLog(g, seg, stone) });
  }
}

function pushCamp<G>(H: SkinHooks<G>, g: G, cp: Camp | null, t: number, things: DrawItem[]) {
  if (!cp) return;
  things.push({ d: cp.x + cp.y - 0.15, draw: () => H.drawCampfire(g, cp, t) });
  cp.benches.forEach(b => pushBenchSegments(H, g, b.pts, { stone: b.stone, fallback: [cp.x, cp.y], dBias: 0.06 }, things));
}

function pushCompoundActors<G extends { ctx: CanvasRenderingContext2D; cam: ScreenCamera; _env: RenderEnv }>(
  env: RenderEnv,
  H: SkinHooks<G>,
  g: G,
  opts: { comp: Compound; frame?: CompoundVillageFrame; skinId: string; t: number },
  things: DrawItem[],
) {
  const { comp, frame, t } = opts;
  H.pushTownWalls(g, comp, things, t);
  const hallCut = centralCutaway(env.cam, comp);
  if (hallCut < 0.96) {
    things.push({
      d: comp.cx + comp.cy + 0.4,
      draw() {
        if (hallCut <= 0.01) { H.drawTownCenter(g, comp, t); return; }
        env.ctx.save();
        env.ctx.globalAlpha *= 1 - hallCut;
        env.ctx.translate(0, -hallCut * 18);
        H.drawTownCenter(g, comp, t);
        env.ctx.restore();
      },
    });
  }
  (comp.rubble || []).forEach(rb => things.push({ d: rb.x + rb.y - 0.02, draw: () => H.drawRubbleStone(g, rb) }));
  (comp.wildFlora || []).forEach(fl => things.push({ d: fl.x + fl.y + 0.04, draw: () => H.drawWildFlora(g, fl, t) }));
  comp.districts.forEach(d => {
    const unfold = frame?.districtUnfold.get(d.name) || 0;
    if (unfold >= 0.96) return;
    const isHot = comp.hotDistricts.has(d.name);
    d.subs.forEach((sub, subIdx) => {
      const subCut = frame?.buildingCutaways?.get(`${d.name}:${subIdx}`) || 0;
      const hideFrac = Math.max(unfold, subCut);
      if (hideFrac >= 0.96) return;
      const alpha = 1 - hideFrac;
      const lift = subCut > 0.01 ? subCut * 14 : 0;
      const depth = subCut > 0.01 ? (sub.x + sub.rx) + (sub.y + sub.ry) + 0.05 : sub.x + sub.y;
      things.push({
        d: depth,
        draw() {
          if (alpha >= 0.99 && lift <= 0) {
            H.drawDistrictStructure(g, { sub, d, townId: comp.townId, isHot, ruin: comp.ruin || 0 }, t);
            return;
          }
          env.ctx.save();
          env.ctx.globalAlpha *= alpha;
          if (lift > 0) env.ctx.translate(0, -lift);
          H.drawDistrictStructure(g, { sub, d, townId: comp.townId, isHot, ruin: comp.ruin || 0 }, t);
          env.ctx.restore();
        },
      });
    });
  });
  comp.secondaryScaffolds.forEach(sc => things.push({ d: sc.x + sc.y + 0.1, draw: () => H.drawSecondaryScaffold(g, sc, t) }));
  comp.sites.forEach(site => {
    things.push({ d: site.x + site.y + 0.3, draw: () => drawBuildingLifecycle(env, { comp, key: siteEffectKey(site), item: site, complete: false }, () => H.drawConstructionSite(g, site, comp, t), e => H.drawBuildEffect(g, e)) });
    pushCamp(H, g, site.camp, t, things);
  });
  pushCamp(H, g, comp.camp, t, things);
  comp.epics.forEach(ep => things.push({ d: ep.x + ep.y, draw: () => drawBuildingLifecycle(env, { comp, key: milestoneKey(ep), item: ep, complete: milestoneComplete(ep, comp.epochMs) }, () => H.drawEpicMonument(g, ep, comp.townId, t), e => H.drawBuildEffect(g, e)) }));
  if (!comp.pipeline?.backlogDepot) {
    comp.carts.forEach(c => things.push({ d: c.x + c.y, draw: () => H.drawCart(g, c, comp.townId, t) }));
    if (comp.barn) things.push({ d: comp.barn.x + comp.barn.y, draw: () => H.drawBarn(g, comp.barn!, comp.townId, t) });
  }
  for (const courier of pipelineCouriersFor(env.state, comp, t, env.nowMs, env.reducedMotion)) {
    things.push({ d: courier.x + courier.y + 0.06, draw: () => H.drawPipelineCourier(g, courier, t) });
  }
  comp.yardStacks.forEach(st => things.push({ d: st.x + st.y, draw: () => H.drawCategoryStack(g, st, comp.townId) }));
  comp.yardCrates.forEach(item => things.push({ d: item.x + item.y, draw: () => H.drawCrate(g, item, comp.townId) }));
  comp.stations.forEach(st => things.push({ d: st.x + st.y, draw: () => H.drawStation(g, st, comp.townId, t) }));
  comp.expeditionCamps.forEach(item => things.push({ d: item.x + item.y, draw: () => H.drawExpeditionTent(g, item, t) }));
  if (comp.extBench) {
    const b = comp.extBench;
    things.push({ d: b.x + b.y - 0.14, draw: () => H.drawExternalBenchPad(g, b, t) });
    pushBenchSegments(H, g, b.pts, { stone: false, fallback: [b.x, b.y], dBias: 0.05 }, things);
  }
}

function pushVisibleTrees<G>(world: World, H: SkinHooks<G>, g: G, t: number, scene: { things: DrawItem[]; view: ViewRect }) {
  for (const [tx, ty, variant] of world.trees) {
    if (pointInView(scene.view, tx + 0.5, ty + 0.5, TREE_PAD)) scene.things.push({ d: tx + ty, draw: () => H.drawTree(g, { x: tx, y: ty, variant }, t) });
  }
}

function pushVisibleFreeNodes<G>(world: World, H: SkinHooks<G>, g: G, t: number, scene: { things: DrawItem[]; view: ViewRect }) {
  const { things, view } = scene;
  for (const n of world.freeNodes) {
    if (!boundsInView(view, n.bounds, NODE_PAD)) continue;
    n.districts.forEach(d => d.subs.forEach(sub => things.push({ d: sub.x + sub.y, draw: () => H.drawDistrictStructure(g, { sub, d, townId: '', isHot: n.exps.some(x => x.e.folder === d.name), ruin: 0 }, t) })));
    n.exps.forEach(item => things.push({ d: item.x + item.y, draw: () => H.drawExpeditionTent(g, item, t) }));
  }
}

function pushWorldActors<G>(env: RenderEnv, H: SkinHooks<G>, g: G, t: number, scene: { things: DrawItem[]; view: ViewRect; treeAlpha: number }) {
  const world = env.state.world!;
  const { things, treeAlpha } = scene;
  if (treeAlpha > 0.08) {
    const from = things.length;
    pushVisibleTrees(world, H, g, t, scene);
    wrapAlpha(env.ctx, things, from, treeAlpha);
  }
  pushVisibleFreeNodes(world, H, g, t, scene);
  for (const m of world.metas) {
    if (!m.visible) continue;
    things.push({ d: m.x + m.y + 1.2, draw: () => H.drawMetaTower(g, m, t) });
    (m.metaSeats || []).forEach(seat => things.push({ d: seat.x + seat.y + 1.26, draw: () => H.drawRestingFigure(g, seat, t) }));
  }
}

function fadeRange(camScale: number, start: number, span: number, floor = 0) {
  if (camScale <= start) return 1;
  const u = Math.max(0, Math.min(1, (camScale - start) / span));
  return 1 - u * u * (3 - 2 * u) * (1 - floor);
}

function hasOpenShell(frames: Map<TownId, CompoundVillageFrame>) {
  for (const frame of frames.values()) {
    if ((frame.shells?.length || 0) > 0) return true;
  }
  return false;
}

function macroVisibility(_camScale: number, _hasVillage: boolean, _openShell: boolean) {
  // Real buildings stay solid around cutaway interiors; distant compounds are viewport-culled.
  return 1;
}

function treeVisibility(camScale: number, openShell: boolean) {
  return openShell ? fadeRange(camScale, 4.5, 4.0, 0) : 1;
}

function wrapAlpha(ctx: CanvasRenderingContext2D, things: DrawItem[], from: number, alpha: number) {
  if (alpha >= 0.99) return;
  for (let i = from; i < things.length; i++) {
    const draw = things[i].draw;
    things[i].draw = () => { ctx.save(); ctx.globalAlpha *= alpha; draw(); ctx.restore(); };
  }
}

function pushShownCompounds<G extends { ctx: CanvasRenderingContext2D; cam: ScreenCamera; _env: RenderEnv }>(
  env: RenderEnv,
  H: SkinHooks<G>,
  g: G,
  opts: { shown: Compound[]; frames: Map<TownId, CompoundVillageFrame>; skinId: string; t: number; macroAlpha: number },
  things: DrawItem[],
) {
  const { shown, frames, skinId, t, macroAlpha } = opts;
  for (const comp of shown) {
    const frame = frames.get(comp.townId);
    if (macroAlpha > 0.12) {
      const from = things.length;
      pushCompoundActors(env, H, g, { comp, frame, skinId, t }, things);
      const compAlpha = (comp.isWorking ? 1 : 1 - comp.dormancy * 0.45) * macroAlpha;
      wrapAlpha(env.ctx, things, from, compAlpha);
    }
    if (frame) pushVillageActors(env, H, g, { comp, frame, skinId, t }, things);
  }
}

type LiveMotion = { poses: ReturnType<typeof collectExternalTargets>['poses']; motion: ReturnType<typeof stepAgentMotion>; crew: ReturnType<typeof stepCrewMotion>; drones: ReturnType<typeof stepDroneMotion> };
const lastMotion = new WeakMap<RenderEnv['state'], LiveMotion>();

function sceneMotion(env: RenderEnv, world: World, frames: Map<TownId, CompoundVillageFrame>, t: number) {
  const cached = lastMotion.get(env.state);
  if (env.capture && cached) return cached;
  const stepOpts = { t, nowMs: env.nowMs, still: env.reducedMotion };
  const { targets, poses } = collectExternalTargets(world, frames);
  const motion = stepAgentMotion(env.state, world, targets, stepOpts);
  const crew = stepCrewMotion(env.state, world, stepOpts);
  const drones = stepDroneMotion(env.state, motion.agents, frames, { ...stepOpts, epochMs: world.epochMs });
  const result = { motion, crew, drones, poses };
  lastMotion.set(env.state, result);
  return result;
}

function stepAndPushLiveActors<G>(
  env: RenderEnv,
  world: World,
  H: SkinHooks<G>,
  g: G,
  spec: { t: number; skinId: string; shown: Compound[]; view: ViewRect; frames: Map<TownId, CompoundVillageFrame>; things: DrawItem[] },
) {
  const { t, skinId, shown, view, frames, things } = spec;
  const { motion, crew, drones, poses } = sceneMotion(env, world, frames, t);
  pushLiveExternalAgents(env, H, g, { motion, poses, view, skinId, t }, things);
  pushLiveCrew(env, H, g, { crew, view, skinId, t }, things);
  pushLiveDrones(env, { drones, view, skinId, t }, things);
  const courierActive = shown.some(c => pipelineCouriersFor(env.state, c, t, env.nowMs, env.reducedMotion).length > 0);
  return motion.moving || crew.moving || drones.moving || courierActive;
}

function feedbackAnimating(env: RenderEnv, moving: boolean, feedback: boolean) {
  return moving || feedback || (!env.reducedMotion && hasBuildAnimations(env.state, env.nowMs));
}

function renderActors<G extends { ctx: CanvasRenderingContext2D; cam: ScreenCamera; _env: RenderEnv }>(
  env: RenderEnv,
  world: World | null,
  H: SkinHooks<G>,
  g: G,
  opts: { t: number; skinId: string; shown: Compound[]; view: ViewRect; frames: Map<TownId, CompoundVillageFrame>; macroAlpha: number },
) {
  if (!world) return false;
  const { t, skinId, shown, view, frames, macroAlpha } = opts;
  const strength = frameLighting(env);
  const lights: LightSource[] = [];
  H = collectLightSources(env, H, lights, strength);
  const things: DrawItem[] = [];
  drawVillageGrounds(env, skinId, frames);
  if (macroAlpha > 0.12) {
    const worldFrom = things.length;
    const treeAlpha = treeVisibility(env.cam.scale, hasOpenShell(frames));
    pushWorldActors(env, H, g, t, { things, view, treeAlpha });
    wrapAlpha(env.ctx, things, worldFrom, macroAlpha);
  }
  pushShownCompounds(env, H, g, { shown, frames, skinId, t, macroAlpha }, things);
  drawLayers(g, H.layers, { env, t, shown }, things);
  const moving = stepAndPushLiveActors(env, world, H, g, { t, skinId, shown, view, frames, things });
  things.sort((a, b) => a.d - b.d).forEach(it => it.draw());
  if (macroAlpha > 0.12) {
    env.ctx.save();
    env.ctx.globalAlpha = macroAlpha;
    shown.forEach(c => {
      H.drawMainHealthAtmosphere(g, c, t);
      drawWorktreeSoftOverlaps(env, { comp: c, frame: frames.get(c.townId), skinId }, t);
      H.drawRuinMist(g, c, t);
      H.drawRuinCrows(g, c, t);
      drawMultiDirArcs(env, c);
    });
    env.ctx.restore();
    registerWorldHits(env, { ...world, compounds: shown }, t);
  }
  paintLighting(env, lights, strength);
  drawTownSelection(env, shown, strength);
  registerVillageHits(env, frames);
  drawLayers(g, H.layers, { env, t, shown });
  registerLayerHits(env);
  return feedbackAnimating(env, moving, false);
}

function drawMacroGround(env: RenderEnv, macroAlpha: number, draw: () => void) {
  if (macroAlpha <= 0.12) return;
  if (macroAlpha >= 0.99) { draw(); return; }
  env.ctx.save();
  env.ctx.globalAlpha = macroAlpha;
  draw();
  env.ctx.restore();
}

/** Records whether the picture is still loading (unfolds or village data on its way), which a video export waits out; actors and a gliding camera may keep moving. */
function atRest(env: RenderEnv, scene: { loaded: boolean; pending: boolean }, moving: boolean) {
  if (!env.capture) env.state.sceneSettling = !scene.loaded || scene.pending;
  return scene.loaded && !moving;
}

function resolveVillageFrames(env: RenderEnv, shown: Compound[], view: ViewRect, village?: VillageStore) {
  if (env.capture) return { frames: env.state.villageFrames || new Map<TownId, CompoundVillageFrame>(), transitioning: false, pending: false };
  return prepareVillageFrames(env, shown, view, village);
}

export const INTERACTIVE_GROUND_WINDOW_MS = 95;

function isInteractiveGround(env: RenderEnv) {
  // Playback keeps running when a gesture takes over the camera. Only captures need every frame at full density.
  if (env.capture || env.cam.poseOwnedByExport || env.state.tlRecording) return false;
  if (env.cam.wheelEasing || env.cam.panVelocity) return true;
  const lastInput = env.state.lastMapInputMs || 0;
  return lastInput > 0 && env.nowMs - lastInput < INTERACTIVE_GROUND_WINDOW_MS;
}

/** Paint one frame. Returns false while villages unfold, actors move, or interactive ground awaits a crisp settle pass. */
export function renderScene(
  env: RenderEnv,
  opts: { terrainCache: TerrainCache; t: number; skin?: ResolvedSkin; buildIsoKit?: IsoKitBuilder; village?: VillageStore },
) {
  const { terrainCache, t, skin, buildIsoKit, village } = opts;
  setLightingTheme(env.ctx, skin?.id || 'world');
  const world = env.state.world;
  const view = cameraViewRect(env.cam);
  const shown = world ? world.compounds.filter(comp => boundsInView(view, comp.bounds, COMPOUND_PAD)) : [];
  const { frames, transitioning, pending } = resolveVillageFrames(env, shown, view, village);
  const macroAlpha = macroVisibility(env.cam.scale, frames.size > 0, hasOpenShell(frames));
  const interactive = isInteractiveGround(env);
  if (skin && skin.id !== 'world' && skin.hooks?.drawTerrain && buildIsoKit) {
    const g = buildIsoKit(env);
    const terrainSettled = drawSkinTerrain(env, terrainCache, {
      coast: world?.coast, native: skin.nativeTerrain, interactive,
      paintTile: skinTerrainPainter(env, skin.hooks.drawTerrain, buildIsoKit),
    });
    env.hits.clear();
    drawMacroGround(env, macroAlpha, () => skin.hooks.drawGroundLayers(g, world, activeRelationFocus(env.state), t));
    const moving = renderActors(env, world, skin.hooks, g, { t, skinId: skin.id, shown, view, frames, macroAlpha });
    return atRest(env, { loaded: !transitioning && terrainSettled, pending }, moving);
  }
  const g = { _env: env, ctx: env.ctx, cam: env.cam, tokens: skin?.tokens ?? env.state.activeSkin?.tokens };
  const terrainSettled = drawWorldTerrain(env, terrainCache, world?.coast, interactive);
  env.hits.clear();
  let townsSettled = true;
  drawMacroGround(env, macroAlpha, () => { townsSettled = drawGroundLayers(env, world, interactive); });
  const moving = renderActors(env, world, AOE_BASE_HOOKS, g, { t, skinId: 'world', shown, view, frames, macroAlpha });
  return atRest(env, { loaded: !transitioning && terrainSettled && townsSettled, pending }, moving);
}
