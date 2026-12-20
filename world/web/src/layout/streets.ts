/** Lay regional highways first, then hierarchical settlement street trees once solid footprints are known. */
import { type TownId } from '../repository-bindings.js';
import type { Camp, District, Position, Site } from './types';
import type { Compound, LayoutCache, World } from '../world-types';
import type { GroundSpace } from '../ground-space';
import { campRadius } from './compound';
import { connectPointToPlot, groundRoute, type RoadPlot } from '../ground-route';
import { connectDestination, createSettlementNetwork, exportedJunctions, seedPassingRoad, seedRegionalTrunk, type SettlementNetwork } from '../street-network';
import { applyCompoundApproaches, applyOutpostApproaches, frontage, streetApproaches, townGate, type OutpostSpur, type PipelineSpur, type StreetMeta } from '../street-approaches';
import { applyCachedTownBeforeWork, cachedHighwayRoute, cloneCachedNet, finalizeCachedTown, lookupTownStreets, saveTownStreets, streetCacheBucket, townStreetKey, type CachedTownStreets, type StreetCacheBucket } from '../street-cache';
import { samplePolyline } from './roads';
import { shareRegionalTrunks } from '../regional-trunks';
import { townFootprintR, townWallR } from '../math';
import { PLOT_RADIUS } from '../layers/profiles/zoom';

export function townPlot(x: number, y: number, maturity: number): RoadPlot {
  const wall = townWallR(maturity);
  return { x, y, gated: wall > 0, r: townFootprintR(maturity) };
}
const districtPlot = (d: District) => ({ x: d.x, y: d.y, r: d.radius });
const town = (c: Compound) => townPlot(c.cx, c.cy, c.maturity);
const campPlot = (c: Camp) => ({ x: c.x, y: c.y, r: campRadius(c.seats.length) });

interface Router {
  direct: (a: RoadPlot, b: RoadPlot, maxCost?: number) => number[][];
  fromPoint: (start: Position, b: RoadPlot, maxCost?: number) => number[][];
}
type Settlements = Pick<World, 'repoRoads' | 'freeNodes' | 'liveMode'> & { compounds: Map<TownId, Compound> };

// Scrubbing through old streets must not evict today's routes. Keep one layout per mode.
type Routes = { solids: string; paths: Map<string, number[][]> };
const liveRoutes = new WeakMap<LayoutCache, Routes>();
const replayRoutes = new WeakMap<LayoutCache, Routes>();
function routeCache(ground: GroundSpace, cache: LayoutCache | null, live: boolean) {
  const lastLayout = live ? liveRoutes : replayRoutes;
  const paths = new Map<string, number[][]>();
  if (!cache) return paths;
  const solids = ground.circles.map(p => [p.x, p.y, p.r].join(',')).join('|');
  const last = lastLayout.get(cache);
  if (last?.solids === solids) return last.paths;
  lastLayout.set(cache, { solids, paths });
  return paths;
}

function pushSegments(segments: number[][], pts: number[][]) {
  for (let i = 1; i < pts.length; i++) segments.push([...pts[i - 1], ...pts[i]]);
}

function makeRouter(ground: GroundSpace, paths: Map<string, number[][]>): Router {
  return {
    direct(a, b, maxCost = Infinity) {
      const key = ['d', a.x, a.y, a.r, a.gated, b.x, b.y, b.r, b.gated].join(',');
      let pts = paths.get(key);
      if (!pts) {
        pts = groundRoute(ground, a, b, undefined, maxCost);
        if (pts.length >= 2 || !Number.isFinite(maxCost)) paths.set(key, pts);
      }
      return pts;
    },
    fromPoint(start, b, maxCost = Infinity) {
      const key = ['p', start.x.toFixed(2), start.y.toFixed(2), b.x, b.y, b.r, b.gated].join(',');
      let pts = paths.get(key);
      if (!pts) {
        pts = connectPointToPlot(ground, start, b, maxCost);
        if (pts.length >= 2 || !Number.isFinite(maxCost)) paths.set(key, pts);
      }
      return pts;
    },
  };
}

