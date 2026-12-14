import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { HudContext, HudStore } from '../src/hud/hud-store';
import type { Selection } from '../src/world-types';
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { collisionMarkers } from '../src/layers/collisions/model';
import { testState } from './state-fixture';
import { applyStatusPayload } from '../src/snapshot-state';
import { readSnapshot } from '../src/snapshot-contract';
import { buildWorld } from '../src/layout/world';
import { auditWorld } from '../src/world-audit';
import { townIdOf } from '../src/repository-bindings';
import { villageLayouts } from '../src/village-layouts';
import { treeGroups, treeParents, treeGrouping, type LayoutTree } from '../src/village-layouts/tree';
import { clusterTree } from '../src/village-layouts/clusters';
import { baseName } from '../src/village-grouping';
import type { Lot, Ward, VillageTile } from '../src/village-types';
import { prepareVillageFrames } from '../src/village-render';
import { buildCompoundVillageFrame } from '../src/village-model';
import { positionLifetime, worldPositions } from '../src/world-positions';
import { workplaceOf, wallGap } from '../src/agent-workplaces';
import { collectActiveDirLabels, districtSelection } from '../src/village-labels';
import { registerWorldHits } from '../src/world-hits';
import { createHitRegistry } from '../src/hit-testing';
import type { RenderEnv } from '../src/world-types';
import { layoutAgent, layoutWork } from '../src/village-layouts/projection';
import { VillageStore } from '../src/village-store';
import type { WorldTransport } from '../src/types';

const at = (d: number) => Date.parse(`2026-12-0${d}T00:00:00Z`);
const input = () => readSnapshot(JSON.parse(readFileSync(new URL('./fixtures/world-audit.json', import.meta.url), 'utf8')));
const lot = (path: string, importers: number, born = at(1)): Lot => ({ path, importers, at: [0, 0], door: [0, 0], loc: 500, states: [[born, 2], [at(5), 4]] });
const ward = (id: number, path: string, file?: string): Ward => ({ id, path, file, at: [0, 0], r: 5, count: 3, alive: 3, loc: 1500, spans: [[at(1), -1]], hull: [], landmarks: [] });
function fixture(): LayoutTree {
  const root = ward(0, ''), main = ward(1, 'src/main.ts', 'src/main.ts'), nested = ward(2, 'lib/nested.ts', 'lib/nested.ts');
  const late = ward(3, 'tests/late.ts', 'tests/late.ts');
  const tile = (wards: Ward[], lots: Lot[]): VillageTile => ({ wards, lots, streets: [] });
  return { root, version: 'head-dependencies', tiles: new Map([
    [0, tile([main, late], [lot('README.md', 0)])],
    [1, tile([nested], [lot('src/main.ts', 20), lot('ui/view.ts', 0)])],
    [2, tile([], [lot('lib/nested.ts', 3), lot('data/model.ts', 12)])],
    [3, tile([], [lot('tests/late.ts', 4, at(5)), lot('src/older.ts', 0)])],
  ]) };
}
function setup() {
  const state = testState();
  applyStatusPayload(state, input());
  const f = state.factories.find(f => f.factory === 'mill')!;
  f.settlement!.head = 'fixture';
  state.villageTrees = new Map([[townIdOf(f), fixture()]]);
  return { state, id: townIdOf(f) };
}

test('registered layouts build the same snapshot and unavailable towns retain folders', () => {
  const { state, id } = setup();
  const original = buildWorld(state, null, at(7));
  assert.equal(state.villageLayout, 'folders');
  for (const layout of Object.keys(villageLayouts) as (keyof typeof villageLayouts)[]) {
    state.villageLayout = layout;
    const world = buildWorld(state, null, at(7));
    const town = world.compounds.find(c => c.townId === id)!;
    assert.deepEqual(town.districts.map(d => d.name), layout === 'folders' ? ['src', 'docs'] : ['src/main.ts', 'tests/late.ts', 'README.md']);
    assert.deepEqual(world.compounds.find(c => c.f.factory === 'neighbour')?.districts, original.compounds.find(c => c.f.factory === 'neighbour')?.districts);
  }
  state.villageTrees!.clear();
  assert.deepEqual(buildWorld(state, null, at(7)), original);
});

