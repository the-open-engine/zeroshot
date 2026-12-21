import assert from 'node:assert/strict';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { pipelineCouriersFor } from '../src/layers/pipeline/couriers';
import { activePulseEvents, emitPulseEvent } from '../src/layers/pipeline/events';
import { branchRibbonColor, classifyAgentPosture } from '../src/layers/pipeline/model';
import { resolveAgentPose } from '../src/render-agent-choreography';
import { testState } from './state-fixture';

test('minimal repos render zero conditional pipeline landmarks; active repos populate compass sockets without moving districts', () => {
  const now = Date.parse('2026-12-09T11:00:00Z');
  const cache = createLayoutCache();
  const state = testState();
  state.factories = [
    {
      factory: 'solo-repo', kind: 'repo', repoRoot: '/tmp/solo',
      settlement: { totalLoc: 12000, totalCommits: 40, firstAt: '2026-01-01T00:00:00Z', lastAt: '2026-12-09T10:00:00Z' },
      folders: [{ name: 'src', loc: 10000, files: 18 }, { name: 'tests', loc: 2000, files: 5 }],
    },
  ];
  const quietWorld = buildWorld(state, cache, now);
  const quietComp = quietWorld.compounds[0];
  assert.equal(quietComp.pipeline?.backlogDepot, null);
  assert.equal(quietComp.pipeline?.prYard, null);
  assert.equal(quietComp.pipeline?.mergeGate, null);
  assert.equal(quietComp.pipeline?.releaseBeacon, null);
  assert.equal(quietComp.pipeline?.scrapyard, null);
  const beforeDistrict = { x: quietComp.districts[0].x, y: quietComp.districts[0].y };

  // Populate live pipeline data — districts must stay anchored in exact same coordinates!
  state.factories[0].pipeline = {
    state: 'ready',
    mainCi: 'failing',
    backlog: { total: 14, items: [{ number: 104, title: 'P0 bug', priority: 'p0', priorityRank: 0 }] },
    pullRequests: [
      { number: 91, title: 'Add gate', url: 'https://github.com/o/r/pull/91', branch: 'feat/gate', ci: 'passing', reviewDecision: 'APPROVED' },
      { number: 92, title: 'Fix CI', url: 'https://github.com/o/r/pull/92', branch: 'fix/ci', ci: 'failing' },
    ],
    mergeQueue: [{ position: 1, state: 'AWAITING_CHECKS', prNumber: 89, branch: 'feat/sockets' }],
    release: { tag: 'v0.4.0', publishedAt: '2026-12-09T06:00:00Z' },
    recentFailures: [{ id: 'fail-1', title: 'Watchdog rollback', kind: 'rollback', atMs: now - 3_600_000, ageHours: 1 }],
  };
  const busyWorld = buildWorld(state, cache, now);
  const busyComp = busyWorld.compounds[0];
  assert.equal(busyComp.districts[0].x, beforeDistrict.x);
  assert.equal(busyComp.districts[0].y, beforeDistrict.y);
  assert.ok(busyComp.pipeline?.backlogDepot);
  assert.equal(busyComp.pipeline?.prYard?.total, 2);
  assert.equal(busyComp.pipeline?.prYard?.bays[0].bayState, 'ready');
  assert.equal(busyComp.pipeline?.prYard?.bays[1].bayState, 'failing');
  assert.equal(busyComp.pipeline?.mergeGate, null, 'merge gate landmark is removed from the map');
  assert.equal(busyComp.pipeline?.releaseBeacon, null, 'release lighthouse is removed from the map');
  assert.equal(busyComp.pipeline?.scrapyard, null, 'scrapyard is removed from the map');
  assert.equal(busyComp.pipeline?.mainCi, 'failing');

  // Drain merge queue -> still emits Merged pulse event
  state.factories[0].pipeline.mergeQueue = [];
  buildWorld(state, cache, now + 5_000);
  const events = activePulseEvents(state, now + 5_200);
  assert.ok(events.some((e) => e.kind === 'merge' && e.text.includes('#89')));
});

