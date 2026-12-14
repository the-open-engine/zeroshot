import assert from 'node:assert/strict';
import test from 'node:test';
import { LoopbackTransport } from '../src/transport';
import { VillageStore } from '../src/village-store';
import type { VillagePage, Ward } from '../src/village-types';

const ward = (id: number): Ward => ({ id, path: '', at: [0, 0], r: 10, count: 1, hull: [], landmarks: [] });

test('village streams send grouping and isolate repository/grouping tiles and lookups', async () => {
  const requests: URLSearchParams[] = [];
  const pending: (() => void)[] = [];
  const transport = new LoopbackTransport(input => new Promise(resolve => {
    const params = new URL(String(input), 'http://localhost/').searchParams;
    requests.push(params);
    const grouping = params.get('grouping')!;
    const id = grouping === 'folders' ? 1 : 2;
    const page: VillagePage = params.has('version')
      ? { grouping, tiles: { 3: { wards: [], lots: [], streets: [] } }, locations: { 'source/file.rs': [id] } }
      : { grouping, version: 'same-version', root: ward(id), tiles: { [id]: { wards: [], lots: [], streets: [] } } };
    pending.push(() => resolve(Response.json(page)));
  }));
  let changed!: () => void;
  const store = new VillageStore(transport, () => changed());
  const target = { factory: 'demo', repoId: 'git:example/demo', repoRoot: '/repo' };
  const named = { ...target, grouping: 'test-named' };
  const install = async (index: number) => {
    const done = new Promise<void>(resolve => { changed = resolve; });
    pending[index]();
    await done;
  };
  try {
    store.ensure(target);
    store.ensure({ ...target, grouping: 'folders' });
    store.ensure(named);
    assert.equal(requests.length, 2, 'omitted and explicit folders share a stream');
    assert.deepEqual(requests.map(p => p.get('grouping')), ['folders', 'test-named']);
    assert.ok(requests.every(p => p.get('repoId') === target.repoId));
    await install(1); // A reply for another grouping must not populate folders.
    assert.equal(store.snapshot(target, 0, true), undefined);
    assert.equal(store.snapshot(named, 0, true)?.root?.id, 2);
    await install(0);
    assert.equal(store.snapshot(target, 0, true)?.root?.id, 1);
    store.requestTiles(named, [3], ['source/file.rs']);
    assert.equal(requests[2].get('grouping'), 'test-named');
    assert.equal(requests[2].get('version'), 'same-version');
    assert.equal(requests[2].get('paths'), '["source/file.rs"]');
    await install(2);
    assert.ok(store.snapshot(named, 0, true)?.tiles.has(3));
    assert.equal(store.snapshot(target, 0, true)?.tiles.has(3), false);
    store.ensure({ ...target, repoRoot: '/other-checkout' });
    assert.equal(requests.length, 4, 'linked checkouts keep distinct village streams');
    await install(3);
  } finally { store.dispose(); }
});

test('a disposed village stream ignores a late page and never reports a change', async () => {
  const { VillageStream } = await import('../src/village-stream');
  let finish!: (page: VillagePage) => void;
  let changed = 0;
  const stream = new VillageStream('repo', () => new Promise((resolve) => { finish = resolve; }), () => changed++);
  const request = stream.refresh();
  stream.dispose(); finish({ root: ward(0), version: 'late', tiles: {} }); await request;
  assert.equal(stream.root, undefined); assert.equal(changed, 0);
});
