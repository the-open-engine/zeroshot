/** Pure per-moment town assembly: the runs and agents each town hosts, its sites, yards and bounds. */
import { compoundTerrain, reach, buildFreeDistricts, layoutAgent, layoutRun } from './terrain';
import { claimedBuildings } from './ground';
import { type TownId, factoryById, attachedTownId } from '../repository-bindings.js';
import type { AppState, Compound, FreeRepo, StaticLayout, World } from '../world-types.js';
import type { Expedition, ExternalAgent, Factory } from '../factory-types.js';
import type { AgentPlacement, MapBounds, Site, Station } from './types.js';
import { freeSiteCenter, groupFreeRepos, type ExpeditionSites } from '../expedition-sites';
import { growBox, markWorkDistricts, type SeatMemory } from '../agent-seats.js';
import { buildCompoundExtras, buildCompoundSites, computeTownPeakZ, stationPlots } from './compound.js';
import { GroundSpace, STREET_SETBACK } from '../ground-space';
import { computeDistrictHeat, extendPipelineBounds } from '../layers/pipeline/model';
import { strSeed } from '../math.js';
import { passesWorkFilter } from '../recent-work.js';
import { expeditionsAt, externalAgentsAt, projectFactoryAt } from '../projection.js';
import { isMeta } from '../selectors.js';
import { PLOT_PAD, expandBounds, townCoreBounds } from './static';
export interface LayoutEnv { seats: SeatMemory; state: AppState; stLayout: StaticLayout; attachedExt: Map<TownId, ExternalAgent[]>; attachedExp: Map<TownId, Expedition[]>; ground: GroundSpace; activeMetaTargeting: Set<string>; liveMode: boolean; epochMs: number | null; nowMs: number; refNow: number }
function pushGrouped<T>(map: Map<TownId, T[]>, key: TownId, val: T) {
  (map.get(key) ?? map.set(key, []).get(key)!).push(val);
}

export function partitionExpeditionsAndExt(state: AppState, epochMs: number | null) {
  const attachedExp = new Map<TownId, Expedition[]>();
  const freeExp = [];
  for (const e of expeditionsAt(state, epochMs)) {
    const townId = attachedTownId(state.factories, e);
    if (townId !== '') pushGrouped(attachedExp, townId, layoutRun(e, factoryById(state.factories, townId)));
    else if (!state.onlyFactories && passesWorkFilter(state, e.repoRoot || e.run)) freeExp.push(e);
  }
  const attachedExt = new Map<TownId, ExternalAgent[]>();
  for (const a of externalAgentsAt(state, epochMs)) {
    const townId = attachedTownId(state.factories, a);
    if (townId !== '') pushGrouped(attachedExt, townId, layoutAgent(a, factoryById(state.factories, townId), epochMs));
  }
  return { attachedExp, attachedExt, freeRepos: groupFreeRepos(freeExp) };
}

function computeCompoundBounds(cx: number, cy: number, maturity: number, parts: Pick<Compound, 'districts' | 'sites' | 'camp' | 'epics' | 'yardStacks' | 'carts' | 'exps' | 'extWorking' | 'extBench' | 'stations' | 'barn' | 'yardCrates' | 'secondaryScaffolds'>) {
  const b = townCoreBounds(cx, cy, maturity);
  const inc = (x: number, y: number, pad = 1.6) => growBox(b, x, y, pad);
  for (const district of parts.districts) {
    inc(district.x, district.y, district.radius + PLOT_PAD);
    for (const sub of district.subs) b.topZ = Math.max(b.topZ, sub.peakZ);
  }
  parts.sites.forEach(s => { inc(s.x, s.y, 1.8); if (s.camp) inc(s.camp.x, s.camp.y, 1.5); });
  if (parts.camp) inc(parts.camp.x, parts.camp.y, 1.8);
  if (parts.barn) inc(parts.barn.x, parts.barn.y);
  parts.yardCrates.forEach(c => inc(c.x, c.y));
  parts.secondaryScaffolds.forEach(c => inc(c.x, c.y));
  for (const c of [parts.camp, ...parts.sites.map(s => s.camp)]) c?.seats.forEach(s => inc(s.x, s.y));
  parts.epics.forEach(ep => inc(ep.x, ep.y, 1.5)); parts.yardStacks.forEach(st => inc(st.x, st.y, 1.2));
  parts.carts.forEach(c => inc(c.x, c.y, 1.2)); parts.exps.forEach(it => inc(it.x, it.y, 1.6));
  parts.extWorking.forEach(it => inc(it.x, it.y, 1.3)); if (parts.extBench) inc(parts.extBench.x, parts.extBench.y, 1.6);
  parts.stations.forEach(it => inc(it.x, it.y, 1.4));
  return b;
}

/** The zeroshot runs and coding agents working in a town: none before it is founded, and no agents while it errors. */
export function workIn(townId: TownId, env: LayoutEnv, f: Factory, founded: boolean) {
  return { runs: founded ? env.attachedExp.get(townId) || [] : [], extAll: f.error || !founded ? [] : env.attachedExt.get(townId) || [] };
}