test('cluster own file is main, footprint uses importers, and metrics use file histories', () => {
  const { state, id } = setup(); state.villageLayout = 'dependencies';
  const worldAt = (epoch: number) => buildWorld(state, null, at(7), epoch).compounds.find(c => c.townId === id)!;
  const early = worldAt(at(2)), late = worldAt(at(6));
  assert.ok(!early.districtMap.has('tests/late.ts'), 'children cannot found a cluster before its main file');
  assert.ok(late.districtMap.has('tests/late.ts'));
  const d = late.districtMap.get('src/main.ts')!;
  assert.equal(d.subs[0].module?.path, 'src/main.ts');
  assert.equal(d.subs[0].isMain, true);
  assert.equal(d.subs[0].arch, 'foundry');
  assert.equal(d.subs.find(b => b.module?.path === 'ui/view.ts')!.arch, 'atelier');
  const view = d.subs.find(b => b.module?.path === 'ui/view.ts')!;
  assert.ok(d.subs[0].rx > view.rx);
  // Its cluster holds about 2k lines, so only its 20 importers can raise a second storey.
  assert.ok(d.subs[0].stories >= 2 && d.subs[0].tall > view.tall, 'a file many modules import rises above its leaves');
  assert.equal(early.districtMap.get(d.name)!.filesAtT, 4);
  assert.ok(early.districtMap.get(d.name)!.locAtT < d.locAtT);
  const layoutView = late.f.layoutView!;
  const frame = buildCompoundVillageFrame(late, { ...layoutView, opacity: () => 1 }, { x0: -1e6, y0: -1e6, x1: 1e6, y1: 1e6 }, { ...state.cam, scale: 100 }, true);
  assert.ok(frame.nodes.some(n => n.path === 'data/model.ts'), 'nested cluster opens to its owned file');
  assert.ok(frame.nodes.some(n => n.path === 'src/main.ts'), 'main file is available inside its cluster');
});

test('working file crosses folder boundaries, cluster hits and labels carry the actual ward', () => {
  const { state, id } = setup(); state.villageLayout = 'dependencies';
  state.externalAgents = [{ id: 'live', title: 'Live worker', state: 'working', attachedTo: 'mill', repoRoot: '/mill', folder: 'ui', file: 'ui/view.ts' }];
  const world = buildWorld(state, null, at(7), null); state.world = world;
  const comp = world.compounds.find(c => c.townId === id)!;
  const a = layoutAgent({ id: 'worker', title: 'worker', folder: 'ui', file: 'ui/view.ts', state: 'working' }, comp.f, null);
  const square = { key: 'square', x: comp.cx, y: comp.cy, rx: 1, ry: 1, pad: 0, district: null, own: false };
  const place = workplaceOf(a, comp.districtMap, square);
  const sub = comp.districtMap.get('src/main.ts')!.subs.find(b => b.module?.path === 'ui/view.ts')!;
  assert.equal(place.x, sub.x); assert.equal(place.y, sub.y);
  assert.deepEqual(comp.extWorking.find(p => p.a.id === 'live')?.at, { x: sub.x, y: sub.y });
  const historical = layoutAgent({ ...a, file: 'tests/late.ts', workPath: 'src', fileTrail: [[at(1), 'data/model.ts']] }, comp.f, at(2));
  assert.equal(historical.folder, 'src/main.ts'); assert.equal(historical.workPath, 'data/model.ts');
  const pf = layoutWork({ ...comp.f, lanes: [{ lane: '1', state: 'running', diff: { folders: ['ui'], topFiles: [{ path: 'ui/view.ts', added: 8, deleted: 2 }] } }] });
  assert.deepEqual(pf.lanes?.[0].diff?.folders, ['src/main.ts']);
  const hits = createHitRegistry();
  registerWorldHits({ state, cam: { ...state.cam, scale: 1 }, hits, nowMs: at(7) } as RenderEnv, world, 0);
  const hit = hits.points.find(h => h.kind === 'ward' && h.wardPath === 'src/main.ts');
  assert.equal(hit?.wardObj?.file, 'src/main.ts');
  assert.equal(districtSelection(id, comp.districtMap.get('src/main.ts')!).wardObj?.id, hit?.wardId);
  assert.equal(districtSelection(id, comp.districtMap.get('README.md')!).kind, 'file');
  assert.ok(hits.points.some(h => h.kind === 'file' && h.filePath === 'ui/view.ts'));
});

// The folders layout's audit is world-audit.test.ts; this pins the dependency layout's own ground.
test('dependencies audit keeps lasting ground still across passing work', () => {
  const { state } = setup();
  const steps = [...auditWorld(input(), { from: at(1), to: at(8), steps: 24, layout: 'dependencies', villages: state.villageTrees })];
  assert.equal(steps.flatMap(s => s.moves.filter(m => m.withoutCommit)).length, 0);
  assert.ok(steps.some(s => s.positions.some(p => p.kind === 'agent')));
});

test('tree containment follows ownership and preserves same-key own files through buckets', () => {
  const tree = fixture();
  const main = tree.tiles.get(1)!;
  const bucket = ward(4, 'src/main.ts');
  const own = main.lots.shift()!;
  main.wards.push(bucket);
  tree.tiles.set(4, { wards: [], lots: [own, ...Array.from({ length: 30 }, (_, i) => lot(`elsewhere/${i}.ts`, i))], streets: [] });
  const grouping = treeGrouping(treeParents(treeGroups(tree)));
  assert.equal(grouping.parentOf('src/main.ts'), '');
  assert.equal(grouping.topGroup('data/model.ts'), 'src/main.ts');
  assert.ok(grouping.contains('src/main.ts', 'elsewhere/29.ts'));
  assert.equal(grouping.parentOf('lib/nested.ts'), 'src/main.ts');
});

