import assert from 'node:assert/strict';
import test from 'node:test';
import type { WorldApp } from '../src/app-types';
import { areaToCamera } from '../src/camera';
import { createHitRegistry, hitAt, hitId } from '../src/hit-testing';
import { HudStore } from '../src/hud/hud-store';
import { selectOnMap } from '../src/map-selection';
import { toScreen } from '../src/iso-primitives';
import { SCREEN_HALF_H, SCREEN_HALF_W, WALL_Z, closeView } from '../src/layers/profiles/zoom';
import { factoryFocus, unitLit } from '../src/layers/profiles/focus';
import { collectLayerLabels, registerLayerHits } from '../src/layers/runtime';
import type { LayerLabel } from '../src/layers/types';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { createSearchIndex, searchPalette } from '../src/palette-search';
import { paletteTargets } from '../src/palette-targets';
import { resolveTooltip } from '../src/tooltip-content';
import { renderToStaticMarkup } from 'react-dom/server';
import { createElement } from 'react';
import { HudContext } from '../src/hud/hud-store';
import type { Expedition, RunExecution } from '../src/factory-types';
import { LoopbackTransport } from '../src/transport';
import { makeStubCtx, testGeometry } from './skin-fixture';
import { testState } from './state-fixture';

function fixture(w = 1280, h = 720) {
  const state = testState();
  const at = '2026-01-02T12:00:00Z';
  const cam = Object.assign(state.cam, { w, h, scale: .85 });
  state.factories = ['ledger', 'server'].map(factory => ({
    factory, repoRoot: '/' + factory, kind: 'repo',
    settlement: { lastAt: at, totalLoc: 900, timeline: [{ at, total: 1, totalLoc: 900 }] },
    graphProfiles: [{ name: 'check<PR>', graphId: 'g', nodes: [{ kind: 'step', name: 'build', stage: 0 }], edges: [] }],
  }));
  state.world = buildWorld(state, createLayoutCache(), Date.parse(at) + 1000, null);
  const item = state.world.compounds.find(c => c.f.factory === 'server')!.profiles![0];
  const transport = new LoopbackTransport(async () => Response.json({}));
  const hud = new HudStore(state, transport);
  const app = { state, hud, dom: { canvas: { focus() {} } }, viewport: {
    clearHover() {},
    focusOn(townId: string) { state.focusTownId = townId; },
    focusWorldArea(x: number, y: number, radius: number, {minScale}: {minScale: number}) { Object.assign(cam, areaToCamera(x, y, radius, cam, { minScale })); },
  } } as unknown as WorldApp;
  const inspector = { openInspect(hit: import('../src/world-types').Selection) { selectOnMap(app, hit); } };
  hud.actions = { ...inspector, redraw() {} } as typeof hud.actions;
  return { state, app, inspector, hud, item, cam };
}

test('palette finds idle profiles, disambiguates repositories, and frames the whole compound without a drawer', () => {
  // A phone and one desktop size: desktop sizes take the same framing path.
  for (const [w, h] of [[320, 640], [1280, 720]]) {
    const { state, app, item, cam } = fixture(w, h);
    const index = createSearchIndex(paletteTargets(app));
    const profiles = searchPalette(index, 'graph profiles', []).find(g => g.title === 'Graph profiles')!;
    assert.equal(new Set(profiles.entries.map(e => e.id)).size, 2);
    const [group] = searchPalette(index, 'factory server check', []);
    assert.equal(group.entries.length, 1);
    assert.equal(group.entries[0].label, item.name);
    state.inspect = { kind: 'factory', townId: item.townId };
    group.entries[0].run();
    assert.equal(state.focusTownId, item.townId);
    assert.equal(state.inspect, null);
    assert.ok(closeView(cam));
    const [x, y] = toScreen(cam, item.x, item.y);
    const halfWidth = SCREEN_HALF_W * cam.scale;
    assert.ok(x - halfWidth > 0 && x + halfWidth < w);
    assert.ok(y - (SCREEN_HALF_H + WALL_Z) * cam.scale > 0 && y + SCREEN_HALF_H * cam.scale < h);
  }
});

