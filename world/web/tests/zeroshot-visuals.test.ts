import assert from 'node:assert/strict';
import test from 'node:test';
import { HARNESS_STYLE } from './harness-fixture';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { activePulseEvents } from '../src/layers/pipeline/events';
import { drawExpeditionTent } from '../src/render-props';
import { drawExternalSeated, drawExternalWorker } from '../src/render-figures';
import { drawStagePips } from '../src/render-stage-pips';
import { resolveTooltip } from '../src/tooltip-content';
import {
  expeditionAsLane,
  expeditionCrewMembers,
  expeditionStageSummary,
  isVerifierStep,
  memberHarnessColor,
  siteStageSummary,
} from '../src/zeroshot-stages';
import orbital from '../src/skins/orbital';
import worldSkin from '../src/skins/world';
import * as contract from '../src/skin-contract';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import { makeStubCtx, testGeometry, world as skinWorld } from './skin-fixture';
import { testState } from './state-fixture';

const NOW = Date.parse('2026-12-10T10:00:00Z');

test('siteStageSummary distinguishes autonomous repair loops from quiet stalls and preserves each stage’s harness color', () => {
  const state = testState();
  state.factories = [{
    factory: 'demo', kind: 'factory', repoRoot: '/demo',
    settlement: { totalLoc: 5000, totalCommits: 10, firstAt: '2026-12-01T00:00:00Z', lastAt: new Date(NOW).toISOString() },
    folders: [{ name: 'src', loc: 5000, files: 12 }],
    lanes: [{
      lane: '1', run: 'run-a', state: 'running', started: new Date(NOW).toISOString(),
      diff: { folders: ['src'] },
      checkpoints: { visited: ['implement'], loopIteration: 2 },
      crew: [
        { step: 'implement', graphKind: 'worker', stage: 0, active: false, model: 'claude-sonnet-4' },
        { step: 'verify', graphKind: 'verifier', stage: 1, active: true, model: 'gpt-5-codex', started: new Date(NOW).toISOString(), lastSeen: new Date(NOW).toISOString() },
      ],
    }],
  }];
  const comp = buildWorld(state, createLayoutCache(), NOW).compounds[0];
  const summary = siteStageSummary(comp.sites[0]);
  assert.equal(summary.stageCount, 2);
  assert.equal(summary.stageIndex, 1);
  assert.equal(summary.pips[0].kind, 'worker');
  assert.equal(summary.pips[0].status, 'done');
  assert.equal(summary.pips[1].kind, 'verifier');
  assert.equal(summary.pips[1].status, 'active');
  assert.equal(summary.loopIter, 2);
  assert.equal(summary.repairing, true);
  assert.equal(summary.isQuiet, false);
  assert.deepEqual(summary.pips.map(p => p.harnessColor), [HARNESS_STYLE.claude.color, HARNESS_STYLE.codex.color]);

  // Quiet stall overrides repairing so actual trouble stays warning-toned.
  state.factories[0].lanes![0].health = [{ kind: 'quiet-stall', severity: 'critical', label: 'Quiet', detail: 'No output' }];
  const stalledComp = buildWorld(state, createLayoutCache(), NOW).compounds[0];
  const stalled = siteStageSummary(stalledComp.sites[0]);
  assert.equal(stalled.isQuiet, true);
  assert.equal(stalled.repairing, false);
  assert.equal(stalled.pips[1].status, 'quiet');
});

test('expedition stage summary and lane projection reflect real steps instead of hardcoded bars', () => {
  const exp = {
    run: 'exp-1', title: 'Fix auth token', step: 'review',
    steps: [['implement', NOW - 60000, NOW - 20000], ['review', NOW - 20000, null]] as [string, number | null, number | null][],
  };
  const crew = expeditionCrewMembers(exp);
  assert.deepEqual(crew.map(c => [c.step, c.active, isVerifierStep(c)]), [
    ['implement', false, false],
    ['review', true, true],
  ]);
  const summary = expeditionStageSummary(exp);
  assert.equal(summary.stageCount, 2);
  assert.equal(summary.pips[0].status, 'done');
  assert.equal(summary.pips[1].status, 'active');
  assert.equal(summary.pips[1].kind, 'verifier');

  const lane = expeditionAsLane(exp);
  assert.ok(lane);
  assert.deepEqual(lane.checkpoints?.visited, ['implement']);
  assert.equal(memberHarnessColor({ model: 'claude-opus' }), HARNESS_STYLE.claude.color);
  assert.equal(memberHarnessColor({ model: 'o3-mini' }), HARNESS_STYLE.codex.color);
  assert.equal(memberHarnessColor({ model: 'custom-script', kind: 'script' }), null);

  // Animated stage pips render from the summary. Themes only pick a palette; run-details covers each theme still.
  const pipCtx = makeStubCtx();
  drawStagePips(pipCtx as unknown as CanvasRenderingContext2D, { x: 100, y: 100 }, summary, { theme: 'world', t: 1, reducedMotion: false });
  assert.ok(pipCtx.calls > 4);
  const envCtx = makeStubCtx();
  drawExpeditionTent({ ctx: envCtx as unknown as CanvasRenderingContext2D, reducedMotion: false } as never, { x: 0, y: 0, e: exp }, 1);
  assert.ok(envCtx.calls > 10);
});

