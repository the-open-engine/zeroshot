import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import type { WorldRead, Changes, Checkpoint } from '../src/generated/world-read-v1.js';
import { WorldViewCache } from '../src/host/read.js';

function fixture(name: string): WorldRead {
  return JSON.parse(readFileSync(new URL(`../../docs/examples/world-read-v1/${name}.json`, import.meta.url), 'utf8'));
}
const before = fixture('checkpoint').data as Checkpoint;
const first = fixture('change-1').data as Changes;
const second = fixture('change-2').data as Changes;
const after = fixture('fresh').data as Checkpoint;

for (const field of ['repositories', 'factories', 'graphs', 'runs', 'executions', 'sessions', 'artifacts', 'work'] as const) {
  test(`checkpoint entity collection ${field} requires an array`, () => {
    const cache = new WorldViewCache(before.position.view);
    for (const invalid of [undefined, null, {}, '', 'not-an-array']) {
      cache.replace(before);
      const incomplete = structuredClone(before);
      const state = incomplete.state as unknown as Record<string, unknown>;
      if (invalid === undefined) delete state[field];
      else state[field] = invalid;
      assert.throws(() => cache.replace(incomplete));
      assert.equal(cache.checkpoint, undefined);
      assert.throws(() => cache.apply(first), /checkpoint required/);
    }
    const empty = structuredClone(before);
    empty.state[field] = [];
    cache.replace(empty);
    assert.deepEqual(cache.checkpoint!.state[field], []);
  });

  test(`delta edit collection ${field} requires upsert and removal arrays`, () => {
    const cache = new WorldViewCache(before.position.view);
    for (const operation of ['upsert', 'remove'] as const) {
      for (const invalid of [undefined, null, {}, '', 'not-an-array']) {
        cache.replace(before);
        const change = structuredClone(first);
        const edits = change.changes[field] as unknown as Record<string, unknown>;
        if (invalid === undefined) delete edits[operation];
        else edits[operation] = invalid;
        assert.throws(() => cache.apply(change));
        assert.equal(cache.checkpoint, undefined);
        assert.throws(() => cache.apply(first), /checkpoint required/);
      }
    }
    cache.replace(before);
    const empty = structuredClone(first);
    empty.changes[field] = { upsert: [], remove: [] };
    cache.apply(empty);
    assert.deepEqual(cache.checkpoint!.state[field], before.state[field]);
  });
}

for (const field of ['eligibility', 'repositoryRelations', 'aliases'] as const) {
  test(`complete reads require ${field} arrays before retaining a checkpoint or delta`, () => {
    const cache = new WorldViewCache(before.position.view);
    for (const invalid of [undefined, null, {}, 'not-an-array']) {
      cache.replace(before);
      const incomplete = structuredClone(before);
      const state = incomplete.state as unknown as Record<string, unknown>;
      if (invalid === undefined) delete state[field];
      else state[field] = invalid;
      assert.throws(() => cache.replace(incomplete), /Invalid World relation collection/);
      assert.equal(cache.checkpoint, undefined);
      assert.throws(() => cache.apply(first), /checkpoint required/);
    }
    for (const invalid of [null, {}, 'not-an-array']) {
      cache.replace(before);
      const change = structuredClone(first);
      (change.changes as unknown as Record<string, unknown>)[field] = invalid;
      assert.throws(() => cache.apply(change), /Invalid World relation collection/);
      assert.equal(cache.checkpoint, undefined);
      assert.throws(() => cache.apply(first), /checkpoint required/);
    }
    cache.replace(before);
    const omitted = structuredClone(first);
    delete omitted.changes[field];
    cache.apply(omitted);
    assert.deepEqual(cache.checkpoint!.state[field], before.state[field]);
    cache.replace(before);
    const cleared = structuredClone(first);
    cleared.changes[field] = [];
    cache.apply(cleared);
    assert.deepEqual(cache.checkpoint!.state[field], []);
  });
}

