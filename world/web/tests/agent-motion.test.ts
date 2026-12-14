import assert from 'node:assert/strict';
import test from 'node:test';
import { createAgentMotion } from '../src/agent-motion';
import { buildAgentPath } from '../src/agent-path';
import { createCrewMotion, crewMotionKey } from '../src/crew-motion';
import { createDroneMotion } from '../src/drone-motion';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { distPtSeg, townFootprintR } from '../src/math';
import { collectExternalTargets } from '../src/render-agent-choreography';
import { testState } from './state-fixture';

function twoRepoWorld(agentPatch: Partial<{ attachedTo: string; folder: string; file: string; state: string; action: string }> = {}) {
  const state = testState();
  const when = '2026-12-09T12:00:00Z';
  const folders = ['src', 'web', 'docs', 'ops', 'tests'].map(name => ({ name, loc: 80000, files: 120 }));
  state.factories = ['alpha', 'beta'].map(factory => ({
    factory, repoRoot: '/' + factory, kind: 'repo', folders,
    settlement: { totalCommits: 90, totalLoc: 400000, lastAt: when },
  }));
  state.relations = [{ from: 'alpha', to: 'beta' }];
  state.externalAgents = [{
    id: 'claude-1',
    title: 'Claude',
    harness: 'claude',
    attachedTo: agentPatch.attachedTo ?? 'alpha',
    folder: agentPatch.folder ?? 'src',
    file: agentPatch.file,
    state: agentPatch.state ?? 'idle',
    action: agentPatch.action ?? 'Edit src/app.ts',
  }];
  return { state, world: buildWorld(state, createLayoutCache(), Date.parse(when)), nowMs: Date.parse(when) };
}

test('street paths route around the town core and cross-repo moves follow regional roads', () => {
  const { world } = twoRepoWorld({ state: 'working', folder: 'src' });
  const alpha = world.compounds[0];
  const beta = world.compounds[1];
  const d0 = alpha.districts[0];
  const opposite = alpha.districts.reduce((best, d) =>
    Math.hypot(d.x - d0.x, d.y - d0.y) > Math.hypot(best.x - d0.x, best.y - d0.y) ? d : best, d0);
  const townPath = buildAgentPath(world, { x: d0.x, y: d0.y, townId: alpha.townId, districtName: d0.name }, { x: opposite.x, y: opposite.y, townId: alpha.townId, districtName: opposite.name });
  assert.equal(townPath.regime, 'town');
  assert.ok(townPath.pts.length >= 3, 'cross-town path stitches street waypoints instead of cutting straight through');
  const coreR = townFootprintR(alpha.maturity);
  for (let i = 1; i < townPath.pts.length; i++) {
    const seg = [...townPath.pts[i - 1], ...townPath.pts[i]];
    assert.ok(distPtSeg(alpha.cx, alpha.cy, seg) >= coreR - 0.15, 'town path avoids cutting through the town center');
  }

  const repoPath = buildAgentPath(world, { x: alpha.cx, y: alpha.cy, townId: alpha.townId }, { x: beta.cx, y: beta.cy, townId: beta.townId });
  assert.equal(repoPath.regime, 'world');
  assert.ok(repoPath.pts.length >= world.repoRoads[0].pts.length, 'cross-repo path follows regional road');
});