// The server's first atlas dates every file at 0 until its history replay ends; publishing it made a replay or video
// show every block from the first commit.
test('store publishes a dependency atlas once, only when complete and dated by file history', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { state, id } = setup(); state.villageLayout = 'dependencies'; state.villageTrees!.clear();
  const history = fixture();
  const headOnly = { ...history, version: 'head-only', tiles: new Map([...history.tiles].map(([k, tile]) =>
    [k, { ...tile, lots: tile.lots.map(l => ({ ...l, states: [[0, 2]] as [number, number][] })) }])) };
  let served: LayoutTree = headOnly;
  let notify!: () => void;
  const wait = () => new Promise<void>(r => { notify = r; });
  const transport = { capabilities: { village: true }, fetchVillage: async (_repo: string, _version?: string, ids?: number[]) => ({
    grouping: 'dependencies', version: served.version, root: served.root,
    tiles: Object.fromEntries((ids ?? [0]).map(id => [id, served.tiles.get(id)!])),
  }) } as unknown as WorldTransport;
  const store = new VillageStore(transport, () => notify());
  state.factories = state.factories.filter(f => townIdOf(f) === id);
  try {
    for (let i = 0; i < 3; i++) { const changed = wait(); assert.equal(store.prepareLayouts(state), false); await changed; }
    assert.equal(store.prepareLayouts(state), false, 'a complete head-only atlas keeps folders');
    assert.equal(state.villageTrees!.has(id), false);
    served = history;
    let changed = wait(); t.mock.timers.tick(1000); await changed;
    for (let i = 0; i < 2; i++) { changed = wait(); assert.equal(store.prepareLayouts(state), false); await changed; }
    assert.equal(store.prepareLayouts(state), true);
    assert.equal(store.prepareLayouts(state), false);
    assert.equal(state.villageTrees!.get(id)?.version, history.version);
    assert.equal(state.villageTrees!.get(id)?.tiles.size, 4);
  } finally { store.dispose(); }
});

test('descriptor measure controls buildings and interiors when switching layouts on a warm cache', () => {
  const { state, id } = setup();
  villageLayouts.dependencyLoc = { id: 'dependencyLoc', label: 'Dependencies by LOC', grouping: 'dependencies', measure: 'loc' };
  const tree = state.villageTrees!.get(id)!;
  Object.assign(tree.tiles.get(1)!.lots[0], { loc: 20 });
  Object.assign(tree.tiles.get(1)!.lots[1], { loc: 18000 });
  const [small, large] = tree.tiles.get(2)!.lots;
  Object.assign(small, { loc: 20, importers: 20, states: [[at(1), 0]] });
  Object.assign(large, { loc: 18000, importers: 0, states: [[at(1), 6]] });
  const scenes = [];
  try {
    for (const layout of ['dependencies', 'dependencyLoc', 'dependencies']) {
      state.villageLayout = layout;
      const comp = buildWorld(state, state.layoutCache, at(7)).compounds.find(c => c.townId === id)!;
      assert.equal(comp.f.layoutDefinition?.id, layout);
      assert.equal(comp.districts[0].layout?.measure, villageLayouts[layout].measure);
      const buildings = comp.districts[0].subs;
      const main = buildings.find(b => b.module?.path === 'src/main.ts')!;
      const view = buildings.find(b => b.module?.path === 'ui/view.ts')!;
      assert.equal(main.rx > view.rx, layout === 'dependencies');
      const frame = buildCompoundVillageFrame(comp, { ...comp.f.layoutView!, opacity: () => 1 },
        { x0: -1e6, y0: -1e6, x1: 1e6, y1: 1e6 }, { ...state.cam, scale: 100 }, true);
      const size = (path: string) => frame.nodes.find(n => n.path === path && n.kind === 'file')!.worldR;
      scenes.push({ small: size(small.path), large: size(large.path) });
    }
    assert.ok(scenes[0].small > scenes[0].large, 'importers size the open cluster');
    assert.ok(scenes[1].small < scenes[1].large, 'LOC sizes the same open cluster');
    assert.deepEqual(scenes[2], scenes[0], 'switching back restores importer geometry');
  } finally { delete villageLayouts.dependencyLoc; }
});