test('checkpoint extension observations require an array when present', () => {
  const cache = new WorldViewCache(before.position.view);
  for (const invalid of [null, {}, '', 'not-an-array', false, 0]) {
    cache.replace(before);
    const checkpoint = structuredClone(before);
    (checkpoint.state as unknown as Record<string, unknown>).extensionObservations = invalid;
    assert.throws(() => cache.replace(checkpoint), /Invalid World extension observations/);
    assert.equal(cache.checkpoint, undefined);
    assert.throws(() => cache.apply(first), /checkpoint required/);
  }
});

test('delta extension observations reject non-array replacements and clear the cache', () => {
  const cache = new WorldViewCache(before.position.view);
  for (const invalid of [{}, '', 'not-an-array', false, 0]) {
    cache.replace(before);
    const change = structuredClone(first);
    (change.changes as unknown as Record<string, unknown>).extensionObservations = invalid;
    assert.throws(() => cache.apply(change), /Invalid World extension observations/);
    assert.equal(cache.checkpoint, undefined);
    assert.throws(() => cache.apply(first), /checkpoint required/);
  }
});

test('extension observation arrays can be omitted, replaced, emptied or explicitly removed', () => {
  const cache = new WorldViewCache(before.position.view);
  const checkpoint = structuredClone(before);
  const observations = [{ workspace: { observed: true }, scope: {} }];
  checkpoint.state.extensionObservations = observations;
  for (const replacement of [undefined, [{ workspace: { replacement: true }, scope: {} }], [], null]) {
    cache.replace(checkpoint);
    const change = structuredClone(first);
    change.changes.extensionObservations = replacement;
    cache.apply(change);
    assert.deepEqual(cache.checkpoint!.state.extensionObservations, replacement === null ? undefined : replacement ?? observations);
    assert.equal(cache.checkpoint!.position.revision, change.position.revision);
  }
  for (const value of [undefined, [], observations]) {
    checkpoint.state.extensionObservations = value;
    cache.replace(checkpoint);
    assert.deepEqual(cache.checkpoint!.state.extensionObservations, value);
  }
});

test('generated complete view and changes converge on independent fresh read', () => {
  const cache = new WorldViewCache(before.position.view);
  cache.replace(before);
  cache.apply(first);
  cache.apply(second);
  assert.deepEqual(cache.checkpoint, after);
  assert.equal(before.state.sessions.length, 1); // caller inputs remain unchanged
});

test('duplicate, stale and skipped revisions clear cached data until a checkpoint', () => {
  const cache = new WorldViewCache(before.position.view);
  cache.replace(before);
  assert.throws(() => cache.apply(second), /checkpoint required/);
  assert.equal(cache.checkpoint, undefined);
  cache.replace(before);
  cache.apply(first);
  assert.throws(() => cache.apply(first), /checkpoint required/);
  cache.replace(after);
  assert.throws(() => cache.apply(first), /checkpoint required/);
  assert.equal(cache.checkpoint, undefined);
});

test('viewer and organization switches discard retained view and refuse old reads', () => {
  for (const id of ['viewer-b', 'organization-b']) {
    const cache = new WorldViewCache(before.position.view);
    cache.replace(before);
    cache.changeView({ ...before.position.view, id });
    assert.equal(cache.checkpoint, undefined);
    assert.throws(() => cache.replace(before), /checkpoint required/);
    assert.throws(() => cache.apply(first), /checkpoint required/);
  }
});

test('conflicting removals and changed graph versions fail atomically', () => {
  const cache = new WorldViewCache(before.position.view);
  cache.replace(before);
  const change = structuredClone(first);
  change.changes.repositories.remove.push(change.changes.repositories.upsert[0].id);
  assert.throws(() => cache.apply(change), /Conflicting/);
  assert.equal(cache.checkpoint, undefined);
  cache.replace(before);
  const graphChange = structuredClone(first);
  graphChange.changes.graphs.upsert.push({ ...before.state.graphs[0], version: 'changed' });
  assert.throws(() => cache.apply(graphChange), /graph version/);
  assert.equal(cache.checkpoint, undefined);
});

