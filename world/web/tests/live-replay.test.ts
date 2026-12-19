import assert from 'node:assert/strict';
import test from 'node:test';
import { expeditionsAt, externalAgentsAt } from '../src/projection';
import { FOLDER_PERIOD_MS, folderAt, workAt } from '../src/projection-agents';
import { indexTemporalData } from '../src/projection-index';
import { externalById } from '../src/selectors';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { townIdOf } from '../src/repository-bindings';
import { playbackClock, replayEpoch, timelineExtent, timelineSpan } from '../src/timeline-state';
import { testState } from './state-fixture';

test('feed-only history establishes an overview range for playback and scrubbing', () => {
  const state = testState();
  const from = Date.parse('2026-12-08T10:00:00Z');
  const to = from + 3600_000;
  state.externalAgentTimeline = [{ id: 'feed', title: 'Independent history',
    startedMs: from, endedMs: to, spans: [[from, to]] }];
  assert.deepEqual(state.factories, []);
  assert.deepEqual(timelineExtent(state), { minT: from, maxT: to, scoped: [] });
  assert.equal(timelineSpan(state)?.fullMinT, from);
  state.tlLive = false;
  state.tlFrac = 0.25;
  assert.equal(replayEpoch(state), from + 900_000);
  const clock = playbackClock(state);
  assert.ok(clock?.kind === 'rate');
  assert.equal(clock.atMs, from + 900_000);
  assert.equal(externalAgentsAt(state, replayEpoch(state))[0]?.state, 'working');
  state.tlFrac = 0.75;
  assert.equal(replayEpoch(state), from + 2700_000);
  state.externalAgentTimeline = [];
  assert.equal(timelineExtent(state), null, 'an empty overview still has no range');
});

test('unattached history does not extend a focused or filtered replay range', () => {
  const state = testState();
  const from = Date.parse('2026-12-08T10:00:00Z');
  state.externalAgentTimeline = [{ id: 'feed', title: 'Independent history',
    startedMs: from, endedMs: from + 3600_000 }];
  for (const filter of ['onlyActive', 'onlyFactories', 'onlyWorked24h'] as const) {
    state[filter] = true;
    assert.equal(timelineExtent(state), null, filter);
    state[filter] = false;
  }
  state.factories = [{ factory: 'repo', kind: 'repo', lanes: [] }];
  state.focusTownId = townIdOf(state.factories[0]);
  assert.equal(timelineExtent(state), null, 'a focused empty repository excludes unattached history');
  state.externalAgentTimeline.push({ id: 'attached', title: 'Repository history', attachedTo: 'repo',
    startedMs: from + 7200_000, endedMs: from + 10800_000 });
  assert.equal(timelineExtent(state)?.minT, from + 7200_000);
  assert.equal(timelineExtent(state)?.maxT, from + 10800_000);
});

test('short observed work replays at its recorded folder after idle, metadata enrichment and exit', () => {
  const state = testState();
  const base = Date.parse('2026-12-08T10:00:00Z');
  const action = (folder: string, at: number) => [{ at: new Date(at).toISOString(), kind: 'Edit', text: `${folder}/file` }];
  state.factories = [{ factory: 'repo', kind: 'repo', lanes: [],
    folders: [{ name: 'src', files: 1, loc: 10 }, { name: 'web', files: 1, loc: 10 }],
    settlement: { firstAt: new Date(base - 86400000).toISOString(), totalCommits: 2, totalLoc: 20,
      timeline: [{ at: new Date(base - 86400000).toISOString(), total: 2, totalLoc: 20,
        folders: { src: 1, web: 1 }, folderLoc: { src: 10, web: 10 } }] } }];
  state.externalAgents = [];
  state.externalAgentTimeline = [{ id: 'agent', title: 'Recorded worker', attachedTo: 'repo',
    startedAt: new Date(base).toISOString(), endedAt: new Date(base + 6000).toISOString(),
    state: 'idle', folder: 'src', spans: [[base, base + 1000]], recent: action('src', base + 5000),
    observations: [
      { atMs: base + 1000, state: 'working', folder: 'web', file: 'web/file', recent: action('web', base + 1000) },
      { atMs: base + 4000, state: 'working', folder: 'src', file: 'src/file', recent: action('src', base + 4000) },
      { atMs: base + 5000, state: 'idle', folder: 'src', recent: action('src', base + 4000) },
      { atMs: base + 6000, state: 'stopped', recent: [] },
    ] }];
  indexTemporalData(state);
  const at = base + 2000;
  const replayed = externalById(state, 'agent', at)!;
  assert.equal(replayed.state, 'working');
  assert.equal(replayed.folder, 'web');
  assert.deepEqual(replayed.recent, action('web', base + 1000));
  assert.equal(externalById(state, 'agent', base + 4500)?.folder, 'src');
  assert.equal(externalById(state, 'agent', base + 5500)?.state, 'idle');
  assert.deepEqual(externalAgentsAt(state, base + 6000), []);
  assert.equal(externalById(state, 'agent', base - 1), null, 'do not borrow future live state');
  assert.equal(externalById(state, 'agent', base + 6000), null, 'do not borrow stale timeline state');
  state.tlLive = false;
  state.tlFrac = (at - (base - 86400000)) / (base + 6000 - (base - 86400000));
  state.lastAt = new Date(base + 6000).toISOString();
  const world = buildWorld(state, createLayoutCache(), at);
  assert.equal(world.compounds[0].extWorking[0].district?.name, 'web', 'recorded folder controls map placement');
});


