import assert from 'node:assert/strict';
import test from 'node:test';
import { createAgentMotion } from '../src/agent-motion';
import { createDroneMotion } from '../src/drone-motion';
import type { ExternalAgent } from '../src/factory-types';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { collectExternalTargets, resolveCompoundAgentPoses } from '../src/render-agent-choreography';
import type { CompoundVillageFrame } from '../src/village-model';
import type { BuildingShell } from '../src/village-types';
import type { TownId } from '../src/repository-bindings';
import { testState } from './state-fixture';

const WHEN = '2026-12-09T12:00:00Z';

/** One town whose `web` folder stands as several buildings (`web/src`, `web/tests`, `web/src/hud`). */
function multiBuildingWorld(agents: ExternalAgent[]) {
  const state = testState();
  state.factories = [{
    factory: 'world', repoRoot: '/world', kind: 'repo',
    settlement: { totalCommits: 300, totalLoc: 500000, lastAt: WHEN },
    folders: [
      {
        name: 'web', loc: 180000, files: 120,
        children: [
          { name: 'src', path: 'web/src', loc: 100000, files: 60 },
          { name: 'tests', path: 'web/tests', loc: 40000, files: 30 },
          { name: 'hud', path: 'web/src/hud', loc: 25000, files: 20 },
        ],
      },
      { name: 'crates', loc: 140000, files: 90 },
      { name: 'docs', loc: 20000, files: 20 },
    ],
  }];
  state.externalAgents = agents;
  return { world: buildWorld(state, createLayoutCache(), Date.parse(WHEN)), nowMs: Date.parse(WHEN) };
}

const testsWorker: ExternalAgent = {
  id: 'agy:tests', harness: 'antigravity', title: 'Tests worker', state: 'working',
  attachedTo: 'world', folder: 'web', file: 'web/tests/labels.test.ts', action: 'edit_file: web/tests/labels.test.ts',
};

function shell(key: string, path: string, at: { x: number; y: number; rx: number; ry: number }, cutaway: number): BuildingShell {
  return {
    key, path, label: path, cx: at.x, cy: at.y, rx: at.rx, ry: at.ry, tall: 20, baseZ: 3, arch: 'foundry',
    townStyle: 'citadel', masonry: 0.6, roof: '#446', cutaway, hot: true, ruin: 0, rooms: [],
  };
}

/** A zoomed-in frame in which only the building `idx` of `web` is open, as village-model writes it for a cluster. */
function openClusterFrame(townId: TownId, idx: number, at: { x: number; y: number; rx: number; ry: number }, path: string, cutaway: number): CompoundVillageFrame {
  return {
    townId, repo: 'world', districtUnfold: new Map(), buildingCutaways: new Map([[`web:${idx}`, cutaway]]),
    shells: [shell(`web:${idx}`, path, at, cutaway)], zones: [], roads: [], overflows: [], missing: [], prefetch: false, transitioning: false,
    nodes: [{
      townId, kind: 'file', id: 'f:web/tests/labels.test.ts', path: 'web/tests/labels.test.ts', label: 'labels.test.ts',
      interior: { style: 'crate', rx: 0.04, ry: 0.04, floorZ: 3 },
      wx: at.x + 0.05, wy: at.y - 0.04, worldR: 0.04, worldScale: 0.06,
      alpha: 1, depth: 1, files: 1, loc: 200, tier: 2, hot: true, agents: ['agy'], activeFiles: ['web/tests/labels.test.ts'],
    }],
  };
}

test('an agent goes into its own open building in a multi-building district and keeps its walk key on zoom', () => {
  const { world } = multiBuildingWorld([testsWorker]);
  const comp = world.compounds[0];
  const web = comp.districtMap.get('web')!;
  const idx = web.subs.findIndex(s => s.module?.path === 'web/tests');
  assert.ok(idx >= 0 && web.subs.length > 1, 'web stands as several buildings');
  const testsSub = web.subs[idx];
  const item = comp.extWorking[0];
  assert.equal(item.building, 'web/tests', 'the agent stands at the building of its file');

  const frame = openClusterFrame(comp.townId, idx, testsSub, 'web/tests', 1);
  const [{ pose }] = resolveCompoundAgentPoses(comp, frame);
  assert.equal(pose.onFile, true, 'the open building cutaway brings the agent indoors though districtUnfold is empty');
  assert.equal(pose.fileNode?.path, 'web/tests/labels.test.ts');
  assert.ok(Math.hypot(pose.x - (testsSub.x + 0.05), pose.y - (testsSub.y - 0.04)) < 0.25, 'it stands beside the small crate, not outside the room');

  const closed = collectExternalTargets(world, new Map()).targets[0];
  const open = collectExternalTargets(world, new Map([[comp.townId, frame]])).targets[0];
  assert.equal(open.locationKey, closed.locationKey, 'zooming in does not make the agent walk');
  // Part way in, only the building's marker stands for the file: the key must still not change.
  const marker = openClusterFrame(comp.townId, idx, testsSub, 'web/tests', 0.3);
  marker.nodes = [{ ...marker.nodes[0], kind: 'ward', id: 'w:web/tests', path: 'web/tests', label: 'tests', interior: undefined }];
  const half = collectExternalTargets(world, new Map([[comp.townId, marker]])).targets[0];
  assert.equal(half.locationKey, closed.locationKey, 'a building marker standing for the file does not move the agent either');
});

test('a sibling building opening does not pull an agent indoors', () => {
  const { world } = multiBuildingWorld([testsWorker]);
  const comp = world.compounds[0];
  const web = comp.districtMap.get('web')!;
  const idx = web.subs.findIndex(s => s.module?.path === 'web/src');
  const frame = openClusterFrame(comp.townId, idx, web.subs[idx], 'web/src', 1);
  frame.nodes = [];
  const [{ pose }] = resolveCompoundAgentPoses(comp, frame);
  assert.equal(pose.onFile, false);
});

test('outside, a subagent drone circles the building its file is in', () => {
  const { world, nowMs } = multiBuildingWorld([{
    id: 'claude:parent', harness: 'claude', title: 'Parent', state: 'working', attachedTo: 'world',
    folder: 'crates', file: 'crates/lib.rs', action: 'Edit crates/lib.rs',
    subagents: [{ id: 'sub-hud', file: 'web/src/hud/Topbar.tsx', folder: 'web', action: 'Inspect Topbar' }],
  }]);
  const comp = world.compounds[0];
  const web = comp.districtMap.get('web')!;
  const hud = web.subs.find(s => s.module?.path === 'web/src/hud')!;
  const live = createAgentMotion().step(world, collectExternalTargets(world, new Map()).targets, { t: 0, nowMs, still: true });
  const drones = createDroneMotion();
  let frame = drones.step(live.agents, new Map(), { t: 0, nowMs, still: false });
  for (let i = 1; i <= 30; i++) frame = drones.step(live.agents, new Map(), { t: i * 0.05, nowMs: nowMs + i * 50, still: false });
  const [drone] = frame.drones;
  assert.equal(drone.phase, 'active');
  const away = Math.hypot(drone.x - hud.x, drone.y - hud.y);
  assert.ok(Math.abs(away - (Math.hypot(hud.rx, hud.ry) + 0.42)) < 0.35, `drone circles web/src/hud (${away.toFixed(2)} away)`);
});
