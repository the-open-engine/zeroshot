import assert from 'node:assert/strict';
import test from 'node:test';
import type { Factory } from '../src/factory-types.js';
import { planClip } from '../src/replay-plan.js';
import { samplePace } from '../src/sample-pace.js';
import { testState } from './state-fixture.js';

const start = Date.parse('2025-01-01');
const day = 86_400_000;
const range = [start, start + 1000 * day] as const;
const linear = (u: number) => u;
const at = (n: number) => new Date(start + n * day).toISOString();

function repo(days = [0, 490, 500, 510, 1000]): Factory {
  return { factory: 'project', settlement: {
    timeline: days.map((n, i) => ({
      at: at(n), total: i + 1, totalLoc: 1000,
      folderLoc: { [n < 500 ? 'left' : 'right']: 1000 },
      folderFiles: { [n < 500 ? 'left' : 'right']: i + 1 },
    })),
  } };
}

test('short intervals get a visible share without extra holds for large changes', () => {
  const pace = samplePace(linear, [repo()], range);
  const counts = [0, 0, 0, 0];
  for (let i = 0; i < 1200; i++) {
    const t = pace((i + 0.5) / 1200);
    counts[t < 0.49 ? 0 : t < 0.5 ? 1 : t < 0.51 ? 2 : 3]++;
  }
  // Each tree gets 200 frames plus its share of the remaining 400 activity frames.
  assert.deepEqual(counts, [396, 204, 204, 396]);
});

test('a trim uses only visible trees and counts simultaneous changes once', () => {
  const cut = [start + 480 * day, start + 520 * day] as const;
  const single = samplePace(linear, [repo()], cut);
  const combined = samplePace(linear, [repo([0, 490, 510, 900]), repo([470, 490, 500, 530])], cut);
  for (let i = 0; i <= 100; i++) {
    assert.equal(single(i / 100), combined(i / 100));
    assert.ok(Math.abs(single(i / 100) - i / 100) < 1e-9);
  }
});

test('incomplete and sparse maps retain their clock', () => {
  const old = repo();
  delete old.settlement!.timeline![1].folderFiles;
  assert.equal(samplePace(linear, [old, repo()], range), linear);
  assert.equal(samplePace(linear, [repo([0, 50, 1000])], range), linear);
  assert.equal(samplePace(linear, [repo()], [start + 501 * day, range[1]]), linear);
  assert.equal(samplePace(linear, [repo()], [start, start]), linear);
});

test('the date keeps moving through dense changes on a nonlinear clock', () => {
  const dense = repo(Array.from({ length: 101 }, (_, i) => i * 10));
  const pace = samplePace(t => t * t, [dense], range);
  assert.equal(pace(0), 0);
  assert.equal(pace(1), 1);
  for (let i = 1; i <= 1000; i++) assert.ok(pace(i / 1000) > pace((i - 1) / 1000));
  // One quarter of the samples would take 50% of the old clock.
  assert.ok(Math.abs(pace(1 / 3) - 0.25) < 1e-9);
});

test('only automatic reveal exports adjust activity and the final hold stays exact', () => {
  const state = testState();
  state.followAction = false;
  state.onlyActive = false;
  state.factories = [repo()];
  state.tlIn = 0;
  state.tlOut = 1;
  state.tlWinDays = 0;
  state.lastAt = at(1000);
  const clip = (reveal: boolean, pace: 'activity' | 'linear', interactive = false, quietShare?: number) =>
    planClip({ state, actions: {} }, 541, { w: 800, h: 600 }, interactive,
      { reveal, pace, fps: 30, endHoldS: 2, enableFloaters: false, quietShare }).frac;
  const automatic = clip(true, 'activity');
  const standard = clip(false, 'activity');
  const straight = clip(true, 'linear');
  const live = clip(true, 'activity', true);
  const tuned = clip(true, 'activity', false, 0.4);
  const manual = clip(false, 'activity', false, 0.4);
  assert.ok(Array.from({ length: 480 }, (_, i) => Math.abs(automatic(i) - standard(i))).some(n => n > 0.001));
  for (let i = 0; i <= 540; i++) {
    assert.equal(straight(i), Math.min(1, i / 480));
    assert.equal(live(i), i / 540);
    assert.equal(tuned(i), manual(i));
    if (i >= 480) assert.equal(automatic(i), 1);
  }
});