test('descriptor grouping owns requests and prevents reuse of another grouping with the same version', async () => {
  const { state, id } = setup();
  const tree = state.villageTrees!.get(id)!;
  tree.grouping = 'dependencies';
  villageLayouts.custom = { id: 'custom', label: 'Custom grouping', grouping: 'ownership-test', measure: 'loc' };
  state.villageLayout = 'custom';
  state.factories = state.factories.filter(f => townIdOf(f) === id);
  let notify!: () => void;
  const requests: string[] = [];
  const transport = { capabilities: { village: true }, fetchVillage: async (_repo: string, _version: string, _ids: number[], _paths: string[], opts: { grouping: string }) => {
    requests.push(opts.grouping);
    return { grouping: opts.grouping, version: tree.version, root: tree.root, tiles: Object.fromEntries(tree.tiles) };
  } } as unknown as WorldTransport;
  const store = new VillageStore(transport, () => notify());
  try {
    assert.equal(buildWorld(state, null, at(7)).compounds[0].f.layoutTree, undefined, 'old grouping stays in folders');
    const arrived = new Promise<void>(r => { notify = r; });
    assert.equal(store.prepareLayouts(state), false); await arrived;
    assert.equal(store.prepareLayouts(state), true, 'same version in a new grouping is a new atlas');
    state.world = buildWorld(state, state.layoutCache, at(7));
    prepareVillageFrames({ state, cam: { ...state.cam, scale: 100 }, reducedMotion: true } as RenderEnv, state.world.compounds,
      { x0: -1e6, y0: -1e6, x1: 1e6, y1: 1e6 }, store);
    assert.deepEqual(requests, ['ownership-test']);
    assert.equal(state.world.compounds[0].f.layoutDefinition?.grouping, 'ownership-test');
    assert.equal((store.targetFor(state, state.factories[0]) as { grouping: string }).grouping, 'ownership-test');
  } finally { store.dispose(); delete villageLayouts.custom; }
});

test('active atlases survive the zoom LRU budget, delayed tiles and scope changes', async () => {
  const { state } = setup();
  state.villageLayout = 'dependencies'; state.villageTrees!.clear();
  const source = state.factories[0];
  state.factories = Array.from({ length: 30 }, (_, i) => ({ ...source, factory: `town-${i}`, repoRoot: `/town-${i}`, repoId: `local:${i}` }));
  const tree = fixture();
  const requests: string[] = [];
  const pending: (() => void)[] = [];
  let callbacks = 0;
  const transport = { capabilities: { village: true }, fetchVillage: (repo: string, _version?: string, ids?: number[]) => {
    requests.push(repo);
    return new Promise(resolve => pending.push(() => resolve({ grouping: 'dependencies', version: 'v1', root: tree.root,
      tiles: Object.fromEntries((ids ?? [0]).map(id => [id, tree.tiles.get(id)!])),
    })));
  } } as unknown as WorldTransport;
  const store = new VillageStore(transport, () => { callbacks++; store.prepareLayouts(state); });
  try {
    store.prepareLayouts(state);
    // Zooming an unrelated folder must not evict a pending world atlas either.
    store.ensure('zoom-only');
    for (let wave = 0; pending.length && wave < 6; wave++) {
      pending.splice(0).reverse().forEach(release => release());
      await new Promise<void>(resolve => setImmediate(resolve));
    }
    assert.equal(state.villageTrees!.size, 30);
    assert.equal(callbacks, 91, 'three pages per active town plus the optional zoom response');
    assert.equal(requests.length, 91, 'bounded requests, including one optional zoom page');
    for (let i = 0; i < 10; i++) store.prepareLayouts(state);
    assert.equal(requests.length, 91, 'completed callbacks do not restart hydration');
    const removed = state.factories[0];
    state.factories = state.factories.slice(1);
    store.prepareLayouts(state);
    for (let i = 0; i < 24; i++) store.ensure(`other-zoom-${i}`);
    assert.equal(store.snapshot({ ...removed, grouping: 'dependencies' }, 0, true), undefined, 'removed towns become eligible for ordinary LRU eviction');
    state.villageLayout = 'folders'; store.prepareLayouts(state);
    assert.ok(state.factories.filter(f => store.snapshot({ ...f, grouping: 'dependencies' }, 0, true)).length <= 24);
  } finally { store.dispose(); }
});

test('district labels and scripted selection retain groups without own files', async () => {
  const { state, id } = setup(); state.villageLayout = 'dependencies';
  const tree = state.villageTrees!.get(id)!;
  const docs = ward(10, 'docs');
  tree.tiles.get(0)!.wards.push(docs);
  tree.tiles.set(10, { wards: [], lots: [lot('docs/a.md', 0), lot('docs/b.md', 0)], streets: [] });
  state.world = buildWorld(state, null, at(7));
  const comp = state.world.compounds.find(c => c.townId === id)!;
  const district = comp.districtMap.get('docs')!;
  assert.ok(district.subs[0].layoutUnit?.lot, 'exercise the visual fallback file');
  assert.deepEqual(districtSelection(id, district), { kind: 'ward', townId: id, wardId: docs.id, wardPath: 'docs', wardObj: comp.f.layoutView!.tiles.get(0)!.wards.find(w => w.path === 'docs') });
  const { resolveDevTarget } = await import('../src/dev-targets');
  const target = resolveDevTarget(state, '/mill/docs');
  assert.equal(target.selection.kind, 'ward');
  assert.equal(target.selection.wardId, docs.id);
  assert.ok(target.bounds);
  assert.equal(districtSelection(id, state.world.compounds.find(c => c.townId === id)!.districtMap.get('README.md')!).kind, 'file');
});

