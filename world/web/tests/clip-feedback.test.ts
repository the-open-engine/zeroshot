import assert from 'node:assert/strict';
import test from 'node:test';
import { CARD_FADE_S, FLOAT_S, TICK_S, clipTotals, closingOpacity, openingTitle, planFloaters, rangeLength, settleFloaters } from '../src/clip-feedback';
import { movingFrames } from '../src/export-plan';
import type { FactoryFrame } from '../src/layout/types';

const FPS = 20;
const FRAMES = 200;
const clip = { progress: (frame: number) => frame / (FRAMES - 1), frames: FRAMES, fps: FPS };
const curve = (fill: (i: number) => number) => Float64Array.from({ length: 64 }, (_, i) => fill(i));

function everyLanding(folders: Map<string, Map<string, Float64Array>>) {
  const air = planFloaters(folders, clip);
  const born: { frame: number; townId: string; folder: string; amount: number }[] = [];
  for (let frame = 0; frame < FRAMES; frame++) {
    for (const f of air(frame)) if (f.age === 0) born.push({ frame, townId: f.townId, folder: f.folder, amount: f.amount });
  }
  return born;
}

test('a folder shows the commits that landed in it, in whole numbers that add up', () => {
  const folders = new Map([['0', new Map([['src', curve(i => (i < 32 ? 0 : 2.5))]])]]);
  const born = everyLanding(folders);
  assert.ok(born.length > 3);
  assert.ok(born.every(b => b.frame / (FRAMES - 1) >= 0.5 && Number.isInteger(b.amount) && b.amount >= 1), 'nothing before the work starts');
  const shown = born.reduce((sum, b) => sum + b.amount, 0);
  assert.ok(shown <= 80 && shown > 80 - 2.5 * 64 * (TICK_S * FPS / FRAMES) - 1, 'all 80 commits but the last beat');
  for (let k = 1; k < born.length; k++) assert.ok(born[k].frame - born[k - 1].frame >= TICK_S * FPS, 'at most one beat per tick');
});

test('quiet folders stay silent and slow ones wait until a whole commit has landed', () => {
  const folders = new Map([['0', new Map([['quiet', curve(() => 0)], ['slow', curve(() => 3 / 64)]])]]);
  const born = everyLanding(folders);
  assert.deepEqual([...new Set(born.map(b => b.folder))], ['slow']);
  assert.ok(born.every(b => b.amount === 1));
  assert.ok(born.length === 2 || born.length === 3);
});

test('a +N rises for its lifetime and folders of one repository take turns', () => {
  const folders = new Map([['3', new Map([['a', curve(() => 10)], ['b', curve(() => 10)]])]]);
  const air = planFloaters(folders, clip);
  const born = everyLanding(folders);
  const firstA = born.find(b => b.folder === 'a')!;
  const firstB = born.find(b => b.folder === 'b')!;
  assert.notEqual(firstA.frame % (TICK_S * FPS), firstB.frame % (TICK_S * FPS));
  const life = FLOAT_S * FPS;
  const ages = Array.from({ length: life + 1 }, (_, k) => air(firstA.frame + k).find(f => f.folder === 'a' && f.amount === firstA.amount && Math.abs(f.age - k / life) < 1e-9));
  assert.ok(ages.slice(0, life).every(Boolean), 'in the air for its whole lifetime');
  assert.ok(air(firstA.frame).every(f => f.townId === '3'));
});

test('totals count only what is founded at the moment', () => {
  const snap = (over: Partial<FactoryFrame>): FactoryFrame => ({ founded: true, totalCommits: 0, totalLoc: 0, keptChanges: 0, folders: {}, ...over });
  const folder = (files: number) => ({ files, loc: 0, commits: 0, fresh: false });
  const totals = clipTotals([
    { snap: snap({ totalCommits: 10, totalLoc: 500, folders: { src: folder(4), docs: folder(1) } }) },
    { snap: snap({ totalCommits: 2, totalLoc: 40, folders: { lib: folder(3) } }) },
    { snap: snap({ founded: false, totalCommits: 99, totalLoc: 99, folders: { x: folder(9) } }) },
  ]);
  assert.deepEqual(totals, { repositories: 2, files: 8, lines: 540, commits: 12 });
});

test('the opening title fades in, holds, and is gone before the camera sets off', () => {
  assert.equal(openingTitle(0, 2.5), 0);
  assert.equal(openingTitle(CARD_FADE_S, 2.5), 1);
  assert.equal(openingTitle(1.2, 2.5), 1);
  assert.equal(openingTitle(2.5 - CARD_FADE_S, 2.5), 0);
  assert.equal(openingTitle(3, 2.5), 0);
});

test('the title says how long the range is in the unit a person would use', () => {
  const hour = 3600_000;
  assert.equal(rangeLength(hour), '1 hour');
  assert.equal(rangeLength(24 * hour), '24 hours');
  assert.equal(rangeLength(7 * 24 * hour), '7 days');
  assert.equal(rangeLength(90 * 24 * hour), '3 months');
  assert.equal(rangeLength(3 * 365.25 * 24 * hour), '3 years');
});

// A "+N" was drawn wherever its folder rose, so a zoomed-out clip printed "exa+8les/" across folder names.
test('commit floaters never cover a map label or each other, and drop out when boxed in', () => {
  const overlap = (a: { x: number; y: number }, b: { x: number; y: number; w: number; h: number }, w: number, h: number) =>
    Math.abs(a.x - b.x) < (w + b.w) / 2 && Math.abs(a.y - b.y) < (h + b.h) / 2;
  const label = { x: 100, y: 100, w: 80, h: 18 };
  const floater = { x: 100, y: 96, w: 30, h: 18 };
  const [moved, second] = settleFloaters([floater, floater], [label]);
  assert.ok(moved && !overlap(moved, label, floater.w, floater.h), 'the floater leaves the label');
  assert.ok(second && !overlap(second, label, floater.w, floater.h), 'the second floater leaves the label');
  assert.ok(!overlap(second!, { ...moved!, w: floater.w, h: floater.h }, floater.w, floater.h), "floaters do not stack");
  assert.deepEqual(settleFloaters([{ x: 300, y: 300, w: 30, h: 18 }], [label])[0], { x: 300, y: 300 }, 'a clear floater stays put');
  const wall = { x: 100, y: 80, w: 400, h: 200 };
  assert.equal(settleFloaters([floater], [wall])[0], null, 'with no clear spot it is not drawn');
});

test('a summary always shows the closing totals on its final frame', () => {
  for (const [fps, frames] of [[1, 2], [30, 30], [30, 450]]) {
    const move = movingFrames(frames, fps, Math.min(2, frames / fps / 6));
    assert.equal(closingOpacity(0, move, fps, frames - 1), 0);
    assert.equal(closingOpacity(frames - 1, move, fps, frames - 1), 1);
  }
  assert.equal(closingOpacity(1, 1, 1), 0, 'a regular export with no hold keeps its clean final frame');
});
