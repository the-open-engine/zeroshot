import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { BUILD_DURATION_MS, buildProgress, milestoneKey, siteEffectKey } from '../src/build-lifecycle';
import { activePulseEvents, emitPulseEvent } from '../src/layers/pipeline/events';
import { drawBuildEffect, drawDeliveryEffect, feedbackDisplay } from '../src/render-feedback';
import { testState } from './state-fixture';
import type { RenderEnv } from '../src/world-types';

const NOW = Date.parse('2026-12-09T12:00:00Z');
function fixture() {
  const state = testState();
  state.factories = [{ factory: 'feedback', kind: 'factory', repoRoot: '/fixture/feedback',
    settlement: { totalLoc: 12000, totalCommits: 10, head: 'a', firstAt: '2026-12-08T12:00:00Z', lastAt: new Date(NOW).toISOString() },
    folders: [{ name: 'src', loc: 12000, files: 20 }], pipeline: { mainCi: 'running' },
    lanes: [{ lane: 'one', run: 'run-1', state: 'running', started: new Date(NOW).toISOString(), diff: { folders: ['src'] }, crew: [] }],
    epics: [{ id: 'release', title: 'Release', open: 1, closed: 3 }],
  }];
  const cache = createLayoutCache();
  return { state, f: state.factories[0], build: (now = NOW) => buildWorld(state, cache, now).compounds[0] };
}

test('lifecycle progresses, expires, survives snapshot replacement and restarts only for a new run or milestone completion', () => {
  const { state, f, build } = fixture();
  let comp = build();
  const key = siteEffectKey(comp.sites[0]);
  assert.equal(buildProgress(state, comp, key, NOW, false), 0);
  f.lanes = structuredClone(f.lanes);
  comp = build(NOW + 600);
  assert.equal(buildProgress(state, comp, key, NOW + 600, false), 0.5);
  assert.equal(buildProgress(state, comp, key, NOW + BUILD_DURATION_MS, false), 1);
  assert.equal(buildProgress(state, comp, key, NOW + 500, true), 1);
  f.lanes![0].run = 'run-2';
  f.epics![0].open = 0;
  comp = build(NOW + 2000);
  assert.equal(buildProgress(state, comp, siteEffectKey(comp.sites[0]), NOW + 2000, false), 0);
  assert.equal(buildProgress(state, comp, milestoneKey(comp.epics[0]), NOW + 2000, false), 0);
  assert.equal(buildProgress(state, comp, key, NOW + 2000, false), 1, 'removed run is pruned');
  assert.ok(activePulseEvents(state, NOW + 2000).some(e => e.kind === 'milestone'));
});

test('real commits, final checks, merges, failures and stall edges emit once and expire without another snapshot', () => {
  const { state, f, build } = fixture();
  build();
  assert.deepEqual(activePulseEvents(state, NOW), [], 'baseline is quiet');
  f.settlement!.totalLoc = 13000;
  build(NOW + 100);
  assert.deepEqual(activePulseEvents(state, NOW + 100), [], 'working-tree LOC is not a commit');
  f.settlement!.head = 'b';
  f.pipeline!.mainCi = 'passing';
  f.pipeline!.mergeQueue = [{ position: 1, state: 'checking', prNumber: 12 }];
  build(NOW + 200);
  assert.ok(activePulseEvents(state, NOW + 200).some(e => e.kind === 'commit'));
  assert.ok(activePulseEvents(state, NOW + 200).some(e => e.kind === 'ci' && e.tone === 'ok'));
  f.pipeline!.mainCi = 'running';
  f.pipeline!.mergeQueue = [];
  f.lanes![0].state = 'failed';
  f.stalled = 'no deliveries';
  build(NOW + 300);
  const events = activePulseEvents(state, NOW + 300);
  assert.ok(events.some(e => e.kind === 'merge'));
  assert.ok(events.some(e => e.kind === 'failure'));
  assert.ok(events.some(e => e.kind === 'stall'));
  assert.equal(events.filter(e => e.kind === 'ci').length, 1, 'running is not failure');
  build(NOW + 400);
  assert.equal(activePulseEvents(state, NOW + 400).length, events.length, 'unchanged poll is silent');
  assert.deepEqual(activePulseEvents(state, NOW + 4000), []);
  f.stalled = null; build(NOW + 5000);
  f.stalled = 'no deliveries'; build(NOW + 6000);
  assert.ok(activePulseEvents(state, NOW + 6000).some(e => e.kind === 'stall'), 'recovery rearms warning');
});