test('lane repair iteration advances emit a cyan repair pulse without triggering a stall', () => {
  const state = testState();
  state.factories = [{
    factory: 'demo', kind: 'factory', repoRoot: '/demo',
    settlement: { totalLoc: 5000, totalCommits: 10, firstAt: '2026-12-01T00:00:00Z', lastAt: new Date(NOW).toISOString() },
    folders: [{ name: 'src', loc: 5000, files: 12 }],
    lanes: [{ lane: '1', run: 'run-r', state: 'running', started: new Date(NOW).toISOString(), diff: { folders: ['src'] }, checkpoints: { loopIteration: 1 }, crew: [] }],
  }];
  const cache = createLayoutCache();
  buildWorld(state, cache, NOW);
  assert.deepEqual(activePulseEvents(state, NOW), []);
  state.factories[0].lanes![0].checkpoints = { loopIteration: 2 };
  buildWorld(state, cache, NOW + 100);
  const events = activePulseEvents(state, NOW + 100);
  assert.deepEqual(events.map(e => [e.kind, e.tone, e.text]), [['repair', 'cyan', 'Repair #2']]);
});

test('agent tooltips preserve waiting and finished states without notification dots', () => {
  const state = testState();
  const awaiting = { id: 'a1', title: 'Approve migration', harness: 'claude', state: 'awaiting_input', folder: 'src', lastActive: new Date(NOW).toISOString() };
  const unread = { id: 'a2', title: 'Add tests', harness: 'codex', state: 'idle', unread: true, lastActive: new Date(NOW - 60000).toISOString() };
  state.externalAgents = [awaiting, unread];
  const tipAwaiting = resolveTooltip(state, { kind: 'external', agentId: 'a1' }, { nowMs: NOW });
  assert.match(tipAwaiting?.sub || '', /Waiting for your reply/);
  const tipUnread = resolveTooltip(state, { kind: 'external', agentId: 'a2' }, { nowMs: NOW });
  assert.equal(tipUnread?.sub, 'codex · Done 1m ago');
  const tipDrone = resolveTooltip(state, { kind: 'external', agentId: 'a1', drone: { label: 'Explorer', file: 'src/auth.ts', action: 'Read src/auth.ts' } }, { nowMs: NOW });
  assert.equal(tipDrone?.title, 'Subagent · Explorer');
  assert.match(tipDrone?.sub || '', /auth\.ts/);

  // A completed turn stays in the tooltip, with no extra shape above the agent.
  const idleCtx = makeStubCtx();
  const unreadCtx = makeStubCtx();
  const baseEnv = (ctx: unknown) => ({ ctx, state, cam: state.cam, reducedMotion: true } as never);
  drawExternalSeated(baseEnv(idleCtx), { x: 0, y: 0, townId: '0', seed: 1, a: { ...unread, unread: false } }, 0);
  drawExternalSeated(baseEnv(unreadCtx), { x: 0, y: 0, townId: '0', seed: 1, a: unread }, 0);
  assert.equal(unreadCtx.calls, idleCtx.calls);

  // Non-editing posture suppresses ambient editing sparks on World external workers.
  const editCtx = makeStubCtx();
  const readCtx = makeStubCtx();
  const baseAgent = { x: 0, y: 0, townId: '0', seed: 1, a: { ...awaiting, state: 'working' } };
  drawExternalWorker({ ctx: editCtx, state, cam: state.cam, reducedMotion: false } as never, { ...baseAgent, posture: 'editing' }, 1.2);
  drawExternalWorker({ ctx: readCtx, state, cam: state.cam, reducedMotion: false } as never, { ...baseAgent, posture: 'reading' }, 1.2);
  assert.ok(editCtx.calls > readCtx.calls, 'reading posture suppresses editing sparks');
});

test('Orbital probes paint harness colors instead of overriding every external agent to gold', () => {
  const fillsFor = (harness: string) => {
    const fills: string[] = [];
    const base = makeStubCtx();
    const ctx = new Proxy(base, {
      set(target, key, val) {
        if (key === 'fillStyle' && typeof val === 'string') fills.push(val);
        return Reflect.set(target, key, val);
      },
    });
    const H = contract.resolveSkin(orbital, worldSkin.tokens, AOE_BASE_HOOKS).hooks;
    const item = { ...skinWorld.compounds[0].extWorking[0], hs: HARNESS_STYLE[harness] };
    H.drawExternalWorker(testGeometry(ctx), item, 1);
    return fills;
  };
  assert.ok(fillsFor('claude').includes(HARNESS_STYLE.claude.color));
  assert.ok(fillsFor('codex').includes(HARNESS_STYLE.codex.color));
});
