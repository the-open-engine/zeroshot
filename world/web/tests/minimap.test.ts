import { testState } from './state-fixture';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { indexFactory } from '../src/projection-index';
import { timelineSpan } from '../src/timeline-state';
import assert from 'node:assert/strict';
import test from 'node:test';
import { computeMinimapProj, createMinimapPainter, minimapClickToCamera } from '../src/minimap';
import { createMinimapDrag } from '../src/minimap-input';
import { classifyMinimapRadar, paintRadarRing, radarExpiryDelay, RADAR_FRESH_MS } from '../src/minimap-radar';
import { P } from '../src/iso-primitives';
import type { Camera } from '../src/camera';
import type { Compound, World } from '../src/world-types';

const cam: Camera = {x: 20, y: 30, w: 800, h: 600, scale: 2, dpr: 2, targetX: 20, targetY: 30, targetScale: 2, userMoved: false};
const bounds = {minX: -20, minY: -10, maxX: 40, maxY: 30, topZ: 0};
const rect = {left: 25, top: 40, width: 180, height: 110} as DOMRect;
function comp(overrides: Partial<Compound> = {}): Compound {
  return {townId: '0', appearanceSeed: 0, cx: 0, cy: 0, maturity: .3, ruin: 0, pf: {factory: 'test'},
    snap: {founded: true}, extWorking: [], extBench: null, exps: [], isWorking: false,
    epochMs: null, ...overrides} as Compound;
}

test('minimap projection round trips an isometric point at both device scales and clamps captured pointers', () => {
  for (const dpr of [1, 2]) {
    const c = {...cam, dpr};
    const proj = computeMinimapProj(bounds, rect.width * dpr, rect.height * dpr);
    const [wx, wy] = P(4, 8);
    const next = minimapClickToCamera(proj, rect.left + (wx * proj.s + proj.ox) / dpr, rect.top + (wy * proj.s + proj.oy) / dpr, rect, c)!;
    assert.ok(Math.abs(wx * c.scale + next.x - c.w / 2) < 1e-8);
    assert.ok(Math.abs(wy * c.scale + next.y - c.h / 2) < 1e-8);
    assert.deepEqual(minimapClickToCamera(proj, -400, 10000, rect, c), minimapClickToCamera(proj, rect.left, rect.top + rect.height, rect, c));
  }
  assert.equal(minimapClickToCamera(null, 0, 0, rect, cam), null);
  assert.equal(minimapClickToCamera({s: 0, ox: 0, oy: 0}, 0, 0, rect, cam), null);
});

test('minimap drag owns only its primary pointer until up, cancellation, capture loss or reset', () => {
  const drag = createMinimapDrag();
  assert.equal(drag.down(1, 2, true), false);
  assert.equal(drag.down(2, 0, false), false);
  assert.equal(drag.down(1, 0, true), true);
  assert.equal(drag.down(2, 0, true), false);
  assert.equal(drag.owns(2), false);
  assert.equal(drag.end(2), false);
  assert.equal(drag.owns(1), true);
  assert.equal(drag.end(1), true);
  assert.equal(drag.owns(1), false);
  assert.equal(drag.down(3, 0, true), true);
  assert.equal(drag.reset(), 3);
  assert.equal(drag.owns(3), false);
  assert.equal(drag.down(4, 0, true), true);
});

