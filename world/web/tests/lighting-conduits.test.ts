import assert from 'node:assert/strict';
import test from 'node:test';
import { conduitMask } from '../src/lighting/conduits';
import { createPrefStore, createStore } from '../src/store';
import { buildWorld } from '../src/layout/world';
import { strokeMapBand, withFlattenedRoad } from '../src/road-surface';
import orbital from '../src/skins/orbital';
import type { RenderEnv } from '../src/world-types';

class TracePath {
  points: number[][] = [];
  moveTo(x: number, y: number) { this.points.push([x, y]); }
  lineTo(x: number, y: number) { this.points.push([x, y]); }
}
function context() {
  const strokes: { path: TracePath; transform: number[] }[] = [];
  let matrix = [1, 0, 0, 1, 0, 0];
  const stack: number[][] = [];
  const ctx = {
    save() { stack.push([...matrix]); }, restore() { matrix = stack.pop()!; },
    setTransform(...args: number[]) { matrix = args; },
    transform(a: number, b: number, c: number, d: number, e: number, f: number) {
      const [A, B, C, D, E, F] = matrix;
      matrix = [A * a + C * b, B * a + D * b, A * c + C * d, B * c + D * d, A * e + C * f + E, B * e + D * f + F];
    },
    setLineDash() {}, stroke(path: TracePath) { strokes.push({ path, transform: [...matrix] }); },
  } as unknown as CanvasRenderingContext2D;
  return { ctx, strokes };
}
function activeWorld() {
  const state = createStore(createPrefStore(null), { chat: false, recording: false, localActions: false });
  const at = '2026-12-09T12:00:00Z', firstAt = '2025-01-01T12:00:00Z';
  const folders = ['src', 'tests', 'docs', 'web', 'crates', 'infra'].map(name => ({ name, loc: 8000, files: 30 }));
  state.lastAt = at;
  state.factories = [{ factory: 'active-work-7', kind: 'repo', repoRoot: '/lighting/active-work', folders,
    settlement: { totalLoc: 48000, totalCommits: 150, firstAt, lastAt: at,
      timeline: [{ at: firstAt, totalLoc: 48000, total: 150, folderLoc: Object.fromEntries(folders.map(f => [f.name, f.loc])) }] } }];
  state.externalAgents = folders.map((f, i) => ({ id: `lamp${i}`, attachedTo: 'active-work-7', harness: 'codex',
    title: 'Building', state: 'working', startedAt: firstAt, lastActive: at, folder: f.name }));
  state.world = buildWorld(state, null, Date.parse(at), null);
  state.activeSkin = orbital as unknown as typeof state.activeSkin;
  return state;
}

test('Orbital light masks reuse the rendered road path and transform across bends, zoom and DPR', () => {
  const previous = globalThis.Path2D;
  globalThis.Path2D = TracePath as unknown as typeof Path2D;
  try {
    const state = activeWorld();
    const comp = state.world!.compounds[0];
    const routes = comp.districts.filter(d => comp.hotDistricts.has(d.name)).map(d => d.renderRoad ?? d.road);
    assert.ok(routes.some(raw => raw.length > 3), 'generated active roads include sharp corners');
    for (const [scale, dpr] of [[0.4, 1], [1, 1], [2.5, 2]]) {
      const cam = { ...state.cam, x: 37, y: -12, scale, dpr };
      const road = context(), mask = context();
      road.ctx.setTransform(scale * dpr, 0, 0, scale * dpr, cam.x * dpr, cam.y * dpr);
      for (const raw of routes) withFlattenedRoad(road.ctx, raw, pts => strokeMapBand(road.ctx, pts, { width: 0.06, color: '#38d9f5' }));
      conduitMask({ state, cam } as RenderEnv, mask.ctx);
      assert.equal(mask.strokes.length, road.strokes.length);
      mask.strokes.forEach((stroke, i) => {
        assert.equal(stroke.path, road.strokes[i].path, 'the exact cached Path2D is shared, not a second centerline');
        assert.deepEqual(stroke.transform, road.strokes[i].transform, 'projection and camera match the road renderer');
      });
      assert.ok(road.strokes.some((s, i) => s.path.points.length > routes[i].length), 'the rendered paths contain the rounded corner samples');
    }
  } finally { globalThis.Path2D = previous; }
});
