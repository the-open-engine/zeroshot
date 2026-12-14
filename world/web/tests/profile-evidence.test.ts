import assert from 'node:assert/strict';
import test from 'node:test';
import type { Expedition, GraphProfile, RunExecution } from '../src/factory-types';
import { idleLabel, profileFactories, type ProfileFactory } from '../src/layers/profiles/model';
import { drawFactory } from '../src/layers/profiles/render';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import { resolveSkin } from '../src/skin-contract';
import worldSkin from '../src/skins/world';
import { makeStubCtx, testGeometry, world } from './skin-fixture';
import { projectExpedition } from '../src/projection';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { testState } from './state-fixture';
import { RETURN_RAIL } from '../src/layers/profiles/routes';
import { HALF_X, HALF_Y } from '../src/layers/profiles/zoom';
import type { DiscoveryInput } from '../src/layers/profiles/discovery';
import { stationCrew } from '../src/layers/profiles/worker';
import { byAttention, runsBreakdown, unitStory } from '../src/layers/profiles/runs/story';
import { factoryOutput } from '../src/layers/profiles/output';
import { townIdOf } from '../src/repository-bindings';
import { storyLine } from '../src/hud/run-live/run-story';

const profile: GraphProfile = {
  name: 'ship', graphId: 'graph', topologyId: 'shape',
  nodes: [
    { name: 'worker', kind: 'step', stage: 0 },
    { name: 'architecture', kind: 'verifier', stage: 1 },
    { name: 'interaction', kind: 'verifier', stage: 1 },
    { name: 'deliver', kind: 'delivery', stage: 2 },
  ],
  edges: [
    { from: 'worker', to: 'architecture' }, { from: 'worker', to: 'interaction' },
    { from: 'architecture', to: 'deliver' }, { from: 'interaction', to: 'deliver' },
    { from: 'architecture', to: 'worker', loop: true }, { from: 'interaction', to: 'worker', loop: true },
    { from: 'deliver', to: 'worker', loop: true },
  ],
};

function floor(runs: Expedition[], liveMode = true, graphProfiles = [profile], discovery: DiscoveryInput = { runDiscovery: { state: 'ready' } }) {
  const f = { factory: 'test', graphProfiles };
  return profileFactories({
    f, townId: 'test', cx: 0, cy: 0,
    snap: { founded: true, totalCommits: 1, totalLoc: 1, keptChanges: 0, folders: {} },
    folders: { pf: f, coreR: 5, refNow: 100, liveMode, liveOuterR: 6, districts: [], districtMap: new Map(), runs },
  }, discovery)[0];
}

function row(node: string, startedAt: number, endedAt?: number, signals?: Record<string, string>): RunExecution {
  const id = node + startedAt;
  return { id, node, instance: id, attempt: 1, startedAt, endedAt, state: endedAt ? 'completed' : 'running',
    outcome: signals && { status: 'verifier', signals } };
}

function run(id: string, ...executions: RunExecution[]): Expedition {
  const active = executions.filter(r => r.state === 'running').map(r => ({ node: r.node }));
  return { run: id, title: id, runDetails: {
    phase: 'running', graphId: profile.graphId, nodes: profile.nodes, complete: true, active, executions,
  } };
}

function moving(item: ProfileFactory) {
  return item.belts.filter(b => b.active).map(b => [b.from, b.to]);
}

const work = row('worker', 10, 20);
const rejected = row('architecture', 20, 30, { verdict: 'rejected' });
const accepted = row('interaction', 20, 35, { verdict: 'accepted' });
const repair = row('worker', 40);