test('file markers use dependency ownership in live and replay without moving lasting ground', () => {
  const { state, id } = setup(); state.villageLayout = 'dependencies';
  const tree = state.villageTrees!.get(id)!;
  // A prefix match is actively misleading, not merely absent.
  tree.tiles.get(0)!.wards.push(ward(20, 'ui'));
  tree.tiles.set(20, { wards: [], lots: [lot('ui/unrelated.ts', 0)], streets: [] });
  const lasting = (world: ReturnType<typeof buildWorld>) => worldPositions(world).filter(p => positionLifetime[p.kind] === 'lasting');
  for (const epoch of [null, at(7), at(2)]) {
    state.markers = [];
    const baseline = buildWorld(state, null, at(7), epoch);
    for (const [path, buildingPath] of [['ui/view.ts', 'ui/view.ts'], ['src/main.ts', 'src/main.ts'],
      ['data/model.ts', 'lib/nested.ts'], ['lib/nested.ts', 'lib/nested.ts']]) {
      state.markers = [{ id: 'ownership', kind: 'test', repo: '/mill', path, severity: 'warn', at: new Date(epoch ?? at(7)).toISOString() }];
      const world = buildWorld(state, null, at(7), epoch);
      const comp = world.compounds.find(c => c.townId === id)!;
      const building = comp.districtMap.get('src/main.ts')!.subs.find(b => b.module?.path === buildingPath)!;
      assert.ok(wallGap(world.markers![0], building) < 2, `${path} reaches its owner at ${epoch}`);
      assert.deepEqual(lasting(world), lasting(baseline));
    }
    state.markers = [{ id: 'fallback', kind: 'test', repo: '/mill', path: 'unknown/file.ts', at: new Date(epoch ?? at(7)).toISOString() }];
    const unknown = buildWorld(state, null, at(7), epoch).markers![0];
    state.markers = [{ ...state.markers[0], path: '' }];
    const town = buildWorld(state, null, at(7), epoch).markers![0];
    assert.deepEqual([unknown.x, unknown.y], [town.x, town.y], 'unknown paths retain the town-square fallback');
  }
});

test('parent ward lookup and map selection expose identical live and replay metrics', () => {
  const { state, id } = setup(); state.villageLayout = 'dependencies';
  const store = new VillageStore({ capabilities: { village: false } } as WorldTransport, () => {});
  for (const epoch of [null, at(2), at(7)]) {
    state.world = buildWorld(state, null, at(7), epoch);
    const comp = state.world.compounds.find(c => c.townId === id)!;
    const parent = treeGrouping(comp.f.layoutParents).parentOf('lib/nested.ts');
    const found = store.viewWard(state, comp.f, parent)!;
    const selected = districtSelection(id, comp.districtMap.get(parent)!);
    assert.equal(selected.kind, 'ward');
    assert.deepEqual(found.ward, selected.wardObj);
    assert.equal(found.tile, store.viewTile(state, comp.f, found.ward.id));
    assert.equal(found.ward.loc, epoch === null ? 2000 : epoch === at(2) ? 280 : 2400);
  }
  store.dispose();
});

test('wide import graphs open recursively without routing a street per file or losing files at room limits', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  const tree = state.villageTrees!.get(id)!;
  const leaves = Array.from({ length: 336 }, (_, i) => lot(`lib/part-${i}.ts`, i % 9));
  for (const [i, file] of leaves.entries()) {
    const child = { ...ward(i + 4, file.path, file.path), count: 1 };
    tree.tiles.get(0)!.wards.push(child);
    tree.tiles.set(child.id, { wards: [], lots: [file], streets: [] });
  }
  const comp = buildWorld(state, null, at(7)).compounds.find(c => c.townId === id)!;
  assert.ok(comp.districts.length >= 12 && comp.districts.length <= 24, 'wide graphs keep dense branching neighborhoods while bounding street count');
  assert.ok(comp.districts.reduce((n, d) => n + d.subs.length, 0) >= 80, 'neighborhoods retain individual houses instead of collapsing into six blobs');
  const expected = [...tree.tiles.values()].flatMap(t => t.lots.map(l => l.path)).sort();
  const frame = buildCompoundVillageFrame(comp, { ...comp.f.layoutView!, opacity: () => 1 },
    { x0: -1e6, y0: -1e6, x1: 1e6, y1: 1e6 }, { ...state.cam, scale: 160 }, true);
  assert.ok(frame.maxDepth! >= 2);
  assert.deepEqual(frame.nodes.filter(n => n.kind === 'file').map(n => n.path).sort(), expected);
  assert.ok(treeGrouping(comp.f.layoutParents).contains('src/main.ts', 'data/model.ts'));
});