test('external agent walks smoothly from idle bench to work, across districts, and back to bench', () => {
  const motion = createAgentMotion();
  const emptyFrames = new Map();
  const s0 = twoRepoWorld({ state: 'idle' });
  const t0 = collectExternalTargets(s0.world, emptyFrames).targets;

  // Initial load snaps straight onto bench with zero fake walk.
  const f0 = motion.step(s0.world, t0, { t: 10, nowMs: s0.nowMs, still: false });
  assert.equal(f0.moving, false);
  const seated = f0.byId.get('claude-1')!;
  assert.equal(seated.phase, 'seated');
  const benchPos = { x: seated.x, y: seated.y };

  // After a quiet 10s gap, waking up to work must start a real walk (not teleport!).
  const s1 = twoRepoWorld({ state: 'working', folder: 'src', action: 'Edit src/main.ts' });
  const t1 = collectExternalTargets(s1.world, emptyFrames).targets;
  const f1 = motion.step(s1.world, t1, { t: 20, nowMs: s0.nowMs + 10_000, still: false });
  assert.equal(f1.moving, true);
  assert.equal(f1.byId.get('claude-1')!.phase, 'walking');
  assert.ok(Math.hypot(f1.byId.get('claude-1')!.x - benchPos.x, f1.byId.get('claude-1')!.y - benchPos.y) < 0.01);

  // Advance frames at 20 Hz; the agent moves progressively and its arrival effects end cleanly.
  let prev = { x: f1.byId.get('claude-1')!.x, y: f1.byId.get('claude-1')!.y };
  let moved = 0;
  let cur = f1;
  for (let i = 1; i <= 85; i++) {
    cur = motion.step(s1.world, t1, { t: 20 + i * 0.05, nowMs: s0.nowMs + 10_000 + i * 50, still: false });
    const ag = cur.byId.get('claude-1')!;
    moved += Math.hypot(ag.x - prev.x, ag.y - prev.y);
    prev = { x: ag.x, y: ag.y };
  }
  const arrived = cur.byId.get('claude-1')!;
  assert.equal(arrived.phase, 'working');
  assert.equal(arrived.settle, 1, 'arrival settle completes cleanly');
  assert.equal(arrived.wake.length, 0, 'footfall dust puffs expire cleanly after arrival');
  assert.equal(cur.moving, false);
  assert.ok(moved > 1.5, 'agent walked along the street');

  // Returning to idle walks back to the bench before switching to seated pose.
  const fBack = motion.step(s0.world, t0, { t: 24.3, nowMs: s0.nowMs + 14_300, still: false });
  assert.equal(fBack.byId.get('claude-1')!.phase, 'walking', 'returning to bench walks instead of snapping');
  for (let i = 1; i <= 85; i++) {
    cur = motion.step(s0.world, t0, { t: 24.3 + i * 0.05, nowMs: s0.nowMs + 14_300 + i * 50, still: false });
  }
  assert.equal(cur.byId.get('claude-1')!.phase, 'seated');
  assert.ok(Math.hypot(cur.byId.get('claude-1')!.x - benchPos.x, cur.byId.get('claude-1')!.y - benchPos.y) < 0.05);
});

test('mid-stride retargeting continues from live position and cross-repo switches activate transit mode', () => {
  const motion = createAgentMotion();
  const emptyFrames = new Map();
  const sA = twoRepoWorld({ state: 'working', attachedTo: 'alpha', folder: 'src', action: 'Edit src/a.ts' });
  const tA = collectExternalTargets(sA.world, emptyFrames).targets;
  motion.step(sA.world, tA, { t: 0, nowMs: sA.nowMs, still: false });

  // Start walking to docs/
  const sB = twoRepoWorld({ state: 'working', attachedTo: 'alpha', folder: 'docs', action: 'Edit docs/b.md' });
  const tB = collectExternalTargets(sB.world, emptyFrames).targets;
  motion.step(sB.world, tB, { t: 0.05, nowMs: sA.nowMs + 50, still: false });
  const mid = motion.step(sB.world, tB, { t: 0.35, nowMs: sA.nowMs + 350, still: false }).byId.get('claude-1')!;
  assert.equal(mid.phase, 'walking');
  const midPos = { x: mid.x, y: mid.y };

  // Retarget mid-walk to repo beta -> must start from live midPos and set transit=true!
  const sC = twoRepoWorld({ state: 'working', attachedTo: 'beta', folder: 'web', action: 'Edit web/c.ts' });
  const tC = collectExternalTargets(sC.world, emptyFrames).targets;
  const retargeted = motion.step(sC.world, tC, { t: 0.40, nowMs: sA.nowMs + 400, still: false }).byId.get('claude-1')!;
  assert.equal(retargeted.phase, 'walking');
  assert.equal(retargeted.transit, true, 'cross-repo move uses fast transit mode');
  assert.ok(Math.hypot(retargeted.x - midPos.x, retargeted.y - midPos.y) < 3.0, 'retarget continues from live position without teleporting');
});