export function prepareCompound(townId: TownId, env: LayoutEnv, terrain: ReturnType<typeof compoundTerrain>) {
  const { f, pf, cx, cy, snap, coreR, dormancy, districtMap, liveOuterR } = terrain;
  const ctx = { townId, f, pf, cx, cy, snap, coreR, dormancy, districtMap, liveMode: env.liveMode, refNow: env.refNow, onlyActive: env.state.onlyActive, ground: env.ground };
  // What stands for as long as the code does claims ground before the work that comes and goes: workflow stations, then
  // the pipeline's sockets, then building sites, camps and queues.
  const stations = snap.founded ? stationPlots(pf.operations?.workflows || [], [cx, cy], liveOuterR, env.ground) : [];
  const { runs, extAll } = workIn(townId, env, f, snap.founded);
  return { ctx, liveOuterR, runs, extAll, stations, terrain };
}

function compoundWorking(sites: Site[], working: number, stations: Station[]) {
  return sites.length > 0 || working > 0 || stations.some(st => st.group.state === 'running');
}

export function buildCompound(townId: TownId, env: LayoutEnv, prepared: ReturnType<typeof prepareCompound>, world: World) {
  const { ctx, stations, runs, extAll, terrain } = prepared;
  const { f, pf, cx, cy, snap, maturity, coreR, archStyle, ageDays, vitality, dormancy, ruin, districts, districtMap, liveOuterR } = terrain;
  const { sockets, profiles } = claimedBuildings(world, townId);
  const { sites, hotDistricts, secondaryScaffolds } = buildCompoundSites(ctx);
  const outerR = reach(cx, cy, coreR, [...districts.map(d => ({ x: d.x, y: d.y, r: d.radius })), ...sites.map(st => ({ x: st.x, y: st.y, r: 1.4 }))]);
  const { yard, camp, wildFlora, rubble } = buildCompoundExtras(ctx, outerR, { factoryName: f.factory, cx, cy, maturity, ruin, founded: snap.founded, districts });
  // Agents and runs take their places once the streets are laid (`placeWork`), so nothing here moves for them as they come and go.
  const [working, exps, extWorking, extBench]: [number, Compound['exps'], AgentPlacement[], Compound['extBench']] = [markWorkDistricts(extAll, runs, districtMap, hotDistricts), [], [], null];
  const pipeline = { ...sockets, districtHeat: computeDistrictHeat(f, districts, hotDistricts) };
  const bounds = computeCompoundBounds(cx, cy, maturity, { districts, sites, secondaryScaffolds, camp, ...yard, exps, extWorking, extBench, stations });
  extendPipelineBounds(bounds, pipeline);
  profiles?.forEach(p => growBox(bounds, p.x, p.y, 2.45));
  const isWorking = compoundWorking(sites, working, stations);
  const peakZ = computeTownPeakZ({ f, maturity, archStyle, ruin, founded: snap.founded });
  return {
    townId, appearanceSeed: strSeed(townId), f, pf, cx, cy, snap, maturity, archStyle, ageDays, vitality, dormancy, ruin, wildFlora, rubble,
    outerR, liveOuterR, districts, districtMap, hotDistricts, sites, secondaryScaffolds, camp,
    ...yard, exps, expeditionCamps: [], extWorking, extBench, stations, profiles, pipeline, pipelineRoads: [] as number[][][], approaches: [],
    liveMode: env.liveMode, epochMs: env.epochMs, isWorking, peakZ, metaActive: env.activeMetaTargeting.has(f.factory), bounds,
  };
}

export function buildFreeNodes(sites: ExpeditionSites, active: Map<string, FreeRepo>, stLayout: StaticLayout, ground: GroundSpace) {
  return sites.flatMap(site => {
    const repo = active.get(site.id);
    if (!repo) return [];
    const { cx, cy } = freeSiteCenter(site, stLayout);
    const districts = buildFreeDistricts(repo, { cx, cy }, ground);
    const exps = repo.exps.map((e, ei) => ({ e, ...ground.place({ x: cx + ei * 2.7, y: cy + 0.4 }, 1.4, 0, STREET_SETBACK) }));
    const bounds = { x1: cx - 1, y1: cy - 1, x2: cx + 1, y2: cy + 1 };
    for (const p of [...districts.map(d => ({ x: d.x, y: d.y, r: d.radius })), ...exps]) {
      bounds.x1 = Math.min(bounds.x1, p.x - p.r); bounds.x2 = Math.max(bounds.x2, p.x + p.r);
      bounds.y1 = Math.min(bounds.y1, p.y - p.r); bounds.y2 = Math.max(bounds.y2, p.y + p.r);
    }
    return [{ repo, cx, cy, districts, exps, bounds }];
  });
}

export function activeMetaTargets(factories: Factory[], epochMs: number | null) {
  const out = new Set<string>();
  for (const f of factories) {
    if (!isMeta(f) || f.error) continue;
    const mpf = projectFactoryAt(f, epochMs);
    if ((mpf.lanes || []).some(l => l.state === 'running')) (f.targets || []).forEach(t => out.add(t));
  }
  return out;
}

export function filteredBounds(compounds: Map<TownId, Compound>, layout: StaticLayout): MapBounds {
  const bounds: MapBounds = { minX: Infinity, maxX: -Infinity, minY: Infinity, maxY: -Infinity, topZ: 90 };
  for (const townId of compounds.keys()) expandBounds(bounds, layout.slotsByTown.get(townId)!.liveBounds);
  return compounds.size ? bounds : { minX: -1, maxX: 1, minY: -1, maxY: 1, topZ: 90 };
}
