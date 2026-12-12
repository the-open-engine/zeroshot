import { position, v5Detail, v5Event } from './v5-test-support';
import test from 'node:test';
import assert from 'node:assert/strict';
import { ApiError, createApiClient } from './api';
import {
  appendHistory,
  createExampleRunHistory,
  createRunHistorySource,
  readRunDetail,
} from './run-history-source';
import type { HistoryEvent, HistoryPage } from './run-history';
import { HISTORY_PENDING_RETRY_MS } from './history-response';
import { runDetailFixture as detail } from './test-support';

test('downloaded v5 histories preserve exact integers through definitions and accepted answer pages', async () => {
  const id = 'original-run';
  for (const integer of ['9007199254740993', '18446744073709551615', '-9223372036854775808']) {
    const accepted = v5Event(1, {
      kind: 'vector',
      vector: {
        id: 'answer',
        runId: id,
        kind: 'answer',
        createdAt: 2000,
        requestId: 'question',
        answer: { signals: {}, output: { count: 'EXACT' } },
        answeredBy: { kind: 'person', displayName: 'Example reviewer' },
        answeredAt: 2000,
      },
    });
    const definition = {
      ...v5Detail(id),
      initialInput: { count: 'EXACT' },
      phase: 'finished',
      terminal: { status: 'succeeded', output: { count: 'EXACT' } },
      cursor: position(1),
      history: { initialCursor: position(0), cursor: position(1), complete: true, limitations: [] },
    };
    const text = JSON.stringify([
      { detail: definition, definitions: [definition], events: [accepted] },
    ]).replaceAll('"EXACT"', integer);
    const fetcher = async () => new Response(text);
    const http = await createApiClient(new URL('https://example.test/'), fetcher)('example');
    const source = createExampleRunHistory(new URL('https://example.test/'), fetcher);
    const selected = await source.detail(id);
    assert.equal(JSON.stringify(selected.initialInput), `{"count":${integer}}`);
    assert.equal(
      JSON.stringify(selected.terminal),
      `{"status":"succeeded","output":{"count":${integer}}}`
    );
    assert.equal(
      JSON.stringify(await source.forDefinition!(position(0)).detail(id)),
      JSON.stringify(selected)
    );
    const page = await source.page(id, position(0));
    assert.equal(JSON.stringify(page.events[0]), JSON.stringify((http as any)[0].events[0]));
    assert.equal(
      JSON.stringify(page.events[0].event.vector?.answer?.output),
      `{"count":${integer}}`
    );
  }
});

test('the HTTP source maps only the pending history problem to a retry delay', () => {
  const base = new URL('https://example.test/ui/api/');
  const source = createRunHistorySource(createApiClient(base), base);
  assert.equal(
    source.retryDelay?.(new ApiError(503, 'history_pending', 'History is pending.')),
    HISTORY_PENDING_RETRY_MS
  );
  assert.equal(
    source.retryDelay?.(new ApiError(503, 'history_unavailable', 'History is unavailable.')),
    undefined
  );
  assert.equal(source.retryDelay?.(new Error('not an HTTP problem')), undefined);
});

test('HTTP history details require supported definition and projection versions before replay', async () => {
  const base = new URL('https://example.test/ui/api/');
  let response: unknown = v5Detail();
  const source = createRunHistorySource(
    createApiClient(base, async () => Response.json(response)),
    base
  );
  assert.deepEqual(await source.detail('run/selected'), v5Detail());
  for (const field of ['version', 'projectionVersion']) {
    for (const version of [0, 1, '2', null, undefined]) {
      response = { ...v5Detail(), [field]: version };
      await assert.rejects(
        source.detail('run/selected'),
        (error: unknown) => error instanceof ApiError && error.code === 'incompatible_history'
      );
    }
  }
});

test('run definition identity must exactly match the selected run', async () => {
  const expected = v5Detail();
  assert.equal(expected.runId, 'run/selected');
  for (const runId of ['other-run', '', undefined]) {
    const base = new URL('https://example.test/ui/api/');
    const source = createRunHistorySource(
      createApiClient(base, async () => Response.json({ ...expected, runId })),
      base
    );
    await assert.rejects(
      source.detail(expected.runId),
      (error: unknown) => error instanceof ApiError && error.code === 'run_identity_mismatch'
    );
  }
});

test('simulated histories use the same explicit definition version checks', async () => {
  const mount = new URL('https://example.test/ui/');
  for (const versions of [
    { version: 1, projectionVersion: 1 },
    { version: undefined, projectionVersion: 1 },
    { version: 1, projectionVersion: 2 },
  ]) {
    const source = createExampleRunHistory(mount, async () =>
      Response.json([{ detail: { ...detail(), ...versions }, events: [] }])
    );
    if (versions.version === 1 && versions.projectionVersion === 1)
      assert.equal((await source.detail('run/selected')).example, true);
    else
      await assert.rejects(
        source.detail('run/selected'),
        (error: unknown) => error instanceof ApiError && error.code === 'incompatible_history'
      );
  }
});

