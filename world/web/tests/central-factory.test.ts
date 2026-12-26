import assert from 'node:assert/strict';
import test from 'node:test';
import { areaToCamera } from '../src/camera';
import { createHitRegistry, hitAt } from '../src/hit-testing';
import { toWorldSnapshot, type WorldData, type WorldProfile, type WorldRun } from '../src/host/index';
import { toScreen } from '../src/iso-primitives';
import { factoryArchetype, factoryRoofClosure, worldProfileExceptions } from '../src/layers/profiles/central';
import { drawFactory } from '../src/layers/profiles/render';
import { collectLayerLabels, registerLayerHits } from '../src/layers/runtime';
import type { LayerLabel } from '../src/layers/types';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { applyStatusPayload } from '../src/snapshot-state';
import { makeStubCtx, testGeometry } from './skin-fixture';
import { testState } from './state-fixture';

const at = '2026-12-19T11:00:00Z';
const start = '2026-12-18T11:27:00Z';

function makeProfile(factoryId: string, name: string): WorldProfile {
  return {
    name,
    factoryId,
    graphId: `g-${factoryId}`,
    nodes: [
      { name: 'worker', kind: 'step', stage: 0 },
      { name: 'deliver', kind: 'delivery', stage: 1 },
    ],
    edges: [{ from: 'worker', to: 'deliver' }],
  };
}

function hostedScene(runs: WorldRun[]) {
  const state = testState();
  Object.assign(state.cam, { w: 1280, h: 720, scale: 0.72 });
  const data: WorldData = {
    at,
    repositories: [{
      id: 'zero-cloud',
      name: 'zero-cloud',
      profiles: [
        makeProfile('changes', 'Changes'),
        makeProfile('visitor', 'Visitor changes'),
        makeProfile('triage', 'Issue triage'),
      ],
    }],
    runs,
  };
  applyStatusPayload(state, toWorldSnapshot(data));
  state.world = buildWorld(state, createLayoutCache(), Date.parse(at), null);
  const comp = state.world.compounds[0];
  return { state, comp };
}

test('hosted factories get distinct architectural silhouettes and organize cleanly along an Industrial Avenue', () => {
  const { comp } = hostedScene([
    { id: 'r1', title: 'Fix API', startedAt: start, phase: 'running', repositoryId: 'zero-cloud', factoryId: 'changes', workers: [{ node: 'worker' }] },
  ]);
  const [changes, visitor, triage] = comp.profiles!;
  assert.equal(factoryArchetype(changes), 'assembly');
  assert.equal(factoryArchetype(visitor), 'conservatory');
  assert.equal(factoryArchetype(triage), 'sorting');
  // Organized non-overlapping row beside the village
  assert.ok(Math.hypot(changes.x - visitor.x, changes.y - visitor.y) > 4);
  assert.ok(Math.hypot(visitor.x - triage.x, visitor.y - triage.y) > 4);
});

test('active hosted factories stay open on the map while idle ones close their roof and lift on zoom', () => {
  const { state, comp } = hostedScene([
    { id: 'r1', title: 'Fix API', startedAt: start, phase: 'running', repositoryId: 'zero-cloud', factoryId: 'changes', workers: [{ node: 'worker' }] },
  ]);
  const [changes, visitor, triage] = comp.profiles!;

  // At village zoom (0.72): active Changes is open, idle Visitor & Triage are closed and quiet.
  Object.assign(state.cam, areaToCamera(visitor.x, visitor.y, 4, state.cam, { minScale: 0.72 }));
  state.cam.scale = 0.72;
  assert.equal(factoryRoofClosure(changes, state.cam), 0, 'active factory stays open on the map');
  assert.equal(factoryRoofClosure(visitor, state.cam), 1, 'idle factory closes its roof');
  assert.equal(factoryRoofClosure(triage, state.cam), 1, 'idle factory closes its roof');

  // Closed idle factory intercepts clicks at the building shell and hides floating pills.
  const hitsClosed = createHitRegistry();
  const envClosed = { ...testGeometry(makeStubCtx())._env, cam: state.cam, state, hits: hitsClosed };
  registerLayerHits(envClosed);
  const vStation = visitor.stations[0];
  const [vx, vy] = toScreen(state.cam, visitor.x + vStation.x, visitor.y + vStation.y, 14);
  assert.equal(hitAt(hitsClosed, vx, vy, state.cam)?.kind, 'layer:profiles');

  const labels: LayerLabel[] = [];
  collectLayerLabels({ state, cam: state.cam, actions: { openInspect() {} } as never, add: l => labels.push(l) });
  assert.ok(labels.some(l => l.html.includes('Changes')));
  assert.ok(!labels.some(l => l.html.includes('Visitor changes')), 'closed idle building stays free of floating pills');

  // Zooming close to an idle factory lifts its roof, while an idle neighbor off-center stays closed.
  Object.assign(state.cam, areaToCamera(visitor.x, visitor.y, 1.8, state.cam, { minScale: 1.6 }));
  assert.equal(factoryRoofClosure(visitor, state.cam), 0, 'centering on an idle factory lifts its roof');
  assert.ok(factoryRoofClosure(triage, state.cam) > 0.7, 'off-center idle neighbor keeps its roof closed');

  const g = testGeometry(makeStubCtx());
  g._env.state = state;
  g._env.cam = state.cam;
  Object.assign(g.cam, state.cam);
  drawFactory(g, changes, 1);
  drawFactory(g, visitor, 1);
  drawFactory(g, triage, 1);
});

test('cross-world exceptions surface awaiting and stalled hosted factories', () => {
  const { state } = hostedScene([
    { id: 'r1', title: 'Approve', startedAt: start, phase: 'suspended', reason: 'request', repositoryId: 'zero-cloud', factoryId: 'visitor' },
    { id: 'r2', title: 'Stuck', startedAt: start, phase: 'suspended', reason: 'command', repositoryId: 'zero-cloud', factoryId: 'changes' },
  ]);
  const ex = worldProfileExceptions(state.world);
  assert.equal(ex.awaiting.length, 1);
  assert.equal(ex.awaiting[0].profile.name, 'Visitor changes');
  assert.equal(ex.stalled.length, 1);
  assert.equal(ex.stalled[0].profile.name, 'Changes');
});