function routeDistricts(c: Compound, net: SettlementNetwork, router: Router, meta: StreetMeta, segments: number[][]) {
  const ordered = c.districts.slice().sort((a, b) =>
    Math.hypot(a.x - c.cx, a.y - c.cy) - Math.hypot(b.x - c.cx, b.y - c.cy));
  for (const d of ordered) {
    const res = connectDestination(net, districtPlot(d), {
      allowCourtyard: true, district: d,
      routeDirect: router.direct, routeFromPoint: router.fromPoint,
    });
    d.road = res.pts;
    if (res.branched) meta.branched.add(res.pts);
    pushSegments(segments, res.pts);
  }
}

function routeSites(c: Compound, net: SettlementNetwork, router: Router, meta: StreetMeta, segments: number[][]) {
  for (const s of c.sites) {
    const site = { x: s.x, y: s.y, r: 1.55 };
    const targets = [site, ...c.secondaryScaffolds.filter(sc => sc.k === s.k).map(sc => ({ ...sc, r: 0.58 }))];
    const spurs: { pts: number[][]; branched: boolean }[] = [];
    s.allRoads = targets.map((target, idx) => {
      const res = connectDestination(net, target, {
        addToNetwork: idx === 0,
        routeDirect: router.direct, routeFromPoint: router.fromPoint,
      });
      spurs.push({ pts: res.pts, branched: res.branched });
      pushSegments(segments, res.pts);
      return res.fullPts;
    });
    meta.siteSpurs.set(s, spurs);
    if (s.camp) {
      s.camp.road = router.direct(site, campPlot(s.camp));
      pushSegments(segments, s.camp.road);
    }
  }
}

function routePipeline(c: Compound, net: SettlementNetwork, router: Router, meta: StreetMeta, segments: number[][]) {
  const p = c.pipeline;
  const routes: NonNullable<Compound['pipelineRoutes']> = [];
  const spurs: PipelineSpur[] = [];
  const connectNode = (kind: PipelineSpur['kind'], plot: RoadPlot, reverseCourier: boolean) => {
    const res = connectDestination(net, plot, {
      addToNetwork: true, routeDirect: router.direct, routeFromPoint: router.fromPoint,
    });
    if (res.pts.length < 2) return;
    routes.push({ kind, pts: reverseCourier ? res.fullPts.slice().reverse() : res.fullPts });
    spurs.push({ kind, pts: res.pts, branched: res.branched });
    pushSegments(segments, res.pts);
  };
  if (p?.backlogDepot) connectNode('backlog', { x: p.backlogDepot.x, y: p.backlogDepot.y, r: 1.65 }, true);
  if (p?.prYard) connectNode('pr', { x: p.prYard.x, y: p.prYard.y, r: 1.85 }, false);
  if (p?.mergeGate) {
    const gate = { x: p.mergeGate.x, y: p.mergeGate.y, r: 1.55 };
    connectNode('gate', gate, true);
    if (p.prYard) {
      const link = router.direct({ x: p.prYard.x, y: p.prYard.y, r: 1.85 }, gate);
      if (link.length >= 2) routes.push({ kind: 'merge', pts: link });
    }
  }
  c.pipelineRoutes = routes;
  c.pipelineRoads = spurs.map(s => s.pts);
  meta.pipelineSpurs.set(c, spurs);
}

type Outpost = { plot: RoadPlot; stop: RoadPlot; factory?: NonNullable<Compound['profiles']>[number] };
function stationOutposts(c: Compound): Outpost[] {
  const posts: Outpost[] = c.stations.map(({ x, y }) => ({ plot: { x, y, r: 1.65 }, stop: { x, y, r: 0.6 } }));
  for (const factory of c.profiles ?? []) {
    if (factory.central) continue;
    const { x, y } = factory;
    posts.push({ factory, plot: { x, y, r: PLOT_RADIUS }, stop: { x, y, r: 1.55 } });
  }
  return posts;
}
const runOutposts = (c: Compound): Outpost[] => c.expeditionCamps.map(e => ({ plot: { x: e.x, y: e.y, r: 1.55 }, stop: { x: e.x, y: e.y, r: 0.45 } }));

/** What laying one town's streets works with. */
interface Laying { net: SettlementNetwork; router: Router; meta: StreetMeta; segments: number[][] }