test('rapid read bursts emit a scan pulse instead of twitching, then walk if the agent dwells', () => {
  const motion = createAgentMotion();
  const emptyFrames = new Map();
  const s0 = twoRepoWorld({ state: 'working', folder: 'src', file: 'src/a.ts', action: 'Edit src/a.ts' });
  const t0 = collectExternalTargets(s0.world, emptyFrames).targets;
  motion.step(s0.world, t0, { t: 1, nowMs: s0.nowMs, still: false });
  const anchor = { x: t0[0].x, y: t0[0].y };

  // Read another file inside the same district -> body stays planted and emits scanPulse.
  const readTarget = [{ ...t0[0], x: anchor.x + 1.5, y: anchor.y + 0.5, locationKey: 'work:0:src:src/b.ts', posture: 'reading' as const }];
  const fBurst = motion.step(s0.world, readTarget, { t: 1.1, nowMs: s0.nowMs + 100, still: false });
  const agBurst = fBurst.byId.get('claude-1')!;
  assert.equal(agBurst.phase, 'working', 'body stays planted during initial read burst');
  assert.ok(agBurst.scanPulse, 'emits scan pulse to inspected target');
  assert.equal(fBurst.moving, true, 'active scan pulse keeps render loop alive');

  // After dwelling >= 450ms on that read target, agent commits to walking there.
  const fDwell = motion.step(s0.world, readTarget, { t: 1.6, nowMs: s0.nowMs + 600, still: false });
  assert.equal(fDwell.byId.get('claude-1')!.phase, 'walking', 'commits to walking after dwelling');
});

test('zoom unfolding, timeline scrubbing, and reduced motion never trigger fake walks', () => {
  const motion = createAgentMotion();
  const emptyFrames = new Map();
  const s0 = twoRepoWorld({ state: 'working', folder: 'src', action: 'Edit src/a.ts' });
  const t0 = collectExternalTargets(s0.world, emptyFrames).targets;
  motion.step(s0.world, t0, { t: 1, nowMs: s0.nowMs, still: false });

  // Same locationKey with shifted coordinates (zoom unfolding) tracks smoothly without walking.
  const zoomed = [{ ...t0[0], x: t0[0].x + 1.4, y: t0[0].y - 0.8, onFile: true }];
  const fZoom = motion.step(s0.world, zoomed, { t: 1.05, nowMs: s0.nowMs + 50, still: false });
  assert.equal(fZoom.byId.get('claude-1')!.phase, 'working');
  assert.equal(fZoom.byId.get('claude-1')!.x, zoomed[0].x);

  // Scrubbing snaps immediately across districts.
  const s1 = twoRepoWorld({ state: 'working', folder: 'web', action: 'Edit web/z.ts' });
  const t1 = collectExternalTargets(s1.world, emptyFrames).targets;
  const fScrub = motion.step(s1.world, t1, { t: 1.10, nowMs: s0.nowMs + 100, still: false, scrubbing: true });
  assert.equal(fScrub.moving, false);
  assert.equal(fScrub.byId.get('claude-1')!.phase, 'working');
  assert.equal(fScrub.byId.get('claude-1')!.x, t1[0].x);

  // Reduced motion snaps immediately.
  const fStill = motion.step(s0.world, t0, { t: 1.15, nowMs: s0.nowMs + 150, still: true });
  assert.equal(fStill.moving, false);
  assert.equal(fStill.byId.get('claude-1')!.x, t0[0].x);
});

function factoryCrewWorld(laneState: 'idle' | 'running', activeStep: 'implement' | 'verify' | null) {
  const state = testState();
  const when = '2026-12-09T12:00:00Z';
  const folders = ['src', 'web', 'docs'].map(name => ({ name, loc: 40000, files: 60 }));
  state.factories = [{
    factory: 'foundry', repoRoot: '/foundry', kind: 'factory', folders,
    settlement: { totalCommits: 50, totalLoc: 120000, lastAt: when },
    lanes: [{
      lane: '1', state: laneState, diff: { folders: ['src'] },
      crew: [
        { step: 'implement', active: laneState === 'running' && activeStep === 'implement', graphKind: 'step' },
        { step: 'verify', active: laneState === 'running' && activeStep === 'verify', graphKind: 'verifier' },
      ],
    }],
  }];
  return { world: buildWorld(state, createLayoutCache(), Date.parse(when)), nowMs: Date.parse(when) };
}