test('replay crossings produce delivery feedback, rewind clears it and returning live does not replay old events', () => {
  const { state, f, build } = fixture();
  const start = NOW - 86400000, at = start + 43200000;
  f.settlement!.timeline = [
    { at: new Date(start).toISOString(), total: 1, totalLoc: 1000, folders: { src: 1 }, folderLoc: { src: 1000 } },
    { at: new Date(at).toISOString(), total: 2, totalLoc: 1000, folders: { src: 2 }, folderLoc: { src: 1000 } },
  ];
  f.runTimeline = [{ id: 'verify', lane: 'one', outcome: 'succeeded', startedMs: start, endedMs: at, folders: ['src'] }];
  f.epicTimeline = [{ id: 'release', createdMs: start, closedMs: at, open: 0, closed: 4 }];
  f.ledgerTimeline = [{ id: 'pr-9', atMs: at, delivered: true, link: 'https://github.com/a/b/pull/9' }];
  state.lastAt = new Date(NOW).toISOString(); state.tlWinDays = 0;
  state.tlLive = false; state.tlFrac = 0.25;
  build();
  state.tlFrac = 0.75; const comp = build(NOW + 100);
  const kinds = activePulseEvents(state, NOW + 100).map(e => e.kind);
  for (const kind of ['commit', 'delivery', 'merge', 'milestone']) assert.ok(kinds.includes(kind as typeof kinds[number]), kind);
  const run = activePulseEvents(state, NOW + 100).find(e => e.kind === 'delivery')!;
  assert.equal(run.x, comp.districtMap.get('src')!.x, 'run completion is district-directed');
  state.tlFrac = 0.25; build(NOW + 200);
  assert.deepEqual(activePulseEvents(state, NOW + 200), []);
  state.tlFrac = 0.75; build(NOW + 300);
  assert.ok(activePulseEvents(state, NOW + 300).some(e => e.kind === 'commit'));
  f.runTimeline!.push({ id: 'backfilled', outcome: 'succeeded', endedMs: start + 1000 });
  build(NOW + 4000);
  assert.deepEqual(activePulseEvents(state, NOW + 4000), [], 'replay enrichment before the cursor is not a crossing');
  state.tlLive = true; build(NOW + 5000);
  assert.deepEqual(activePulseEvents(state, NOW + 5000), []);
});

test('reduced motion suppresses build particles and draws time-invariant success and warning shapes in every theme', () => {
  const calls: unknown[][] = [];
  const ctx = new Proxy({ globalAlpha: 1 } as CanvasRenderingContext2D, { get: (target, key) => key in target ? Reflect.get(target, key) : (...args: unknown[]) => calls.push([key, ...args]) });
  const env = { ctx, reducedMotion: true, nowMs: NOW + 100, cam: { scale: 0.5 } } as RenderEnv;
  for (const theme of ['world', 'orbital', 'blueprint'] as const) {
    drawBuildEffect(env, { x: 0, y: 0, progress: 0.4, completion: false }, theme);
    assert.deepEqual(calls, []);
    for (const kind of ['commit', 'failure', 'stall'] as const) {
      const ev = { id: '1', townId: '0', kind, text: kind, tone: kind === 'commit' ? 'ok' as const : 'bad' as const, x: 0, y: 0, z: 40, atMs: NOW, durationMs: 2800 };
      env.nowMs = NOW + 100; drawDeliveryEffect(env, ev, theme);
      const first: unknown[][] = calls.splice(0);
      env.nowMs = NOW + 1000; drawDeliveryEffect(env, ev, theme);
      assert.deepEqual(calls.splice(0), first);
      assert.ok(first.some(c => c[0] === 'stroke'));
      env.nowMs = NOW + 2800; drawDeliveryEffect(env, ev, theme);
      assert.deepEqual(calls, []);
    }
  }
});

test('hydration is silent and feedback stays with its repository when discovery order changes', () => {
  const { state, f, build } = fixture();
  f.settlement!.historyComplete = false;
  build();
  f.settlement!.totalCommits = 100;
  f.settlement!.historyComplete = true;
  f.runTimeline = [{ id: 'old-run', outcome: 'succeeded', endedMs: NOW - 1000 }];
  f.epicTimeline = [{ id: 'old-milestone', closedMs: NOW - 1000 }];
  build(NOW + 100);
  assert.deepEqual(activePulseEvents(state, NOW + 100), []);
  f.settlement!.totalCommits++;
  build(NOW + 200);
  const event = activePulseEvents(state, NOW + 200).find(e => e.kind === 'commit')!;
  assert.equal(event.townId, townIdOf(state.factories[0]));
  state.factories = [{ factory: 'other', kind: 'repo', repoRoot: '/fixture/other', settlement: { totalLoc: 1, totalCommits: 1 } }, ...state.factories];
  build(NOW + 300);
  assert.equal(event.townId, townIdOf(state.factories[1]));
  state.factories = [state.factories[0]];
  build(NOW + 400);
  assert.deepEqual(activePulseEvents(state, NOW + 400), []);
});