test('branch ribbons link workers to PRs, postures classify honestly, and L2 village zoom relocates agents onto exact file doorsteps', () => {
  assert.equal(branchRibbonColor('main'), null);
  assert.equal(branchRibbonColor('feat/merge-gate'), branchRibbonColor('feat/merge-gate'));
  assert.equal(classifyAgentPosture({ state: 'working', action: 'Edit src/app.ts' }), 'editing');
  assert.equal(classifyAgentPosture({ state: 'working', action: 'Read src/app.ts' }), 'reading');
  assert.equal(classifyAgentPosture({ state: 'working', action: 'cargo test --workspace' }), 'testing');
  assert.equal(classifyAgentPosture({ state: 'working', steering: { permissionMode: 'readonly' } }), 'planning');
  assert.equal(classifyAgentPosture({ state: 'awaiting_input' }), 'waiting');
  assert.equal(classifyAgentPosture({ state: 'working', health: [{ kind: 'quiet-stall', severity: 'warning', label: 'Quiet', detail: '10m' }] }), 'stalled');

  const state = testState();
  state.factories = [{
    factory: 'demo', kind: 'repo', repoRoot: '/tmp/demo',
    settlement: { totalLoc: 8000, totalCommits: 20, firstAt: '2026-01-01T00:00:00Z', lastAt: '2026-12-09T10:00:00Z' },
    folders: [{ name: 'src', loc: 8000, files: 10 }],
  }];
  state.externalAgents = [{
    id: 'a1', title: 'Claude', harness: 'claude', state: 'working', attachedTo: 'demo',
    folder: 'src', file: 'src/render.ts', action: 'Edit src/render.ts', branch: 'feat/merge-gate',
  }];
  const world = buildWorld(state, createLayoutCache(), Date.parse('2026-12-09T11:00:00Z'));
  const comp = world.compounds[0];
  const item = comp.extWorking[0];
  const frame = {
    townId: '0', repo: 'demo', districtUnfold: new Map([['src', 1]]), zones: [], roads: [], overflows: [], missing: [], prefetch: false, transitioning: false,
    nodes: [{
      townId: '0', id: 'file:src/render.ts', kind: 'file' as const, path: 'src/render.ts', label: 'render.ts',
      wx: 4.5, wy: -2.2, worldR: 0.45, worldScale: 1, alpha: 1, depth: 1, files: 1, loc: 300, tier: 2, hot: true, agents: ['Claude'], activeFiles: ['src/render.ts'],
    }],
  };
  const pose = resolveAgentPose(item, comp, frame, 0, 1);
  assert.equal(pose.onFile, true);
  assert.ok(Math.hypot(pose.x - 4.5, pose.y - (-2.2)) < 0.65, 'agent should stand on the file doorstep');
  assert.equal(pose.posture, 'editing');
  assert.equal(pose.ribbonColor, branchRibbonColor('feat/merge-gate'));
  assert.equal(classifyAgentPosture({ state: 'working', posture: 'testing', action: 'Read a.ts' }), 'testing');
});

