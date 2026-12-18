import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { nodeIteration, projectRunDetails, runIteration, runNodeState, type RunDetails } from '../src/run-details';
import { expeditionAsLane, expeditionStageSummary } from '../src/zeroshot-stages';
import { testState } from './state-fixture';
import { indexTemporalData } from '../src/projection-index';
import { expeditionsAt, projectExpedition } from '../src/projection';
import type { Expedition } from '../src/factory-types';
import { drawStagePips } from '../src/render-stage-pips';
import { makeStubCtx } from './skin-fixture';

function repair(): RunDetails {
  return { complete: true, phase: 'running', active: [{ node: 'worker' }], nodes: [
    { name: 'worker', kind: 'step', stage: 0 },
    { name: 'architecture_review', kind: 'verifier', stage: 1 },
    { name: 'interaction_review', kind: 'verifier', stage: 1 },
    { name: 'delivery', kind: 'step', stage: 2 },
  ], executions: [
    { id: '1', instance: '1', node: 'worker', attempt: 1, state: 'completed', startedAt: 10, endedAt: 20 },
    { id: '2', instance: '2', node: 'architecture_review', attempt: 1, state: 'completed', startedAt: 20, endedAt: 30,
      outcome: { status: 'verifier', signals: { verdict: 'rejected' }, feedback: 'Keep scans out of status.' } },
    { id: '3', instance: '3', node: 'interaction_review', attempt: 1, state: 'completed', startedAt: 20, endedAt: 30,
      outcome: { status: 'verifier', signals: { verdict: 'accepted' }, feedback: 'Map is clear.' } },
    { id: '4', instance: '4', node: 'worker', attempt: 1, state: 'running', startedAt: 40 },
  ] };
}

test('run evidence drives worker, parallel reviewers, pending delivery, and repair on the map', () => {
  const runDetails = repair();
  const e = { run: 'r', title: 'Repair progress', runDetails };
  const summary = expeditionStageSummary(e);
  assert.equal(summary.stageCount, 3);
  assert.deepEqual(summary.pips.map(p => [p.kind, p.status]), [
    ['worker', 'active'], ['verifier', 'rejected'], ['worker', 'pending'],
  ]);
  assert.equal(summary.loopIter, 2);
  assert.equal(summary.repairing, true);
  assert.deepEqual(expeditionAsLane(e)?.checkpoints?.visited, ['architecture_review', 'interaction_review']);
  assert.equal(runNodeState(runDetails, 'delivery'), 'pending');
});

test('provider retries and parallel map items stay in their original node iteration', () => {
  const details = repair();
  details.executions.push({ ...details.executions[3], id: 'retry', attempt: 2 });
  details.executions.push({ ...details.executions[3], id: 'mapped', instance: '5', mapIndices: [1] });
  assert.equal(nodeIteration(details, details.executions[4]), 2);
  assert.equal(nodeIteration(details, details.executions[5]), 1);
  assert.equal(runIteration(details), 2);
});

test('replay reveals results at recorded completion times and hides future delivery', () => {
  const details = { ...repair(), endedAt: 100, phase: 'finished', result: { status: 'succeeded' },
    delivery: { links: { url: 'https://github.com/example/repo/pull/189' } } };
  const before = projectRunDetails(details, 25)!;
  assert.equal(before.executions.length, 3);
  assert.equal(before.executions[1].outcome, undefined);
  assert.equal(before.result, undefined);
  assert.equal(before.delivery, undefined);
  assert.equal(projectRunDetails(details, 45)!.executions[1].outcome?.signals?.verdict, 'rejected');
  assert.equal(projectRunDetails(details, 100)!.delivery?.links?.url, details.delivery.links.url);
});

test('hosted replay reveals terminal facts at the finished observation when duration is unknown', () => {
  const run: Expedition = { run: 'hosted', title: 'Delivery followed by failure', state: 'failed', outcome: 'failed',
    startedMs: 10, runDetails: { nodes: [], executions: [], complete: false, source: 'hosted', phase: 'finished',
      observations: [{ at: 10, phase: 'running', active: [{ node: 'worker' }] }, { at: 30, phase: 'finished', active: [] }],
      result: { status: 'failed', reason: 'after_delivery' }, delivery: { url: 'https://example.invalid/pull/1' } } };
  for (const at of [9, 10, 29]) {
    const before = projectExpedition(run, at);
    assert.equal(before.runDetails?.result, undefined);
    assert.equal(before.runDetails?.delivery, undefined);
    assert.equal(before.outcome, undefined);
  }
  for (const at of [30, 31]) {
    const finished = projectExpedition(run, at);
    assert.equal(finished.runDetails?.phase, 'finished');
    assert.equal(finished.runDetails?.result?.status, 'failed');
    assert.deepEqual(finished.runDetails?.delivery, run.runDetails!.delivery);
    assert.equal(finished.outcome, 'failed');
    assert.equal(finished.runDetails?.endedAt, undefined, 'an observation does not establish an exact end');
    assert.equal(finished.endedMs, undefined);
    assert.equal(finished.runDetails?.complete, false);
  }
  const unobserved = projectRunDetails({ ...run.runDetails!, observations: undefined }, 31)!;
  assert.equal(unobserved.result, undefined, 'the latest phase cannot reveal a future result');
  assert.equal(unobserved.delivery, undefined);
});