test('replay uses observed health and permissions without borrowing recovery or future signals', () => {
  const state = testState();
  const health = [{kind:'rate-limited' as const,severity:'critical' as const,label:'Rate limited',detail:'Wait'}];
  state.externalAgentTimeline = [{id:'health',title:'Health worker',startedMs:0,live:true,health,steering:{permissionMode:'edit'},observations:[
    {atMs:1000,state:'working',health:[],steering:{permissionMode:'plan'}},
    {atMs:2000,state:'working',health,steering:{permissionMode:'plan'}},
    {atMs:3000,state:'working',health:[],steering:{permissionMode:'edit'}},
  ]}];
  assert.deepEqual(externalAgentsAt(state,500)[0]?.health,[]);
  assert.deepEqual(externalAgentsAt(state,1500)[0]?.health,[]);
  const unhealthy = externalAgentsAt(state,2500)[0];
  assert.deepEqual(unhealthy.health,health);
  assert.equal(unhealthy.steering?.permissionMode,'plan');
  assert.equal(unhealthy.steering?.canStop,false);
  assert.deepEqual(externalAgentsAt(state,3500)[0]?.health,[]);
  assert.equal(externalAgentsAt(state,3500)[0]?.steering?.permissionMode,'edit');
});

test('a recording clip keeps brief work and finished runs in view for its exposure, agents a few exposures, and replay without one does not', () => {
  const state = testState();
  const hour = 3_600_000;
  const base = Date.parse('2026-12-08T10:00:00Z');
  const iso = (ms: number) => new Date(ms).toISOString();
  state.externalAgentTimeline = [{ id: 'agent', harness: 'claude', startedAt: iso(base), endedAt: iso(base + hour), state: 'idle', spans: [[base, base + hour]] }] as never;
  state.expeditionTimeline = [{ run: 'run', started: iso(base), ended: iso(base + hour), steps: [] }] as never;
  indexTemporalData(state);
  const later = base + 5 * hour;
  const seen = () => [externalAgentsAt(state, later).map(a => a.state), expeditionsAt(state, later).map(e => e.run)];
  assert.deepEqual(seen(), [[], []], 'both are long over');
  state.tlExposureMs = 6 * hour;
  assert.deepEqual(seen(), [['working'], ['run']], 'the exposure reaches back to them');
  state.tlExposureMs = 2 * hour;
  assert.deepEqual(seen(), [['working'], []], 'an agent works through pauses of a few exposures, so a timelapse does not flicker it in and out');
  state.tlExposureMs = 20 * 60_000;
  assert.deepEqual(seen(), [[], []], 'the exposure has moved past them');
  assert.deepEqual(externalAgentsAt(state, base - 1), [], 'nothing is shown before it started');
});

test('an agent replays as working inside its recorded spans, whatever an older live snapshot said', () => {
  const state = testState();
  const base = Date.parse('2026-12-08T10:00:00Z');
  state.factories = [{ factory: 'repo', kind: 'repo', lanes: [] }];
  state.externalAgentTimeline = [{ id: 'agent', title: 'Worker', attachedTo: 'repo', startedMs: base, endedMs: base + 4 * 3600_000,
    spans: [[base + 3600_000, base + 2 * 3600_000]],
    observations: [{ atMs: base, state: 'idle', folder: 'src' }] }];
  indexTemporalData(state);
  assert.equal(externalAgentsAt(state, base + 1800_000)[0]?.state, 'idle', 'outside its spans the snapshot stands');
  assert.equal(externalAgentsAt(state, base + 5400_000)[0]?.state, 'working', 'inside a span it was working');
});