test('passing PR verification celebrates even while review blocks the merge', () => {
  const { state, f, build } = fixture();
  const pr = { number: 22, url: 'https://github.com/a/b/pull/22', branch: 'fix', ci: 'running' as 'running' | 'passing', reviewDecision: 'CHANGES_REQUESTED' };
  f.pipeline!.pullRequests = [pr];
  build();
  pr.ci = 'passing';
  const comp = build(NOW + 100);
  assert.equal(comp.pipeline!.prYard!.bays[0].bayState, 'blocked');
  assert.ok(activePulseEvents(state, NOW + 100).some(e => e.text === 'Checks passed'));
});


test('lane stall feedback follows core health with no crew and rearms only after recovery', () => {
  const { state, f, build } = fixture();
  build();
  const lane = f.lanes![0];
  const stall = { kind: 'quiet-stall' as const, severity: 'critical' as const, label: 'Quiet for 10 minutes', detail: 'No output' };
  lane.health = [stall];
  const comp = build(NOW + 600001);
  assert.equal(comp.sites[0].isQuiet, false, 'no crew timestamps for frontend quiet inference');
  const events = activePulseEvents(state, NOW + 600001);
  assert.deepEqual(events.map(e => e.kind), ['stall']);
  assert.equal(events[0].x, comp.districtMap.get('src')!.x);
  build(NOW + 600002);
  assert.equal(activePulseEvents(state, NOW + 600002)[0].id, events[0].id, 'unchanged health does not repeat');
  lane.health = []; build(NOW + 604000);
  lane.health = [stall]; build(NOW + 605000);
  assert.ok(activePulseEvents(state, NOW + 605000).some(e => e.kind === 'stall' && e.id !== events[0].id));
});

test('stale crew timestamps alone do not classify a stall', () => {
  const { state, f, build } = fixture();
  build();
  const old = new Date(NOW - 1200000).toISOString();
  f.lanes![0].crew = [{ step: 'build', active: true, started: old, lastSeen: old }];
  const comp = build(NOW + 100);
  assert.equal(comp.sites[0].isQuiet, true, 'probe exercises the legacy visual quiet hint');
  assert.deepEqual(activePulseEvents(state, NOW + 100), [], 'only core health classifies run stalls');
});

test('live results may arrive after intervening observations and deduplicate across temporary absence', () => {
  const { state, f, build } = fixture();
  build();
  build(NOW + 4000);
  const result = { id: 'late-result', outcome: 'succeeded', ended: new Date(NOW + 2000).toISOString(), folders: ['src'] };
  f.runTimeline = [result];
  build(NOW + 6000);
  const events = activePulseEvents(state, NOW + 6000);
  assert.equal(events.length, 1);
  assert.equal(events[0].kind, 'delivery');
  assert.equal(events[0].atMs, NOW + 6000, 'animation begins on discovery');
  build(NOW + 7000);
  assert.equal(activePulseEvents(state, NOW + 7000)[0].id, events[0].id);
  f.runTimeline = []; build(NOW + 10000);
  f.runTimeline = [result]; build(NOW + 12000);
  assert.deepEqual(activePulseEvents(state, NOW + 12000), [], 'retained result does not replay after rehydration');
  f.runTimeline.push({ ...result, id: 'even-later-result', ended: new Date(NOW + 3000).toISOString() });
  build(NOW + 14000);
  assert.equal(activePulseEvents(state, NOW + 14000).length, 1, 'live eligibility uses the initial baseline, not the latest poll');
});

test('current lane health never warns on healthy historical executions', () => {
  const { state, f, build } = fixture();
  const start = NOW - 86400000, first = start + 21600000, second = start + 64800000;
  f.settlement!.timeline = [{ at: new Date(start).toISOString(), total: 1, totalLoc: 12000, folders: { src: 1 }, folderLoc: { src: 12000 } }];
  f.lanes![0].run = 'current-stalled';
  f.lanes![0].health = [{ kind: 'quiet-stall', severity: 'critical', label: 'Current run quiet', detail: 'Current run only' }];
  f.runTimeline = [
    { id: 'healthy-old-1', lane: 'one', startedMs: start, endedMs: first, outcome: 'succeeded', folders: ['src'] },
    { id: 'healthy-old-2', lane: 'one', startedMs: second, endedMs: NOW - 1000, outcome: 'succeeded', folders: ['src'] },
  ];
  state.lastAt = new Date(NOW).toISOString(); state.tlWinDays = 0; state.tlLive = false; state.tlFrac = 0.1;
  assert.equal(build().pf.lanes![0].run, 'healthy-old-1');
  state.tlFrac = 0.8;
  assert.equal(build(NOW + 100).pf.lanes![0].run, 'healthy-old-2');
  assert.deepEqual(activePulseEvents(state, NOW + 100).map(e => e.text), ['Run complete']);
  state.tlFrac = 0.1; build(NOW + 200);
  assert.deepEqual(activePulseEvents(state, NOW + 200), []);
});

