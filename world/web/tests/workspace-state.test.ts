import assert from 'node:assert/strict';
import test from 'node:test';
import { workspaceFixture, workspaceState, workspaceActivityFixture } from '../src/generated/workspace-fixture';
import { readSnapshot } from '../src/snapshot-contract';
import { attachedTownId, factoryById, townIdOf } from '../src/repository-bindings';
import { factoryLabel } from '../src/factory-types';
import { applyStatusPayload } from '../src/snapshot-state';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { externalAgentsAt } from '../src/projection-agents';
import { paletteTargets } from '../src/palette-targets';
import type { WorldApp } from '../src/app-types';
import { testState } from './state-fixture';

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

test('shared native profiles become searchable buildings while runs stay in their actual repository', () => {
  const state = testState();
  applyStatusPayload(state, structuredClone(workspaceActivityFixture));
  const shared = state.factories.find(f => factoryLabel(f) === 'Shared')!;
  const managed = state.expeditionTimeline.find(r => r.title === 'Managed')!;
  state.world = buildWorld(state, createLayoutCache(), Date.parse('2026-01-01T00:00:30Z'), null);
  const floors = state.world.compounds.flatMap(c => (c.profiles ?? []).map(p => ({ town: factoryLabel(c.f), p })));
  assert.deepEqual(floors.map(f => f.town).sort(), ['First', 'Second']);
  assert.ok(floors.every(f => f.p.factoryId === shared.factory));
  assert.deepEqual(floors.find(f => f.town === 'First')!.p.runs, []);
  assert.deepEqual(floors.find(f => f.town === 'Second')!.p.runs.map(r => r.run), [managed.run]);
  assert.equal(floors.find(f => f.town === 'Second')!.p.stations[0].runs[0]?.run, managed.run);
  assert.equal(managed.runDetails?.active?.length, 2, 'sibling executions keep their distinct identities');
  const targets = paletteTargets({ state } as WorldApp).filter(t => t.section === 'Graph profiles');
  assert.equal(targets.length, 2);
  assert.equal(new Set(targets.map(t => t.id)).size, 2);
  const second = state.factories.find(f => factoryLabel(f) === 'Second')!;
  const original = second.graphProfiles![0];
  second.graphProfiles!.push({ ...original, name: '2', graphId: 'replacement', nodes: [{ name: 'replacement', kind: 'worker', stage: 0 }] });
  state.world = buildWorld(state, createLayoutCache(), Date.parse('2026-01-01T00:00:30Z'), null);
  const versions = state.world.compounds.find(c => c.f.factory === second.factory)!.profiles!;
  assert.equal(new Set(versions.map(p => p.key)).size, 2);
  assert.deepEqual(versions.find(p => p.graphId === original.graphId)!.runs.map(r => r.run), [managed.run]);
  assert.deepEqual(versions.find(p => p.graphId === 'replacement')!.runs, []);
});

test('native sessions appear live and replay their own evidence without borrowing live state', () => {
  const state = testState();
  applyStatusPayload(state, structuredClone(workspaceFixture));
  const start = Date.parse('2026-01-01T00:00:00Z');
  const live = externalAgentsAt(state, null);
  assert.deepEqual(live.map(s => s.title), ['Outside a run']);
  assert.equal(live[0].state, 'working');
  assert.equal(externalAgentsAt(state, start - 1).length, 0);
  const replay = externalAgentsAt(state, start + 30_000);
  assert.equal(replay.find(s => s.title === 'Outside a run')?.state, 'working');
  assert.equal(replay.find(s => s.title === 'Outside a run')?.file, 'src/lib.rs');
  assert.equal(replay.find(s => s.title === 'Managed session')?.state, 'working');
  assert.equal(externalAgentsAt(state, start + 120_000).some(s => s.title === 'Managed session'), false);
  for (const epoch of [start + 60_000, start + 86_400_000]) {
    assert.equal(externalAgentsAt(state, epoch).some(s => s.title === 'Managed session'), false);
    const world = buildWorld(state, createLayoutCache(), epoch, epoch);
    const second = world.compounds.find(c => factoryLabel(c.f) === 'Second')!;
    assert.equal(second.extWorking.some(a => a.a.title === 'Managed session'), false);
  }
  for (const epoch of [null, start + 30_000]) {
    const world = buildWorld(state, createLayoutCache(), start + 30_000, epoch);
    const first = world.compounds.find(c => factoryLabel(c.f) === 'First')!;
    assert.ok(first.extWorking.some(a => a.a.title === 'Outside a run'));
    const second = world.compounds.find(c => factoryLabel(c.f) === 'Second')!;
    assert.equal(second.extWorking.some(a => a.a.title === 'Managed session'), epoch !== null);
  }
});
