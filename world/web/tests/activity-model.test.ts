import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { activityDensity, activityByFolder, activityCurve, directorActivityByRepository, forEachScopedActivity, rangeTotals } from '../src/activity-model';
import { timelineSpan } from '../src/timeline-state';
import { testState } from './state-fixture';

const day = 86400000;
const t0 = Date.parse('2026-01-01T00:00:00Z');
const iso = (d: number) => new Date(t0 + d * day).toISOString();

function world() {
  const state = testState();
  state.factories.push(
    { factory: 'old', settlement: { timeline: [{ at: iso(0), total: 1 }, { at: iso(10), total: 41 }, { at: iso(100), total: 41 }] } },
    { factory: 'new', settlement: { timeline: [{ at: iso(90), total: 5 }, { at: iso(100), total: 105 }] },
      runTimeline: [{ id: 'a', startedMs: t0 + 95 * day, endedMs: t0 + 96 * day }, { id: 'b', startedMs: t0 + 99 * day, endedMs: null }] },
  );
  return state;
}

test('commits count by how much history grew between frames, and every run counts once', () => {
  const seen: Record<string, number> = {};
  forEachScopedActivity(world(), (townId, from, to, weight) => {
    assert.ok(from <= to);
    seen[townId] = (seen[townId] || 0) + weight;
  });
  assert.deepEqual(seen, { [townIdOf(world().factories[0])]: 41, [townIdOf(world().factories[1])]: 107 });
});

test('the activity curve keeps everything that happened and puts it where it happened', () => {
  const state = world();
  const span = timelineSpan(state)!;
  assert.deepEqual([span.fullMinT, span.fullMaxT], [t0, t0 + 100 * day], 'the timeline range comes from the same activity');
  const curve = activityCurve(state, span.minT, span.maxT, 10);
  assert.ok(Math.abs(curve.reduce((sum, v) => sum + v, 0) - 148) < 1e-6);
  assert.ok(Math.abs(curve[0] - 41) < 1e-6, 'the first repository grew in the first tenth');
  assert.equal(curve.slice(1, 9).reduce((sum, v) => sum + v, 0), 0, 'nothing happened in the middle');
  assert.ok(Math.abs(curve[9] - 107) < 1e-6, 'the second repository and its runs fill the last tenth');
  state.focusTownId = townIdOf(state.factories[0]);
  assert.ok(Math.abs(activityCurve(state, t0, t0 + 100 * day, 4).reduce((sum, v) => sum + v, 0) - 41) < 1e-6, 'a focused repository counts alone');
});

test('folder activity says where inside a repository the commits landed', () => {
  const state = testState();
  state.factories.push({ factory: 'app', settlement: { timeline: [
    { at: iso(0), total: 2, folders: { src: 2 } },
    { at: iso(50), total: 12, folders: { src: 4, docs: 8 } },
    { at: iso(100), total: 30, folders: { src: 22, docs: 8 } },
  ] } });
  const folders = activityByFolder(state, t0, t0 + 100 * day, 10).get(townIdOf(state.factories[0]))!;
  const sum = (c: Float64Array, from: number, to: number) => c.slice(from, to).reduce((a, b) => a + b, 0);
  assert.ok(Math.abs(sum(folders.get('src')!, 0, 10) - 22) < 1e-9);
  assert.ok(Math.abs(sum(folders.get('docs')!, 0, 5) - 8) < 1e-9 && sum(folders.get('docs')!, 5, 10) < 1e-9, 'docs grew only in the first half');
  assert.ok(sum(folders.get('src')!, 5, 10) > sum(folders.get('src')!, 0, 5), 'src grew mostly in the second half');
});

test('density clips durations and includes both window boundaries without inventing activity in empty slices', () => {
  const state = testState();
  state.factories = [{ factory: 'density', runTimeline: [
    { id: 'start', startedMs: t0, endedMs: t0 },
    { id: 'end', startedMs: t0 + 4 * day, endedMs: t0 + 4 * day },
    { id: 'clipped', startedMs: t0 - day, endedMs: t0 + day },
    { id: 'outside', startedMs: t0 + 5 * day, endedMs: null },
  ] }];
  assert.deepEqual([...activityDensity(state, t0, t0 + 4 * day, 4)], [1, 0, 0, 2 / 3]);
  assert.deepEqual([...activityDensity(state, t0 + 10 * day, t0 + 14 * day, 4)], [0, 0, 0, 0]);
  for (const end of [t0, t0 - 1, NaN, Infinity]) {
    assert.deepEqual([...activityDensity(state, t0, end, 4)], [0, 0, 0, 0]);
  }
});