// Birth-ordered slicing cut import communities into creation-date blocks; a community must stay one district whose
// replay founding follows its own first file, on the plot it has at head.
test('over-cap towns keep import communities whole, bundle only small leftovers, and found each on its head plot', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  const tree = state.villageTrees!.get(id)!;
  const communities = ['billing', 'chat', 'search', 'auth', 'late'].map((name, c) => {
    const community = { ...ward(30 + c, name), count: 3 };
    const lots = [0, 1, 2].map(i => lot(`${name}/part-${i}.ts`, 1, name === 'late' ? at(5) : at(1)));
    tree.tiles.get(0)!.wards.push(community);
    tree.tiles.set(community.id, { wards: [], lots, streets: [] });
    return { name, lots: lots.map(l => l.path) };
  });
  // Enough uncovered root files to push the top level past its district cap.
  tree.tiles.get(0)!.lots.push(...Array.from({ length: 16 }, (_, i) => lot(`root-${String(i).padStart(2, '0')}.md`, 0, i === 15 ? at(5) : at(1))));
  const townAt = (epoch: number | null) => buildWorld(state, state.layoutCache, at(7), epoch).compounds.find(c => c.townId === id)!;
  const head = townAt(null), before = townAt(at(2)), after = townAt(at(6));
  const grouping = treeGrouping(head.f.layoutParents);
  for (const { name, lots } of communities) {
    assert.ok(head.districtMap.has(name), `${name} stays a district`);
    for (const path of lots) assert.equal(grouping.topGroup(path), name, `${path} stays in ${name}`);
  }
  assert.ok(head.districts.length <= 20);
  assert.ok(!before.districtMap.has('late') && after.districtMap.has('late'), 'a community waits for its first file');
  for (const d of [...before.districts, after.districtMap.get('late')!]) {
    assert.deepEqual([d.x, d.y], [head.districtMap.get(d.name)!.x, head.districtMap.get(d.name)!.y], `${d.name} keeps its head plot`);
  }
  const keys = new Set(treeParents(treeGroups(tree)).keys());
  const bundles = head.districts.filter(d => !keys.has(d.name)).map(d => d.name);
  assert.ok(bundles.length > 0, 'leftover root files share bundles');
  assert.equal(new Set(bundles.map(baseName)).size, bundles.length);
  const bundle = grouping.topGroup('root-15.md');
  assert.ok(bundles.includes(bundle));
  const caption = (town: typeof head) => {
    const labels = new Map<string, string>();
    collectActiveDirLabels({
      state: { ...state, labelMode: 'all' }, cam: state.cam, actions: { focusOn() {}, openInspect() {} },
      add: spec => labels.set(spec.id, spec.rec!.title),
    }, town, true, 1);
    return labels.get(`dl-${id}-${bundle}`)!;
  };
  assert.match(caption(after), /root-15.md/);
  assert.match(caption(before), /root-14.md/);
  assert.doesNotMatch(caption(townAt(at(2))), /root-15.md/, 'rewinding must also rewind the recorded range');
});

// A bundle named by its folder majority read `chat` beside the bundled `docs/chat` folder row: two rows looked alike.
test('a view-only bundle never repeats the label of a community, folder or file it sits beside', () => {
  const big = Array.from({ length: 19 }, (_, i) => ({ ...ward(100 + i, `community-${i}`), count: 9 }));
  const docs = ward(200, 'docs'), chat = ward(201, 'docs/chat');
  const tiles = new Map<number, VillageTile>([[0, { wards: [...big, docs], lots: [lot('a.md', 0), lot('b.md', 0)], streets: [] }],
    [200, { wards: [chat], lots: [], streets: [] }], [201, { wards: [], lots: ['x', 'y', 'z'].map(f => lot(`docs/chat/${f}.md`, 0)), streets: [] }],
    ...big.map(w => [w.id, { wards: [], lots: [lot(`${w.path}/m${w.id}.ts`, 1)], streets: [] }] as [number, VillageTile])]);
  const { root } = clusterTree({ root: ward(0, ''), tiles });
  const labels = (g: typeof root): string[] => [g.ward.path, ...g.lots.map(l => l.path), ...g.groups.flatMap(labels)];
  const bundle = root.groups.find(g => g.ward.cluster)!;
  assert.ok(labels(bundle).includes('docs/chat'), 'docs is bundled with the root files');
  const shown = labels(root).filter(Boolean).map(baseName);
  assert.equal(new Set(shown).size, shown.length, shown.join(' | '));
});

// Below scale 2 a dependency town skips its historical view, which read as tiles still loading: a video waited 1.5 s per frame.
test('a focused dependency town in replay never holds a video frame for village data', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies'; state.focusTownId = id;
  state.world = buildWorld(state, state.layoutCache, at(7), at(6));
  const store = new VillageStore({ capabilities: { village: true }, fetchVillage: () => new Promise(() => {}) } as unknown as WorldTransport, () => {});
  try {
    const { pending, frames } = prepareVillageFrames({ state, cam: { ...state.cam, scale: 1.5 }, reducedMotion: true } as RenderEnv,
      state.world.compounds, { x0: -1e6, y0: -1e6, x1: 1e6, y1: 1e6 }, store);
    assert.equal(frames.get(id)?.prefetch, true, 'the focused town asks for its interiors');
    assert.equal(pending, false);
  } finally { store.dispose(); }
});

