/** Flat, semantic positions for comparing layouts without a renderer. */
import type { Camp, Position } from './layout/types.js';
import type { Compound, World } from './world-types.js';
import { siteBuilders } from './site-builders.js';

/** Ground owners precede passing work in layout/world. Tracks to passing work are passing too. */
export const positionLifetime = {
  town: 'lasting', folder: 'lasting', station: 'lasting', socket: 'lasting',
  tower: 'lasting', coast: 'lasting', tree: 'lasting', street: 'lasting',
  site: 'passing', camp: 'passing', cart: 'passing', bench: 'passing', agent: 'passing',
  'work-street': 'passing', marker: 'passing',
} as const;
export type PositionKind = keyof typeof positionLifetime;
export interface WorldPosition extends Position { id: string; kind: PositionKind }

// JSON tuples escape arbitrary repository/folder names without delimiter collisions.
const identity = (towns: string[], kind: PositionKind, keys: string[]) => JSON.stringify([towns, kind, ...keys]);
export const positionTowns = (position: WorldPosition): string[] => JSON.parse(position.id)[0];
type Add = (kind: PositionKind, keys: string[], p: Position) => void;

/** Semantic distances along a route survive insertion/removal of routing vertices. */
function street(add: Add, key: string[], pts: number[][], kind: 'street' | 'work-street' = 'street') {
  if (!pts.length) return;
  for (const fraction of [0, 0.25, 0.5, 0.75, 1]) {
    const [x, y] = alongStreet(pts, fraction);
    add(kind, [...key, `${fraction * 100}%`], { x, y });
  }
}

function alongStreet(pts: number[][], fraction: number) {
  const lengths = pts.slice(1).map((p, i) => Math.hypot(p[0] - pts[i][0], p[1] - pts[i][1]));
  let remaining = lengths.reduce((sum, length) => sum + length, 0) * fraction;
  for (let i = 0; i < lengths.length; i++) {
    const length = lengths[i];
    if (remaining <= length && length > 0) {
      const t = remaining / length;
      return [pts[i][0] + (pts[i + 1][0] - pts[i][0]) * t, pts[i][1] + (pts[i + 1][1] - pts[i][1]) * t];
    }
    remaining -= length;
  }
  return pts.at(-1)!;
}

function camp(add: Add, key: string[], c: Camp | null) {
  if (!c) return;
  add('camp', key, c);
  street(add, ['camp', ...key], c.renderRoad ?? c.road, 'work-street');
  for (const seat of c.seats) add('agent', ['crew', seat.l.lane, seat.m.step], seat);
}

function buildings(add: Add, c: Compound) {
  add('town', [], { x: c.cx, y: c.cy });
  for (const d of c.districts) {
    add('folder', [d.name], d);
    street(add, ['folder', d.name], d.renderRoad ?? d.road);
  }
  for (const s of c.stations) add('station', [s.group.name], s);
  const p = c.pipeline;
  for (const key of ['backlogDepot', 'prYard', 'mergeGate', 'releaseBeacon', 'scrapyard'] as const) {
    if (p?.[key]) add('socket', [key], p[key]);
  }
  for (const route of c.pipelineRoutes ?? []) street(add, ['pipeline', route.kind], route.pts);
}

function sites(add: Add, c: Compound) {
  for (const s of c.sites) {
    const key = [s.l.lane, s.l.run ?? ''];
    add('site', key, s);
    for (const a of siteBuilders(s)) add('agent', ['crew', s.l.lane, a.member.step], a);
    camp(add, ['site', ...key], s.camp);
    const targets = ['primary', ...c.secondaryScaffolds.filter(sc => sc.k === s.k).map(sc => sc.district.name)];
    s.allRoads.forEach((road, i) => street(add, ['site', ...key, targets[i]], road, 'work-street'));
  }
}

