import assert from 'node:assert/strict';
import test from 'node:test';
import { workspaceFixture, workspaceState } from '../src/generated/workspace-fixture';
import { readSnapshot } from '../src/snapshot-contract';
import { attachedTownId, factoryById, townIdOf } from '../src/repository-bindings';
import { factoryLabel } from '../src/factory-types';

test('the generated native fixture preserves explicit associations at the browser boundary', () => {
  const snapshot = readSnapshot(JSON.parse(JSON.stringify(workspaceFixture)));
  if (snapshot.loading) throw new Error('Expected a complete fixture');
  assert.ok(snapshot.factories);
  assert.ok(snapshot.expeditionTimeline);
  assert.ok(snapshot.externalAgentTimeline);
  assert.deepEqual(snapshot.workspaces, [workspaceState]);
  const repositories = snapshot.factories.filter(f => f.kind === 'repo');
  const factories = snapshot.factories.filter(f => f.kind === 'factory');
  assert.equal(repositories.length, 3);
  assert.equal(factories.length, 2);
  const shared = factories.find(f => factoryLabel(f) === 'Shared')!;
  assert.equal(shared.targets?.length, 2);
  const managed = snapshot.expeditionTimeline.find(r => r.title === 'Managed')!;
  assert.equal(managed.checkoutRoot, '/synthetic/checkouts/second');
  assert.equal(managed.revision, 'admitted-revision');
  const town = attachedTownId(snapshot.factories, managed);
  assert.equal(factoryLabel(factoryById(snapshot.factories, town)), 'Second');
  assert.notEqual(town, townIdOf(shared));
  assert.equal(shared.runTimeline?.length, 1);
  assert.equal(shared.history?.length, 1);
  assert.equal(snapshot.expeditionTimeline.filter(r => r.title === 'Other source').length, 1);
  assert.equal(snapshot.externalAgentTimeline.find(s => s.title === 'Outside a run')?.managed, undefined);
});

test('renaming or reusing display labels keeps renderer identity and explicit routing', () => {
  const factories = workspaceFixture.factories.map(f => ({ ...f, displayName: 'Same label' }));
  assert.equal(new Set(factories.map(townIdOf)).size, factories.length);
  for (let i = 0; i < factories.length; i++) {
    assert.equal(townIdOf(factories[i]), townIdOf(workspaceFixture.factories[i]));
    assert.equal(factoryLabel(factories[i]), 'Same label');
  }
  const run = workspaceFixture.expeditionTimeline.find(r => r.title === 'Managed')!;
  assert.equal(attachedTownId(factories, run), attachedTownId(workspaceFixture.factories, run));
  assert.equal(factoryLabel({ factory: 'v1 label' }), 'v1 label');
});

test('native state is additive to saved v1 snapshots and requires an array when supplied', () => {
  const legacy = { schemaVersion: 1, factories: [], future: { intact: true } };
  assert.deepEqual(readSnapshot(legacy), legacy);
  for (const workspaces of [null, {}, 'private']) {
    assert.throws(() => readSnapshot({ ...legacy, workspaces }), /array for workspaces/);
  }
});
