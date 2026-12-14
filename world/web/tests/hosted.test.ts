import assert from 'node:assert/strict';
import test from 'node:test';
import { toWorldSnapshot, type WorldData, type WorldProfile, type WorldRun } from '../src/host/index';
import { runLabel } from '../src/host/status';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { applyStatusPayload } from '../src/snapshot-state';
import { activeExpsFor } from '../src/selectors';
import { testState } from './state-fixture';

const at = '2026-12-13T11:59:00Z';
const start = '2026-12-13T11:00:00Z';
const profile: WorldProfile = {
  name: 'Changes', factoryId: 'fix', graphId: 'same',
  nodes: [{ name: 'write', kind: 'step', stage: 0 }, { name: 'check', kind: 'verifier', stage: 1 }],
  edges: [{ from: 'write', to: 'check' }],
};
const repo = { id: 'r', name: 'example', profiles: [profile, { ...profile, factoryId: 'build', canStart: true }] };
const running: WorldRun = {
  id: 'live', title: 'Working', startedAt: start, phase: 'running', repositoryId: 'r',
  factoryId: 'build', workers: [{ node: 'write' }], actions: ['steer', 'stop'],
};
const waiting: WorldRun = {
  id: 'question', title: 'Choose scope', startedAt: start, phase: 'suspended',
  repositoryId: 'r', factoryId: 'fix', reason: 'request', actions: ['answer'],
};
const data: WorldData = { at, repositories: [repo], runs: [waiting, running] };

test('a checkout-free host can light the right factory and keep a waiting run off the workstations', () => {
  const state = testState();
  const snapshot = toWorldSnapshot(data);
  applyStatusPayload(state, snapshot);
  const cache = createLayoutCache();
  const plots = () => buildWorld(state, cache, Date.parse(at), null).compounds[0].profiles!;
  const [fix, build] = plots();
  assert.equal(state.factories[0].checkoutRoot, null);
  assert.notEqual(fix.key, build.key);
  assert.equal(fix.attention, 'Awaiting input');
  assert.equal(fix.active, false);
  assert.equal(fix.runs[0]?.run, 'question');
  assert.equal(build.stations[0].runs[0]?.run, 'live');
  assert.equal(build.active, true);
  assert.equal(activeExpsFor(state, state.factories[0]).length, 2);
  const changed = { ...repo, profiles: [{ ...profile, name: 'Renamed', factoryId: 'build' }] };
  applyStatusPayload(state, toWorldSnapshot({ ...data, repositories: [changed] }));
  assert.equal(plots()[0].key, build.key);
  assert.deepEqual(plots()[0].runs.map(e => e.run), ['live'], 'deleted factory does not rebind');
  applyStatusPayload(state, toWorldSnapshot({ ...data, runs: [{ ...running, graphId: 'older' }] }));
  assert.ok(plots().every(p => !p.active), 'an obsolete graph cannot animate the new stations');
});

test('a hosted run keeps its identity across waits, parallel work and replay, without exposing later evidence', () => {
  const state = testState();
  const phases: [WorldRun, string][] = [
    [{ ...running, phase: 'queued' }, 'Queued'],
    [{ ...running, phase: 'admitted', waitingReason: 'capacity_unavailable' }, 'Waiting for capacity'],
    [{ ...running, phase: 'suspended', reason: 'command' }, 'Suspended'],
    [{ ...running, hasRequest: true }, 'Awaiting input'],
  ];
  for (const [run, label] of phases) {
    applyStatusPayload(state, toWorldSnapshot({ ...data, runs: [run] }));
    assert.equal(runLabel(state.expeditions[0].runDetails), label);
  }
  const done: WorldRun = {
    ...running, phase: 'finished', result: 'failed', reason: 'Verification failed', endedAt: at,
    history: { complete: true, executions: [{
      id: '1', node: 'write', instance: '1', attempt: 1, state: 'completed',
      startedAt: Date.parse(start), endedAt: Date.parse(at), outcome: { status: 'error' },
    }] },
  };
  applyStatusPayload(state, toWorldSnapshot({ ...data, runs: [done] }));
  assert.equal(state.expeditions.length, 0);
  const [replay] = activeExpsFor(state, state.factories[0], Date.parse(at) - 1000);
  assert.equal(replay.run, 'live');
  assert.equal(replay.runDetails?.active?.[0].node, 'write');
  assert.equal(replay.runDetails?.result, undefined);
  assert.equal(replay.runDetails?.allowedActions, undefined);
});

test('projection rejects ambiguous identities and omits host-only properties', () => {
  assert.throws(() => toWorldSnapshot({ ...data, runs: [running, running] }), /duplicate/);
  assert.throws(() => toWorldSnapshot({ ...data, repositories: [] }), /Unknown/);
  assert.throws(() => toWorldSnapshot({ ...data, repositories: [{ ...repo, profiles: [profile, profile] }] }), /duplicate/);
  const record = { ...running, token: 'private', workers: [{ node: 'write', prompt: 'private' }] };
  assert.ok(!JSON.stringify(toWorldSnapshot({ ...data, runs: [record] })).includes('private'));
});