test('simulated run lists keep successful output only in detail', async () => {
  const output = { report: 'large retained result' };
  const run = {
    ...detail(),
    phase: 'finished',
    terminal: { status: 'succeeded' as const, output },
  };
  const source = createExampleRunHistory(new URL('https://example.test/ui/'), async () =>
    Response.json([{ detail: run, events: [] }])
  );
  const [summary] = (await source.list()).runs;
  assert.deepEqual(summary.terminal, { status: 'succeeded' });
  assert.equal('graph' in summary, false);
  assert.deepEqual((await source.detail(run.runId)).terminal, { status: 'succeeded', output });
});

const record = (cursor: string): HistoryEvent => ({
  cursor,
  event: { kind: 'safe_log', execution: null, line: cursor },
});
const page = (...records: HistoryEvent[]): HistoryPage => ({
  events: records,
  nextCursor: records.at(-1)?.cursor ?? 'v2:0',
  headCursor: 'v2:12',
  complete: false,
});

test('detail and terminal replay reject malformed or forward-pointing failure context', () => {
  const run = detail();
  const valid = { recorded: [{ message: 'Delivery failed', cursor: 'v2:1' }], incomplete: false };
  for (const context of [
    false,
    'invalid',
    { incomplete: null },
    { recorded: null, incomplete: false },
    { ...valid, recorded: Array(6).fill({ message: 'too many' }) },
    { ...valid, primary: { message: '\u001bunsafe control' } },
    ...['v2:2', 'v2:00', 'v2:9223372036854775808'].map((cursor) => ({
      ...valid,
      primary: { message: 'Unavailable log', cursor },
    })),
  ]) {
    const terminal = { status: 'failed', reason: 'delivery_failed', context };
    assert.throws(() => readRunDetail({ ...run, cursor: 'v2:1', terminal }, run.runId));
    const incoming = page({
      cursor: 'v2:1',
      event: { kind: 'terminal', result: terminal },
    } as HistoryEvent);
    assert.throws(() => appendHistory([], incoming));
  }
  for (const context of [
    valid,
    {},
    { primary: { message: 'Runtime failed' } },
    { recorded: valid.recorded },
    { incomplete: true },
    undefined,
  ]) {
    const terminal = { status: 'failed', reason: 'delivery_failed', context } as const;
    assert.equal(readRunDetail({ ...run, cursor: 'v2:1', terminal }, run.runId).terminal, terminal);
    assert.equal(
      appendHistory([], page({ cursor: 'v2:1', event: { kind: 'terminal', result: terminal } }))
        .length,
      1
    );
  }
});

test('retried and overlapping replay pages do not duplicate events or mutate the earlier prefix', () => {
  const previous = Array.from({ length: 9 }, (_, index) => record(`v2:${index + 1}`));
  const incoming = page(record('v2:9'), record('v2:10'), record('v2:10'), record('v2:11'));
  const next = appendHistory(previous, incoming);
  assert.deepEqual(
    next.map(({ cursor }) => cursor),
    Array.from({ length: 11 }, (_, index) => `v2:${index + 1}`)
  );
  assert.deepEqual(
    previous.map(({ cursor }) => cursor),
    Array.from({ length: 9 }, (_, index) => `v2:${index + 1}`)
  );
  assert.deepEqual(appendHistory(next, incoming), next);
});

test('ledger-recorded times are optional and must be positive safe Unix milliseconds', () => {
  const timed = { ...record('v2:1'), recordedAt: 1_725_000_000_123 };
  const untimed = record('v2:2');
  const next = appendHistory([], page(timed, untimed));
  assert.equal(next[0].recordedAt, 1_725_000_000_123);
  assert.equal(next[1].recordedAt, undefined);
  for (const recordedAt of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, '1', null]) {
    const invalid = { ...record('v2:1'), recordedAt } as unknown as HistoryEvent;
    assert.throws(() => appendHistory([], page(invalid)));
  }
});

test('ledger-recorded times never go backwards and do not affect resent copies', () => {
  const at = (cursor: string, recordedAt?: number): HistoryEvent =>
    recordedAt === undefined ? record(cursor) : { ...record(cursor), recordedAt };
  const previous = appendHistory([], page(at('v2:1', 2_000), at('v2:2')));
  // An unknown time between known ones and an equal time are accepted.
  assert.equal(appendHistory(previous, page(at('v2:3', 2_000))).length, 3);
  assert.throws(() => appendHistory(previous, page(at('v2:3', 1_999))));
  assert.throws(() => appendHistory([], page(at('v2:1', 2_000), at('v2:2', 1_999))));
  // A resent event may gain or lose its time, as during a mixed-version upgrade.
  const resent = appendHistory(previous, page(at('v2:2', 3_000), at('v2:3', 3_000)));
  assert.equal(resent[1].recordedAt, undefined);
  assert.equal(resent[2].recordedAt, 3_000);
});

