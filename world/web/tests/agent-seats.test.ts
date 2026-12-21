import assert from 'node:assert/strict';
import test from 'node:test';
import { takeSeats, type SeatMemory } from '../src/agent-seats';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import type { ExternalAgent, Factory } from '../src/factory-types';
import { testState } from './state-fixture';

const agent = (id: string, startedMs: number, extra: Partial<ExternalAgent> = {}) =>
  ({ id, title: id, attachedTo: 'mill', folder: 'src', state: 'working', harness: 'codex', startedMs, ...extra }) as ExternalAgent;

test('an agent keeps its seat while others come and go, and a newcomer takes the first free one', () => {
  const memory: SeatMemory = new Map();
  const order = [0, 1, 2, 3];
  const [a, b, c] = [agent('a', 1), agent('b', 2), agent('c', 3)];
  assert.deepEqual([...takeSeats([c, a, b], 'mill:src', memory, order)], [['a', 0], ['b', 1], ['c', 2]], 'earliest started first');
  assert.deepEqual([...takeSeats([b, c], 'mill:src', memory, order)], [['b', 1], ['c', 2]], 'nobody moves up when the first leaves');
  assert.deepEqual([...takeSeats([b, c, agent('d', 4)], 'mill:src', memory, order)], [['b', 1], ['c', 2], ['d', 0]]);
  assert.deepEqual([...takeSeats([a, b], 'mill:docs', memory, order)], [['a', 0], ['b', 1]], 'a seat is kept only in its own place');
  assert.deepEqual([...takeSeats([b, c, agent('d', 4)], 'mill:src', memory, order)], [['b', 1], ['c', 2], ['d', 0]], 'and is there again on coming back');
  assert.deepEqual([...takeSeats([a, b, c], 'bench', new Map(), [2])], [['a', 2]], 'without a free seat an agent gets none');
});

const child = (path: string, loc: number) => ({ name: path.split('/').pop()!, path, loc, files: loc / 400 });

function town(agents: ExternalAgent[], memory = createLayoutCache(), runs: unknown[] = []) {
  const state = testState();
  const when = '2026-12-08T10:00:00Z';
  const folders = ['src', 'tests', 'docs'].map(name => ({ name, loc: 200000, files: 340 }));
  folders[0] = { ...folders[0], children: [child('src/engine', 90000), child('src/web', 70000), child('src/cli', 40000)] } as never;
  state.factories = ['mill', 'depot'].map(factory => ({ factory, repoRoot: '/' + factory, kind: 'repo', folders, settlement: { totalCommits: 100, totalLoc: 600000, lastAt: when } }));
  state.relations = [{ from: 'mill', to: 'depot' }];
  state.externalAgents = agents;
  state.expeditions = runs as never;
  return buildWorld(state, memory, Date.parse(when));
}

test('agents coming and going move neither the other agents nor the streets', () => {
  const cache = createLayoutCache();
  const crowd = [agent('a', 1), agent('b', 2), agent('c', 3, { folder: 'docs' }), agent('d', 4, { state: 'idle' }), agent('e', 5, { state: 'idle' })];
  const where = (world: ReturnType<typeof town>) => {
    const mill = world.compounds.find(c => c.f.factory === 'mill')!;
    return new Map([...mill.extWorking, ...(mill.extBench?.seats || [])].map(p => [p.a.id, [p.x, p.y]]));
  };
  const streets = (world: ReturnType<typeof town>) => JSON.stringify([world.repoRoads.map(r => r.pts), world.compounds.map(c => c.districts.map(d => d.road))]);
  const all = town(crowd, cache);
  const fewer = town([crowd[1], crowd[2], crowd[4]], cache);
  for (const [id, at] of where(fewer)) assert.deepEqual(at, where(all).get(id), `${id} stays where it was`);
  assert.equal(streets(fewer), streets(all), 'streets do not bend round agents');
  assert.equal(streets(town([], createLayoutCache())), streets(all));
});

test('a zeroshot run coming and going moves neither the streets, the camp, the agents nor the coast, and gets its own track', () => {
  const crowd = [agent('a', 1), agent('b', 2, { state: 'idle' })];
  const run = { run: 'run-1', repo: 'mill', attachedTo: 'mill', folder: 'src', state: 'running', started: '2026-12-08T09:50:00Z' };
  const quiet = town(crowd, createLayoutCache());
  const busy = town(crowd, createLayoutCache(), [run]);
  const mill = (w: ReturnType<typeof town>) => w.compounds.find(c => c.f.factory === 'mill')!;
  assert.equal(mill(busy).exps.length, 1, 'the run is in town');
  const fixed = (w: ReturnType<typeof town>) => JSON.stringify({
    roads: w.repoRoads.map(r => r.pts), districts: mill(w).districts.map(d => d.road), camp: [mill(w).camp?.x, mill(w).camp?.y, mill(w).camp?.road],
    agents: [...mill(w).extWorking, ...(mill(w).extBench?.seats || [])].map(p => [p.a.id, p.x, p.y]),
    coast: w.coast?.lobes,
  });
  assert.equal(fixed(busy), fixed(quiet));
  const [camp] = mill(busy).exps;
  const track = (w: ReturnType<typeof town>) => w.compounds.flatMap(c => c.junctions ?? []).length;
  assert.ok(track(busy) >= track(quiet), 'its track joins the streets');
  for (const d of mill(busy).districts) for (const p of d.road) assert.ok(Math.hypot(p[0] - camp.x, p[1] - camp.y) > 1.5, 'no street runs through the run');
});

