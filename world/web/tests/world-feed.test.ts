import assert from 'node:assert/strict';
import test from 'node:test';
import { createRunSource, RunHistoryError, type RunAdapter, type RunEvidence, WorldFeed, type WorldData, type WorldRun, type WorldPatch } from '../src/host/index';
import { applyPatch } from '../src/host/patch';
import { HostSession } from '../src/host/session';
import { HOST_PROTOCOL } from '../src/host/protocol';
import { EmbeddedTransport } from '../src/transport';
import { projectExpedition } from '../src/projection';
import { runLabel } from '../src/host/status';
import { testState } from './state-fixture';
import { applyStatusPayload } from '../src/snapshot-state';
import { buildWorld, createLayoutCache } from '../src/layout/world';

const time = (n: number) => new Date(Date.UTC(2026, 11, 13, 10, 0, n)).toISOString();
const ids = { repositoryId: 'abc', factoryId: 'fix', startedAt: time(1), id: 'r1', title: 'Maintenance' };
const live: WorldRun = {
  ...ids, phase: 'running', actions: ['stop'],
  workers: [
    { node: 'check', executionId: 'exec1', workerId: 'a', model: 'red' },
    { node: 'check', executionId: 'exec2', workerId: 'b', model: 'blue' },
  ],
};
const suspended: WorldRun = { ...ids, phase: 'suspended', reason: 'request', actions: ['answer'] };
const data: WorldData = {
  at: time(1), revision: 1, repositories: [{ id: 'abc', name: 'tools', profiles: [{
    name: 'Review', factoryId: 'fix', graphId: 'g', nodes: [{ name: 'check', kind: 'step', stage: 0 }], edges: [],
  }] }], runs: [{ ...ids, phase: 'queued' }],
};
const change = (revision: number, run: WorldRun): WorldPatch =>
  ({ revision, baseRevision: revision - 1, at: time(revision), runs: [run] });
const fail = () => assert.fail('unexpected recovery');

test('replay uses observations from that point, including parallel executions and independent permissions', () => {
  const feed = new WorldFeed(fail);
  feed.update(data);
  const working = feed.update(change(2, live))!.snapshot;
  const state = testState();
  applyStatusPayload(state, working);
  const floor = () => buildWorld(state, createLayoutCache(), Date.parse(time(5)), null).compounds[0].profiles![0];
  // Two executions of one node are still one run, so one courtyard unit.
  assert.deepEqual(floor().units.map(u => u.nodes), [['check']]);
  const paused = feed.update(change(3, suspended))!.snapshot;
  const readonly = structuredClone(paused);
  delete readonly.expeditions[0].runDetails!.allowedActions;
  applyStatusPayload(state, readonly);
  assert.equal(floor().attention, 'Awaiting input');
  assert.equal(floor().active, false);
  assert.deepEqual(floor().units.map(u => u.status), ['awaiting'], 'a paused hosted run keeps its unit and raises its pennant');
  feed.update(change(4, { ...suspended, reason: 'wait', actions: [] }));
  const latest = feed.update(change(5, { ...ids, phase: 'finished', endedAt: time(5), result: 'succeeded' }))!.snapshot;
  const replay = (t: number) => projectExpedition(latest.expeditionTimeline[0], Date.parse(time(t)));
  assert.deepEqual([0, 1, 2, 3, 4, 5].map(t => runLabel(replay(t).runDetails)),
    ['unknown', 'Queued', 'running', 'Awaiting input', 'Waiting for timer', 'succeeded']);
  assert.deepEqual(replay(2).crew?.map(w => [w.executionId, w.workerId]), [['exec1', 'a'], ['exec2', 'b']]);
  assert.equal(replay(3).outcome, undefined);
  assert.equal(replay(3).runDetails?.allowedActions, undefined);
  assert.deepEqual(replay(3).crew, []);
  const duplicate = { ...live, workers: [live.workers[0], live.workers[0]] };
  assert.throws(() => new WorldFeed(() => {}).update({ ...data, runs: [duplicate] }), /execution ID/);
});

test('a delta preserves unrelated histories and carries no previous executions or private host fields', () => {
  const history = { complete: true, executions: [{ id: 'old', node: 'check', instance: '1', attempt: 1, state: 'completed' as const }] };
  const feed = new WorldFeed(fail);
  const base = feed.update({ ...data, runs: [{ ...live, history }, { ...live, id: 'other', history }] })!.snapshot;
  const row = { ...live, title: 'Renamed', token: 'private' };
  const { delta, snapshot } = feed.update(change(2, row))!;
  const wire = structuredClone(delta!);
  assert.equal(wire.runs.length, 1);
  assert.doesNotMatch(JSON.stringify(wire), /private|other|"old"/);
  assert.equal(snapshot.expeditions[1], base.expeditions[1]);
  assert.equal(snapshot.expeditions[0].runDetails!.executions, base.expeditions[0].runDetails!.executions);
  assert.deepEqual(applyPatch(base, wire), snapshot);
  assert.equal(base.expeditions[0].title, live.title);
  const cleared = feed.update(change(3, { ...live, history: { executions: [], complete: false } }))!.snapshot;
  assert.deepEqual(cleared.expeditions[0].runDetails!.executions, []);
  const empty = feed.update({ at: time(4), baseRevision: 3, revision: 4, removedRepositoryIds: ['abc'] })!.snapshot;
  assert.deepEqual([empty.factories, empty.expeditions, empty.expeditionTimeline], [[], [], []]);
});