test('completion-only replay reveals outcomes at the observed end without inventing starts', () => {
  for (const source of [undefined, 'hosted'] as const) {
    const details: RunDetails = { nodes: [{ name: 'worker', kind: 'step', stage: 0 }], complete: false, source,
      phase: 'finished', endedAt: 30, result: { status: 'failed' }, executions: [
        { id: 'worker', node: 'worker', instance: '1', attempt: 1, state: 'completed', endedAt: 20,
          outcome: { status: 'verifier', signals: { verdict: 'accepted' } } },
        { id: 'unknown', node: 'unknown', instance: '2', attempt: 1, state: 'completed' },
      ] };
    for (const at of [0, 19]) {
      const before = projectRunDetails(details, at)!;
      assert.equal(before.executions.length, 0);
      assert.equal(runNodeState(before, 'worker'), 'pending');
    }
    for (const at of [20, 29, 30, 31]) {
      const projected = projectRunDetails(details, at)!;
      assert.equal(projected.executions.length, 1);
      assert.equal(runNodeState(projected, 'worker'), 'completed');
      assert.deepEqual(projected.executions[0].outcome, details.executions[0].outcome);
      assert.equal(projected.executions[0].startedAt, undefined);
      assert.equal(projected.executions[0].endedAt, 20);
      assert.equal(projected.complete, false);
      assert.deepEqual(projected.active, []);
      assert.equal(projected.result?.status, at >= 30 ? 'failed' : undefined);
    }
  }
});

test('replay labels use recorded reviews after an initially observed repair worker', () => {
  const details = repair();
  details.executions[3] = { ...details.executions[3], state: 'completed', endedAt: 50 };
  details.executions.push(
    { ...details.executions[1], id: '5', instance: '5', startedAt: 60, endedAt: 80 },
    { ...details.executions[2], id: '6', instance: '6', startedAt: 65, endedAt: 90 },
    { ...details.executions[2], id: '7', instance: '7', mapIndices: [1], startedAt: 75, endedAt: 95 },
  );
  const observed: Expedition = { run: 'r', title: 'First seen during repair', started: new Date(0).toISOString(),
    step: 'worker', steps: [['worker', 40, null]], runDetails: details };
  const state = testState();
  state.expeditionTimeline = [observed];
  indexTemporalData(state);
  for (const [at, step, started] of [[70, 'architecture_review + interaction_review', 60], [85, 'interaction_review', 65]] as const) {
    const marker = expeditionsAt(state, at)[0];
    assert.equal(marker.step, step);
    assert.equal(marker.stepStarted, new Date(started).toISOString());
    state.world = { epochMs: at } as typeof state.world;
  }
  assert.equal(projectExpedition(observed, 55).step, 'running', 'a gap must not resurrect the stale worker');
  assert.equal(projectExpedition(observed, 96).step, 'running', 'completed reviewers are not active labels');
});

test('replay retains legacy step labels when recorded execution history is unavailable', () => {
  const legacy: Expedition = { run: 'r', title: 'Legacy run', steps: [['worker', 40, null]] };
  for (const runDetails of [undefined, { nodes: [], executions: [], complete: false, unavailable: true }]) {
    const projected = projectExpedition({ ...legacy, runDetails }, 85);
    assert.equal(projected.step, 'worker');
    assert.equal(projected.stepStarted, new Date(40).toISOString());
  }
});

test('a rejection draws a contrasting cross in every map theme', () => {
  for (const theme of ['world', 'orbital', 'blueprint'] as const) {
    const summary = expeditionStageSummary({ run: 'r', title: 'Run', runDetails: repair() });
    const ctx = makeStubCtx();
    const marks: string[] = [];
    ctx.stroke = () => { if (ctx.strokeStyle === '#fff') marks.push('cross'); };
    drawStagePips(ctx, { x: 100, y: 100 }, summary, { theme, t: 0, reducedMotion: true });
    assert.deepEqual(marks, ['cross'], theme);
  }
});