test('dependency replay reuses Today’s coastline and keeps unchanged town streets identical across frames', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  const today = buildWorld(state, state.layoutCache, at(7), null);
  const first = buildWorld(state, state.layoutCache, at(7), at(6));
  const second = buildWorld(state, state.layoutCache, at(7), at(6) + 3600_000);
  assert.strictEqual(first.coast, today.coast, 'replay must reuse Today’s coast instead of rebuilding the live map');
  assert.strictEqual(second.coast, today.coast);
  const compA = first.compounds.find(c => c.townId === id)!;
  const compB = second.compounds.find(c => c.townId === id)!;
  assert.strictEqual(compB.districts[0].renderRoad, compA.districts[0].renderRoad, 'unchanged town streets reuse rendered polylines between commits');
  assert.strictEqual(second.trees, first.trees, 'unchanged vegetation reuses settled trees between commits');
});

test('all dependency clusters use letters even with a shared directory and stay put during replay', async () => {
  const { resolvePillTooltip } = await import('../src/tooltip-content');
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  const tree = state.villageTrees!.get(id)!;
  const top = tree.tiles.get(0)!;
  const groups = [
    ['hub', ['engine/a.ts', 'engine/b.ts', 'engine/c.ts']],
    ['other', ['engine/d.ts', 'engine/e.ts']],
    ['domain', ['web/src/a.ts', 'web/src/b.ts']],
    ['rep', ['mill/x.ts', 'mill/y.ts']],
    ['docs', ['docs/a.md', 'docs/b.md']],
  ] as const;
  top.wards = groups.map(([name, files], index) => {
    const w = { ...ward(index + 20, name), count: files.length, cluster: name !== 'docs' };
    tree.tiles.set(w.id, { wards: [], lots: files.map((path, i) => lot(path, 1, at(i + 1))), streets: [] });
    return w;
  });
  const collect = (mode: 'all' | 'minimal' | 'off', day: number) => {
    state.labelMode = mode;
    state.world = buildWorld(state, null, at(7), at(day));
    const comp = state.world.compounds.find(c => c.townId === id)!;
    const labels = new Map<string, import('../src/village-labels').VillageLabelSpec>();
    collectActiveDirLabels({
      state, cam: state.cam, actions: { openInspect() {}, focusOn() {} },
      add: s => labels.set(s.id.slice(('dl-' + id + '-').length), s),
    }, comp, false, 1);
    return labels;
  };
  const early = collect('minimal', 2);
  const late = collect('minimal', 6);
  const latest = collect('minimal', 8);
  assert.match(late.get('hub')!.html, /≈1.8k/);
  assert.match(latest.get('hub')!.html, /class="loc">1.5k</);
  assert.equal(latest.get('hub')!.selection?.wardObj?.loc, 1500);
  assert.equal(collect('minimal', 6).get('hub')!.html, late.get('hub')!.html);
  assert.equal(late.size, 4, 'neither root files nor ordinary folders compete with real clusters');
  const all = collect('all', 6);
  for (const [key, caption] of [['hub', 'Cluster A'], ['other', 'Cluster B'], ['domain', 'Cluster C'], ['rep', 'Cluster D']]) {
    const a = early.get(key)!, b = late.get(key)!;
    assert.ok(a.html.startsWith(caption + '<span class="loc">'), a.html);
    assert.ok(b.rec?.title.startsWith(caption + ' '));
    assert.notEqual(a.html, b.html, 'line counts update');
    assert.deepEqual([a.x, a.y, a.prio], [b.x, b.y, b.prio], 'neither growth nor replay metrics move labels');
    assert.equal(b.fixed, true);
    assert.equal(b.selection?.wardPath, key);
    assert.equal(resolvePillTooltip(state, b.selection!, caption)?.title, key);
    assert.equal(all.get(key)?.rec?.title, b.rec?.title);
    assert.equal(all.get(key)?.html, b.html);
  }
  assert.equal(collect('off', 6).size, 0);
  assert.ok(all.has('docs'));
  state.cam.scale = 0.25;
  const compact = collect('minimal', 8).get('hub')!;
  assert.equal(compact.html, '<span class="sr-only">Cluster </span>A<span class="loc">1.5k</span>');
  assert.equal(compact.rec?.title, 'A  1.5k');
  assert.equal(compact.selection?.wardPath, 'hub');
});