test('overview feedback geometry clears placed label pills', () => {
  const state = testState();
  const event = { townId: '0', kind: 'failure' as const, text: 'Run failed', tone: 'bad' as const, x: 0, y: 0, z: 40, atMs: NOW, durationMs: 2800 };
  emitPulseEvent(state, event);
  const pill = { x: 300, y: 300 - event.z - 24, w: 140, h: 24, rec: null };
  state.lastPlacedLabels = [pill];
  const env = { state, nowMs: NOW + 100, reducedMotion: false, cam: { scale: 1, x: 300, y: 300 } } as RenderEnv;
  const display = feedbackDisplay(env, { ...event, id: 'probe' });
  assert.equal(display.x, event.x);
  assert.equal(display.y, event.y);
  assert.ok(300 - display.z + 13 < pill.y - pill.h / 2, 'whole warning clears the pill');
});

function expeditionFixture() {
  const setup = fixture();
  setup.state.expeditions = [{ run: 'ad-hoc', title: 'Active build', attachedTo: 'feedback', repoRoot: '/fixture/feedback', folder: 'src', started: new Date(NOW - 1200000).toISOString() }];
  return { ...setup, expedition: setup.state.expeditions[0] };
}

test('expedition quiet-stall health emits a district stall at either severity and rearms after recovery', () => {
  for (const severity of ['warning', 'critical'] as const) {
    const { state, expedition, build } = expeditionFixture();
    build();
    expedition.health = [{ kind: 'quiet-stall', severity, label: 'Quiet run', detail: 'No output' }];
    const comp = build(NOW + 100);
    const events = activePulseEvents(state, NOW + 100);
    assert.equal(comp.exps.length, 1);
    assert.deepEqual(events.map(e => [e.kind, e.tone]), [['stall', 'warn']]);
    assert.equal(events[0].x, comp.districtMap.get('src')!.x);
    assert.equal(comp.pipeline?.scrapyard, null, 'scrapyard is removed from the map');
    build(NOW + 200);
    assert.equal(activePulseEvents(state, NOW + 200)[0].id, events[0].id);
    build(NOW + 4000);
    assert.deepEqual(activePulseEvents(state, NOW + 4000), [], 'unchanged health does not restart the warning');
    expedition.health = []; build(NOW + 5000);
    expedition.health = [{ kind: 'quiet-stall', severity, label: 'Quiet again', detail: 'No output' }];
    build(NOW + 6000);
    assert.deepEqual(activePulseEvents(state, NOW + 6000).map(e => e.kind), ['stall']);
  }
});

test('critical expedition health is not a terminal failure', () => {
  const { state, expedition, build } = expeditionFixture();
  build();
  expedition.health = [{ kind: 'retry-looping', severity: 'critical', label: 'Retrying', detail: 'Repeated attempts' }];
  const unhealthy = build(NOW + 100);
  assert.equal(unhealthy.pipeline?.scrapyard, null);
  assert.deepEqual(activePulseEvents(state, NOW + 100), [], 'severity alone cannot classify a failure or stall');
});

test('replay ignores unrecorded expedition health and crosses recorded terminal failures', () => {
  const { state, f, expedition, build } = expeditionFixture();
  const start = NOW - 86400000, middle = start + 43200000;
  f.settlement!.timeline = [{ at: new Date(start).toISOString(), total: 1, totalLoc: 12000, folders: { src: 1 }, folderLoc: { src: 12000 } }];
  state.expeditionTimeline = [{ ...expedition, startedMs: middle,
    health: [{ kind: 'quiet-stall', severity: 'critical', label: 'Current health only', detail: 'No observation history' }] }];
  state.lastAt = new Date(NOW).toISOString(); state.tlWinDays = 0; state.tlLive = false; state.tlFrac = 0.25;
  build();
  state.tlFrac = 0.75;
  assert.equal(build(NOW + 100).exps.length, 1);
  assert.deepEqual(activePulseEvents(state, NOW + 100), [], 'historical appearance cannot turn current health into a warning or failure');
  f.runTimeline = [{ id: 'older-run', title: 'Recorded failure', outcome: 'failed', startedMs: middle - 1000, endedMs: middle }];
  state.tlFrac = 0.25; build(NOW + 200);
  state.tlFrac = 0.75; build(NOW + 300);
  assert.deepEqual(activePulseEvents(state, NOW + 300).map(e => e.kind), ['failure']);
});