test('pipeline couriers traverse routed perimeter streets and timeline replay projects historical failures and releases', () => {
  const now = Date.parse('2026-12-09T12:00:00Z');
  const tFail = Date.parse('2026-12-07T10:00:00Z');
  const tRelease = Date.parse('2026-12-08T12:00:00Z');
  const state = testState();
  state.factories = [{
    factory: 'replay-repo', kind: 'factory', repoRoot: '/tmp/replay',
    settlement: {
      totalLoc: 14000, totalCommits: 50, firstAt: '2026-12-06T10:00:00Z', lastAt: '2026-12-09T12:00:00Z',
      timeline: [
        { at: '2026-12-06T10:00:00Z', total: 10, totalLoc: 10000, folders: { src: 10 }, folderLoc: { src: 10000 } },
        { at: '2026-12-09T12:00:00Z', total: 50, totalLoc: 14000, folders: { src: 50 }, folderLoc: { src: 14000 } },
      ],
    },
    folders: [{ name: 'src', loc: 14000, files: 24 }],
    runTimeline: [{ id: 'r-fail', title: 'Bad build', outcome: 'failed', started: '2026-12-07T09:50:00Z', ended: '2026-12-07T10:00:00Z', startedMs: tFail - 600_000, endedMs: tFail }],
    pipeline: {
      state: 'ready', mainCi: 'passing',
      backlog: { total: 5, items: [{ number: 1, title: 'Ship courier', priority: 'p1', priorityRank: 1 }] },
      pullRequests: [{ number: 88, title: 'Add couriers', url: 'https://github.com/o/r/pull/88', branch: 'feat/couriers', ci: 'passing', reviewDecision: 'APPROVED' }],
      mergeQueue: [{ position: 1, state: 'AWAITING_CHECKS', prNumber: 88, branch: 'feat/couriers' }],
      release: { tag: 'v0.5.0', publishedAt: new Date(tRelease).toISOString() },
    },
  }];
  state.externalAgents = [{ id: 'a1', title: 'Claude', harness: 'claude', state: 'working', attachedTo: 'replay-repo', folder: 'src', action: 'Edit src/a.ts' }];
  const liveWorld = buildWorld(state, createLayoutCache(), now, null);
  const comp = liveWorld.compounds[0];
  assert.deepEqual(pipelineCouriersFor(state, comp, 1.5, now, false), [], 'no decorative couriers without a real pulse event');
  // Opening a real PR dispatches a one-shot pr courier along routed streets
  state.factories[0].pipeline!.pullRequests!.push({ number: 99, title: 'Real PR', url: 'https://github.com/o/r/pull/99', branch: 'feat/real-motion', ci: 'passing', reviewDecision: 'APPROVED' });
  const afterDiff = buildWorld(state, createLayoutCache(), now + 1000, null);
  const diffCouriers = pipelineCouriersFor(state, afterDiff.compounds[0], 2.0, now + 1500, false);
  assert.ok(diffCouriers.some((c) => c.kind === 'pr'), 'real newly opened PR dispatches a pr courier');

  emitPulseEvent(state, { townId: comp.townId, kind: 'claim', text: 'Claimed #1', tone: 'warn', x: comp.cx, y: comp.cy, z: 30, atMs: now - 400, durationMs: 2_400 });
  const couriers = pipelineCouriersFor(state, comp, 1.5, now, false);
  assert.ok(couriers.some((c) => c.kind === 'claim'), 'real claim event courier');

  // Replay keeps removed landmarks absent and keeps trees outside the courtyard
  state.tlLive = false;
  state.tlWinStart = tFail - 86_400_000;
  state.tlWinEnd = now;
  const atFail = tFail + 2 * 3_600_000;
  state.tlFrac = (atFail - state.tlWinStart) / (state.tlWinEnd - state.tlWinStart);
  const replayAtFail = buildWorld(state, createLayoutCache(), now);
  assert.equal(replayAtFail.compounds[0].pipeline?.scrapyard, null);
  assert.equal(replayAtFail.compounds[0].pipeline?.releaseBeacon, null);

  // Pipeline roads connect cleanly to landmark frontages (no dead-end stubs)
  const prRoute = comp.pipelineRoutes?.find((r) => r.kind === 'pr');
  const prYard = comp.pipeline?.prYard;
  assert.ok(prRoute && prYard);
  const prEnd = prRoute.pts.at(-1)!;
  assert.ok(Math.hypot(prEnd[0] - prYard.x, prEnd[1] - prYard.y) <= 1.0, 'PR road reaches PR yard frontage');

  // Sibling branches get distinct ribbon colors
  const ribbonSet = new Set([
    branchRibbonColor('feat/merge-gate'),
    branchRibbonColor('feat/cutaway-polish'),
    branchRibbonColor('fix/stream-backpressure'),
  ]);
  assert.equal(ribbonSet.size, 3, 'sibling branches should not collide on ribbon color');

  // Trees stay outside the paved factory courtyard even at low historical maturity
  const earlyComp = replayAtFail.compounds[0];
  const insidePlaza = replayAtFail.trees.filter(([x, y]) => Math.hypot(x + 0.5 - earlyComp.cx, y + 0.5 - earlyComp.cy) < 2.8);
  assert.equal(insidePlaza.length, 0, 'no trees inside factory courtyard during replay');
});
