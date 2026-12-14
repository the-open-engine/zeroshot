import test from 'node:test';
import assert from 'node:assert/strict';
import { createPrefStore, createStore } from '../src/store';
import { createFilterActions } from '../src/filter-actions';
import { dependenciesUnavailable } from '../src/village-layouts/controls';
import { createCommandRegistry, registerCoreCommands } from '../src/palette-commands';
import { buildWorld } from '../src/layout/world';
import { townIdOf } from '../src/repository-bindings';
import type { Selection } from '../src/world-types';
import type { WorldApp } from '../src/app-types';
import type { LayoutTree } from '../src/village-layouts/tree';
import { VillageStore } from '../src/village-store';
import type { WorldTransport } from '../src/types';
import type { VillagePage, Ward } from '../src/village-types';

const caps = { localActions: false, chat: false, recording: false, village: true };
function setup() {
  const saved = new Map<string, string>();
  const storage = { getItem: (k: string) => saved.get(k) ?? null, setItem: (k: string, v: string) => { saved.set(k, v); } };
  const prefs = createPrefStore(storage), state = createStore(prefs, caps);
  state.factories = [{ factory: 'mill', repoRoot: '/mill', folders: [{ name: 'src', loc: 500, files: 2 }, { name: 'docs', loc: 500, files: 2 }],
    settlement: { totalLoc: 1000 } }];
  return { saved, storage, prefs, state, id: townIdOf(state.factories[0]) };
}
const tree = (): LayoutTree => {
  const ward = (id: number, path: string) => ({ id, path, at: [0, 0] as [number, number], r: 5, count: 2, alive: 2, loc: 1000, hull: [], landmarks: [] });
  const root = ward(0, ''), cluster = { ...ward(1, 'src/main.ts'), file: 'src/main.ts' }, docs = ward(2, 'docs');
  const lot = (path: string) => ({ path, loc: 500, importers: 10, at: [0, 0] as [number, number], door: [0, 0] as [number, number], states: [[Date.parse('2026-12-01T00:00:00Z'), 3]] as [number, number][] });
  return { grouping: 'dependencies', version: 'v1', root, tiles: new Map([
    [0, { wards: [cluster, docs], lots: [], streets: [] }],
    [1, { wards: [], lots: [lot('src/main.ts'), lot('src/other.ts')], streets: [] }],
    [2, { wards: [], lots: [lot('docs/a.md'), lot('docs/b.md')], streets: [] }],
  ]) };
};

test('layout persists before rebuild, ignores repeats, survives Clear filters, and URL overrides never write', () => {
  const { state, prefs, storage, saved } = setup();
  let rebuilds = 0, redraws = 0;
  const actions = createFilterActions(state, prefs, layout => {
    if (layout) { rebuilds++; assert.equal(createStore(prefs, caps).villageLayout, state.villageLayout); }
  }, () => redraws++);
  assert.equal(state.villageLayout, 'folders');
  for (const layout of ['dependencies', 'folders'] as const) {
    actions.setVillageLayout(layout); actions.setVillageLayout(layout); actions.clear();
    assert.equal(state.villageLayout, layout);
  }
  assert.equal(rebuilds, 2); assert.equal(redraws, 0);
  for (const stored of ['folders', 'dependencies', 'bad']) {
    saved.set('zf.villageLayout', stored);
    for (const [raw, expected] of [['folders', 'folders'], ['dependencies', 'dependencies'], ['bad', 'folders']]) {
      assert.equal(createStore(createPrefStore(storage, `?layout=${raw}`), caps).villageLayout, expected);
      assert.equal(saved.get('zf.villageLayout'), stored);
    }
  }
  assert.equal(createStore(prefs, caps).villageLayout, 'folders');
  assert.equal(createStore(createPrefStore(null), caps).villageLayout, 'folders');
});

test('unavailable dependencies disable all entry points, while one available or pending town enables them', () => {
  const { state, prefs, id } = setup();
  state.villageLayoutErrors = new Map([[id, 'Import graph unavailable']]);
  let changes = 0;
  const actions = createFilterActions(state, prefs, () => changes++);
  assert.equal(dependenciesUnavailable(state), 'Import graph unavailable');
  actions.setVillageLayout('dependencies'); assert.equal(changes, 0);
  const app = { state, snapshot: { available: () => false } } as WorldApp;
  const registry = createCommandRegistry(); registerCoreCommands(app, registry, actions);
  const entry = () => registry.entries().find(c => c.id === 'command:layout-dependencies')!;
  assert.equal(entry().disabled, 'Import graph unavailable');
  state.factories.push({ factory: 'other', folders: [] });
  assert.equal(dependenciesUnavailable(state), undefined); assert.equal(entry().disabled, undefined);
  entry().run(); assert.equal(state.villageLayout, 'dependencies'); assert.equal(changes, 1);
  registry.entries().find(c => c.id === 'command:layout-folders')!.run();
  assert.equal(state.villageLayout, 'folders');
  state.capabilities = { ...caps, village: false };
  assert.match(dependenciesUnavailable(state)!, /map source/);
});