function work(add: Add, c: Compound) {
  camp(add, ['town'], c.camp);
  sites(add, c);
  for (const cart of c.carts) add('cart', [String(cart.id ?? cart.number ?? cart.link ?? cart.title)], cart);
  for (const exp of c.expeditionCamps) add('site', ['expedition', exp.e.run], exp);
  for (const agent of [...c.extWorking, ...c.extBench?.seats ?? []]) add('agent', ['external', agent.a.id], agent);
  if (c.extBench) add('bench', [], c.extBench);
  outpostStreets(add, c);
}

function outpostStreets(add: Add, c: Compound) {
  const targets = [
    ...c.stations.map(s => ({ ...s, key: ['station', s.group.name], kind: 'street' as const })),
    ...(c.profiles ?? []).map(p => ({ x: p.x, y: p.y, key: ['profile', p.key], kind: 'street' as const })),
    ...c.expeditionCamps.map(e => ({ ...e, key: ['expedition', e.e.run], kind: 'work-street' as const })),
  ];
  for (const pts of c.outpostRoads ?? []) {
    const end = pts.at(-1);
    if (!end) continue;
    const target = targets.reduce<typeof targets[number] | undefined>((best, t) =>
      !best || Math.hypot(t.x - end[0], t.y - end[1]) < Math.hypot(best.x - end[0], best.y - end[1]) ? t : best, undefined);
    if (target) street(add, target.key, pts, target.kind);
  }
}

type InTowns = (towns: string[]) => Add;

function towers(world: World, inTowns: InTowns) {
  for (const m of world.metas) {
    if (!m.visible) continue;
    const add = inTowns([m.townId]);
    add('tower', [], m);
    for (const seat of m.metaSeats) add('agent', ['crew', seat.l.lane, seat.m.step], seat);
    for (const a of m.activeCrew) add('agent', ['crew', m.pf.lanes?.[0]?.lane ?? '', a.m.step], a);
  }
}

function freeNodes(world: World, inTowns: InTowns) {
  for (const n of world.freeNodes) {
    const add = inTowns([`free:${n.repo.name}`]);
    for (const d of n.districts) {
      add('folder', [d.name], d);
      street(add, ['folder', d.name], d.road);
    }
    for (const e of n.exps) add('site', ['expedition', e.e.run], e);
  }
}

function geography(world: World, inTowns: InTowns) {
  for (const lobe of world.coast?.lobes ?? []) {
    const add = inTowns(lobe.sources ?? []);
    const key = lobe.sources?.length ? [] : [`${lobe.x},${lobe.y}`];
    add('coast', [...key, 'center'], lobe);
    // Extents expose a changing radius even when its centre stands still.
    add('coast', [...key, 'east'], { x: lobe.x + lobe.r, y: lobe.y });
    add('coast', [...key, 'north'], { x: lobe.x, y: lobe.y + lobe.r });
  }
  for (const tree of world.trees) {
    const [x, y] = tree;
    inTowns(tree.town ? [tree.town] : [])('tree', [tree.seedId ?? `${x},${y}`], { x, y });
  }
}

/** No list offsets are identities. Woodland seeds survive movement and temporary clearing. */
export function worldPositions(world: World): WorldPosition[] {
  const positions = new Map<string, WorldPosition>();
  const inTowns: InTowns = towns => (kind, keys, p) => {
    const id = identity(towns, kind, keys);
    positions.set(id, { id, kind, x: p.x, y: p.y });
  };
  for (const c of world.compounds) {
    const add = inTowns([c.townId]);
    buildings(add, c);
    work(add, c);
  }
  for (const m of world.markers || []) {
    const c = world.compounds.find(c => c.townId === m.townId);
    if (c) inTowns([c.townId])('marker', [m.marker.id], m);
  }
  towers(world, inTowns);
  freeNodes(world, inTowns);
  geography(world, inTowns);
  for (const r of world.repoRoads) {
    const towns = [r.fromComp.townId, r.toComp.townId];
    street(inTowns(towns), ['highway', r.id], r.renderPts ?? r.pts);
  }
  return [...positions.values()].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}
