import assert from 'node:assert/strict';
import test from 'node:test';
import { agentPill, PILL_MAX } from '../src/agent-words/pill';
import { agentTipLine, editDiffAt } from '../src/agent-words/tooltip';
import type { ExternalAgent } from '../src/factory-types';
import { FLOAT_S, FRESH_MS, captureFirstSeen, floaterProgress, placeEditFloaters } from '../src/layers/edit-floaters/model';
import { floaterSpot, paintFloater, WORLD_FLOATER } from '../src/layers/edit-floaters/render';
import { boxesClear } from '../src/label-dom';
import type { Compound } from '../src/world-types';
import { makeStubCtx, testGeometry } from './skin-fixture';
import { testState } from './state-fixture';

const NOW = Date.parse('2026-12-09T12:00:00Z');
const minsAgo = (m: number) => new Date(NOW - m * 60_000).toISOString();
const working = (extra: Partial<ExternalAgent>): ExternalAgent => ({
  id: 'a', title: 'Refactor OAuth token refresh', harness: 'claude', label: 'Claude', state: 'working', lastActive: minsAgo(0), ...extra,
});
const pill = (extra: Partial<ExternalAgent>, compact = false) => agentPill(working(extra), { refNow: NOW, compact }).text;

// Pills are what several agents in one folder show at once: any regression back to branch, PR, folder or raw
// command text makes them overlap into walls of text.
test('single-agent pills say one or two plain words and never echo branch, PR, folder or raw commands', () => {
  const bloated = { branch: 'feat/oauth-token-refresh', prUrl: 'https://github.com/o/r/pull/9', folder: 'docs', worktree: true };
  const editing = pill({ ...bloated, action: 'Edit web/src/timeline-ui-controller.ts', file: 'web/src/timeline-ui-controller.ts' });
  assert.match(editing, /^editing timeline.*…\.ts$/);
  assert.ok(editing.length <= PILL_MAX, editing);
  assert.equal(pill({ ...bloated, action: 'Edit src/auth.ts', file: 'src/auth.ts' }), 'editing auth.ts');
  assert.equal(pill({ action: 'Edit src/auth.ts', file: 'src/auth.ts' }, true), 'editing', 'town overview keeps the verb alone');
  assert.equal(pill({ action: 'Read', file: '' }), 'reading');
  assert.equal(pill({ action: 'Bash: cargo test -p core --no-fail-fast' }), 'running tests');
  assert.equal(pill({ action: 'Bash: npm --prefix web run build' }), 'building');
  assert.equal(pill({ action: 'Bash: git commit -m "wip"' }), 'running git');
  assert.equal(pill({ action: 'Bash: echo hello > /tmp/x' }), 'running bash');
  assert.equal(pill({}), 'thinking');
  assert.equal(pill({ steering: { permissionMode: 'plan' } }), 'planning');
  assert.deepEqual(agentPill(working({ state: 'awaiting_input' }), { refNow: NOW }), { text: 'needs you', tone: 'attention' });
  const stalled = working({ lastActive: minsAgo(14), health: [{ kind: 'quiet-stall', severity: 'warning', label: 'Quiet', detail: '' }] });
  assert.deepEqual(agentPill(stalled, { refNow: NOW }), { text: 'quiet 14m', tone: 'warn' });
  for (const text of [editing, pill({ ...bloated })]) assert.doesNotMatch(text, /feat|#9|docs|claude/i);
});

test('the hover tooltip second line names who, doing what, the diff and how long, without fragment soup', () => {
  const line = (a: ExternalAgent, isWorking = true) => agentTipLine(a, { refNow: NOW, epochMs: null, working: isWorking });
  const editing = working({ action: 'Edit web/src/auth.ts', file: 'web/src/auth.ts', folder: 'web', startedAt: minsAgo(4), linesAdded: 48, linesRemoved: 12 });
  assert.equal(line(editing), 'Claude · Editing auth.ts · +48 -12 · 4 min');
  assert.equal(line({ ...editing, linesAdded: 0, linesRemoved: 0, branch: 'feat/oauth' }), 'Claude · Editing auth.ts · 4 min · feat/oauth');
  assert.equal(line({ ...editing, branch: 'feat/oauth-token-refresh-with-a-long-name' }), 'Claude · Editing auth.ts · +48 -12 · 4 min', 'a branch never wraps the line');
  assert.equal(line(working({ state: 'awaiting_input', lastActive: minsAgo(6) })), 'Claude · Waiting for your reply · 6 min');
  const quiet = working({ folder: 'src', lastActive: minsAgo(12), health: [{ kind: 'quiet-stall', severity: 'warning', label: 'Quiet', detail: '' }] });
  assert.equal(line(quiet), 'Claude · Quiet in src/ for 12 min');
  assert.equal(line(working({ state: 'idle', unread: true, lastActive: minsAgo(4) }), false), 'Claude · Done 4m ago');
  assert.equal(line(working({ state: 'idle', lastActive: minsAgo(12) }), false), 'Claude · Idle 12m ago');
});

// A replay that showed session totals at every moment would claim lines written hours later.
test('replayed diffs count only edits made by the replay moment', () => {
  const a = { linesAdded: 30, linesRemoved: 4, editTrail: [[1_000, 5, 1, 'a.ts'], [2_000, 20, 3, 'b.ts']] as [number, number, number, string][] };
  assert.deepEqual(editDiffAt(a, null), { added: 30, removed: 4 });
  assert.deepEqual(editDiffAt(a, 500), { added: 0, removed: 0 });
  // 5 added lines predate the trail; they count once the replay is inside it.
  assert.deepEqual(editDiffAt(a, 1_500), { added: 10, removed: 1 });
});

function town(agent: ExternalAgent): Compound[] {
  return [{ townId: '0', extWorking: [{ a: agent, x: 1, y: 2 }] } as unknown as Compound];
}

test('live edit floaters rise once from when an edit is first seen, and history on page load never floats', () => {
  const agent = working({ id: 'live', editTrail: [[NOW - FRESH_MS * 2, 9, 9, 'old.ts']] });
  const towns = town(agent);
  const state = testState();
  let seen = captureFirstSeen(state, towns, NOW, true);
  assert.deepEqual(placeEditFloaters(state, towns, { at: NOW, nowMs: NOW, liveMode: true, seen }), [], 'an old edit is history');
  agent.editTrail = [...agent.editTrail!, [NOW + 900, 24, 6, 'auth.ts'], [NOW + 900, 2, 0, 'auth.ts']];
  seen = captureFirstSeen(state, towns, NOW + 1_000, true);
  const [floater] = placeEditFloaters(state, towns, { at: NOW, nowMs: NOW + 1_000, liveMode: true, seen });
  assert.deepEqual([floater.added, floater.removed], [26, 6], 'parallel edits in one batch sum');
  assert.ok(floaterProgress(floater, NOW + 2_000)! > 0);
  assert.equal(floaterProgress(floater, NOW + 1_000 + FLOAT_S * 1000), null, 'gone after its window');
  seen = captureFirstSeen(state, towns, NOW + 9_000, true);
  assert.deepEqual(placeEditFloaters(state, towns, { at: NOW, nowMs: NOW + 9_000, liveMode: true, seen }), [], 'a rebuild never replays it');
});

test('replay floats an edit as playback crosses it, and stays still while paused', () => {
  const editAt = NOW - 3_600_000;
  const towns = town(working({ id: 'replayed', editTrail: [[editAt, 7, 2, 'a.ts']] }));
  const state = testState();
  state.tlPlaying = true;
  state.tlClock = { kind: 'rate', atMs: editAt + 60_000, msPerS: 60_000 };
  const [floater] = placeEditFloaters(state, towns, { at: editAt + 60_000, nowMs: NOW, liveMode: false, seen: new Map() });
  assert.equal(floater.ageS, 1);
  state.tlPlaying = false;
  assert.deepEqual(placeEditFloaters(state, towns, { at: editAt + 60_000, nowMs: NOW, liveMode: false, seen: new Map() }), []);
});

test('reduced motion shows a still floater chip that neither rises, fades, nor strokes text', () => {
  const ys: number[] = [];
  const alphas: number[] = [];
  let strokedText = 0;
  let fills = 0;
  let strokes = 0;
  const ctx = makeStubCtx();
  const g = testGeometry(ctx);
  g.cam.scale = 1.48;
  g._env.reducedMotion = true;
  ctx.fillText = ((_: string, __: number, y: number) => { ys.push(y); alphas.push(ctx.globalAlpha); }) as CanvasRenderingContext2D['fillText'];
  ctx.strokeText = (() => { strokedText++; }) as CanvasRenderingContext2D['strokeText'];
  ctx.fill = (() => { fills++; }) as CanvasRenderingContext2D['fill'];
  ctx.stroke = (() => { strokes++; }) as CanvasRenderingContext2D['stroke'];
  for (const age of [0.2, FLOAT_S * 0.9]) paintFloater(g, { x: 0, y: 0, townId: '0', agentId: 'x', added: 3, removed: 0, startMs: null, ageS: age }, WORLD_FLOATER);
  assert.equal(ys.length, 2);
  assert.equal(ys[0], ys[1]);
  assert.deepEqual(alphas, [1, 1]);
  assert.equal(strokedText, 0, 'chip text is filled cleanly inside a frosted panel rather than outlined');
  assert.equal(fills, 2);
  assert.equal(strokes, 2);
});

// Catches a floater drawn into a neighbouring pill at focus zoom, or as a fixed-size speck at overview zoom.
test('floaters show only at the detail tier and their whole rise stays clear of every placed label', () => {
  const drawn: number[] = [];
  const ctx = makeStubCtx();
  const g = testGeometry(ctx);
  ctx.fillText = ((_: string, x: number) => { drawn.push(x); }) as CanvasRenderingContext2D['fillText'];
  const item = { x: 0, y: 0, townId: '0', agentId: 'x', added: 120, removed: 0, startMs: null, ageS: 1 };
  g.cam.scale = 0.6;
  paintFloater(g, item, WORLD_FLOATER);
  assert.equal(drawn.length, 0, 'nothing at overview zoom');

  const size = { w: 30, h: 14 }, rise = 18;
  const pill = { x: 120, y: 88, w: 80, h: 20 };
  const spot = floaterSpot({ x: 100, y: 100 }, size, rise, [pill]);
  assert.ok(spot && (spot.x !== 100 || spot.y !== 100), 'a pill on the rise path moves the floater');
  const path = { x: spot.x + size.w / 2, y: spot.y - rise / 2, w: size.w, h: size.h + rise };
  assert.ok(boxesClear(path.x, path.y, path.w, path.h, [pill]), 'its whole path clears the pill');
  assert.equal(floaterSpot({ x: 100, y: 100 }, size, rise, [{ x: 115, y: 80, w: 400, h: 400 }]), null, 'with no clear spot it is not drawn');
});
