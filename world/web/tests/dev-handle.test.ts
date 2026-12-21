import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { resolveDevTarget } from '../src/dev-targets';
import { applyStatusPayload } from '../src/snapshot-state';
import { buildWorld } from '../src/layout/world';
import { replayEpoch } from '../src/timeline-state';
import { factoryStateAt } from '../src/projection';
import { testState } from './state-fixture';
import { collectExternalTargets } from '../src/render-agent-choreography';
import { stepAgentMotion, liveAgentPose } from '../src/agent-motion';

test('agent focus follows a live cross-repository walk and uses placement before paint and in replay', () => {
  const state = testState();
  state.tlLive = true;
  const now = Date.parse('2026-12-09T12:00:00Z');
  const folders = ['src', 'web', 'docs', 'ops', 'tests'].map(name => ({ name, loc: 80000, files: 120 }));
  state.factories = ['alpha', 'beta'].map(factory => ({ factory, repoRoot: `/${factory}`, kind: 'repo', folders,
    settlement: { totalCommits: 90, totalLoc: 400000, lastAt: new Date(now).toISOString() } }));
  state.relations = [{ from: 'alpha', to: 'beta' }];
  const id = 'custom-agent';
  state.externalAgents = [{ id, title: 'Agent', harness: 'custom', attachedTo: 'alpha', folder: 'src',
    state: 'working', action: 'Edit src/app.ts' }];
  const placement = () => state.world!.compounds.flatMap(comp => comp.extWorking).find(agent => agent.a.id === id)!;
  const assertCentered = (position: { x: number; y: number }) => {
    const bounds = resolveDevTarget(state, id).bounds!;
    assert.ok(Math.abs((bounds.x1 + bounds.x2) / 2 - position.x) < 1e-7);
    assert.ok(Math.abs((bounds.y1 + bounds.y2) / 2 - position.y) < 1e-7);
  };
  const paint = (t: number) => stepAgentMotion(state, state.world!,
    collectExternalTargets(state.world!, new Map()).targets, { t, nowMs: now + t * 1000, still: false });
  state.world = buildWorld(state, state.layoutCache, now, null);
  assertCentered(placement()); // No motion frame has been painted yet.
  paint(10);
  state.externalAgents[0] = { ...state.externalAgents[0], attachedTo: 'beta' };
  state.world = buildWorld(state, state.layoutCache, now, null);
  paint(20);
  const live = liveAgentPose(state, id)!;
  assert.equal(live.phase, 'walking');
  assert.ok(Math.hypot(live.x - placement().x, live.y - placement().y) > 20, "still walking, more than half a town away");
  assertCentered(live);

  state.externalAgentTimeline = [{ ...state.externalAgents[0], startedMs: now - 1000, spans: [[now - 1000, now + 1000]] }];
  state.tlLive = false;
  state.tlEpochMs = now;
  state.world = buildWorld(state, state.layoutCache, now);
  assert.equal(liveAgentPose(state, id), live, 'seek precedes the next paint, leaving a cached live pose');
  assert.ok(Math.hypot(live.x - placement().x, live.y - placement().y) > 20);
  assertCentered(placement());
});

test('script targets follow stable repository, folder and agent ids across snapshot reordering', () => {
  const state = testState();
  let factories = ['one', 'two'].map(name => ({ factory: name, repoRoot: `/${name}`, repoId: `repo:${name}`,
    kind: 'repo' as const, folders: [{ name: 'src', loc: 1200, files: 5 }] }));
  const agent = { title: 'Agent one', id: 'agent:one', tool: 'codex', repoId: 'repo:one', attachedTo: 'one', state: 'working' };
  const apply = () => {
    applyStatusPayload(state, { schemaVersion: 1, at: '2026-12-08T00:00:00Z', factories, externalAgents: [agent],
      expeditions: [], expeditionTimeline: [], externalAgentTimeline: [], relations: [] });
    state.world = buildWorld(state, state.layoutCache);
  };
  apply();
  assert.equal(resolveDevTarget(state, 'repo:one').selection.townId, townIdOf(state.factories[0]));
  assert.equal(resolveDevTarget(state, '/one/src').selection.townId, townIdOf(state.factories[0]));
  assert.equal(resolveDevTarget(state, 'agent:one').selection.townId, townIdOf(state.factories[0]));
  factories = [...factories].reverse(); apply();
  assert.equal(resolveDevTarget(state, 'repo:one').selection.townId, townIdOf(state.factories[1]));
  assert.equal(resolveDevTarget(state, '/one/src').selection.townId, townIdOf(state.factories[1]));
  const target = resolveDevTarget(state, 'agent:one');
  assert.equal(target.selection.townId, townIdOf(state.factories[1]));
  assert.ok(target.bounds, 'focus resolves the current projected agent seat');
  assert.throws(() => resolveDevTarget(state, '0'), /Unknown/);
  assert.throws(() => resolveDevTarget(state, 'src'), /Unknown/);
  factories[1].repoId = factories[0].repoId;
  assert.throws(() => resolveDevTarget(state, 'repo:two'), /Ambiguous/);
});

test('absolute script epochs work without slider history, including zero and subminute timestamps', () => {
  const state = testState();
  state.tlLive = false;
  for (const epoch of [0, 1000.5, Date.parse('2026-01-01T00:00:00Z')]) {
    state.tlEpochMs = epoch;
    assert.equal(replayEpoch(state), epoch);
    assert.equal(buildWorld(state).epochMs, epoch);
  }
  state.tlLive = true;
  assert.equal(replayEpoch(state), null);
});

test('1Y replays a full year even when the focused repo was founded in July', () => {
  const state = testState();
  state.lastAt = '2026-12-08T12:00:00Z';
  const founded = '2026-07-10T12:00:00Z';
  const repo = { factory: 'young', settlement: { timeline: [{ at: founded, total: 1 }] } };
  state.factories = [repo];
  state.focusTownId = townIdOf(state.factories[0]);
  state.tlLive = false;
  state.tlFrac = 0;
  assert.equal(replayEpoch(state), Date.parse(founded));

  state.tlWinDays = 365;
  const start = replayEpoch(state)!;
  assert.equal(start, Date.parse('2025-12-08T12:00:00Z'));
  assert.equal(factoryStateAt(repo, start).founded, false);
  state.tlFrac = 1;
  assert.equal(replayEpoch(state), Date.parse(state.lastAt));

  // Zoom into a selection entirely before the first commit.
  state.tlWinStart = Date.parse('2026-02-01T12:00:00Z');
  state.tlWinEnd = Date.parse('2026-03-01T12:00:00Z');
  state.tlWinDays = 0;
  assert.equal(replayEpoch(state), state.tlWinEnd);
  state.tlFrac = 0;
  assert.equal(replayEpoch(state), state.tlWinStart);
});