test('a working agent stands at the wall of the building it works on, nearer it than any other, and an agent of no known folder at the square', () => {
  const crowd = [
    ...['engine', 'web', 'cli'].flatMap((m, i) => [0, 1, 2].map(k => agent(`${m}${k}`, i * 3 + k, { file: `src/${m}/f${k}.ts` }))),
    agent('docs', 20, { folder: 'docs', file: 'docs/guide.md' }), agent('lost', 21, { folder: 'target' }), agent('none', 22, { folder: undefined }),
  ];
  const mill = town(crowd).compounds.find(c => c.f.factory === 'mill')!;
  const wall = (p: { x: number; y: number }, b: { x: number; y: number; rx: number; ry: number }) =>
    Math.hypot(Math.max(Math.abs(p.x - b.x) - b.rx, 0), Math.max(Math.abs(p.y - b.y) - b.ry, 0));
  const buildings = mill.districts.flatMap(d => d.subs);
  assert.equal(mill.extWorking.length, crowd.length);
  for (const p of mill.extWorking) {
    if (['lost', 'none'].includes(p.a.id)) {
      assert.equal(p.district, null, `${p.a.id} has no building of its own`);
      assert.deepEqual(p.at, { x: mill.cx, y: mill.cy }, `${p.a.id} faces the square`);
      continue;
    }
    const own = p.district!.subs.find(b => b.x === p.at!.x && b.y === p.at!.y)!;
    const expected = p.a.id === 'docs' ? 'docs' : `src/${p.a.id.slice(0, -1)}`;
    assert.equal(own.module?.path ?? p.district!.name, expected, `${p.a.id} works on its own building`);
    assert.ok(wall(p, own) < 0.6, `${p.a.id} stands at the wall, ${wall(p, own).toFixed(2)} away`);
    for (const b of buildings) assert.ok(wall(p, own) <= wall(p, b) + 0.05, `${p.a.id} is nearer its own building than any other`);
  }
});

const LANES_AT = '2026-12-08T10:00:00Z';
const LANE_FOLDERS = ['src', 'tests', 'docs', 'web', 'ops', 'tools'];

/** A town whose lanes are all at work, or all idle with their crews in camp. */
function laneTown(running: boolean) {
  const state = testState();
  const lanes = LANE_FOLDERS.map((folder, i) => ({
    lane: `lane-${i}`, run: `run-${i}`, state: running ? 'running' : 'idle', diff: { folders: [folder] },
    crew: [{ step: 'build', active: running }, { step: 'review', active: false }],
  }));
  const mill = {
    factory: 'mill', repoRoot: '/mill', kind: 'repo', lanes,
    folders: LANE_FOLDERS.map(name => ({ name, loc: 90000, files: 200 })),
    settlement: { totalCommits: 400, totalLoc: 540000, lastAt: LANES_AT },
    operations: { workflows: ['ci', 'deploy', 'nightly', 'release', 'lint', 'docs', 'audit', 'bench'].map(name => ({ name, state: 'idle', jobs: [] })) },
    pipeline: { state: 'ready', backlog: { total: 12, items: [{ number: 1, title: 'Fix it', priority: 'p1', priorityRank: 1 }] } },
    waiting: Array.from({ length: running ? 2 : 7 }, (_, n) => ({ number: 10 + n, title: `Issue ${n}` })),
  };
  const overseer = { factory: 'overseer', repoRoot: '/overseer', targets: ['mill'], lanes: [{ lane: 'watch', run: 'w', state: running ? 'running' : 'idle', crew: [{ step: 'watch', active: running }] }] };
  state.factories = [mill, overseer] as unknown as Factory[];
  return buildWorld(state, createLayoutCache(), Date.parse(LANES_AT));
}

test('work coming and going moves none of what lasts: stations, the pipeline, meta towers, the coast', () => {
  const [busy, quiet] = [laneTown(true), laneTown(false)];
  const lasting = (w: ReturnType<typeof laneTown>) => {
    const mill = w.compounds.find(c => c.f.factory === 'mill')!;
    return {
      folders: mill.districts.map(d => [d.name, d.x, d.y]),
      stations: mill.stations.map(s => [s.group.name, s.x, s.y]),
      depot: [mill.pipeline?.backlogDepot?.x, mill.pipeline?.backlogDepot?.y],
      tower: w.metas.map(m => [m.f.factory, m.x, m.y]),
      coast: w.coast?.lobes,
    };
  };
  const [b, q] = [busy.compounds[0], quiet.compounds[0]];
  assert.ok(b.sites.length >= 4 && !b.camp && q.camp && !q.sites.length, 'the busy town builds, the quiet one camps');
  assert.ok((q.carts?.length ?? 0) > (b.carts?.length ?? 0), 'and has more waiting');
  assert.deepEqual(lasting(busy), lasting(quiet));
});