test('the SDK rejects stale snapshots and pauses through a revision gap', async () => {
  const messages: { type: string; payload: any }[] = [];
  const session = new HostSession({
    onResync: request => messages.push({ type: 'gap', payload: request }),
  }, (type, payload) => messages.push({ type, payload }));
  session.update({ ...data, runs: [suspended] });
  session.receive({ type: 'zeroshot-world:ready', schemaVersion: 1, hostProtocol: HOST_PROTOCOL });
  session.update(change(2, { ...suspended, actions: [] }));
  session.update({ ...data, runs: [suspended] });
  session.update(change(2, suspended));
  session.update(change(4, suspended));
  assert.deepEqual(messages.find(m => m.type === 'gap')?.payload, { afterRevision: 2, minimumRevision: 4 });
  session.update({ ...data, revision: 3, runs: [suspended] });
  session.update({ ...data, at: time(4), revision: 4, runs: [suspended] });
  assert.equal(messages.filter(m => m.type === 'status').at(-1)?.payload.hostRevision, 4);
  assert.equal(messages.filter(m => m.type === 'patch').length, 1);
});

test('invalid writes are atomic and cannot reopen controls with a stale recovery snapshot', () => {
  const gaps: (number | undefined)[] = [];
  const feed = new WorldFeed(gap => gaps.push(gap.minimumRevision));
  feed.update(data);
  const invalid = { ...change(2, live), revision: 5, removedRunIds: [live.id] };
  assert.throws(() => feed.update(invalid), /Conflicting/);
  assert.deepEqual(gaps, [5]);
  feed.update({ ...data, revision: 4, runs: [suspended] });
  assert.equal(feed.current, undefined);
  const recovered = feed.update({ ...data, revision: 5, at: time(5), runs: [
    { ...suspended, transitions: [{ phase: 'queued', at: time(1) }, { ...live, at: time(2) }] },
  ] })!.snapshot;
  assert.equal(projectExpedition(recovered.expeditions[0], Date.parse(time(2))).crew?.length, 2);
  const updated = feed.update({ baseRevision: 5, revision: 6, at: time(6),
    repositories: [{ ...data.repositories[0], name: 'renamed' }] })!.snapshot;
  assert.equal(updated.expeditions[0].repoName, 'renamed');
});

test('old viewers receive full snapshots without commands and stale legacy snapshots cannot restore grants', () => {
  const sent: string[] = [];
  const session = new HostSession({}, type => sent.push(type));
  session.receive({ type: 'zeroshot-world:ready', schemaVersion: 1 });
  session.update(data);
  session.update(change(2, suspended));
  assert.equal(sent.filter(t => t === 'status').length, 2);
  assert.ok(!sent.includes('patch'));
  const legacy = new WorldFeed(fail);
  legacy.update({ ...data, revision: undefined, at: time(4) });
  assert.equal(legacy.update({ ...data, revision: undefined, runs: [suspended] }), undefined);
  assert.deepEqual(legacy.current?.expeditions[0].runDetails?.allowedActions, []);
});

test('a missed frame message requests a checkpoint and a burst paints only the latest state', async t => {
  const events = new EventTarget();
  const sent: string[] = [];
  const parent = { postMessage(m) { sent.push(m.type); } } as Window;
  const viewer = new EmbeddedTransport({ parent, addEventListener: events.addEventListener.bind(events),
    removeEventListener: events.removeEventListener.bind(events) }, 'https://host.test');
  const feed = new WorldFeed(fail);
  const push = (type: string, payload: unknown) => events.dispatchEvent(Object.assign(new Event('message'), {
    source: parent, origin: 'https://host.test', data: { type: 'zeroshot-world:' + type, payload },
  }));
  const paints: FrameRequestCallback[] = [];
  globalThis.requestAnimationFrame = callback => paints.push(callback);
  t.after(() => { Reflect.deleteProperty(globalThis, 'requestAnimationFrame'); });
  const rendered: (number | undefined)[] = [];
  const controls: boolean[] = [];
  const off = viewer.subscribePush({ onStatus: (s, only) => {
    rendered.push(s.hostRevision);
    controls.push(Boolean(only));
  } });
  t.after(off);
  push('capabilities', { runActions: true });
  push('status', feed.update(data)!.snapshot);
  const first = feed.update(change(2, live))!;
  const second = feed.update(change(3, suspended))!;
  push('patch', second.delta);
  push('patch', first.delta);
  push('patch', second.delta);
  assert.equal(sent.filter(type => type === 'zeroshot-world:resync').length, 1);
  assert.equal((await viewer.fetchStatus()).hostRevision, 1);
  assert.equal(viewer.capabilities.runActions, false);
  push('status', second.snapshot);
  push('patch', first.delta);
  push('patch', feed.update(change(4, live))!.delta);
  push('patch', feed.update(change(5, suspended))!.delta);
  assert.equal(paints.length, 1);
  paints[0](99);
  push('patch', feed.update(change(6, { ...suspended, actions: [] }))!.delta);
  paints[1](100);
  assert.deepEqual(controls, [false, false, false, true], 'revoking a grant must not relayout every repository');
  assert.deepEqual(rendered, [1, 3, 5, 6]);
  assert.equal((await viewer.fetchStatus()).expeditions?.[0].runDetails?.observations?.length, 5);
});

