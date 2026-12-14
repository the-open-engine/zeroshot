/** Per-town street layout cache so unchanged towns skip street routing and approach recomputation across frames. */
import type { GroundSpace } from './ground-space';
import type { Compound, LayoutCache, World } from './world-types';
import type { RoadJunction, SettlementNetwork } from './street-network';
import type { OutpostSpur } from './street-approaches';

export interface CachedDistrictStreet {
  rawRoad: number[][];
  finalRoad: number[][];
  renderRoad?: number[][];
  roadGrade: number;
}

export interface CachedSiteStreet {
  allRoads: number[][][];
  renderRoads?: number[][][];
  campRoad?: number[][];
  campRenderRoad?: number[][];
}

export interface CachedTownStreets {
  districts: CachedDistrictStreet[];
  junctions: RoadJunction[] | undefined;
  camp: { road: number[][]; renderRoad?: number[][] } | null;
  pipelineRoutes: Compound['pipelineRoutes'];
  pipelineRoads: Compound['pipelineRoads'];
  outpostRoads: Compound['outpostRoads'];
  profileApproaches: (number[][] | undefined)[];
  sites: CachedSiteStreet[];
  segments: number[][];
  net: SettlementNetwork;
  outpostSpurs: OutpostSpur[];
}

export interface StreetCacheBucket {
  towns: Map<string, CachedTownStreets>;
  highways: Map<string, number[][]>;
}

const MAX_TOWN_ENTRIES = 96;
const MAX_HIGHWAY_ENTRIES = 256;
const liveBuckets = new WeakMap<LayoutCache, StreetCacheBucket>();
const replayBuckets = new WeakMap<LayoutCache, StreetCacheBucket>();

export function streetCacheBucket(cache: LayoutCache | null, live: boolean): StreetCacheBucket | null {
  if (!cache) return null;
  const store = live ? liveBuckets : replayBuckets;
  let bucket = store.get(cache);
  if (!bucket) {
    bucket = { towns: new Map(), highways: new Map() };
    store.set(cache, bucket);
  }
  return bucket;
}

function lruGet<V>(map: Map<string, V>, key: string): V | undefined {
  const hit = map.get(key);
  if (hit !== undefined) {
    map.delete(key);
    map.set(key, hit);
  }
  return hit;
}

function lruSet<V>(map: Map<string, V>, key: string, value: V, limit: number) {
  if (map.has(key)) map.delete(key);
  map.set(key, value);
  if (map.size > limit) map.delete(map.keys().next().value!);
}

export function cachedHighwayRoute(bucket: StreetCacheBucket, key: string, compute: () => number[][]) {
  const hit = lruGet(bucket.highways, key);
  if (hit) return hit;
  const pts = compute();
  lruSet(bucket.highways, key, pts, MAX_HIGHWAY_ENTRIES);
  return pts;
}

export function lookupTownStreets(bucket: StreetCacheBucket, key: string) {
  return lruGet(bucket.towns, key);
}

export function saveTownStreets(
  bucket: StreetCacheBucket,
  key: string,
  c: Compound,
  rawDistrictRoads: number[][][],
  local: { segments: number[][]; net: SettlementNetwork; outpostSpurs: OutpostSpur[] },
) {
  lruSet(bucket.towns, key, captureTownEntry(c, rawDistrictRoads, local, local.outpostSpurs), MAX_TOWN_ENTRIES);
}

function polylineKey(pts: number[][]) {
  let out = String(pts.length);
  for (let i = 0; i < pts.length; i++) out += `,${pts[i][0].toFixed(2)},${pts[i][1].toFixed(2)}`;
  return out;
}

function pointsNearTown(pts: number[][], cx: number, cy: number, reach: number) {
  for (let k = 0; k < pts.length; k++) {
    if (Math.abs(pts[k][0] - cx) <= reach && Math.abs(pts[k][1] - cy) <= reach) return true;
  }
  return false;
}

function highwayRole(r: World['repoRoads'][number], c: Compound) {
  if (r.fromComp === c && !r.joins?.from) return 'f';
  return r.toComp === c && !r.joins?.to ? 't' : 'p';
}

function highwayKeyForTown(c: Compound, repoRoads: World['repoRoads'], maxR: number) {
  const parts: string[] = [];
  for (let i = 0; i < repoRoads.length; i++) {
    const r = repoRoads[i];
    if (!r.onGround) continue;
    const role = highwayRole(r, c);
    const pts = role === 'p' ? (r.ownPts ?? r.pts) : r.pts;
    if (role === 'p' && !pointsNearTown(pts, c.cx, c.cy, maxR + 6)) continue;
    parts.push(`${role}:${r.grade}:${r.kind}:${polylineKey(pts)}`);
  }
  return parts.join(';');
}

const subsKeyCache = new WeakMap<Compound['districts'][number]['subs'], string>();
function subsKey(subs: Compound['districts'][number]['subs']) {
  let key = subsKeyCache.get(subs);
  if (key === undefined) {
    key = '';
    for (let j = 0; j < subs.length; j++) {
      const s = subs[j];
      key += `${s.x},${s.y},${s.rx},${s.ry};`;
    }
    subsKeyCache.set(subs, key);
  }
  return key;
}

