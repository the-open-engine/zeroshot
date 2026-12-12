'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');
const { resume, logCollector } = require('./smoke-environment');

function fixture(t, { lateClose, duplicateSetup = false }) {
  const { logs, receive } = logCollector();
  const events = [];
  let root;
  let attempt = 1;
  let historyStart = 0;
  let sequence = 0;
  const record = (message) => {
    const event = { runId: root, cursor: `opaque-${++sequence}`, record: { message } };
    events.push(event);
    return event;
  };
  const work = () => {
    record('setup-per-attempt');
    if (attempt === 2 && duplicateSetup) record('setup-per-attempt');
    record(`startup-attempt=${attempt}`);
    record(`teardown-attempt=${attempt}`);
  };
  t.mock.method(global, 'fetch', async (_url, options) => {
    if (options?.method === 'POST') {
      root = JSON.parse(options.body).runId;
      work();
      return Response.json({ runId: root });
    }
    return Response.json({ version: 2, runId: root });
  });
  const rpc = async (method, params) => {
    switch (method) {
      case 'run/logs': {
        assert.equal(params.runId, root);
        assert.ok(!('partId' in params));
        if (attempt === 2) assert.equal(params.fromCursor, undefined, 'reload after rewind');
        const after = params.fromCursor
          ? events.findIndex((e) => e.cursor === params.fromCursor)
          : historyStart - 1;
        for (const event of events.slice(after + 1)) receive(event);
        return {};
      }
      case 'run/status':
        return {
          runId: root,
          atCursor: events.at(-1).cursor,
          status: { phase: 'finished', terminalResult: { reason: 'fixture_failed' } },
          workspaceRecovery: { recoverable: true },
        };
      case 'run/resume': {
        assert.deepEqual(params, { runId: root, from: { kind: 'restart' }, connections: {} });
        const start = events.length;
        historyStart = start;
        attempt = 2;
        work();
        // A draining predecessor stream can observe the very same successor records
        // later replayed by a new subscription. Work still ran only once.
        if (lateClose) for (const event of events.slice(start)) receive(event);
        return { runId: root };
      }
      case 'run/list':
        return { runs: [{ runId: root }] };
      default:
        assert.fail(`Unexpected method: ${method}`);
    }
  };
  return {
    origin: 'http://target.invalid',
    revision: 'a'.repeat(40),
    client: { rpc, logs },
  };
}

for (const lateClose of [false, true]) {
  test(`resume smoke counts real work once with late predecessor closure ${lateClose}`, async (t) => {
    await resume(fixture(t, { lateClose }));
  });
}

test('resume smoke still rejects two actual setup executions', async (t) => {
  await assert.rejects(resume(fixture(t, { lateClose: true, duplicateSetup: true })), {
    code: 'ERR_ASSERTION',
  });
});