test('layout rebuild keeps town focus and selection, drops absent groups after delayed hydration and preserves shared groups', async () => {
  const { state, prefs, id } = setup();
  const atlas = tree();
  const folderRoot = { ...atlas.root, id: 10 };
  const docs = atlas.tiles.get(0)!.wards[1];
  let arrived = () => {};
  const village = new VillageStore({ capabilities: caps, fetchVillage: async () => ({
    version: 'folders', root: folderRoot, tiles: { 10: { wards: [docs], lots: [], streets: [] }, 2: atlas.tiles.get(2)! },
  }) } as unknown as WorldTransport, () => arrived());
  await new Promise<void>(resolve => { arrived = resolve; village.ensure(state.factories[0]); });
  state.world = buildWorld(state); state.inspect = { kind: 'factory', townId: id };
  const actions = createFilterActions(state, prefs, () => {
    const previous = state.world; state.world = buildWorld(state); village.reconcileSelection(state, previous);
  });
  actions.setVillageLayout('dependencies');
  assert.equal(state.focusTownId, id); assert.deepEqual(state.inspect, { kind: 'factory', townId: id });
  state.inspect = { kind: 'folder', townId: id, folder: state.factories[0].folders![0] };
  state.villageTrees = new Map([[id, tree()]]);
  const previous = state.world; state.world = buildWorld(state); village.reconcileSelection(state, previous);
  assert.equal(state.inspect, null); assert.equal(state.focusTownId, id);
  state.inspect = { kind: 'ward', townId: id, wardPath: 'src/main.ts', wardId: 1 };
  actions.setVillageLayout('folders'); assert.equal(state.inspect, null); assert.equal(state.focusTownId, id);
  state.inspect = { kind: 'folder', townId: id, folder: state.factories[0].folders![1] };
  actions.setVillageLayout('dependencies');
  const selected = () => state.inspect as Selection | null;
  assert.equal(selected()?.kind, 'ward');
  assert.equal((selected() as { wardPath: string }).wardPath, 'docs');
  actions.setVillageLayout('folders'); assert.equal(selected()?.kind, 'folder');
  village.dispose();
});

test('failed atlas loads expose their reason and recovery while in folders re-enables dependencies', async t => {
  const { state, id } = setup(); state.villageLayout = 'dependencies';
  let fail = true;
  let notify: () => void = () => {};
  const village = new VillageStore({ capabilities: caps, fetchVillage: async () => {
    if (fail) throw Error('Dependency export unavailable');
    const atlas = tree(); return { version: atlas.version, root: atlas.root, tiles: Object.fromEntries(atlas.tiles) };
  } } as unknown as WorldTransport, () => { village.prepareLayouts(state); notify(); });
  try {
    await new Promise<void>(resolve => { notify = resolve; village.prepareLayouts(state); });
    assert.equal(dependenciesUnavailable(state), 'Dependency export unavailable');
    assert.equal(state.villageTrees?.has(id), false);
    const retryAt = Date.now() + 4000;
    t.mock.method(Date, 'now', () => retryAt);
    fail = false; state.villageLayout = 'folders';
    await new Promise<void>(resolve => { notify = resolve; village.refreshLoaded(); });
    assert.equal(dependenciesUnavailable(state), undefined);
    assert.equal(state.villageTrees?.has(id), false, 'folders does not publish dependency geometry');
    state.villageLayout = 'dependencies'; village.prepareLayouts(state);
    assert.equal(state.villageTrees?.has(id), true);
  } finally { village.dispose(); }
});


test('last release replay keeps pinned folders even with a cached live dependency tree', () => {
  const { state, id } = setup();
  state.villageLayout = 'dependencies'; state.villageTrees = new Map([[id, tree()]]);
  assert.equal(buildWorld(state).compounds[0].f.layoutDefinition?.grouping, 'dependencies');
  state.releaseReplay = { factory: state.factories[0], release: null };
  assert.match(dependenciesUnavailable(state)!, /last release/);
  assert.equal(buildWorld(state).compounds[0].f.layoutTree, undefined);
  state.releaseReplay = null;
  assert.equal(buildWorld(state).compounds[0].f.layoutDefinition?.grouping, 'dependencies');
});