function runAt(node: string, run: string) {
  return { run, title: run, attachedTo: 'server', started: '2026-01-02T11:00:00Z', runDetails: {
    phase: 'running', graphId: 'g', complete: true, nodes: [{ kind: 'step', name: node, stage: 0 }], active: [{ node }], executions: [] } };
}

function hitsAt(state: ReturnType<typeof testState>, cam: ReturnType<typeof testState>['cam']) {
  const hits = createHitRegistry();
  registerLayerHits({ ...testGeometry(makeStubCtx())._env, cam, state, hits });
  return (x: number, y: number, z: number) => hitAt(hits, ...toScreen(cam, x, y, z) as [number, number], cam);
}

// Breaks if the sign and the compound stop sharing one selection, or if a run
// unit or station loses its own target to the compound behind it.
test('the sign and compound share a target, while each run unit and station wins its own ground', () => {
  const { state, cam, inspector } = fixture();
  state.expeditions = [runAt('build', 'run-1')];
  state.world = buildWorld(state, createLayoutCache(), Date.parse('2026-01-02T12:00:01Z'), null);
  const item = state.world.compounds.find(c => c.f.factory === 'server')!.profiles![0];
  Object.assign(cam, areaToCamera(item.x, item.y, 1, cam, .85));
  let at = hitsAt(state, cam);
  const compound = at(item.x + 1.2, item.y + 1.2, 1)!;
  assert.equal(compound.kind, 'layer:profiles');
  const labels: LayerLabel[] = [];
  collectLayerLabels({ state, cam, actions: inspector, add: label => labels.push(label) });
  const label = labels.find(l => l.selection && hitId(l.selection) === hitId(compound))!;
  assert.match(label.html, /check&lt;PR&gt;/);
  const [unit] = item.units;
  const cart = at(item.x + unit.x, item.y + unit.y, 10)!;
  assert.equal(cart.kind, 'expedition');
  assert.equal(cart.exp?.run, 'run-1');
  assert.equal(cart.step, undefined, 'a unit inspects the whole run, not one station');
  assert.match(resolveTooltip(state, cart)?.sub ?? '', /^Build · /);
  inspector.openInspect(cart);
  assert.equal(state.inspect?.kind, 'expedition', 'one click on a unit opens the run inspector');
  const [station] = item.stations;
  assert.equal(at(item.x + station.x, item.y + station.y, 14)?.step, 'build');
  state.expeditions.push(runAt('build', 'run-2'));
  state.world = buildWorld(state, createLayoutCache(), Date.parse('2026-01-02T12:00:01Z'), null);
  const busy = state.world.compounds.find(c => c.f.factory === 'server')!.profiles![0];
  at = hitsAt(state, cam);
  inspector.openInspect(at(item.x + station.x, item.y + station.y, 14)!);
  assert.equal(state.inspect?.kind, 'layer:profile-station', 'a shared station opens its drawer');
  assert.equal(busy.units.length, 2);
  assert.notDeepEqual([busy.units[0].x, busy.units[0].y], [busy.units[1].x, busy.units[1].y]);
});

