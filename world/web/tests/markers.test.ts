import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { markerTimes, visibleMarkers, nextMarkerTime, MOMENT_MS, type Marker } from '../src/layers/markers/model';
import { buildWorld } from '../src/layout/world';
import { applyStatusPayload } from '../src/snapshot-state';
import { positionLifetime, worldPositions } from '../src/world-positions';
import { wallGap } from '../src/agent-workplaces';
import { timelineExtent } from '../src/timeline-state';
import { testState } from './state-fixture';
import { readSnapshot } from '../src/snapshot-contract';
import { resolveSkin } from '../src/skin-contract';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import worldSkin from '../src/skins/world';
import { makeStubCtx, testGeometry } from './skin-fixture';
import { markerLayer } from '../src/layers/markers/layer';
import { registerLayerHits, layerDraw } from '../src/layers/runtime';
import { createHitRegistry } from '../src/hit-testing';

const at = Date.parse('2026-12-02T12:00:00Z');
const marker = (id: string, path = ''): Marker => ({ id, kind: 'deploy', repo: '/mill', path, at: new Date(at).toISOString() });
function state() {
  const s = testState();
  applyStatusPayload(s, readSnapshot(JSON.parse(readFileSync(new URL('./fixtures/world-audit.json', import.meta.url), 'utf8'))));
  return s;
}
test('moments, spans and film exposure project at their timestamps and include timeline bounds', () => {
  const moment = marker('moment'), span = { ...marker('span'), until: new Date(at + 60_000).toISOString() };
  assert.deepEqual(visibleMarkers([moment, span], at - 1), []);
  assert.equal(visibleMarkers([moment, span], at).length, 2);
  assert.deepEqual(visibleMarkers([moment, span], at + 60_001).map(m => m.id), ['moment']);
  assert.equal(visibleMarkers([moment], at + MOMENT_MS + 1).length, 0);
  assert.equal(visibleMarkers([moment], at + MOMENT_MS + 1, MOMENT_MS * 2).length, 1);
  assert.equal(nextMarkerTime([moment], at - 1), at);
  assert.equal(nextMarkerTime([moment], at), at + MOMENT_MS + 1);
  const markers = [moment]; assert.equal(markerTimes(markers), markerTimes(markers));
  const s = state(); s.markers = [{ ...moment, at: '2026-11-01T00:00:00Z' }];
  assert.equal(timelineExtent(s)!.minT, Date.parse(s.markers[0].at));
});
test('markers stand at folder walls, avoid each other, and move no lasting ground in live or replay', () => {
  const s = state();
  const build = (epoch: number | null) => buildWorld(s, s.layoutCache, at, epoch);
  const baseline = build(null);
  s.markers = [marker('folder', 'src'), marker('file', 'src/api.ts'), marker('town')];
  const marked = build(null);
  assert.equal(marked.markers!.length, 3);
  const c = marked.compounds.find(c => c.f.factory === 'mill')!;
  const b = c.districtMap.get('src')!.subs.find(b => b.isMain)!;
  for (const m of marked.markers!.filter(m => m.marker.path)) assert.ok(wallGap(m, b) < 4, 'marker stands by its building');
  for (const a of marked.markers!) for (const b of marked.markers!) if (a !== b) assert.ok(Math.hypot(a.x - b.x, a.y - b.y) >= 0.8);
  const lasting = (w: typeof marked) => worldPositions(w).filter(p => positionLifetime[p.kind] === 'lasting');
  assert.deepEqual(lasting(marked), lasting(baseline));
  assert.equal(build(at - 1).markers!.length, 0);
  const during = build(at); assert.equal(during.markers!.length, 3);
  const after = build(at + MOMENT_MS + 1); assert.equal(after.markers!.length, 0);
  assert.deepEqual(lasting(after), lasting(during));
  assert.equal(worldPositions(during).filter(p => p.kind === 'marker').length, 3);
  s.markers = []; assert.deepEqual(lasting(build(null)), lasting(baseline));
});
test('markers distinguish severity without color and expose it in marker hit names', () => {
  const s = state();
  s.markers = (['info', 'ok', 'warn', 'error'] as const).map(severity => ({ ...marker(severity), severity, label: 'Tool event' }));
  s.world = buildWorld(s, s.layoutCache, at, null);
  assert.deepEqual(s.world.markers!.map(m => m.title).sort(),
    ['Error · Tool event', 'Info · Tool event', 'OK · Tool event', 'Warning · Tool event']);
  const hits = createHitRegistry();
  registerLayerHits({ ...testGeometry(makeStubCtx())._env, state: s, hits, cam: s.cam });
  assert.deepEqual(hits.points.filter(h => h.kind === 'marker').map(h => h.label), s.world.markers!.map(m => m.title));
  const commands: unknown[] = [];
  const paths = new Set(['arc', 'moveTo', 'lineTo']);
  const ctx = new Proxy(makeStubCtx(), {
    get(target, prop) {
      if (paths.has(String(prop))) return (...args: unknown[]) => commands.push([prop, ...args]);
      return Reflect.get(target, prop);
    },
  });
  const g = testGeometry(ctx);
  // No skin overrides the marker painter and zoom only scales it, so one skin at overview zoom covers every skin.
  g.cam.scale = 0.2;
  const hooks = resolveSkin(worldSkin, worldSkin.tokens, AOE_BASE_HOOKS).hooks;
  const geometry: string[] = s.world.markers!.map(item => {
    commands.length = 0;
    layerDraw(markerLayer, hooks.layers)(g, { ...item, x: 0, y: 0 }, 0);
    return JSON.stringify(commands);
  });
  assert.equal(new Set(geometry).size, 4, 'the four severities differ in shape, not only in color');
});