test('empty caught-up page preserves retained output', () => {
  const previous = [record('v2:1')];
  assert.deepEqual(
    appendHistory(previous, { events: [], nextCursor: 'v2:1', headCursor: 'v2:1', complete: true }),
    previous
  );
});

test('replay cannot jump over missing events, reorder new events, or accept a conflicting retransmission', () => {
  const previous = [record('v2:1')];
  for (const incoming of [
    page(record('v2:3')),
    page(record('v2:2'), record('v2:1')),
    page({
      cursor: 'v2:1',
      event: { kind: 'terminal', result: { status: 'succeeded', output: null } },
    }),
  ]) {
    assert.throws(() => appendHistory(previous, incoming), /gap or inconsistent cursor/);
    assert.equal(previous.length, 1);
  }
  assert.throws(
    () => appendHistory([record('v2:8')], page(record('v2:9'))),
    /gap or inconsistent cursor/
  );
});

test('next, head and completion cursors must describe the exact retained prefix', () => {
  const previous = [record('v2:1')];
  const valid = {
    events: [record('v2:2')],
    nextCursor: 'v2:2',
    headCursor: 'v2:3',
    complete: false,
  };
  for (const invalid of [
    { nextCursor: 'v2:3' },
    { nextCursor: 'v2:1' },
    { headCursor: 'v2:1' },
    { complete: true },
    { headCursor: 'v2:2' },
    { events: [] },
  ]) {
    assert.throws(
      () => appendHistory(previous, { ...valid, ...invalid }),
      /gap or inconsistent cursor/
    );
  }
  assert.deepEqual(
    appendHistory(previous, { ...valid, headCursor: 'v2:2', complete: true }).map(
      ({ cursor }) => cursor
    ),
    ['v2:1', 'v2:2']
  );
  assert.deepEqual(
    appendHistory([], { events: [], nextCursor: 'v2:0', headCursor: 'v2:0', complete: true }),
    []
  );
});

test('cursor comparisons retain native integer precision and reject invalid cursor syntax', () => {
  const first = page(record('v2:1'));
  assert.equal(appendHistory([], { ...first, headCursor: 'v2:9223372036854775807' }).length, 1);
  for (const headCursor of [
    'v2:9223372036854775808',
    'v2:01',
    'v2:-1',
    'v2:1.0',
    'v2:1e3',
    'other:1',
  ]) {
    assert.throws(() => appendHistory([], { ...first, headCursor }), /gap or inconsistent cursor/);
  }
});

test('remote launch names are independent recorded text, with no catalog lookup', () => {
  for (const profileName of [undefined, 'saved-profile']) {
    for (const environmentName of [undefined, 'Saved environment']) {
      const value = { ...detail('launch'), profileName, environmentName };
      const recorded = readRunDetail(value, 'launch');
      assert.equal(recorded.profileName, profileName);
      assert.equal(recorded.environmentName, environmentName);
    }
  }
  for (const invalid of ['', 'x'.repeat(129), 'bad\nname', { name: 'profile' }]) {
    for (const field of ['profileName', 'environmentName']) {
      assert.throws(() => readRunDetail({ ...detail('launch'), [field]: invalid }, 'launch'));
    }
  }
});

test('canonical bookmark resolution is bound to the requested alias without adding replay parts', () => {
  const resolved = {
    ...detail('root'),
    currentPartId: 'current',
    parts: ['root', 'current'],
    requestedRunId: 'discarded',
    historyRevision: 3,
    ledgerRanges: [{ partId: 'root', afterCursor: 'v2:0', throughCursor: 'v2:1' }],
  };
  assert.equal(readRunDetail(resolved, 'discarded'), resolved);
  assert.equal(resolved.parts.includes('discarded'), false);
  const laterStart = { ...resolved, parts: ['surviving', 'current'] };
  assert.equal(readRunDetail(laterStart, 'discarded'), laterStart);
  for (const invalid of [
    { ...resolved, requestedRunId: 'another' },
    { ...resolved, requestedRunId: undefined },
    { ...resolved, historyRevision: undefined },
  ]) {
    assert.throws(
      () => readRunDetail(invalid, 'discarded'),
      (error: unknown) => error instanceof ApiError && error.code === 'run_identity_mismatch'
    );
  }
});