// Breaks if hovering a unit stops tracing its own stations, or a hovered
// station stops picking out exactly the units working there.
test('hovering a unit traces that run, and hovering a station picks out its units', () => {
  const { state, cam } = fixture();
  state.factories[1].graphProfiles = [{ name: 'p', graphId: 'g', edges: [{ from: 'build', to: 'check' }],
    nodes: [{ kind: 'step', name: 'build', stage: 0 }, { kind: 'verifier', name: 'check', stage: 1 }] }];
  const done = (node: string, at: number) => ({ id: node, node, instance: node, attempt: 1, startedAt: at, endedAt: at + 1, state: 'completed' });
  const paused = runAt('check', 'paused');
  // Its own two-stage graph makes the run summary fall back to stage 1 with nothing active.
  Object.assign(paused.runDetails, { source: 'hosted', phase: 'suspended', hasRequest: true, active: [], nodes: state.factories[1].graphProfiles![0].nodes,
    executions: [done('build', 1), { ...done('check', 3), outcome: { status: 'verifier', signals: { verdict: 'accepted' } } }] });
  state.expeditions = [runAt('build', 'a'), runAt('check', 'b'), runAt('check', 'c'), paused];
  state.world = buildWorld(state, createLayoutCache(), Date.parse('2026-01-02T12:00:01Z'), null);
  const item = state.world.compounds.find(c => c.f.factory === 'server')!.profiles![0];
  Object.assign(cam, areaToCamera(item.x, item.y, 1.5, cam));
  const at = hitsAt(state, cam);
  const b = item.units.find(u => u.run.run === 'b')!;
  state.hovered = at(item.x + b.x, item.y + b.y, 10);
  assert.equal(factoryFocus(state, item).unit, b);
  const check = item.stations.find(s => s.name === 'check')!;
  state.hovered = at(item.x + check.x, item.y + check.y, 14);
  const focus = factoryFocus(state, item);
  assert.deepEqual(item.units.filter(u => unitLit(focus, u)).map(u => u.run.run).sort(), ['b', 'c']);
  // A paused run stands under the stage it last ran; its hover card names that step, not the first.
  const waiting = item.units.find(u => u.run.run === 'paused')!;
  assert.equal(waiting.col, 1);
  const card = resolveTooltip(state, at(item.x + waiting.x, item.y + waiting.y, 10)!)?.sub ?? '';
  assert.match(card, /^Waiting for your reply · paused at Check \(/);
});

test('working profile labels clear the smoke plume and stay reachable in phone overview', () => {
  for (const [w, scale] of [[1320, .85], [390, .25]]) {
    const { state, item, cam, inspector } = fixture(w, 800);
    Object.assign(cam, areaToCamera(item.x, item.y, 1, cam, scale));
    item.live = item.active = true;
    item.runs.push({ run: '1', title: 'task' });
    const labels: LayerLabel[] = [];
    collectLayerLabels({ state, cam, actions: inspector, add: label => labels.push(label) });
    const label = labels.find(l => l.selection?.itemId === item.key)!;
    assert.match(label.html, /1\u00a0run</);
    const [, y] = toScreen(cam, item.x, item.y);
    assert.ok(label.y < y - scale * (SCREEN_HALF_H + WALL_Z) || label.y > y + scale * SCREEN_HALF_H);
    label.onclick();
    assert.ok(closeView(cam));
    if (w === 390) assert.ok(2 * SCREEN_HALF_W * cam.scale > w * .8);
  }
});

test('stale palette entries cannot focus vanished towns or open empty inspectors', () => {
  const { state, app } = fixture();
  const entry = paletteTargets(app).find(e => e.section === 'Graph profiles')!;
  state.world = null;
  entry.run();
  assert.equal(state.focusTownId, '');
  assert.equal(state.inspect, null);
  assert.ok(!paletteTargets(app).some(e => e.section === 'Graph profiles'));
});

const NOW = Date.parse('2026-01-02T12:00:00Z');
const MIN = 60_000;

function foundry() {
  const env = fixture();
  const nodes = [{ kind: 'step', name: 'worker', stage: 0, model: 'claude-opus-5-5' },
    { kind: 'verifier', name: 'architecture', stage: 1 }, { kind: 'verifier', name: 'interaction', stage: 1 }];
  env.state.factories[1].graphProfiles = [{ name: 'p', graphId: 'g', nodes, edges: [
    { from: 'worker', to: 'architecture' }, { from: 'worker', to: 'interaction' },
    { from: 'architecture', to: 'worker', loop: true }, { from: 'interaction', to: 'worker', loop: true }] }];
  const row = (node: string, from: number, to?: number, verdict?: string): RunExecution => ({ id: node + from, instance: node + from, node, attempt: 1,
    startedAt: NOW - from * MIN, endedAt: to == null ? undefined : NOW - to * MIN, state: to == null ? 'running' : 'completed',
    outcome: verdict ? { status: 'verifier', signals: { verdict }, feedback: 'Keep scans out of status.' } : undefined });
  const run = (id: string, title: string, executions: RunExecution[], extra: Partial<Expedition> = {}): Expedition => ({ run: id, title, attachedTo: 'server',
    started: new Date(NOW - 60 * MIN).toISOString(), ...extra, runDetails: { phase: 'running', graphId: 'g', complete: true, nodes,
      active: executions.filter(e => e.state === 'running').map(e => ({ node: e.node })), executions } });
  env.state.expeditions = [
    run('fix', '#305 Retry flaky checks', [row('worker', 40, 30), row('architecture', 30, 20, 'rejected'), row('interaction', 30, 22, 'accepted'), row('worker', 11)]),
    run('audit', '#308 Skin token audit', [row('worker', 30, 20), row('interaction', 20, 15, 'accepted'), row('architecture', 3)]),
    run('quiet', '#304 Fix replay clock', [row('worker', 40)], { health: [{ kind: 'quiet-stall', severity: 'warn', label: 'Quiet', detail: '' }],
      recent: [{ at: new Date(NOW - 18 * MIN).toISOString(), kind: 'Read', text: 'clock.ts' }] }),
  ];
  env.state.world = buildWorld(env.state, createLayoutCache(), NOW, null);
  const item = env.state.world.compounds.find(c => c.f.factory === 'server')!.profiles![0];
  Object.assign(env.cam, areaToCamera(item.x, item.y, 1.5, env.cam));
  return { ...env, item, at: hitsAt(env.state, env.cam) };
}

// Breaks if a hover card shows a ↻ glyph (a missing-glyph box in system fonts), repeats
// repair wording, drops the rejecting reviewer, or loses how long the run has been like this.
test('hover cards say what, why and how long in plain words', () => {
  const { state, item, at } = foundry();
  const card = (run: string) => {
    const unit = item.units.find(u => u.run.run === run)!;
    return resolveTooltip(state, at(item.x + unit.x, item.y + unit.y, 10)!, { nowMs: NOW })!;
  };
  const fix = card('fix');
  assert.deepEqual([fix.title, fix.sub], ['#305 Retry flaky checks', 'Fixing in Worker · Architecture rejected (pass 2 · 11 min)']);
  assert.equal(card('audit').sub, 'Architecture · 3 min (Interaction passed)');
  assert.equal(card('quiet').sub, 'Worker · quiet for 18 min');
  const worker = item.stations.find(s => s.name === 'worker')!;
  const station = resolveTooltip(state, at(item.x + worker.x, item.y + worker.y, 14)!, { nowMs: NOW })!;
  assert.deepEqual([station.title, station.sub], ['Worker · claude-opus-5-5', '2 runs · 1 quiet, 1 repairing']);
  assert.equal(station.avoid?.length, item.stations.length, 'the card keeps clear of every plaque');
});

// Breaks if the sign goes back to listing issue numbers, or hides a run that needs attention.
test('the compound sign counts its runs and names only the exceptions', () => {
  const { state, cam, inspector, item } = foundry();
  const labels: LayerLabel[] = [];
  collectLayerLabels({ state, cam, actions: inspector, add: label => labels.push(label) });
  const sign = labels.find(l => l.selection?.itemId === item.key || l.id === `profile-${encodeURIComponent(item.key)}`)!;
  // Spaces inside each part are non-breaking, so a wrapped breakdown never splits `1 quiet`.
  assert.match(sign.html.replace(/\u00a0/g, ' '), />3 runs · 1 quiet, 1 repairing</);
  assert.doesNotMatch(sign.html, /#30\d/);
});

// Breaks if a repairing or quiet run gets a plain green row, or a finished PR needs two clicks.