/** Each outpost outside the town gets a track off the nearest street, nearest first. */
function routeOutposts(c: Compound, outposts: Outpost[], { net, router, meta, segments }: Laying) {
  const spurs: OutpostSpur[] = meta.outpostSpurs.get(c) ?? [];
  outposts.sort((a, b) => Math.hypot(a.plot.x - c.cx, a.plot.y - c.cy) - Math.hypot(b.plot.x - c.cx, b.plot.y - c.cy));
  for (const { plot, stop, factory } of outposts) {
    const res = connectDestination(net, plot, { addToNetwork: true, routeDirect: router.direct, routeFromPoint: router.fromPoint });
    if (res.pts.length < 2) continue;
    spurs.push({ pts: res.pts, branched: res.branched, stop });
    if (factory) factory.approach = [...res.fullPts, frontage(res.pts.at(-1)!, [stop])];
    pushSegments(segments, res.pts);
  }
  meta.outpostSpurs.set(c, spurs);
  c.junctions = exportedJunctions(net);
}

/** The town's own highways become its trunks. Every other one nearby is a road its streets meet but do not grow from. */
function seedHighways(net: SettlementNetwork, c: Compound, repoRoads: World['repoRoads']) {
  for (const road of repoRoads) {
    if (!road.onGround) continue;
    const onStone = road.kind === 'submodule' || road.grade >= 2;
    // A highway that joins another on its way into town is no trunk of its own here, but its streets still meet it.
    if (road.fromComp === c && !road.joins?.from) seedRegionalTrunk(net, road.pts, false, road.grade, onStone);
    else if (road.toComp === c && !road.joins?.to) seedRegionalTrunk(net, road.pts, true, road.grade, onStone);
    else seedPassingRoad(net, road.ownPts ?? road.pts, road.grade, onStone);
  }
}

function localStreets(
  c: Compound,
  ground: GroundSpace,
  repoRoads: World['repoRoads'],
  router: Router,
  meta: StreetMeta,
) {
  const segments: number[][] = [];
  const center = town(c);
  const net = createSettlementNetwork(ground, center, Math.max(c.outerR + 8, 22), pt => townGate(c, pt));
  seedHighways(net, c, repoRoads);
  routeDistricts(c, net, router, meta, segments);
  if (c.camp) {
    const res = connectDestination(net, campPlot(c.camp), {
      addToNetwork: false, routeDirect: router.direct, routeFromPoint: router.fromPoint,
    });
    c.camp.road = res.pts;
    if (res.branched) meta.branched.add(res.pts);
    pushSegments(segments, res.pts);
  }
  routePipeline(c, net, router, meta, segments);
  routeOutposts(c, stationOutposts(c), { net, router, meta, segments });
  routeSites(c, net, router, meta, segments);
  return { segments, net };
}

function routeHighway(ground: GroundSpace, road: World['repoRoads'][number], router: Router, bucket: StreetCacheBucket | null) {
  const a = town(road.fromComp), b = town(road.toComp);
  if (!bucket) return router.direct(a, b);
  const key = [
    a.x, a.y, a.r, a.gated, b.x, b.y, b.r, b.gated,
    ground.localSignature((a.x + b.x) * 0.5, (a.y + b.y) * 0.5, Math.hypot(b.x - a.x, b.y - a.y) * 0.5 + 8),
  ].join('|');
  return cachedHighwayRoute(bucket, key, () => router.direct(a, b));
}

/** Route every highway between town gates, then fold the ones that converge into shared trunks. */
function layHighways(ground: GroundSpace, roads: World['repoRoads'], router: Router, bucket: StreetCacheBucket | null, segments: number[][]) {
  for (const road of roads) {
    if (!road.onGround) continue;
    const pts = routeHighway(ground, road, router, bucket);
    if (pts.length < 2) { road.onGround = false; continue; }
    road.pts = pts;
  }
  shareRegionalTrunks(roads);
  for (const road of roads) {
    if (!road.onGround) continue;
    road.mid = samplePolyline(road.pts, 0.5);
    pushSegments(segments, road.ownPts ?? road.pts);
  }
}