function districtsKey(c: Compound) {
  let out = '';
  for (let i = 0; i < c.districts.length; i++) {
    const d = c.districts[i];
    out += `${d.x},${d.y},${d.radius},${d.roadGrade}|${subsKey(d.subs)}/`;
  }
  return out;
}

function extrasKey(c: Compound) {
  const p = c.pipeline;
  const pipe = p ? [
    p.backlogDepot ? `${p.backlogDepot.x},${p.backlogDepot.y}` : '',
    p.prYard ? `${p.prYard.x},${p.prYard.y}` : '',
    p.mergeGate ? `${p.mergeGate.x},${p.mergeGate.y}` : '',
  ].join(':') : '';
  const camp = c.camp ? `${c.camp.x},${c.camp.y},${c.camp.seats.length}` : '';
  const stations = c.stations.map(s => `${s.x},${s.y}`).join(';');
  const profiles = (c.profiles ?? []).map(f => `${f.x},${f.y}`).join(';');
  const sites = c.sites.map(s => `${s.k},${s.x},${s.y},${s.camp ? `${s.camp.x},${s.camp.y},${s.camp.seats.length}` : ''}`).join(';');
  const scaf = c.secondaryScaffolds.map(s => `${s.k},${s.x},${s.y}`).join(';');
  return `${pipe}|${camp}|${stations}|${profiles}|${sites}|${scaf}`;
}

export function townStreetKey(c: Compound, ground: GroundSpace, repoRoads: World['repoRoads']) {
  const maxR = Math.max(c.outerR + 8, 22);
  return [
    c.townId, c.cx, c.cy, c.maturity, maxR,
    ground.localSignature(c.cx, c.cy, maxR + 4),
    highwayKeyForTown(c, repoRoads, maxR),
    districtsKey(c),
    extrasKey(c),
  ].join('#');
}

export function applyCachedTownBeforeWork(c: Compound, entry: CachedTownStreets, segments: number[][]) {
  for (let i = 0; i < c.districts.length; i++) {
    c.districts[i].road = entry.districts[i].rawRoad;
    c.districts[i].roadGrade = entry.districts[i].roadGrade;
  }
  c.junctions = entry.junctions;
  if (c.camp && entry.camp) c.camp.road = entry.camp.road;
  c.pipelineRoutes = entry.pipelineRoutes;
  c.pipelineRoads = entry.pipelineRoads;
  c.outpostRoads = entry.outpostRoads;
  if (c.profiles) {
    for (let i = 0; i < c.profiles.length; i++) c.profiles[i].approach = entry.profileApproaches[i];
  }
  for (let i = 0; i < c.sites.length; i++) {
    c.sites[i].allRoads = entry.sites[i].allRoads;
    if (c.sites[i].camp && entry.sites[i].campRoad) c.sites[i].camp!.road = entry.sites[i].campRoad!;
  }
  for (let i = 0; i < entry.segments.length; i++) segments.push(entry.segments[i]);
}

export function finalizeCachedTown(c: Compound, entry: CachedTownStreets) {
  for (let i = 0; i < c.districts.length; i++) {
    c.districts[i].road = entry.districts[i].finalRoad;
    c.districts[i].renderRoad = entry.districts[i].renderRoad;
  }
  if (c.camp && entry.camp) c.camp.renderRoad = entry.camp.renderRoad;
  for (let i = 0; i < c.sites.length; i++) {
    c.sites[i].renderRoads = entry.sites[i].renderRoads;
    if (c.sites[i].camp && entry.sites[i].campRenderRoad) c.sites[i].camp!.renderRoad = entry.sites[i].campRenderRoad;
  }
}

export function cloneCachedNet(entry: CachedTownStreets, ground: GroundSpace): SettlementNetwork {
  return {
    ...entry.net,
    space: ground,
    roads: entry.net.roads.slice(),
    others: entry.net.others.slice(),
    hubAngles: entry.net.hubAngles.slice(),
    junctions: entry.net.junctions.slice(),
  };
}

function captureTownEntry(
  c: Compound,
  rawDistrictRoads: number[][][],
  local: { segments: number[][]; net: SettlementNetwork },
  outpostSpurs: OutpostSpur[],
): CachedTownStreets {
  return {
    districts: c.districts.map((d, i) => ({
      rawRoad: rawDistrictRoads[i],
      finalRoad: d.road,
      renderRoad: d.renderRoad,
      roadGrade: d.roadGrade,
    })),
    junctions: c.junctions,
    camp: c.camp ? { road: c.camp.road, renderRoad: c.camp.renderRoad } : null,
    pipelineRoutes: c.pipelineRoutes,
    pipelineRoads: c.pipelineRoads,
    outpostRoads: c.outpostRoads,
    profileApproaches: (c.profiles ?? []).map(f => f.approach),
    sites: c.sites.map(s => ({
      allRoads: s.allRoads,
      renderRoads: s.renderRoads,
      campRoad: s.camp?.road,
      campRenderRoad: s.camp?.renderRoad,
    })),
    segments: local.segments,
    net: local.net,
    outpostSpurs: outpostSpurs.slice(),
  };
}
