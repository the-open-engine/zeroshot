/** Pure procedural world layout (zero DOM side effects): the scene at one moment, its geography and town footprints. */
import { compoundTerrain, layoutState, townFrameAt } from './terrain';
import { claimFoundations } from './ground';
import { type TownId, factoryById } from '../repository-bindings.js';
import { runLayerPhase } from '../layers/runtime';
import type { AppState, Compound, LayoutCache, StaticLayout, World } from '../world-types.js';
import type { Bounds } from '../camera.js';
import type { MetaTarget } from './types.js';
import { computeSettlementClearings } from '../settlement-clearing';
import { buildWorldCoast } from '../world-coast';
import { growBox, placeWork } from '../agent-seats.js';
import { buildRepoRoads } from './roads.js';
import { GroundSpace } from '../ground-space';
import { layStreets } from './streets';
import { observeBuildLifecycle } from '../build-lifecycle';
import { observePipelineWorld } from '../layers/pipeline/events';
import { crewMetaTowers, placeMetaTowers } from './metas';
import { settleTrees } from '../tree-clearing.js';
import { townMaturity } from '../math.js';
import { replayEpoch } from '../timeline-state.js';
import { PLOT_PAD, cacheForLayout, createLayoutCache, expandBounds, townCoreBounds, worldScope, type Scope } from './static';
import { activeMetaTargets, buildCompound, buildFreeNodes, filteredBounds, partitionExpeditionsAndExt, prepareCompound, workIn } from './compound-build';
export { createLayoutCache, getStaticWorldLayout } from './static';

function layoutAt(state: AppState, scope: Scope, cacheBox: LayoutCache | null, epochMs: number | null, nowMs: number) {
  const { stLayout, sites, depths, allProjectTowns, projectTowns, metaTowns, visRels } = scope;
  const { attachedExp, attachedExt, freeRepos } = partitionExpeditionsAndExt(state, epochMs);
  const factories = state.factories, liveMode = epochMs === null;
  const compounds = new Map<TownId, Compound>();
  const byName = new Map<string, MetaTarget>();
  const ground = new GroundSpace();
  const world: World = { compounds: [], freeNodes: [], metas: [], repoRoads: [], trees: [], bounds: stLayout.baseBounds, liveMode, epochMs };
  const env = {
    state, epochMs, liveMode, nowMs, refNow: epochMs ?? nowMs, seats: cacheBox?.seats ?? new Map(),
    stLayout, attachedExp, attachedExt, ground,
    activeMetaTargeting: activeMetaTargets(factories, epochMs),
  };
  let layerCtx = claimFoundations({ state, world, ground, streets: [], towns: [], at: epochMs ?? nowMs, nowMs }, stLayout, projectTowns);
  const terrains = projectTowns.map(townId => compoundTerrain(townId, env));
  layerCtx = { ...layerCtx, towns: terrains.flatMap((t, i) => t.snap.founded ? [{
    townId: projectTowns[i], cx: t.cx, cy: t.cy, f: t.f, snap: t.snap,
    folders: { ...t, runs: workIn(projectTowns[i], env, t.f, true).runs, liveMode, refNow: epochMs ?? nowMs },
  }] : []) };
  runLayerPhase('folders', layerCtx);
  // What lasts claims ground before the work that comes and goes: the towns' folders, then the meta towers beside them.
  projectTowns.forEach((townId, k) => { const t = terrains[k]; byName.set(t.f.factory, { cx: t.cx, cy: t.cy, townId, outerR: t.liveOuterR, liveOuterR: t.liveOuterR, founded: t.snap.founded }); });
  const metaEnv = { factories, ground, liveMode, epochMs };
  const towers = placeMetaTowers(metaTowns, depths, metaEnv, byName);
  const prepared = projectTowns.flatMap((townId, i) => terrains[i].snap.founded ? [{ townId, ...prepareCompound(townId, env, terrains[i]) }] : []);
  layerCtx = { ...layerCtx, towns: layerCtx.towns.map((town, i) => ({ ...town, stations: prepared[i].stations })) };
  runLayerPhase('metaTowers', layerCtx);
  for (const town of prepared) compounds.set(town.townId, buildCompound(town.townId, env, town, world));

  const freeNodes = buildFreeNodes(sites, freeRepos, stLayout, ground);
  const metas = crewMetaTowers(towers, metaEnv);
  const repoRoads = buildRepoRoads(factories, compounds, visRels, stLayout.layout.roads);
  const bounds = projectTowns.length === allProjectTowns.length ? { ...stLayout.baseBounds } : filteredBounds(compounds, stLayout);
  for (const it of [...compounds.values(), ...freeNodes, ...metas]) expandBounds(bounds, it.bounds);
  Object.assign(world, { compounds: [...compounds.values()], freeNodes, metas, repoRoads, bounds });
  const work = { ground, agents: attachedExt, runs: attachedExp, seats: env.seats, onlyActive: state.onlyActive };
  const roadSegs = layStreets(ground, { compounds, repoRoads, freeNodes, liveMode }, cacheBox, streets => {
    layerCtx.streets = streets;
    runLayerPhase('streets', layerCtx);
    placeWork(compounds.values(), work, streets);
    runLayerPhase('work', layerCtx);
    for (const c of compounds.values()) expandBounds(bounds, c.bounds);
  });
  for (const [x, y] of roadSegs) expandBounds(bounds, { x1: x, x2: x, y1: y, y2: y });
  const list = [...compounds.values()];
  computeSettlementClearings(list);
  return { compounds, list, freeNodes, metas, repoRoads, bounds, ground, roadSegs, world, layerCtx };
}

