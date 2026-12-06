'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');
const { resume } = require('./smoke-environment');

function fixture(t, { lateClose, duplicateSetup = false }) {
  const logs = new Map();
  const subscriptions = [];
  let root;
  let successor;
  const record = (part, message) => logs.set(part, [...(logs.get(part) || []), message]);
  t.mock.method(global, 'fetch', async (_url, options) => {
    if (options?.method === 'POST') {
      root = JSON.parse(options.body).runId;
      return Response.json({ runId: root });
    }
    return Response.json({ runId: root, parts: [root, successor] });
  });
  const rpc = async (method, params) => {
    switch (method) {
      case 'run/logs': {
        const part = params.partId || root;
        subscriptions.push(params);
        record(part, 'setup-per-attempt');
        if (part === successor) {
          record(part, 'startup-attempt=2');
          if (duplicateSetup) record(part, 'setup-per-attempt');
        }
        record(part, `teardown-attempt=${part === successor ? 2 : 1}`);
        return {};
      }
      case 'run/status':
        return {
          currentPartId: successor || root,
          status: { phase: 'finished', terminalResult: { reason: 'fixture_failed' } },
          workspaceRecovery: { recoverable: true },
        };
      case 'run/resume':
        successor = params.successorPartId;
        // A subscription still draining the predecessor can see the accepted successor.
        // An explicit part selector prevents that stream from crossing the boundary.
        if (lateClose) {
          for (const subscription of subscriptions) {
            if (!subscription.partId) record(successor, 'setup-per-attempt');
          }
        }
        return { runId: root, currentPartId: successor };
      case 'run/list':
        return { runs: [{ runId: root, currentPartId: successor }] };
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

test('resume smoke counts setup once when the predecessor log stream closes early', async (t) => {
  await resume(fixture(t, { lateClose: false }));
});

test('resume smoke counts setup once when the predecessor stream drains after handoff', async (t) => {
  await resume(fixture(t, { lateClose: true }));
});

test('resume smoke still rejects two setup executions in the same part', async (t) => {
  await assert.rejects(resume(fixture(t, { lateClose: true, duplicateSetup: true })), {
    code: 'ERR_ASSERTION',
  });
});