test('filtered and focused activity excludes sessions attached to repositories outside the scope', () => {
  const state = world();
  state.factories[0].kind = 'factory';
  state.factories[1].kind = 'repo';
  state.externalAgentTimeline = [{ id: 'hidden-agent', title: 'Hidden agent', attachedTo: 'new', startedMs: t0 + 200 * day }];
  state.expeditionTimeline = [{ run: 'hidden-run', title: 'Hidden run', attachedTo: 'new', startedMs: t0 + 200 * day }];
  state.onlyFactories = true;
  assert.equal(activityCurve(state, t0, t0 + 200 * day, 4).reduce((a, b) => a + b), 41);
  assert.equal(timelineSpan(state)!.fullMaxT, t0 + 100 * day, 'filtered sessions cannot extend the rail');
  state.onlyFactories = false;
  state.focusTownId = townIdOf(state.factories[0]);
  assert.equal(activityCurve(state, t0, t0 + 200 * day, 4).reduce((a, b) => a + b), 41);
  state.focusTownId = '';
  assert.equal(activityCurve(state, t0, t0 + 200 * day, 4).reduce((a, b) => a + b), 150);
});

test('director weighting keeps Zeroshot runs and coding agents ahead of repetitive cron operation jobs', () => {
  const state = testState();
  const cronJobs = Array.from({ length: 100 }, (_, i) => ({
    id: `j-${i}`, state: 'succeeded', startedMs: t0 + i * 60000, finishedMs: t0 + (i + 1) * 60000,
  }));
  state.factories = [
    { factory: 'ops-factory', operations: { workflows: [{ name: 'cron', state: 'idle', jobs: cronJobs }] } },
    { factory: 'active-repo', settlement: { timeline: [{ at: iso(0), total: 1 }, { at: iso(1), total: 11 }] } },
  ];
  state.externalAgentTimeline = [
    { id: 'a1', title: 'Agent', attachedTo: 'active-repo', folder: 'web', startedMs: t0, endedMs: t0 + day, spans: [[t0, t0 + day]] },
    { id: 'a2', title: 'Agent 2', attachedTo: 'active-repo', folder: 'web', startedMs: t0, endedMs: t0 + day, spans: [[t0, t0 + day]] },
  ];
  const curves = directorActivityByRepository(state, t0, t0 + day, 16);
  const sum = (c?: Float64Array) => (c ? c.reduce((a, b) => a + b, 0) : 0);
  assert.ok(sum(curves.get(townIdOf(state.factories[1]))) > sum(curves.get(townIdOf(state.factories[0]))), 'commits + coding agents outweigh 100 cron jobs for camera direction');
});

test('the camera weighs a coding agent by the hours it worked, so a long session outweighs a burst of short ones', () => {
  const state = testState();
  const hour = 3600_000;
  state.factories = [{ factory: 'long' }, { factory: 'bursts' }];
  state.externalAgentTimeline = [
    { id: 'l', title: 'Long', attachedTo: 'long', startedMs: t0, endedMs: t0 + 6 * hour, spans: [[t0, t0 + 6 * hour]] },
    ...Array.from({ length: 6 }, (_, i) => ({ id: `b${i}`, title: 'Short', attachedTo: 'bursts', startedMs: t0 + i * hour, endedMs: t0 + i * hour + 60_000, spans: [[t0 + i * hour, t0 + i * hour + 60_000]] as [number, number][] })),
  ];
  const curves = directorActivityByRepository(state, t0, t0 + day, 24);
  const sum = (c?: Float64Array) => (c ? c.reduce((a, b) => a + b, 0) : 0);
  assert.ok(sum(curves.get(townIdOf(state.factories[0]))) > 1.5 * sum(curves.get(townIdOf(state.factories[1]))), 'six hours of one agent outweigh six one-minute sessions');
});

test('a clip closes on what happened in its range: repositories worked on, agent sessions and hours, commits', () => {
  const state = testState();
  const hour = 3600_000;
  state.factories = [
    { factory: 'busy', settlement: { timeline: [{ at: iso(-10), total: 100 }, { at: iso(0), total: 100 }, { at: iso(1), total: 120 }] } },
    { factory: 'agents' },
    { factory: 'asleep', settlement: { timeline: [{ at: iso(-10), total: 500 }, { at: iso(1), total: 500 }] } },
  ];
  state.externalAgentTimeline = [
    { id: 'a', title: 'A', attachedTo: 'agents', startedMs: t0 - hour, endedMs: t0 + 2 * hour, spans: [[t0 - hour, t0 + 2 * hour]] },
    { id: 'b', title: 'B', attachedTo: 'agents', startedMs: t0 - 3 * hour, endedMs: t0 - 2 * hour, spans: [[t0 - 3 * hour, t0 - 2 * hour]] },
  ];
  const totals = rangeTotals(state, t0, t0 + day);
  assert.equal(totals.repositories, 2, 'the repository without commits or agents in the range does not count');
  assert.equal(totals.agents, 1, 'a session that ended before the range does not count');
  assert.ok(Math.abs(totals.agentHours - 2) < 1e-9, 'only the hours inside the range count');
  assert.equal(totals.commits, 20, 'commits made in the range, not the size of the history');
});