test('dark-factory lane crews walk out from campfire, swap on step handoff, and walk back when done', () => {
  const crew = createCrewMotion();
  const implKey = crewMotionKey('foundry', '1', 'implement');
  const verKey = crewMotionKey('foundry', '1', 'verify');

  // Initial load: both seated at the idle campfire.
  const idle = factoryCrewWorld('idle', null);
  const f0 = crew.step(idle.world, { t: 0, nowMs: idle.nowMs, still: false });
  assert.equal(f0.moving, false);
  assert.equal(f0.byId.get(implKey)!.phase, 'seated');
  assert.equal(f0.byId.get(verKey)!.phase, 'seated');

  // Lane starts on implement -> both stand up and walk out (implement to site, verify to site camp).
  const implRun = factoryCrewWorld('running', 'implement');
  const fStart = crew.step(implRun.world, { t: 1.0, nowMs: idle.nowMs + 1000, still: false });
  assert.equal(fStart.moving, true);
  assert.equal(fStart.byId.get(implKey)!.phase, 'walking');
  let cur = fStart;
  for (let i = 1; i <= 75; i++) cur = crew.step(implRun.world, { t: 1.0 + i * 0.05, nowMs: idle.nowMs + 1000 + i * 50, still: false });
  assert.equal(cur.moving, false);
  assert.equal(cur.byId.get(implKey)!.phase, 'working');
  assert.equal(cur.byId.get(verKey)!.phase, 'seated');

  // Baton-pass handoff: implement -> verify! Both walk simultaneously in opposite directions.
  const verRun = factoryCrewWorld('running', 'verify');
  const fSwap = crew.step(verRun.world, { t: 4.8, nowMs: idle.nowMs + 4800, still: false });
  assert.equal(fSwap.byId.get(implKey)!.phase, 'walking', 'implement walks off scaffold to camp');
  assert.equal(fSwap.byId.get(verKey)!.phase, 'walking', 'verify walks from camp onto scaffold');
  for (let i = 1; i <= 75; i++) cur = crew.step(verRun.world, { t: 4.8 + i * 0.05, nowMs: idle.nowMs + 4800 + i * 50, still: false });
  assert.equal(cur.byId.get(implKey)!.phase, 'seated');
  assert.equal(cur.byId.get(verKey)!.phase, 'working');

  // Lane finishes -> verify walks back to the main campfire and sits down.
  const fDone = crew.step(idle.world, { t: 8.6, nowMs: idle.nowMs + 8600, still: false });
  assert.equal(fDone.byId.get(verKey)!.phase, 'walking');
  for (let i = 1; i <= 75; i++) cur = crew.step(idle.world, { t: 8.6 + i * 0.05, nowMs: idle.nowMs + 8600 + i * 50, still: false });
  assert.equal(cur.byId.get(verKey)!.phase, 'seated');
});