type Scene = ReturnType<typeof layoutAt>;
function geographyOf(scene: Scene, scope: Scope) {
  // Remember land for a known camp even if its last expedition has ended. It contributes no buildings or roads.
  const retired = scope.sites.filter(site => !site.repo.exps.length);
  const plots = buildFreeNodes(retired, new Map(retired.map(site => [site.id, site.repo])), scope.stLayout, new GroundSpace());
  const bounds = { ...scene.bounds };
  for (const plot of plots) expandBounds(bounds, plot.bounds);
  return { coast: buildWorldCoast(scene.list, [...scene.freeNodes, ...plots], scene.metas, scene.repoRoads), bounds };
}

const referenceGeography = new WeakMap<StaticLayout, { inputs: unknown[]; geography: ReturnType<typeof geographyOf> }>();

/** A cold replay derives its reference from the same live layout as Today, without advancing playback or publishing live events. */
function presentGeography(state: AppState, scope: Scope, live: Scene | null, nowMs: number) {
  const inputs = [state.factories, state.relations, scope.sites, state.externalAgents, state.onlyActive, scope.projectTowns.join(','), scope.metaTowns.join(',')];
  const previous = referenceGeography.get(scope.stLayout);
  if (!live && previous && inputs.every((input, i) => previous.inputs[i] === input)) return previous.geography;
  const geography = geographyOf(live ?? layoutAt(state, scope, null, null, nowMs), scope);
  // The first pan after returning to Live can keep the sampled elevation field for unchanged land.
  const coast = previous?.geography.coast;
  if (coast && JSON.stringify(coast) === JSON.stringify(geography.coast)) geography.coast = coast;
  referenceGeography.set(scope.stLayout, { inputs, geography });
  return geography;
}

export function buildWorld(state: AppState, cacheBox: LayoutCache | null = null, nowMs = Date.now(), epochMs = replayEpoch(state)): World {
  cacheBox = cacheForLayout(state, cacheBox);
  state = layoutState(state);
  const liveMode = epochMs === null;
  const scope = worldScope(state, cacheBox);
  const scene = layoutAt(state, scope, cacheBox, epochMs, nowMs);
  const { coast, bounds } = presentGeography(state, scope, liveMode ? scene : null, nowMs);
  const trees = settleTrees(scene.compounds, scope.stLayout, scene.ground, scene.roadSegs, { coast, cache: cacheBox, live: liveMode });
  const { list } = scene;
  observePipelineWorld(state, list, liveMode, nowMs);
  observeBuildLifecycle(state, list, { live: liveMode, epoch: epochMs, nowMs });
  const world = scene.world;
  Object.assign(world, { townSiteCount: scope.projectTowns.length, trees, coast, bounds });
  runLayerPhase('landscape', { ...scene.layerCtx, streets: scene.roadSegs });
  return world;
}

/** A projection is scoped to one snapshot. The capture time anchors geography even when seeking backwards. */
export function createWorldReplay(state: AppState, cache = createLayoutCache()) {
  const observedAt = Date.parse(state.lastAt ?? '');
  let referenceNow = Number.isFinite(observedAt) ? observedAt : undefined;
  return (epochMs: number) => buildWorld(state, cache, referenceNow ??= epochMs, epochMs);
}

/** A town at one replay moment as the static layout knows it: everything it covers, which folders it has, and the area around its hall and some of their plots. */
export interface TownFootprint { bounds: Bounds; has(folder: string): boolean; around(folders: string[]): Bounds }

/**
 * What `townFootprints` is drawn from, to compare by identity before drawing them again: the factories as the active
 * village layout projects them (a new array whenever atlas trees or the layout change, even in place), the repository
 * graph, and what decides which towns are visible.
 */
export function footprintSources(state: AppState): unknown[] {
  return [layoutState(state).factories, state.relations, state.hiddenTargets, state.hiddenTargets?.size, state.shownAutoTargets,
    state.shownAutoTargets?.size, state.onlyActive, state.onlyWorked24h, state.onlyFactories];
}

/**
 * Where each visible town stands at any replay moment without laying out a world: its core sized by the code it has
 * then and the plots of the folders it has by then, from the static layout every replayed world shares. Interactive
 * replay frames these so Play and live refreshes plan the camera without a run of full rebuilds.
 */
export function townFootprints(state: AppState, cacheBox: LayoutCache | null = null) {
  cacheBox = cacheForLayout(state, cacheBox);
  state = layoutState(state);
  const { stLayout, projectTowns } = worldScope(state, cacheBox);
  return (epochMs: number) => {
    const out = new Map<TownId, TownFootprint>();
    for (const townId of projectTowns) {
      const snap = townFrameAt(factoryById(state.factories, townId), epochMs);
      if (!snap.founded) continue;
      const { cx, cy, allSlots } = stLayout.slotsByTown.get(townId)!;
      const core = townCoreBounds(cx, cy, townMaturity(snap.totalLoc));
      const plots = new Map(allSlots.filter(sl => snap.folders[sl.fl.name]).map(sl => [sl.fl.name, sl] as const));
      const grown = (folders: Iterable<string>, box: Bounds) => {
        for (const name of folders) { const sl = plots.get(name); if (sl) growBox(box, sl.x, sl.y, sl.maxR + PLOT_PAD); }
        return box;
      };
      out.set(townId, {
        bounds: grown(plots.keys(), { ...core }),
        has: folder => plots.has(folder),
        around: folders => grown(folders, { x1: cx - 1.5, y1: cy - 1.5, x2: cx + 1.5, y2: cy + 1.5, topZ: core.topZ }),
      });
    }
    return out;
  };
}