interface PendingTownCapture {
  c: Compound;
  key: string;
  rawRoads: number[][][];
  local: { segments: number[][]; net: SettlementNetwork };
}

function finalizeCachedTowns(
  cachedHits: Map<Compound, CachedTownStreets>,
  ctx: { ground: GroundSpace; router: Router; meta: StreetMeta; segments: number[][]; skipped: Set<Compound> },
) {
  for (const [c, hit] of cachedHits) {
    finalizeCachedTown(c, hit);
    ctx.skipped.add(c);
    if (!c.expeditionCamps.length) continue;
    const net = cloneCachedNet(hit, ctx.ground);
    ctx.meta.outpostSpurs.set(c, hit.outpostSpurs.slice());
    routeOutposts(c, runOutposts(c), { net, router: ctx.router, meta: ctx.meta, segments: ctx.segments });
    applyOutpostApproaches(c, ctx.meta);
  }
}

function captureBuiltTowns(pending: PendingTownCapture[], bucket: StreetCacheBucket | null, meta: StreetMeta, skipped: Set<Compound>) {
  if (!bucket) return;
  for (const item of pending) {
    if (item.c.expeditionCamps.length) continue;
    const baseOutposts = (meta.outpostSpurs.get(item.c) ?? []).slice();
    applyCompoundApproaches(item.c, meta);
    saveTownStreets(bucket, item.key, item.c, item.rawRoads, { ...item.local, outpostSpurs: baseOutposts });
    skipped.add(item.c);
  }
}

function routeFreeNodeStreets(freeNodes: World['freeNodes'], router: Router, segments: number[][]) {
  for (const n of freeNodes) {
    const origin = n.exps[0];
    if (!origin) continue;
    for (const d of n.districts) {
      d.road = router.direct({ ...origin, r: 1.4 }, districtPlot(d));
      pushSegments(segments, d.road);
    }
  }
}

/**
 * Lay every street, then hand the finished street map to `placeWork`, which puts down what comes and goes (agents,
 * runs) clear of it; only the tracks out to those runs are laid after it, so no other street moves for them.
 */
export function layStreets(ground: GroundSpace, world: Settlements, cache: LayoutCache | null, placeWork?: (streets: number[][]) => void) {
  const paths = routeCache(ground, cache, world.liveMode);
  const bucket = streetCacheBucket(cache, world.liveMode);
  const router = makeRouter(ground, paths);
  const segments: number[][] = [];
  layHighways(ground, world.repoRoads, router, bucket, segments);
  const meta: StreetMeta = {
    branched: new Set(),
    siteSpurs: new WeakMap<Site, { pts: number[][]; branched: boolean }[]>(),
    pipelineSpurs: new WeakMap<Compound, PipelineSpur[]>(),
    outpostSpurs: new WeakMap<Compound, OutpostSpur[]>(),
  };
  const nets = new Map<Compound, SettlementNetwork>();
  const cachedHits = new Map<Compound, CachedTownStreets>();
  const pendingCapture: PendingTownCapture[] = [];
  for (const c of world.compounds.values()) {
    const key = bucket ? townStreetKey(c, ground, world.repoRoads) : '';
    const hit = bucket ? lookupTownStreets(bucket, key) : undefined;
    if (hit) { applyCachedTownBeforeWork(c, hit, segments); cachedHits.set(c, hit); continue; }
    const local = localStreets(c, ground, world.repoRoads, router, meta);
    nets.set(c, local.net);
    for (let i = 0; i < local.segments.length; i++) segments.push(local.segments[i]);
    if (bucket) pendingCapture.push({ c, key, rawRoads: c.districts.map(d => d.road), local });
  }
  routeFreeNodeStreets(world.freeNodes, router, segments);
  placeWork?.(segments);
  const skipped = new Set<Compound>();
  finalizeCachedTowns(cachedHits, { ground, router, meta, segments, skipped });
  captureBuiltTowns(pendingCapture, bucket, meta, skipped);
  for (const [c, net] of nets) if (c.expeditionCamps.length) routeOutposts(c, runOutposts(c), { net, router, meta, segments });
  streetApproaches(world.compounds, world.repoRoads, world.freeNodes, meta, skipped);
  return segments;
}