test('wire object order is irrelevant and edits cannot mutate the retained view after publication', () => {
  const cache = new WorldViewCache(before.position.view);
  cache.replace(before);
  const change = structuredClone(first);
  const graph = before.state.graphs[0];
  change.changes.graphs.upsert.push(Object.fromEntries(Object.entries(graph).reverse()) as typeof graph);
  cache.apply(change);
  const retained = cache.checkpoint;
  change.changes.repositories.upsert[0].label = 'changed after publication';
  assert.deepEqual(cache.checkpoint, retained);
});

test('immutable graphs treat optional undefined properties as omitted at every object depth', () => {
  for (const undefinedInCheckpoint of [false, true]) {
    const checkpoint = structuredClone(before);
    const graph = checkpoint.state.graphs[0];
    delete graph.factory;
    graph.flow = { kind: 'loop', body: { kind: 'node', name: 'worker' } };
    graph.edges = [{ from: 'worker', to: 'worker' }];
    const decorated = structuredClone(graph);
    decorated.factory = undefined;
    decorated.nodes[0].model = undefined;
    decorated.edges[0].loop = undefined;
    if (decorated.flow?.kind === 'loop') {
      decorated.flow.max = undefined;
      decorated.flow.name = undefined;
    }
    const change = structuredClone(first);
    checkpoint.state.graphs[0] = undefinedInCheckpoint ? decorated : graph;
    change.changes.graphs.upsert.push(undefinedInCheckpoint ? graph : decorated);
    const cache = new WorldViewCache(checkpoint.position.view);
    cache.replace(checkpoint);
    cache.apply(change);
    assert.equal(cache.checkpoint!.position.revision, change.position.revision);
    assert.deepEqual(JSON.parse(JSON.stringify(cache.checkpoint!.state.graphs[0])), graph);
    const modified = structuredClone(second);
    const changedGraph = structuredClone(graph);
    changedGraph.nodes[0].model = 'different-model';
    modified.changes.graphs.upsert.push(changedGraph);
    assert.throws(() => cache.apply(modified), /Changed World graph version/);
    assert.equal(cache.checkpoint, undefined);
  }
  // Exercise an omitted flow as well as optional fields inside a supplied flow.
  const checkpoint = structuredClone(before);
  checkpoint.state.graphs[0].flow = undefined;
  const change = structuredClone(first);
  change.changes.graphs.upsert.push(JSON.parse(JSON.stringify(checkpoint.state.graphs[0])));
  const cache = new WorldViewCache(checkpoint.position.view);
  cache.replace(checkpoint);
  cache.apply(change);
  assert.equal(cache.checkpoint!.position.revision, change.position.revision);
});

test('extension replacement preserves JSON keys as data and can remove them on the next change', () => {
  const cache = new WorldViewCache(before.position.view);
  cache.replace(before);
  const change = structuredClone(first);
  change.changes.extensions = JSON.parse('{"__proto__":{"display":"metadata"},"future":true}');
  cache.apply(change);
  const state = cache.checkpoint!.state as typeof before.state & Record<string, unknown>;
  assert.equal(Object.getPrototypeOf(state), Object.prototype);
  assert.equal(Object.hasOwn(state, '__proto__'), true);
  assert.deepEqual(state['__proto__'], { display: 'metadata' });
  const remove = structuredClone(second);
  remove.changes.extensions = {};
  cache.apply(remove);
  assert.equal(Object.hasOwn(cache.checkpoint!.state, '__proto__'), false);
  assert.equal(Object.hasOwn(cache.checkpoint!.state, 'future'), false);
});

test('extension replacement requires a map and omission retains existing extensions', () => {
  const cache = new WorldViewCache(before.position.view);
  const checkpoint = structuredClone(before);
  Object.assign(checkpoint.state, { future: true });
  for (const invalid of [null, [], 'not-a-map']) {
    cache.replace(checkpoint);
    const change = structuredClone(first);
    (change.changes as unknown as Record<string, unknown>).extensions = invalid;
    assert.throws(() => cache.apply(change), /Invalid World extensions/);
    assert.equal(cache.checkpoint, undefined);
  }
  cache.replace(checkpoint);
  const omitted = structuredClone(first);
  delete omitted.changes.extensions;
  cache.apply(omitted);
  assert.equal((cache.checkpoint!.state as typeof before.state & Record<string, unknown>).future, true);
});
