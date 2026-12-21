import assert from 'node:assert/strict';
import test from 'node:test';
import type { Bounds } from '../src/camera.js';
import { everythingOn } from '../src/director.js';
import { applyTimeRange } from '../src/render-runner.js';
import { normalizeRenderJob } from '../src/render-spec.js';
import { timelineSpan } from '../src/timeline-state.js';
import { testState } from './state-fixture.js';
import { toScreen } from '../src/iso-primitives.js';
import { reveal } from '../src/reveal.js';

function stage(...towns: Bounds[]) {
  const repositories = new Map(towns.map((town, i) => [String(i), town]));
  return { repositories, all: everythingOn(repositories) };
}

test('the first town stays in view and the camera holds the full map at the end', () => {
  const a: Bounds = { x1: -9, y1: 4, x2: -5, y2: 10 };
  const b: Bounds = { x1: 12, y1: -45, x2: 25, y2: -36, topZ: 240 };
  for (const view of [{ w: 1080, h: 1080 }, { w: 1080, h: 1920 }, { w: 1280, h: 720 }]) {
    const shots = reveal([stage(a), stage(a, b), stage(a, b)], view, 0.8);
    let lastScale = Infinity;
    for (let i = 0; i <= 100; i++) {
      const pose = shots.camera(2 * i / 100);
      assert.ok(pose.scale > 0 && pose.scale <= lastScale);
      lastScale = pose.scale;
      const [x, y] = toScreen(pose, -7, 7);
      assert.ok(x > 0 && x < view.w && y > 0 && y < view.h);
    }
    const end = shots.camera(2);
    assert.deepEqual(end, shots.camera(1.6));
    for (const town of [a, b]) {
      assert.ok(toScreen(end, town.x1, town.y1, town.topZ || 90)[1] > 0);
      assert.ok(toScreen(end, town.x2, town.y2)[1] < view.h);
      assert.ok(toScreen(end, town.x1, town.y2)[0] > 0);
      assert.ok(toScreen(end, town.x2, town.y1)[0] < view.w);
    }
  }
});

test('the camera replay ends at the last commit even if the export crosses midnight', () => {
  const state = testState();
  state.onlyActive = false;
  state.lastAt = '2026-01-01T00:01:00Z';
  const end = '2025-12-31T23:45:00Z';
  state.factories = [{ factory: 'alpha', settlement: { timeline: [
    { at: '2024-08-01T00:00:00Z', total: 1 }, { at: end, total: 25 },
  ] } }];
  const job = normalizeRenderJob({ camera: 'reveal' });
  applyTimeRange(state, { ...job, hud: { ...job.hud, summary: true } });
  assert.equal(timelineSpan(state)?.maxT, Date.parse(end));
});

test('a static town holds its framing, including a small roof change', () => {
  const town = { x1: -3, y1: -3, x2: 3, y2: 3, topZ: 110 };
  const still = reveal([stage(town), stage(town), stage({ ...town, topZ: 111 })], { w: 1080, h: 1080 }, 0.8);
  assert.deepEqual(still.camera(0), still.camera(2));
  assert.deepEqual(still.camera(1.4), still.camera(2));
});

test('an expansion causes a smooth pullback just ahead of growth and stays framed after a deletion', () => {
  const town = { x1: -4, y1: -4, x2: 4, y2: 4, topZ: 110 };
  const branch = { x1: 18, y1: -24, x2: 22, y2: -14, topZ: 210 };
  const stages = Array.from({ length: 42 }, (_, i) => i >= 20 && i <= 27 ? stage(town, branch) : stage(town));
  const path = reveal(stages, { w: 1080, h: 1080 }, 0.8);
  assert.deepEqual(path.camera(0), path.camera(9));
  assert.ok(path.camera(10).scale > path.camera(15).scale);
  assert.ok(path.camera(15).scale > path.camera(19).scale);
  assert.deepEqual(path.camera(19), path.camera(41));
  assert.ok(toScreen(path.camera(20), branch.x2, branch.y1)[0] < 1080);
  assert.ok(toScreen(path.camera(20), branch.x1, branch.y1, branch.topZ)[1] > 0);
});