// Breaks if a roof or zoom gate hides the graph's workers at town zoom again.
test('the open compound uses the selected skin’s workers, work crates and resting poses at every zoom', () => {
  const item = floor([run('one', work, row('architecture', 23), row('interaction', 23))]);
  const g = testGeometry(makeStubCtx());
  const { state, cam } = g._env;
  state.world = { ...world, compounds: [{ ...world.compounds[0], townId: item.townId }] };
  state.labelMode = 'off';
  const painted: string[] = [];
  state.activeSkin = resolveSkin({ id: 'probe', name: 'Probe', hooks: {
    drawCrate(_, crate) { painted.push('crate ' + crate.h.id); },
    drawCrewWorker(_, w, t) {
      assert.equal(w.comp.townId, item.townId);
      assert.equal(w.member.graphKind, 'verifier');
      assert.ok(w.working && w.workTarget);
      painted.push(w.member.step + ' ' + t);
    },
    drawRestingFigure(_, seat) {
      assert.ok(seat.laneIdle && !seat.m.active);
      painted.push('sleep ' + seat.m.step);
    },
  } }, worldSkin.tokens, AOE_BASE_HOOKS);
  for (const scale of [.6, 3]) {
    Object.assign(cam, { scale, targetScale: scale });
    painted.length = 0;
    drawFactory(g, item, 5);
    assert.deepEqual(painted, ['sleep worker', 'crate one', 'architecture 5', 'crate one', 'interaction 5', 'sleep deliver'], `scale ${scale}`);
  }
  painted.length = 0;
  drawFactory(g, { ...item, live: false }, 10);
  assert.ok(painted.includes('architecture 0'));
});

