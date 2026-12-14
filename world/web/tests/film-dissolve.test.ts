import assert from 'node:assert/strict';
import test from 'node:test';
import { carry, changedCells, fadeLeft, grow, isCut, patches, poppedCells, startFade, warp, type Fade } from '../src/film-dissolve';

const size = { w: 40, h: 20 };
const cols = size.w / 10;
const all = { x1: 0, y1: 0, x2: size.w, y2: size.h };
const picture = (paint: (x: number, y: number) => number) => {
  const data = new Uint8ClampedArray(size.w * size.h * 4);
  for (let y = 0; y < size.h; y++) for (let x = 0; x < size.w; x++) data.fill(paint(x, y), (y * size.w + x) * 4, (y * size.w + x) * 4 + 3);
  return data;
};

test('a picture moved with the camera lands where the same map is now', () => {
  const from = { x: 100, y: 50, scale: 2 }, to = { x: 40, y: 10, scale: 3 };
  const t = warp(from, to, 2);
  const world = { x: 7, y: 11 };
  const before = { x: 2 * (world.x * from.scale + from.x), y: 2 * (world.y * from.scale + from.y) };
  assert.ok(Math.abs(t.k * before.x + t.x - 2 * (world.x * to.scale + to.x)) < 1e-9);
  assert.ok(Math.abs(t.k * before.y + t.y - 2 * (world.y * to.scale + to.y)) < 1e-9);
});

test('a cut or a fast move between frames is never dissolved', () => {
  const pose = { x: 0, y: 0, scale: 1 };
  assert.ok(!isCut(pose, { x: 2, y: 1, scale: 1.01 }, 1920, 1080));
  assert.ok(isCut(pose, { x: 0, y: 0, scale: 1.2 }, 1920, 1080));
  assert.ok(isCut(pose, { x: 400, y: 0, scale: 1 }, 1920, 1080));
});

test('what appears at once fades, what walks or grows frame after frame does not leave a trail', () => {
  const blank = picture(() => 100);
  const thing = (at: number) => picture(x => (x >= at && x < at + 5 ? 200 : 100));
  const appears = changedCells(thing(2), blank, size, all);
  assert.deepEqual([...appears], [1, 0, 0, 0, 1, 0, 0, 0], "the cells it is in, row by row");
  assert.ok(poppedCells(appears, null, cols).some(Boolean), 'something new where nothing was changing');
  const step = changedCells(thing(12), thing(7), size, all);
  assert.ok(!poppedCells(step, changedCells(thing(7), thing(2), size, all), cols).some(Boolean), 'a step next to the last one is movement');
  assert.deepEqual([...poppedCells(changedCells(thing(32), blank, size, all), appears, cols)], [0, 0, 0, 1, 0, 0, 0, 1], 'a change far from the last is still a pop, and only where it is');
  assert.ok(!changedCells(thing(2), blank, size, { x1: 10, y1: 0, x2: 40, y2: 20 }).some(Boolean), 'only where the old picture covers');
});

test('a fade covers the cells that popped and their neighbours', () => {
  const cols = 4;
  const one = Uint8Array.from([0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
  assert.deepEqual([...grow(one, cols)], [1, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 0]);
  const corner = Uint8Array.from([0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
  assert.deepEqual([...grow(corner, cols)], [0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 0, 0], 'no wrapping from one row to the next');
  assert.deepEqual(patches(Uint8Array.from([1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1]), cols), [{ x1: 0, y1: 0, x2: 2, y2: 2 }, { x1: 3, y1: 2, x2: 4, y2: 3 }]);
});

test('what fades moves with the map', () => {
  const cols = 4, cell = { w: 10, h: 10 };
  const cells = Uint8Array.from([0, 1, 0, 0, 0, 0, 0, 0]);
  assert.deepEqual([...carry(cells, cols, { k: 1, x: 0, y: 0 }, cell, new Uint8Array(8))], [...cells]);
  assert.deepEqual([...carry(cells, cols, { k: 1, x: 10, y: 10 }, cell, new Uint8Array(8))], [0, 0, 0, 0, 0, 0, 1, 0], 'one cell right and down');
  assert.deepEqual([...carry(cells, cols, { k: 2, x: 0, y: 0 }, cell, new Uint8Array(8))], [0, 0, 1, 1, 0, 0, 1, 1], 'twice as close it covers four');
});

test('small changes all through a camera move never keep the picture behind for longer than one fade', () => {
  const cols = 32, rows = 18, frames = 15;
  const grid = { cols, d: 1, cell: { w: 60, h: 60 } };
  const covered = (fades: Fade[], at: number, pose: { x: number; y: number; scale: number }) => {
    const out = new Uint8Array(cols * rows);
    for (const f of fades.filter(f => fadeLeft(at - f.start, frames) > 0)) carry(f.cells, cols, warp(f.pose, pose, 1), grid.cell, out);
    return out;
  };
  let fades: Fade[] = [];
  let most = 0;
  for (let at = 0; at < 600; at++) {
    const pose = { x: -7 * at, y: -3 * at, scale: 1 };
    fades = fades.filter(f => fadeLeft(at - f.start, frames) > 0);
    const pop = new Uint8Array(cols * rows);
    pop[(at * 37) % pop.length] = 1;
    if (at % 2) pop[(at * 101 + 7) % pop.length] = 1;
    const fade = startFade(fades, pop, { frame: at, pose }, grid);
    if (fade) fades.push(fade);
    most = Math.max(most, covered(fades, at, pose).reduce((a, b) => a + b, 0));
    assert.ok(fades.every(f => at - f.start < frames), 'every fade ends on time');
  }
  assert.ok(most < 0.45 * cols * rows, `a few changes a frame fade where they are, not over the picture: ${most} cells at most`);
});

test('a cell that changes again while it fades keeps its fade instead of starting over', () => {
  const grid = { cols: 4, d: 1, cell: { w: 10, h: 10 } };
  const pose = { x: 0, y: 0, scale: 1 };
  const pop = Uint8Array.from([0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
  const first = startFade([], pop, { frame: 0, pose }, grid)!;
  assert.deepEqual([...first.cells], [1, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 0]);
  assert.equal(startFade([first], pop, { frame: 3, pose }, grid), null);
  const next = startFade([first], Uint8Array.from([0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0]), { frame: 3, pose }, grid)!;
  assert.deepEqual([...next.cells], [0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1], 'only the cells no fade covers yet');
});