test('large fallback folders and loose files cannot crowd clusters out of the dependency overview', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  state.labelMode = 'minimal';
  const tree = state.villageTrees!.get(id)!;
  const top = tree.tiles.get(0)!;
  top.wards = Array.from({ length: 51 }, (_, i) => {
    const cluster = i < 15;
    const w = { ...ward(10 + i, 'group-' + i), cluster, count: cluster ? 2 : 12 };
    const lots = Array.from({ length: w.count }, (_, n) => lot(w.path + '/' + n, 1, i === 14 ? at(5) : at(1)));
    tree.tiles.set(w.id, { wards: [], lots, streets: [] });
    return w;
  }).reverse();
  top.lots = Array.from({ length: 62 }, (_, i) => lot('loose-' + i, 0));
  const { root } = clusterTree(tree);
  assert.equal(root.groups.filter(g => g.ward.clusterCaption).length, 15);
  assert.ok(root.groups.length + root.lots.length <= 20);
  const files = (g: typeof root): string[] => [...g.lots.map(l => l.path), ...g.groups.flatMap(files)];
  assert.deepEqual(files(root).sort(), files(treeGroups(tree)).sort());
  const overview = (day: number) => {
    const town = buildWorld(state, null, at(8), at(day)).compounds.find(c => c.townId === id)!;
    const labels = new Map<string, [number, number]>();
    collectActiveDirLabels({
      state, cam: state.cam, actions: { openInspect() {}, focusOn() {} },
      add: label => labels.set(label.html.split('<')[0], [label.x, label.y]),
    }, town, false, 1);
    return labels;
  };
  const early = overview(2), latest = overview(8);
  assert.deepEqual([...latest.keys()].sort(), [...'ABCDEFGHIJKLMNO'].map(letter => 'Cluster ' + letter));
  assert.equal(early.size, 14);
  assert.ok(!early.has('Cluster O'));
  for (const [name, anchor] of early) assert.deepEqual(latest.get(name), anchor);
});

test('cluster overflow shows the assigned letter range past Z and keeps unrelated files separate', () => {
  const tree = fixture();
  tree.tiles.get(0)!.wards = Array.from({ length: 28 }, (_, i) => {
    const w = { ...ward(i + 10, 'name-' + i), count: 2, cluster: true };
    const paths = i === 0 ? ['Cluster B/x', 'Cluster B/y'] : ['a/' + i, 'b/' + i];
    tree.tiles.set(w.id, { wards: [], lots: paths.map(p => lot(p, 1)), streets: [] });
    return w;
  }).reverse();
  const { root, tree: packed } = clusterTree(tree);
  const wards = [...packed.tiles.values()].flatMap(t => t.wards);
  const captions = new Map(wards.map(w => [w.path, w.clusterCaption]));
  assert.equal(captions.get('name-0'), 'Cluster A');
  assert.equal(captions.get('name-1'), 'Cluster B');
  assert.equal(captions.get('name-27'), 'Cluster AB');
  const overflow = root.groups.find(g => g.ward.clusterRange)!;
  assert.equal(overflow.ward.clusterRange, 'Clusters S–AB');
  assert.deepEqual(overflow.groups.map(g => g.ward.clusterCaption),
    [...'STUVWXYZ', 'AA', 'AB'].map(letter => 'Cluster ' + letter));
  assert.deepEqual(root.lots.map(l => l.path), ['README.md']);
  assert.equal(root.groups.length + root.lots.length, 20);
  assert.ok(wards.filter(w => w.bundleLabel).every(w => !w.clusterCaption));
});

test('letters cover the outer clusters before nested groups and skip the repository title', () => {
  const tree = fixture();
  const [main, late] = tree.tiles.get(0)!.wards;
  const nested = tree.tiles.get(1)!.wards[0];
  for (const w of [main, late, nested]) w.cluster = true;
  main.count = 4;
  late.count = 2;
  nested.count = 2;
  tree.tiles.get(0)!.wards.reverse();
  const { root } = clusterTree(tree, 'Cluster B');
  const outer = root.groups.find(g => g.ward.id === main.id)!;
  assert.equal(outer.ward.clusterCaption, 'Cluster A');
  assert.equal(root.groups.find(g => g.ward.id === late.id)?.ward.clusterCaption, 'Cluster C');
  assert.equal(outer.groups[0].ward.clusterCaption, 'Cluster D');
  assert.equal(outer.groups[0].ward.path, nested.path);
  assert.equal(nested.clusterCaption, undefined, 'original graph is unchanged');
});

test('the last replay frame never reveals a checkout-only file', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  const tree = state.villageTrees!.get(id)!;
  const local = lot('src/local.ts', 0, 8_640_000_000_000_000);
  local.states = [local.states[0]];
  tree.tiles.get(1)!.lots.push(local);
  const district = (epoch: number | null) => buildWorld(state, null, at(8), epoch)
    .compounds.find(c => c.townId === id)!.districtMap.get('src/main.ts')!;
  assert.equal(district(at(8)).filesAtT, 4);
  assert.equal(district(null).filesAtT, 5);
});

test('same-tier edits contribute measured lines only in Live, never in the final replay frame', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies';
  const edited = state.villageTrees!.get(id)!.tiles.get(1)!.lots[0];
  edited.loc = 501;
  edited.states.push([8_640_000_000_000_000, 4]);
  const district = (epoch: number | null) => buildWorld(state, null, at(8), epoch)
    .compounds.find(c => c.townId === id)!.districtMap.get('src/main.ts')!;
  const replay = district(at(8));
  assert.equal(replay.locAtT, 4 * 600);
  assert.equal(replay.layout?.group.ward.estimatedLoc, true);
  assert.equal(district(null).locAtT, 3 * 500 + 501);
});