test('subagent drones launch physically from parent, glide to target, and fly back on completion', () => {
  const agents = createAgentMotion();
  const drones = createDroneMotion();
  const emptyFrames = new Map();

  // Frame 0: parent working with no subagents.
  const s0 = twoRepoWorld({ state: 'working', folder: 'src', action: 'Edit src/a.ts' });
  const live0 = agents.step(s0.world, collectExternalTargets(s0.world, emptyFrames).targets, { t: 0, nowMs: s0.nowMs, still: false });
  const d0 = drones.step(live0.agents, emptyFrames, { t: 0, nowMs: s0.nowMs, still: false });
  assert.equal(d0.drones.length, 0);

  // Spawn a subagent exploring docs/ -> launches from parent coordinates with a 3D flight arc!
  s0.state.externalAgents[0].subagents = [{ id: 'sub-1', folder: 'docs', action: 'Search docs' }];
  const w1 = buildWorld(s0.state, createLayoutCache(), s0.nowMs + 100);
  const live1 = agents.step(w1, collectExternalTargets(w1, emptyFrames).targets, { t: 0.1, nowMs: s0.nowMs + 100, still: false });
  const parent = live1.byId.get('claude-1')!;
  const dLaunch = drones.step(live1.agents, emptyFrames, { t: 0.1, nowMs: s0.nowMs + 100, still: false });
  assert.equal(dLaunch.moving, true);
  assert.equal(dLaunch.drones.length, 1);
  assert.equal(dLaunch.drones[0].phase, 'launching');
  assert.ok(Math.hypot(dLaunch.drones[0].x - parent.x, dLaunch.drones[0].y - parent.y) < 1.5, 'drone starts near parent');

  // Mid-flight has positive arcLift; arrives within ~0.9s.
  const dMid = drones.step(live1.agents, emptyFrames, { t: 0.3, nowMs: s0.nowMs + 300, still: false });
  assert.ok(dMid.drones[0].arcLift > 1, 'launching drone flies along an elevated arc');
  let dCur = dMid;
  for (let i = 1; i <= 20; i++) dCur = drones.step(live1.agents, emptyFrames, { t: 0.3 + i * 0.05, nowMs: s0.nowMs + 300 + i * 50, still: false });
  assert.equal(dCur.drones[0].phase, 'active');
  assert.equal(dCur.moving, false);

  // Subagent completes and disappears from snapshot -> flies back into parent before despawning!
  s0.state.externalAgents[0].subagents = [];
  const w2 = buildWorld(s0.state, createLayoutCache(), s0.nowMs + 1400);
  const live2 = agents.step(w2, collectExternalTargets(w2, emptyFrames).targets, { t: 1.4, nowMs: s0.nowMs + 1400, still: false });
  const dRet = drones.step(live2.agents, emptyFrames, { t: 1.4, nowMs: s0.nowMs + 1400, still: false });
  assert.equal(dRet.moving, true);
  assert.equal(dRet.drones.length, 1);
  assert.equal(dRet.drones[0].phase, 'returning');
  for (let i = 1; i <= 20; i++) dCur = drones.step(live2.agents, emptyFrames, { t: 1.4 + i * 0.05, nowMs: s0.nowMs + 1400 + i * 50, still: false });
  assert.equal(dCur.drones.length, 0, 'drone despawns after docking back into parent');
  assert.equal(dCur.moving, false);
});

test('an agent turned round on its way into a town walks on from where it is, not back to the town it left', () => {
  const motion = createAgentMotion();
  const emptyFrames = new Map();
  const sA = twoRepoWorld({ state: 'working', attachedTo: 'alpha', folder: 'src', action: 'Edit src/a.ts' });
  motion.step(sA.world, collectExternalTargets(sA.world, emptyFrames).targets, { t: 0, nowMs: sA.nowMs, still: false });

  // Walk from alpha towards beta/src until the agent is near beta.
  const sB = twoRepoWorld({ state: 'working', attachedTo: 'beta', folder: 'src', action: 'Edit src/b.ts' });
  const tB = collectExternalTargets(sB.world, emptyFrames).targets;
  const beta = sB.world.compounds[1];
  let cur = motion.step(sB.world, tB, { t: 0.05, nowMs: sA.nowMs + 50, still: false });
  for (let i = 1; i <= 35; i++) {
    cur = motion.step(sB.world, tB, { t: 0.05 + i * 0.05, nowMs: sA.nowMs + 50 + i * 50, still: false });
    const ag = cur.byId.get('claude-1')!;
    if (ag.phase === 'walking' && Math.hypot(ag.x - beta.cx, ag.y - beta.cy) < beta.outerR + 3) break;
  }
  const near = cur.byId.get('claude-1')!;
  assert.equal(near.phase, 'walking');
  const start = Math.hypot(near.x - beta.cx, near.y - beta.cy);

  // Now it switches to beta/docs: it must stay near beta rather than run back to alpha first.
  const sC = twoRepoWorld({ state: 'working', attachedTo: 'beta', folder: 'docs', action: 'Edit docs/c.md' });
  const tC = collectExternalTargets(sC.world, emptyFrames).targets;
  let farthest = start;
  for (let i = 1; i <= 60; i++) {
    cur = motion.step(sC.world, tC, { t: 2 + i * 0.05, nowMs: sA.nowMs + 2000 + i * 50, still: false });
    const ag = cur.byId.get('claude-1')!;
    farthest = Math.max(farthest, Math.hypot(ag.x - beta.cx, ag.y - beta.cy));
  }
  assert.ok(farthest < beta.outerR + 8, `retarget backtracked away from beta (max ${farthest.toFixed(1)})`);
  assert.equal(cur.byId.get('claude-1')!.phase, 'working');
});