test('radar prioritizes alerts, then fresh deliveries/merges, then work and expires against the replay clock', () => {
  const now = Date.parse('2026-12-09T12:00:00Z');
  const c = comp();
  assert.equal(classifyMinimapRadar(c, now), null);
  c.isWorking = true;
  assert.equal(classifyMinimapRadar(c, now), 'active');
  c.pf.lastDelivery = new Date(now - 1000).toISOString();
  assert.equal(classifyMinimapRadar(c, now), 'delivery');
  assert.equal(classifyMinimapRadar(c, now + RADAR_FRESH_MS), 'active');
  assert.equal(classifyMinimapRadar(c, now - 2000), 'active', 'future deliveries are not fresh');
  c.epochMs = now;
  assert.equal(classifyMinimapRadar(c, now + RADAR_FRESH_MS), 'delivery');
  c.pf.error = 'Repository offline';
  assert.equal(classifyMinimapRadar(c, now, true), 'alert');
  c.pf = {factory: 'test'}; c.epochMs = null;
  assert.equal(classifyMinimapRadar(c, now, true), 'delivery');
  for (const patch of [{ownerAlerts: [{title: 'Needs you'}]}, {lanes: [{lane:'one', state:'failed'}]}]) {
    c.pf = {factory:'test', ...patch};
    assert.equal(classifyMinimapRadar(c, now), 'alert');
  }
  c.pf = {factory: 'test', lastRunFailed: true};
  assert.equal(classifyMinimapRadar(c, now), 'active', 'synthesized lastRunFailed does not raise an alert');
});

test('radar alerts on agents waiting for input and ended failed runs, not PR or non-terminal warnings', () => {
  const c = comp();
  c.extWorking = [{a: {id:'a', title:'Agent', state:'awaiting_input'}}] as Compound['extWorking'];
  assert.equal(classifyMinimapRadar(c, 0), 'alert');
  c.extWorking = [];
  c.extBench = {allIdle: [{id:'b', title:'Bench', state:'needs_input'}]} as NonNullable<Compound['extBench']>;
  assert.equal(classifyMinimapRadar(c, 0), 'alert');
  c.extBench = null;
  c.exps = [{x: 0, y: 0, e: {run:'run', title:'Run', runDetails: {nodes:[], executions:[], complete:true, phase:'finished', result:{status:'failed'}}}}] as Compound['exps'];
  assert.equal(classifyMinimapRadar(c, 0), 'alert');
  c.exps = [];
  c.pipeline = {prYard:{hasFailing:true}} as Compound['pipeline'];
  assert.equal(classifyMinimapRadar(c, 0), null, 'failing PRs alone do not trigger a town alert');
});

function recordingContext() {
  const calls: unknown[][] = [];
  const ctx = new Proxy({}, {get: (_, key) => (...args: unknown[]) => calls.push([key, ...args]), set: (_, key, value) => {calls.push([key, value]); return true;}}) as CanvasRenderingContext2D;
  return {ctx, calls};
}

test('radar moves with time, stays identical under reduced motion, and encodes shape without color', () => {
  const draw = (kind: 'active' | 'alert' | 'delivery', reducedMotion: boolean, nowMs: number) => {
    const {ctx, calls} = recordingContext();
    paintRadarRing(ctx, {kind, x:20, y:30, radius:5, seed:0}, {nowMs, reducedMotion, dpr:1});
    return calls;
  };
  assert.notDeepEqual(draw('active', false, 100), draw('active', false, 900));
  assert.deepEqual(draw('active', true, 100), draw('active', true, 900));
  // Each kind is told apart by the structure of its path, not by colour or size.
  const paths = new Set(['arc', 'ellipse', 'moveTo', 'lineTo', 'quadraticCurveTo', 'bezierCurveTo', 'rect', 'closePath']);
  const shape = (kind: 'active' | 'alert' | 'delivery') =>
    draw(kind, true, 100).map(c => String(c[0])).filter(op => paths.has(op)).join(' ');
  assert.equal(new Set([shape('active'), shape('delivery'), shape('alert')]).size, 3);
});