test('a replayed agent stands where it worked most in each half hour, not wherever its last file was', () => {
  const from = Math.ceil(Date.parse('2026-12-08T10:00:00Z') / FOLDER_PERIOD_MS) * FOLDER_PERIOD_MS;
  const fileTrail: [number, string][] = [
    [from + 60_000, 'web/a.ts'], [from + 120_000, 'web/b.ts'], [from + 180_000, 'docs/c.md'], [from + 240_000, 'web/c.ts'], [from + 300_000, 'docs/d.md'],
    [from + FOLDER_PERIOD_MS + 60_000, 'README.md'], [from + FOLDER_PERIOD_MS + 120_000, 'crates/x.rs'], [from + FOLDER_PERIOD_MS + 180_000, 'crates/y.rs'],
  ];
  const agent = { fileTrail, folder: 'fallback' };
  assert.equal(folderAt(agent, from + 200_000), 'web');
  assert.equal(folderAt(agent, from + 310_000), 'web', 'one file elsewhere does not move it');
  assert.equal(folderAt(agent, from + FOLDER_PERIOD_MS + 30_000), 'crates', 'the next half hour has its own place');
  assert.equal(folderAt(agent, from + 3 * FOLDER_PERIOD_MS), 'crates', 'a quiet half hour keeps the last file it touched');
  assert.equal(folderAt({ fileTrail: [], folder: 'fallback' }, from), 'fallback');
});

test('a replayed agent works in the building its transcript put it in that half hour, and its town comes before build output', () => {
  const from = Math.ceil(Date.parse('2026-12-08T10:00:00Z') / FOLDER_PERIOD_MS) * FOLDER_PERIOD_MS;
  const workTrail: [number, string][] = [[from + 600_000, 'web/src'], [from + FOLDER_PERIOD_MS + 60_000, 'crates/core']];
  assert.deepEqual(workAt({ workTrail }, from + 60_000), { folder: 'web', workPath: 'web/src' }, 'its first file that half hour is later on');
  assert.deepEqual(workAt({ workTrail }, from + 2 * FOLDER_PERIOD_MS), { folder: 'crates', workPath: 'crates/core' });
  const fileTrail: [number, string][] = [[from + 1000, 'target/debug/a.d'], [from + 2000, 'target/debug/b.d'], [from + 3000, 'web/src/app.ts']];
  assert.deepEqual(workAt({ fileTrail }, from + 5000, new Set(['web'])), { folder: 'web', workPath: 'web/src' });
  assert.equal(workAt({ fileTrail }, from + 5000).folder, 'target', 'without the town it counts what it saw');
});

test('state-only start observations retain historical folder routing and explicit folders take precedence', () => {
  const from = Math.ceil(Date.parse('2026-12-08T10:00:00Z') / FOLDER_PERIOD_MS) * FOLDER_PERIOD_MS;
  const state = testState();
  state.factories = [{ factory: 'repo', kind: 'repo', lanes: [],
    folders: [{ name: 'docs', files: 1, loc: 1 }, { name: 'src', files: 1, loc: 1 }] }];
  const fileTrail: [number, string][] = [
    [from + 1000, 'target/debug/a.d'], [from + 2000, 'target/debug/b.d'],
    [from + 3000, 'docs/guide/readme.md'], [from + FOLDER_PERIOD_MS + 1000, 'src/lib/main.rs'],
  ];
  for (const trail of [
    { fileTrail },
    { fileTrail, workTrail: [[from + 1000, 'docs/guide'], [from + FOLDER_PERIOD_MS + 1000, 'src/lib']] as [number, string][] },
    {},
  ]) {
    state.externalAgentTimeline = [{ id: 'feed', title: 'Feed session', attachedTo: 'repo',
      startedMs: from, live: true, state: 'working', folder: 'current', workPath: 'current/path', ...trail,
      observations: [{ atMs: from, state: 'needs_input' }] }];
    indexTemporalData(state);
    for (const [at, folder, path] of [
      [from + 5000, 'docs', 'docs/guide'],
      [from + FOLDER_PERIOD_MS + 5000, 'src', 'src/lib'],
    ] as const) {
      const agent = externalAgentsAt(state, at)[0];
      assert.equal(agent.state, 'needs_input', 'the synthesized start state is retained');
      assert.equal(agent.folder, 'fileTrail' in trail ? folder : 'current');
      assert.equal(agent.workPath, 'fileTrail' in trail ? path : 'current/path');
    }
    state.externalAgentTimeline[0].observations = [{ atMs: from, state: 'needs_input', folder: 'recorded' }];
    assert.equal(externalAgentsAt(state, from + 5000)[0].folder, 'recorded', 'explicit observations keep their location');
    state.externalAgentTimeline[0].observations.push({ atMs: from + 6000, state: 'stopped' });
    assert.deepEqual(externalAgentsAt(state, from + 7000), [], 'location inference cannot reopen a stopped observation');
  }
});
