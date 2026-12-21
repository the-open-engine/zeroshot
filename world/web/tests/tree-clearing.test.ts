import assert from 'node:assert/strict';
import test from 'node:test';
import { distPtSeg } from '../src/math';
import { clearTrees } from '../src/tree-clearing';

function random(seed: number) {
  let s = seed;
  return () => (s = (s * 16807) % 2147483647) / 2147483647;
}

function bruteForce(trees: number[][], circles: { x: number; y: number; r: number }[], segs: number[][]) {
  return trees.filter(tr => {
    const wx = tr[0] + 0.5, wy = tr[1] + 0.5;
    return !circles.some(c => Math.hypot(wx - c.x, wy - c.y) < c.r) && !segs.some(s => distPtSeg(wx, wy, s) < 0.85);
  });
}

test('grid tree clearing keeps exactly the trees a full scan keeps', () => {
  const rnd = random(7);
  for (let round = 0; round < 10; round++) {
    // Odd rounds use jittered positions, as generated trees are.
    const coord = () => (round % 2 ? rnd() * 200 - 100 : Math.floor(rnd() * 200 - 100));
    const trees = Array.from({ length: 3000 }, () => [coord(), coord(), round % 2]);
    const circles = Array.from({ length: 50 }, () => ({ x: rnd() * 200 - 100, y: rnd() * 200 - 100, r: rnd() * 9 }));
    const segs = Array.from({ length: 70 }, () => {
      const x = rnd() * 200 - 100, y = rnd() * 200 - 100;
      return [x, y, x + rnd() * 30 - 15, y + rnd() * 30 - 15];
    });
    assert.deepEqual(clearTrees(trees, circles, segs), bruteForce(trees, circles, segs));
  }
});

test('trees on a road or inside a clearing are removed, others stay', () => {
  const trees = [[0, 0, 0], [10, 0, 1], [20, 20, 0], [-6, -6, 1]];
  const kept = clearTrees(trees, [{ x: 0.5, y: 0.5, r: 2 }], [[5, 0.5, 15, 0.5]]);
  assert.deepEqual(kept, [[20, 20, 0], [-6, -6, 1]]);
});