test('floor signs identify the issue once per run, escape titles and handle multiple active issues', () => {
  const first = run('one', work, row('architecture', 23), row('interaction', 23));
  first.title = '#189 Review <html>';
  first.runDetails!.issueNumber = '189';
  const item = floor([first]);
  assert.match(item.caption, /#189 Review &lt;html&gt;/);
  assert.equal(item.caption.match(/#189/g)?.length, 1);
  assert.equal(item.stations.filter(s => s.runs.length).length, 2);
  const next = run('two', row('worker', 15));
  next.title = 'Fix the search field';
  assert.match(floor([next]).caption, /Fix the search field/);
  next.runDetails!.issueNumber = '208';
  assert.equal(floor([first, next]).caption, '', 'every run stands in the courtyard, so the sign lists no issue numbers');
  assert.equal(floor([]).caption, '');
});

test('identical graphs in different towns keep their sites and only show work from their own repository', () => {
  const state = testState();
  const at = '2026-12-11T10:00:00Z';
  const now = Date.parse(at) + 1_000;
  const cache = createLayoutCache();
  state.factories = ['one', 'two'].map(factory => ({
    factory, repoRoot: '/' + factory, kind: 'repo',
    settlement: { lastAt: at, totalLoc: 900, timeline: [{ at, total: 1, totalLoc: 900 }] },
    graphProfiles: [profile, { ...profile, name: 'release', graphId: 'another' }],
  }));
  const towns = () => buildWorld(state, cache, now, null).compounds;
  const sites = () => towns().flatMap(c => c.profiles!.map(p => [p.key, p.x, p.y]));
  const idle = sites();
  const roads = () => towns().find(c => c.f.factory === 'one')!.outpostRoads!.length;
  const permanent = roads();
  assert.equal(idle.length, 4);
  state.expeditions = [{ ...run('local', work, rejected, accepted, repair), attachedTo: 'one', started: at }];
  assert.deepEqual(sites(), idle);
  const working = towns().flatMap(c => c.profiles!.filter(p => p.active).map(p => [c.f.factory, p.name]));
  assert.deepEqual(working, [['one', 'ship']]);
  const one = () => towns().find(c => c.f.factory === 'one')!;
  const { x, y } = one().profiles![0];
  assert.deepEqual(one().exps.map(p => [p.e.run, p.x, p.y]), [['local', x, y]]);
  assert.deepEqual(one().expeditionCamps, []);
  assert.equal(roads(), permanent);
  state.expeditions.push({ run: 'unknown', title: 'Manual run', attachedTo: 'one', started: at });
  assert.deepEqual(one().expeditionCamps.map(p => p.e.run), ['unknown']);
  assert.equal(one().exps.length, 2);
  assert.equal(roads(), permanent + 1);
  for (const town of towns()) {
    const [a, b] = town.profiles!;
    assert.ok(Math.hypot(a.x - b.x, a.y - b.y) > 2 * Math.max(HALF_X, HALF_Y));
    for (const { x, y } of town.profiles!) {
      const { x1, x2, y1, y2 } = town.bounds;
      assert.ok(x1 < x - HALF_X && x2 > x + HALF_X && y1 < y - HALF_Y && y2 > y + HALF_Y);
    }
  }
});

// Breaks if one run's rejection is painted onto stations that healthy runs share.
test('a repair lights its return and its own unit, but never smears the shared stations', () => {
  const first = run('first', work, rejected, accepted, repair);
  const second = run('second', work, row('interaction', 20, 30, { verdict: 'rejected' }), row('architecture', 20));
  const item = floor([first, second]);
  assert.deepEqual(moving(item), [['architecture', 'worker'], ['worker', 'architecture']]);
  assert.ok(item.stations.every(s => !s.rejected && !s.repairing && !s.accepted), 'two runs: the gantry stays neutral');
  const [repairing, healthy] = item.units;
  assert.deepEqual([repairing.rejected, repairing.repairing, repairing.accepted], [['architecture'], ['worker'], ['interaction']]);
  assert.deepEqual([repairing.status, healthy.status], ['repairing', 'healthy']);
  assert.deepEqual(healthy.rejected, [], 'the other run keeps its own verdicts');
  const alone = floor([first]);
  assert.deepEqual(alone.stations.filter(s => s.rejected || s.repairing).map(s => s.name), ['worker', 'architecture'], 'one run may mark the gantry');
  for (const other of [
    run('provider retry', work, rejected, { ...repair, instance: work.instance, attempt: 2 }),
    run('other item', work, { ...rejected, mapIndices: [1] }, repair),
    run('old verdict', work, rejected, row('worker', 40, 50), row('worker', 60)),
    run('voided', work, { ...rejected, state: 'voided' }, repair),
    run('untyped', work, row('architecture', 20, 30, { unrelated: 'rejected' }), repair),
  ]) {
    const check = floor([other]);
    assert.deepEqual(moving(check), [], other.run);
    assert.ok(check.stations.every(s => !s.rejected && !s.repairing), other.run);
  }
});

test('typed delivery evidence controls the retry rail and suppresses previous review results', () => {
  for (const delivery of ['ci_failed', 'conflict', 'repair_required', 'ready', 'unknown']) {
    const deliver = row('deliver', 36, 38, { delivery });
    const item = floor([run('delivery', work, accepted, deliver, repair)]);
    const retry = !['ready', 'unknown'].includes(delivery);
    assert.deepEqual(moving(item), retry ? [['deliver', 'worker']] : [], delivery);
    assert.equal(item.stations.find(s => s.name === 'deliver')!.rejected, retry);
  }
  const next = run('new attempt', work, rejected, accepted, row('worker', 40, 50),
    row('architecture', 50, 60, { verdict: 'accepted' }), row('deliver', 60));
  assert.deepEqual(moving(floor([next])), [['architecture', 'deliver']]);
});

test('idle buildings retain topology, with no effects from unknown, ambiguous, stale or terminal runs', () => {
  const live = run('live', work, rejected, accepted, repair);
  let n = 0;
  const changed = (outer: Partial<Expedition>, details: Partial<NonNullable<Expedition['runDetails']>> = {}): Expedition =>
    ({ ...live, run: 'ignored' + n++, ...outer, runDetails: { ...live.runDetails!, ...details } });
  const unrelated = [{ name: 'planner', kind: 'step', stage: 0 }, { name: 'validator', kind: 'verifier', stage: 1 }];
  const ignored = [
    changed({}, { graphId: 'template', topologyId: 'other', nodes: unrelated }),
    changed({}, { graphId: undefined }), changed({}, { unavailable: true }), changed({}, { phase: 'finalizing' }),
    changed({}, { result: { status: 'succeeded' } }), changed({}, { endedAt: 45 }),
    changed({ state: 'finished' }), changed({ outcome: 'failed' }), changed({ endedMs: 45 }),
    changed({ endedAt: '2026-01-01' }), changed({ ended: '2026-01-01' }),
  ];
  const item = floor(ignored);
  assert.deepEqual(item.runs, [], 'each ignored run stays outdoors');
  assert.equal(item.active, false);
  assert.equal(item.belts.length, profile.edges.length);
  assert.deepEqual(moving(item), []);
  assert.ok(item.stations.every(s => !s.rejected && !s.repairing && !s.runs.length));
  assert.equal(floor([live], true, [profile, { ...profile, name: 'copy' }]).active, false);
  assert.equal(floor([live, live]).runs.length, 1);
  const partial = floor([changed({}, { complete: false })]);
  assert.equal(partial.active, true, 'the status still identifies the current station');
  assert.deepEqual(moving(partial), [], 'an incomplete history does not prove the handoff');
});

// Breaks if editing one prompt in graph.json, or a branch adding a gate step, sends that
// repository's in-flight runs out of their foundry or their finished crate away from its dock,
// if such a run's hover text says "Waiting", or if an unrelated template run, a run two sibling
// profiles could own, or a repository without profiles gets a foundry.
test('prompt-edited and evolved runs work and deliver in their foundry, while unrelated runs stay outdoors', () => {
  const edited = run('edited', work, row('architecture', 20));
  edited.runDetails = { ...edited.runDetails!, graphId: 'prompt-edited', topologyId: profile.topologyId };
  assert.deepEqual(floor([edited]).units.map(u => [u.run.run, u.col]), [['edited', 1]]);
  const grown = [
    { name: 'worker', kind: 'step', stage: 0 }, { name: 'pre_review_gate', kind: 'step', stage: 1 },
    { name: 'architecture', kind: 'verifier', stage: 2 }, { name: 'interaction', kind: 'verifier', stage: 2 },
    { name: 'review_settle', kind: 'step', stage: 3 }, { name: 'deliver', kind: 'delivery', stage: 4 },
  ];
  const evolved = (id: string, ...rows: RunExecution[]) => {
    const r = run(id, ...rows);
    r.runDetails = { ...r.runDetails!, graphId: 'branch', topologyId: 'grown', nodes: grown };
    return r;
  };
  const gate = evolved('gate', work, row('pre_review_gate', 20));
  const settle = evolved('settle', work, row('architecture', 20, 30), row('interaction', 20, 30), row('review_settle', 31));
  const item = floor([gate, settle]);
  assert.deepEqual(item.units.map(u => [u.run.run, u.col, u.nodes]), [['gate', 0, []], ['settle', 1, []]],
    'a new gate stands under the nearest earlier stage and lights no station');
  assert.ok(item.stations.every(s => !s.runs.length));
  assert.match(storyLine(unitStory(item, item.units[0], 100)), /^Pre review gate/, 'the hover names the gate, not "Waiting"');
  const stranger = run('stranger', row('planner', 10));
  stranger.runDetails = { ...stranger.runDetails!, graphId: 'template', topologyId: 'other', nodes: [{ name: 'planner', kind: 'step', stage: 0 }] };
  const succeeded = (r: Expedition, issueNumber: string): Expedition => ({ ...r, attachedTo: 'test',
    runDetails: { ...r.runDetails!, issueNumber, endedAt: 60, active: [], phase: 'finished', result: { status: 'succeeded' } } });
  const state = testState();
  state.factories = [{ factory: 'test' }];
  state.expeditionTimeline = [succeeded(edited, '1'), succeeded(settle, '2'), succeeded(stranger, '3')];
  const dock = { ...floor([]), townId: townIdOf({ factory: 'test' }) };
  factoryOutput(state, [dock], 100);
  assert.deepEqual(dock.output.map(r => r.run).sort(), ['edited', 'settle'], 'a finished run delivers where it worked');
  const sibling = { ...profile, name: 'sibling', graphId: 'sibling', topologyId: 'sibling' };
  assert.deepEqual(floor([gate], true, [profile, sibling]).runs, [], 'an ambiguous evolution stays outdoors');
  const bare = profileFactories({
    f: { factory: 'bare' }, townId: 'bare', cx: 0, cy: 0,
    snap: { founded: true, totalCommits: 1, totalLoc: 1, keptChanges: 0, folders: {} },
    folders: { pf: { factory: 'bare' }, coreR: 5, refNow: 100, liveMode: true, liveOuterR: 6, districts: [], districtMap: new Map(), runs: [gate] },
  });
  assert.deepEqual(bare, [], 'a repository without profiles never gets a foundry');
});

// Breaks if a matched run flickers outdoors between `worker` and the reviewers, while starting,
// or while suspended awaiting input.
test('a matched run with no active step stays under its latest stage', () => {
  const between = run('between', work, row('architecture', 20, 30, { verdict: 'accepted' }), row('interaction', 20, 30, { verdict: 'accepted' }));
  const waiting = run('waiting', work);
  waiting.runDetails = { ...waiting.runDetails!, phase: 'suspended', suspensionReason: 'request' };
  const item = floor([between, waiting]);
  assert.deepEqual(item.units.map(u => [u.run.run, u.col, u.status]), [['between', 1, 'healthy'], ['waiting', 0, 'awaiting']]);
  assert.doesNotMatch(storyLine(unitStory(item, item.units[0], 100)), /Waiting/, 'only a real request reads as waiting');
});

test('projected replay shows one run at parallel stations and reveals rejection only at repair', () => {
  const done = run('past', work, rejected, accepted, row('worker', 40, 50));
  Object.assign(done, { state: 'succeeded', outcome: 'succeeded', endedMs: 50 });
  Object.assign(done.runDetails!, { phase: 'finished', endedAt: 50, result: { status: 'succeeded' } });
  const at = (when: number) => floor([projectExpedition(done, when)], false);
  const parallel = at(25);
  assert.equal(parallel.live, false);
  assert.equal(parallel.runs.length, 1);
  assert.deepEqual(parallel.units.map(u => [u.col, u.nodes.sort()]), [[1, ['architecture', 'interaction']]], 'one unit for both reviewers');
  assert.deepEqual(parallel.stations.filter(s => s.runs.length).map(s => s.name), ['architecture', 'interaction']);
  assert.deepEqual(moving(parallel), [['worker', 'architecture'], ['worker', 'interaction']]);
  assert.ok(parallel.stations.every(s => !s.rejected && !s.repairing));
  assert.deepEqual(moving(at(32)), [['worker', 'interaction']]);
  assert.equal(at(38).active, false);
  const repairing = at(42);
  assert.deepEqual(moving(repairing), [['architecture', 'worker']]);
  assert.deepEqual(repairing.units.map(u => [u.col, u.status]), [[0, 'repairing']]);
  assert.deepEqual(repairing.stations.filter(s => s.accepted).map(s => s.name), ['interaction']);
  assert.ok(!parallel.stations.some(s => s.accepted), 'replay must not reveal future approval');
  assert.equal(at(50).active, false);
});

// Breaks if a belt is routed across the courtyard, over the run units, or a return runs through a station.
test('returns run on the back rail behind every station, and no belt enters the courtyard', () => {
  const item = floor([]);
  const back = Math.min(...item.stations.map(s => s.y));
  for (const belt of item.belts) {
    assert.ok(belt.points.every(([, y]) => y < item.courtyard.top), `${belt.from}→${belt.to}`);
    if (!belt.loop) assert.ok(belt.points.every(([x], i) => !i || x >= belt.points[i - 1][0]), 'forward belts only move east');
    else assert.ok(belt.points.some(([, y]) => y === RETURN_RAIL) && RETURN_RAIL < back);
  }
});

// Breaks if runs are merged, capped or bucketed, if parallel reviewers count a
// run twice, or if a crowded bay spills over its neighbours or the walls.
test('every active run gets its own unit under its stage, even when one bay is crowded', () => {
  const runs = [
    ...Array.from({ length: 30 }, (_, i) => run('w' + i, row('worker', 10 + i))),
    run('p', work, row('architecture', 23), row('interaction', 23)),
    run('d', work, row('architecture', 21, 22, { verdict: 'accepted' }), row('interaction', 21, 22, { verdict: 'accepted' }), row('deliver', 23)),
  ];
  const item = floor(runs);
  assert.equal(item.units.length, runs.length);
  assert.deepEqual(item.units.filter(u => u.nodes.length > 1).map(u => [u.run.run, u.col, u.pips]), [['p', 1, ['active', 'active']]]);
  const { top, bottom, pitch } = item.courtyard;
  for (const [i, u] of item.units.entries()) {
    assert.ok(Math.abs(u.x - item.columns[u.col]) <= item.step / 2 - pitch / 2 + 1e-9, `${u.run.run} stays in its bay`);
    assert.ok(u.y - pitch / 2 >= top - 1e-9 && u.y + pitch / 2 <= bottom + 1e-9, `${u.run.run} stays in the courtyard`);
    for (const v of item.units.slice(i + 1)) assert.ok(Math.hypot(u.x - v.x, u.y - v.y) >= pitch - 1e-9, 'units never overlap');
  }
});

// Breaks if replay or a stale sample shows a stall.
test('a quiet stall marks a unit stalled only while its history is live', () => {
  const quiet = { ...run('quiet', row('worker', 10)), health: [{ kind: 'quiet-stall' as const, severity: 'warn', label: 'Quiet', detail: '' }] };
  assert.equal(floor([quiet]).units[0].status, 'stalled');
  assert.equal(floor([quiet], false).units[0].status, 'healthy');
});

// The incident: no zeroshot on the service PATH, or a CLI without `history --definition`,
// showed "Idle" during an active job.
test('an empty live floor is idle only after a fresh compatible listing', () => {
  const sleeps = (item: ProfileFactory) => {
    const crew = stationCrew(item, item.stations[0], 0);
    return 'seat' in crew && crew.seat.laneIdle;
  };
  const idle = floor([]);
  assert.equal(idleLabel(idle), 'Idle');
  assert.ok(sleeps(idle));
  const missing = floor([], true, [profile], { runDiscovery: { state: 'unavailable', reason: 'spawn_failed' } });
  assert.equal(idleLabel(missing), 'Runs unavailable');
  assert.match(missing.notice!.remedy, /ZEROSHOT_BIN/);
  assert.ok(!sleeps(missing), 'an unchecked floor does not show sleeping crew');
  assert.equal(idleLabel(floor([], true, [profile], { runDiscovery: { state: 'incompatible', reason: 'definition_missing' } })), 'CLI too old');
  assert.equal(idleLabel(floor([], true, [profile], {})), 'Activity unknown', 'a saved snapshot without health is not a check');
  assert.equal(idleLabel(floor([], true, [profile], { runDiscovery: { state: 'ready' }, cached: true })), 'Checking runs');
  const retained = floor([run('kept', row('worker', 10))], true, [profile], { runDiscovery: { state: 'stale', reason: 'timeout' } });
  assert.equal(retained.runs.length, 1, 'the last observation stays on the floor');
  assert.equal(retained.notice?.label, 'Runs stale');
  // History could not be read, so the run is not drawn here, and the floor does not claim idle.
  const unread: Expedition = { run: 'live', title: 'live', runDetails: { phase: 'running', nodes: [], executions: [], complete: false, unavailable: true, active: [{ node: 'worker' }] } };
  const unmatched = floor([unread]);
  assert.equal(unmatched.runs.length, 0);
  assert.equal(idleLabel(unmatched), '1 unmatched run');
  assert.equal(idleLabel(floor([], false, [profile], {})), 'No run recorded', 'replay is history, not a check');
});

// Breaks if the station drawer lists a quiet or waiting run below healthy ones, or the
// count hides an exception (or names healthy runs as one).
test('runs rank by who needs the operator, and the count names only the exceptions', () => {
  const healthy = run('healthy', row('worker', 11));
  const repairing = run('repairing', work, rejected, accepted, repair);
  const quiet = { ...run('quiet', row('worker', 10)), health: [{ kind: 'quiet-stall' as const, severity: 'warn', label: 'Quiet', detail: '' }] };
  const waiting = run('waiting', row('worker', 12));
  waiting.runDetails!.hasRequest = true;
  const item = floor([healthy, repairing, quiet, waiting]);
  assert.deepEqual(byAttention(item, item.runs).map(r => r.run), ['waiting', 'quiet', 'repairing', 'healthy']);
  assert.equal(runsBreakdown(item, item.stations.find(s => s.name === 'worker')), '4 runs · 1 needs you, 1 quiet, 1 repairing');
  assert.equal(runsBreakdown(floor([healthy, run('other', row('worker', 13))])), '2 runs');
});