// Layout switches while folder pages are still loading.
const selectionWard = (id: number, path: string): Ward => ({ id, path, at: [0, 0], r: 5, count: 2, alive: 2, loc: 1000, hull: [], landmarks: [] });
const selectionTile = (wards: Ward[] = []) => ({ wards, lots: [], streets: [] });

function selectionSetup() {
  const prefs = createPrefStore(null), state = createStore(prefs, caps);
  const f = { factory: 'mill', repoRoot: '/mill', folders: [{ name: 'docs', loc: 1000, files: 2 }], settlement: { totalLoc: 1000 } };
  state.factories = [f]; state.villageLayout = 'dependencies';
  const id = townIdOf(f);
  state.villageTrees = new Map([[id, { grouping: 'dependencies', version: 'dependencies', root: selectionWard(0, ''),
    tiles: new Map([[0, selectionTile([selectionWard(1, 'docs')])], [1, selectionTile([selectionWard(2, 'docs/guides')])], [2, selectionTile()]]) }]]);
  state.world = buildWorld(state);
  state.inspect = { kind: 'ward', townId: id, wardPath: 'docs/guides', wardId: 2, wardObj: selectionWard(2, 'docs/guides') };
  const requests: ((page: VillagePage) => void)[] = [];
  let changed = () => {};
  const village = new VillageStore({ capabilities: caps,
    fetchVillage: () => new Promise<VillagePage>(resolve => requests.push(resolve)),
  } as unknown as WorldTransport, () => { village.reconcileSelection(state, state.world); changed(); });
  const actions = createFilterActions(state, prefs, () => {
    const previous = state.world; state.world = buildWorld(state); village.reconcileSelection(state, previous);
  });
  async function reply(page: VillagePage) {
    assert.ok(requests.length, 'lookup requested the missing page');
    await new Promise<void>(resolve => { changed = resolve; requests.shift()!(page); });
  }
  return { state, f, id, village, actions, reply };
}
const rootPage = (): VillagePage => ({ version: 'folders', root: selectionWard(10, ''), tiles: { 10: selectionTile([selectionWard(21, 'docs')]) } });
const nestedPage = (present: boolean): VillagePage => ({ version: 'folders', tiles: { 21: selectionTile(present ? [selectionWard(22, 'docs/guides')] : []), 22: selectionTile() } });

for (const present of [true, false]) test(`layout selection waits for folder pages before deciding a nested group is ${present ? 'present' : 'absent'}`, async () => {
  const { state, f, id, village, actions, reply } = selectionSetup();
  const pending = { kind: 'ward', townId: id, wardPath: 'docs/guides', wardId: 2 };
  try {
    actions.setVillageLayout('folders');
    assert.deepEqual(state.inspect, pending, 'an unloaded root retains the path without stale atlas records');
    assert.equal(village.viewWard(state, f, 'docs/guides'), undefined);
    assert.equal(state.focusTownId, id);
    await reply(rootPage());
    assert.deepEqual(state.inspect, pending, 'an unloaded nested tile cannot discard selection');
    await reply(nestedPage(present));
    const found = village.viewWard(state, f, 'docs/guides');
    if (present) {
      assert.equal(found?.ward.path, 'docs/guides');
      assert.deepEqual(state.inspect, { kind: 'ward', townId: id, wardPath: 'docs/guides', wardId: 22, wardObj: found!.ward });
      actions.setVillageLayout('dependencies');
      assert.equal(state.inspect?.wardId, 2, 'switching back resolves the other atlas ID');
      actions.setVillageLayout('folders');
      assert.equal(state.inspect?.wardId, 22, 'cached nested folders use the same lookup');
    } else {
      assert.equal(found, null, 'loaded pages establish absence');
      assert.equal(state.inspect, null);
    }
    assert.equal(state.focusTownId, id, 'selection reconciliation preserves camera town');
  } finally { village.dispose(); }
});

test('late folder pages cannot replace a newer selection or a newer layout', async () => {
  for (const change of ['selection', 'layout'] as const) {
    const { state, id, village, actions, reply } = selectionSetup();
    try {
      actions.setVillageLayout('folders');
      await reply(rootPage());
      if (change === 'selection') state.inspect = { kind: 'factory', townId: id };
      else actions.setVillageLayout('dependencies');
      const selected = state.inspect;
      await reply(nestedPage(false));
      assert.equal(state.inspect, selected);
    } finally { village.dispose(); }
  }
});