test('camera and ping frames reuse the static raster, while theme/size/world changes invalidate it', () => {
  const front = recordingContext(), back = recordingContext();
  const canvas = {width:0, height:0, getContext: () => back.ctx} as unknown as HTMLCanvasElement;
  const paint = createMinimapPainter(front.ctx, () => canvas);
  const world = {bounds, repoRoads:[], compounds:[comp({isWorking:true})]} as unknown as World;
  const opts = {world, cam:{...cam}, width:360, height:220, visible:true, nowMs:100};
  paint(opts);
  const rasterCalls = back.calls.length;
  opts.cam.x += 100; opts.nowMs = 900; paint(opts);
  assert.equal(back.calls.length, rasterCalls, 'camera or ping rerasterized the backdrop');
  assert.equal(front.calls.filter(c => c[0] === 'drawImage').length, 2);
  paint({...opts, visible:false});
  assert.equal(front.calls.filter(c => c[0] === 'drawImage').length, 2, 'hidden minimap paints nothing');
  for (const change of [{tokens:{bg:'#111'}}, {width:400}, {world:{...world}}]) {
    const before = back.calls.length;
    paint({...opts, ...change});
    assert.ok(back.calls.length > before);
  }
});

test('reduced-motion expiry schedules only the next fresh deadline and never wakes for replay', () => {
  const now = Date.parse('2026-12-09T12:00:00Z');
  const c = comp({pf:{factory:'test', lastDelivery:new Date(now - 2000).toISOString()}});
  const world = {liveMode:true, compounds:[c]} as World;
  assert.equal(radarExpiryDelay(world, [], now), RADAR_FRESH_MS - 2000);
  assert.equal(radarExpiryDelay(world, [], now + RADAR_FRESH_MS), null);
  c.pf.lastDelivery = new Date(now + 86400000).toISOString();
  assert.equal(radarExpiryDelay(world, [], now), null, 'future timestamps do not schedule long timers');
  world.liveMode = false;
  assert.equal(radarExpiryDelay(world, [], now), null);
});

test('workflow snapshots transition radar from work to alert, outrank other workers, and project failures in replay', () => {
  const now = Date.parse('2026-12-09T12:00:00Z');
  const iso = (offset: number) => new Date(now + offset).toISOString();
  // Two cases cover both failure states and both worker states; every other pairing takes the same paths.
  for (const [failed, withWorker] of [['failed', true], ['abandoned', false]] as const) {
    const state = testState();
    const cache = createLayoutCache();
    state.onlyActive = false;
    state.lastAt = iso(0);
    state.factories = [{factory:'demo', kind:'repo', repoRoot:'/demo', folders:[],
      settlement:{totalLoc:2000, totalCommits:30, firstAt:iso(-86400000), lastAt:iso(0)}}];
    if (withWorker) state.externalAgents = [{id:'worker', title:'Working', attachedTo:'demo', state:'working'}];
    const snapshot = (status: string) => {
      state.factories = [{...state.factories[0], operations:{workflows:[{
        name:'build', state:status, jobs:[{id:'job1', state:status,
          scheduled:iso(-120000), started:iso(-120000), finished:status === 'running' ? null : iso(-60000)}],
      }]}}];
      indexFactory(state.factories[0]);
    };
    const radar = (stationState: string) => {
      const c = buildWorld(state, cache, now).compounds[0];
      assert.equal(c.stations[0].group.state, stationState);
      return classifyMinimapRadar(c, now);
    };
    snapshot('running');
    assert.equal(radar('running'), 'active');
    snapshot(failed);
    assert.equal(radar(failed), 'alert', `${failed} must outrank working=${withWorker}`);
    state.tlLive = false; state.tlWinDays = 0;
    const span = timelineSpan(state)!;
    assert.ok(span);
    state.tlFrac = (now - 90000 - span.minT) / (span.maxT - span.minT);
    assert.equal(radar('running'), 'active', 'future workflow failure must not leak into replay');
    state.tlFrac = (now - 30000 - span.minT) / (span.maxT - span.minT);
    assert.equal(radar(failed), 'alert', 'finished workflow failure must appear in replay');
    state.tlLive = true;
    snapshot('idle');
    assert.equal(radar('idle'), withWorker ? 'active' : null, 'recovery clears the workflow alert');
  }
});
