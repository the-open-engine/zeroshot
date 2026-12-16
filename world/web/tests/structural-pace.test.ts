import assert from 'node:assert/strict';
import test from 'node:test';
import type { Factory } from '../src/factory-types.js';
import { planClip } from '../src/replay-plan.js';
import { structuralPace } from '../src/structural-pace.js';
import { testState } from './state-fixture.js';

const start = Date.parse('2025-01-01');
const day = 86_400_000;
const range = [start, start + 1000 * day] as const;
const linear = (u: number) => u;
const at = (n: number) => new Date(start + n * day).toISOString();

function repo(moved: number, days = [0, 490, 500, 510, 1000]): Factory {
  return { factory: 'project', settlement: {
    timeline: days.map((n, i) => {
      const amount = n >= 500 ? moved : 0;
      return { at: at(n), total: i + 1, totalLoc: 1000,
        folderLoc: { left: 1000 - amount, right: amount }, folderFiles: { left: 10, right: 10 } };
    }),
  } };
}

function duration(pace: typeof linear, from: number, to: number, seconds = 16) {
  let count = 0;
  for (let i = 0; i < 1600; i++) {
    const t = pace(i / 1600);
    if (t >= from && t < to) count++;
  }
  return count * seconds / 1600;
}

test('a large move gets time on both sides even when total lines stay constant', () => {
  const pace = structuralPace(linear, [repo(600)], range, 16);
  const small = structuralPace(linear, [repo(180)], range, 16);
  for (const [a, b] of [[0.49, 0.5], [0.5, 0.51]]) {
    const seconds = duration(pace, a, b);
    assert.ok(seconds >= 0.65 && seconds <= 0.72);
    assert.ok(duration(small, a, b) < seconds);
    assert.ok(duration(small, a, b) > duration(linear, a, b));
  }
});

test('steady work, ample viewing time, incomplete measurements and changes outside the trim keep their pace', () => {
  const legacy = repo(800);
  for (const f of legacy.settlement!.timeline!) delete f.folderFiles;
  assert.equal(structuralPace(linear, [legacy, repo(10)], range, 16), linear);
  assert.equal(structuralPace(linear, [repo(900, [0, 250, 500, 750, 1000])], range, 16), linear);
  assert.equal(structuralPace(linear, [repo(900)], [start + 501 * day, range[1]], 16), linear);
});

test('a measured files-only town can change shape, and concurrent changes share one slowdown', () => {
  const files = repo(900);
  for (const f of files.settlement!.timeline!) {
    f.folderFiles = f.folderLoc;
    f.folderLoc = {};
    f.totalLoc = 0;
  }
  const one = structuralPace(linear, [files], range, 16);
  const two = structuralPace(linear, [files, repo(700)], range, 16);
  assert.ok(duration(one, 0.49, 0.51) > 1);
  for (let i = 0; i <= 100; i++) assert.equal(one(i / 100), two(i / 100));
});

test('dense changes keep forward motion, endpoints and the 20% time budget', () => {
  const noisy = repo(0, Array.from({ length: 101 }, (_, i) => i * 10));
  noisy.settlement!.timeline!.forEach((f, i) => { f.folderLoc = i % 2 ? { a: 1000 } : { b: 1000 }; });
  for (const seconds of [0.3, 10, 60]) {
    const pace = structuralPace(linear, [noisy], range, seconds);
    assert.equal(pace(0), 0);
    assert.equal(pace(1), 1);
    for (let i = 1; i <= 1000; i++) {
      const step = pace(i / 1000) - pace((i - 1) / 1000);
      assert.ok(step > 0 && step <= 1.25 / 1000 + 1e-9);
    }
  }
});

test('only automatic reveal exports retime activity and the end hold stays exact', () => {
  const state = testState();
  state.followAction = false;
  state.onlyActive = false;
  state.factories = [repo(900, Array.from({ length: 101 }, (_, i) => i * 10))];
  state.tlIn = 0;
  state.tlOut = 1;
  state.tlWinDays = 0;
  state.lastAt = at(1000);
  const clip = (reveal: boolean, pace: 'activity' | 'linear', interactive = false) =>
    planClip({ state, actions: {} }, 541, { w: 800, h: 600 }, interactive, { reveal, pace, fps: 30, endHoldS: 2, enableFloaters: false }).frac;
  const automatic = clip(true, 'activity');
  const standard = clip(false, 'activity');
  const straight = clip(true, 'linear');
  const live = clip(true, 'activity', true);
  assert.ok(Array.from({ length: 480 }, (_, i) => Math.abs(automatic(i) - standard(i))).some(n => n > 0.001));
  for (let i = 0; i <= 540; i++) {
    assert.equal(straight(i), Math.min(1, i / 480));
    assert.equal(live(i), i / 540);
    if (i >= 480) assert.equal(automatic(i), 1);
  }
});