function delayedSource(send: (update: Parameters<WorldFeed['update']>[0]) => void) {
  const loads: { signal: AbortSignal; finish(data: RunEvidence): void; reject(error: Error): void }[] = [];
  const adapter: RunAdapter<WorldRun> = {
    id: row => row.id, unchanged: Object.is, project: run => ({ run, repository: data.repositories[0] }),
    load: (_row, signal) => new Promise<RunEvidence>((finish, reject) => { loads.push({ signal, finish, reject }); }),
  };
  return { source: createRunSource(adapter, send), loads };
}
const evidence: RunEvidence = { history: { complete: true, executions: [
  { id: 'exec1', node: 'check', instance: '1', attempt: 1, state: 'completed', startedAt: 1, endedAt: 2 },
] } };
const reason = (expected: string) => (error: unknown) => error instanceof RunHistoryError && error.reason === expected;

test('late history cannot restore a removed run or its graph, even if its ID is reused', async () => {
  const feed = new WorldFeed(fail);
  const { source, loads } = delayedSource(update => feed.update(update));
  source.publish([live]);
  const request = source.loadRun(live.id);
  source.change([], [live.id]);
  assert.equal(loads[0].signal.reason, 'removed');
  source.change([suspended]);
  loads[0].finish({ history: { complete: true, executions: [] } });
  await assert.rejects(request, reason('removed'));
  assert.equal(feed.current?.expeditions[0].runDetails?.complete, false);
  assert.equal(feed.current?.expeditions[0].state, 'suspended');
});

test('a status change during a history read keeps the read and lands it on the newest run', async () => {
  const feed = new WorldFeed(fail);
  const { source, loads } = delayedSource(update => feed.update(update));
  source.publish([live]);
  const request = source.loadRun(live.id);
  source.change([suspended]);
  source.change([{ ...live, workers: live.workers.slice(1) }]);
  assert.equal(loads.length, 1, 'one read, not one per change');
  assert.equal(loads[0].signal.aborted, false);
  loads[0].finish(evidence);
  await request;
  const run = feed.current?.expeditions[0];
  assert.equal(run?.state, 'running');
  assert.equal(run?.runDetails?.complete, true);
  assert.deepEqual(run?.runDetails?.executions.map(row => row.id), ['exec1']);
});

test('history reports why it did not arrive: closed, failed or never visible', async () => {
  const { source, loads } = delayedSource(() => {});
  source.publish([live]);
  const closed = source.loadRun(live.id);
  source.close();
  assert.equal(loads[0].signal.reason, 'closed');
  loads[0].reject(new DOMException('aborted', 'AbortError'));
  await assert.rejects(closed, reason('closed'));

  const other = delayedSource(() => {});
  other.source.publish([live]);
  const failed = other.source.loadRun(live.id);
  const cause = new Error('502');
  other.loads[0].reject(cause);
  await assert.rejects(failed, error => reason('failed')(error) && (error as Error).cause === cause);
  await assert.rejects(other.source.loadRun('missing'), reason('removed'));
  other.source.loadRun(live.id);
  assert.equal(other.loads.length, 2, 'a failed read can be retried');
});

test('the session only asks to reopen Details when a retry can help', async () => {
  const replies: unknown[] = [];
  let source!: ReturnType<typeof delayedSource>;
  const session = new HostSession({ loadRun: id => source.source.loadRun(id) }, (type, payload) => {
    if (type === 'history-result') replies.push(payload);
  });
  source = delayedSource(update => session.update(update));
  source.source.publish([live]);
  session.receive({ type: 'zeroshot-world:ready', schemaVersion: 1, hostProtocol: HOST_PROTOCOL });
  const ask = (id: number) => session.receive({ type: 'zeroshot-world:history', payload: { id, runId: live.id } });
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));

  ask(1);
  source.source.change([suspended]);
  source.loads[0].finish(evidence);
  await settle();
  ask(2);
  source.source.change([], [live.id]);
  await settle();
  assert.deepEqual(replies, [{ id: 1 }, { id: 2, error: 'This run is no longer available.' }]);
});
