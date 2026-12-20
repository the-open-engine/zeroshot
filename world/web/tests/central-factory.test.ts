import assert from 'node:assert/strict';
import test from 'node:test';
import { areaToCamera } from '../src/camera';
import { createHitRegistry, hitAt } from '../src/hit-testing';
import { toWorldSnapshot, type WorldData, type WorldProfile, type WorldRun } from '../src/host/index';
import { toScreen } from '../src/iso-primitives';
import { centralCutaway, liveStageBays, profileBayPose, worldProfileExceptions } from '../src/layers/profiles/central';
import { drawFactory } from '../src/layers/profiles/render';
import { collectLayerLabels, registerLayerHits } from '../src/layers/runtime';
import type { LayerLabel } from '../src/layers/types';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { selectOnMap } from '../src/map-selection';
import { applyStatusPayload } from '../src/snapshot-state';
import { registerWorldHits } from '../src/world-hits';
import type { WorldApp } from '../src/app-types';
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

function hostedScene(runs: WorldRun[], profiles?: WorldProfile[]) {
  const state = testState();
  Object.assign(state.cam, { w: 1280, h: 720, scale: 0.55 });
  const data: WorldData = {
    at,
    repositories: [{
      id: 'zero-cloud',
      name: 'zero-cloud',
      profiles: profiles ?? [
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

test('hosted factories anchor inside the central building and keep idle factories off the Live Stage', () => {
  const { state, comp } = hostedScene([
    { id: 'r1', title: 'Fix API', startedAt: start, phase: 'running', repositoryId: 'zero-cloud', factoryId: 'changes', workers: [{ node: 'worker' }] },
  ]);
  const profiles = comp.profiles!;
  assert.equal(profiles.length, 3);
  for (const p of profiles) {
    assert.equal(p.central, true);
    assert.equal(p.x, comp.cx);
    assert.equal(p.y, comp.cy);
    assert.equal(p.approach, undefined, 'central hosted factories do not create outdoor outpost tracks');
  }
  const stage = liveStageBays(profiles);
  assert.deepEqual(stage.map(p => p.name), ['Changes'], 'idle factories stay off the Live Stage');

  // Pinning an idle factory brings it onto the stage without moving lasting coordinates.
  const triage = profiles.find(p => p.name === 'Issue triage')!;
  const withPinned = liveStageBays(profiles, triage.key);
  assert.deepEqual(withPinned.map(p => p.name), ['Changes', 'Issue triage']);
});

test('all-idle village shows one calm floor inside the central building when zoomed in', () => {
  const { state, comp } = hostedScene([]);
  Object.assign(state.cam, areaToCamera(comp.cx, comp.cy, 2, state.cam, { minScale: 1.6 }));
  assert.equal(centralCutaway(state.cam, comp), 1);
  const visible = comp.profiles!.filter(p => profileBayPose(p, state).visible);
  assert.equal(visible.length, 1);
  assert.equal(visible[0].name, 'Changes');
});

test('closed central building blocks hidden interior hits and opens on click to reveal Live Stage', () => {
  const { state, comp } = hostedScene([
    { id: 'r1', title: 'Fix API', startedAt: start, phase: 'running', repositoryId: 'zero-cloud', factoryId: 'changes', workers: [{ node: 'worker' }] },
  ]);
  // Closed at village zoom (0.55)
  Object.assign(state.cam, areaToCamera(comp.cx, comp.cy, 6, state.cam, { minScale: 0.55 }));
  state.cam.scale = 0.55;
  assert.equal(centralCutaway(state.cam, comp), 0);

  const hitsClosed = createHitRegistry();
  const envClosed = { ...testGeometry(makeStubCtx())._env, cam: state.cam, state, hits: hitsClosed };
  registerWorldHits(envClosed, state.world!, 0);
  registerLayerHits(envClosed);
  const [cx, cy] = toScreen(state.cam, comp.cx, comp.cy, 12);
  const closedHit = hitAt(hitsClosed, cx, cy, state.cam);
  assert.equal(closedHit?.kind, 'factory', 'closed central building intercepts clicks before hidden interior stations');

  const labelsClosed: LayerLabel[] = [];
  collectLayerLabels({ state, cam: state.cam, actions: { openInspect() {} } as never, add: l => labelsClosed.push(l) });
  assert.equal(labelsClosed.length, 0, 'no interior profile badges leak through the closed roof');

  // Clicking the closed central building zooms smoothly into the open Live Stage.
  const app = {
    state,
    hud: { actions: { redraw() {} } },
    viewport: {
      clearHover() {},
      focusOn(townId: string) { state.focusTownId = townId; },
      focusWorldArea(x: number, y: number, radius: number, { minScale }: { minScale: number }) {
        Object.assign(state.cam, areaToCamera(x, y, radius, state.cam, { minScale }));
      },
    },
  } as unknown as WorldApp;
  selectOnMap(app, closedHit!);
  assert.equal(state.inspect, null);
  assert.ok(centralCutaway(state.cam, comp) >= 0.99, 'clicking the closed building opens the roof cutaway');

  // Now open: interior stations and run units are clickable, and only Changes renders a badge.
  const hitsOpen = createHitRegistry();
  const envOpen = { ...testGeometry(makeStubCtx())._env, cam: state.cam, state, hits: hitsOpen };
  registerWorldHits(envOpen, state.world!, 0);
  registerLayerHits(envOpen);
  const changes = comp.profiles!.find(p => p.name === 'Changes')!;
  const worker = changes.stations.find(s => s.name === 'worker')!;
  const [wx, wy] = toScreen(state.cam, comp.cx + worker.x, comp.cy + worker.y, 14);
  const stationHit = hitAt(hitsOpen, wx, wy, state.cam);
  assert.equal(stationHit?.step, 'worker');

  const labelsOpen: LayerLabel[] = [];
  collectLayerLabels({ state, cam: state.cam, actions: { openInspect() {} } as never, add: l => labelsOpen.push(l) });
  assert.equal(labelsOpen.length, 1);
  assert.match(labelsOpen[0].html, /Changes/);

  // Direct draw succeeds without error on the open Live Stage.
  const g = testGeometry(makeStubCtx());
  g._env.state = state;
  g._env.cam = state.cam;
  Object.assign(g.cam, state.cam);
  drawFactory(g, changes, 1);
});

test('multi-bay Live Stage places 2-4 simultaneous active factories without overlapping centers and surfaces exceptions', () => {
  const { state, comp } = hostedScene(
    [
      { id: 'r1', title: 'Approve release', startedAt: start, phase: 'suspended', reason: 'request', repositoryId: 'zero-cloud', factoryId: 'release' },
      { id: 'r2', title: 'Deliver PR', startedAt: start, phase: 'suspended', reason: 'command', repositoryId: 'zero-cloud', factoryId: 'changes' },
      { id: 'r3', title: 'Audit secrets', startedAt: start, phase: 'running', repositoryId: 'zero-cloud', factoryId: 'security', workers: [{ node: 'worker' }] },
    ],
    [
      makeProfile('changes', 'Changes'),
      makeProfile('release', 'Release cut'),
      makeProfile('security', 'Security audit'),
      makeProfile('visitor', 'Visitor changes'),
      makeProfile('triage', 'Issue triage'),
    ],
  );
  Object.assign(state.cam, areaToCamera(comp.cx, comp.cy, 2, state.cam, { minScale: 1.8 }));

  const poses = comp.profiles!.map(p => ({ name: p.name, pose: profileBayPose(p, state) }));
  const visible = poses.filter(p => p.pose.visible);
  assert.deepEqual(visible.map(v => v.name).sort(), ['Changes', 'Release cut', 'Security audit'], 'only the 3 live factories appear; 2 idle stay off stage');
  for (let i = 0; i < visible.length; i++) {
    for (let j = i + 1; j < visible.length; j++) {
      const d = Math.hypot(visible[i].pose.x - visible[j].pose.x, visible[i].pose.y - visible[j].pose.y);
      assert.ok(d > 1.5, 'live bays keep clean separation inside the central hall');
    }
  }

  const exceptions = worldProfileExceptions(state.world);
  assert.equal(exceptions.awaiting.length, 1);
  assert.equal(exceptions.awaiting[0].profile.name, 'Release cut');
  assert.equal(exceptions.stalled.length, 1);
  assert.equal(exceptions.stalled[0].profile.name, 'Changes');
});
