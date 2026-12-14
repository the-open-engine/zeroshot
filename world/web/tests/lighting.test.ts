import assert from 'node:assert/strict';
import test from 'node:test';
import { LIGHTING, shadowHull, shadowOffset, SUN_X, SUN_Y } from '../src/lighting/geometry';
import { groundShadow, primitiveShadow, radialGlow, setLightingTheme, withGroundShadow } from '../src/lighting/index';
import { createIsoKit } from '../src/iso-kit';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import { testGeometry, world } from './skin-fixture';
import worldSkin from '../src/skins/world';

const close = (a: number, b: number) => assert.ok(Math.abs(a - b) < 1e-8, `${a} != ${b}`);
test('cast rays oppose the terrain sun in ground space and scale with height', () => {
  const [x, y] = shadowOffset(48);
  const wx = (x / 32 + y / 16) / 2, wy = (y / 16 - x / 32) / 2;
  close(wx, -SUN_X); close(wy, -SUN_Y);
  assert.ok(wx < 0 && wy > 0, 'shadow points southwest in ground coordinates');
  const twice = shadowOffset(96);
  close(twice[0], x * 2); close(twice[1], y * 2);
  assert.deepEqual(shadowOffset(-5), shadowOffset(0));
});

function inside(hull: number[][], p: number[]) {
  return hull.every((a, i) => {
    const b = hull[(i + 1) % hull.length];
    return (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) >= -1e-8;
  });
}
test('swept shadows contain the entire base and displaced roof of asymmetric structures', () => {
  for (const [rx, ry, height] of [[0.2, 1.5, 36], [1.5, 0.2, 80], [0.5, 0.5, 0]]) {
    const hull = shadowHull(rx, ry, height), [dx, dy] = shadowOffset(height);
    for (const x of [-rx, rx]) for (const y of [-ry, ry]) {
      const base = [(x - y) * 32, (x + y) * 16];
      assert.ok(inside(hull, base));
      assert.ok(inside(hull, [base[0] + dx, base[1] + dy]));
    }
    assert.ok(hull.length >= 4 && hull.length <= 6);
  }
});

// Exercise the production sprite path without requiring a browser in the unit suite.
class Surface {
  static allocations = 0;
  ctx = context();
  constructor(public width: number, public height: number) { Surface.allocations++; }
  getContext() { return this.ctx; }
}
function context() {
  const saved: number[] = [];
  return { globalAlpha: 0.4, draws: [] as unknown[][],
    save() { saved.push(this.globalAlpha); }, restore() { this.globalAlpha = saved.pop()!; },
    drawImage(...args: unknown[]) { this.draws.push([...args, this.globalAlpha]); },
    createRadialGradient() { return { addColorStop() {} }; },
    scale() {}, translate() {}, fillRect() {}, beginPath() {}, moveTo() {}, lineTo() {}, closePath() {}, fill() {},
  };
}
test('light sprites reuse shapes across positions, preserve alpha and avoid raised-tier shadows', () => {
  const original = globalThis.OffscreenCanvas;
  globalThis.OffscreenCanvas = Surface as unknown as typeof OffscreenCanvas;
  try {
    const raw = context(), ctx = raw as unknown as CanvasRenderingContext2D;
    const spec = {x: 0, y: 0, rx: 0.5, ry: 0.3, height: 32};
    groundShadow(ctx, spec);
    const allocated = Surface.allocations;
    groundShadow(ctx, {...spec, x: 100, y: -20});
    assert.equal(Surface.allocations, allocated, 'translation must not allocate new sprites');
    assert.equal(raw.draws[0][0], raw.draws[2][0], 'cast sprite is reused');
    const before = raw.draws.length;
    withGroundShadow(ctx, spec, () => {
      primitiveShadow(ctx, {...spec, z: 0}, 4);
      primitiveShadow(ctx, {...spec, z: 4}, 28);
    });
    assert.equal(raw.draws.length - before, 2, 'only one cast and one contact sprite for a composite');
    primitiveShadow(ctx, {...spec, z: 8}, 12);
    assert.equal(raw.draws.length - before, 2, 'raised trim never paints on a lower tier');
    radialGlow(ctx, {x: 0, y: 0, rx: 20, ry: 10, color: '#ffcc33', alpha: 0.5});
    close(raw.draws.at(-1)!.at(-1) as number, 0.2);
    close(raw.globalAlpha, 0.4);
    const glow = raw.draws.at(-1)![0];
    radialGlow(ctx, {x: 5, y: 8, rx: 60, ry: 30, color: '#ffcc33', alpha: 0.8});
    assert.equal(raw.draws.at(-1)![0], glow, 'pulse size and opacity share one sprite');
    setLightingTheme(ctx, 'orbital'); groundShadow(ctx, spec);
    assert.notEqual(raw.draws.at(-2)![0], raw.draws[0][0], 'theme changes cannot reuse a stale shadow');
    const cast = raw.draws.at(-2)!;
    groundShadow(ctx, {...spec, groundZ: 12});
    close(raw.draws.at(-2)![2] as number, (cast[2] as number) - 12);
    assert.equal(raw.draws.at(-2)![0], cast[0], 'raised receiver floors reuse the same cast geometry');
  } finally { globalThis.OffscreenCanvas = original; }
});

test('legacy skin ellipses keep solid coverage while soft light is explicitly requested', () => {
  const original = globalThis.OffscreenCanvas;
  globalThis.OffscreenCanvas = Surface as unknown as typeof OffscreenCanvas;
  try {
    const raw = {...context(), ellipses: [] as number[][], fills: [] as number[], gradientFills: 0,
      fillRect() { this.gradientFills++; },
      ellipse(...args: number[]) { this.ellipses.push(args); },
      fill() { this.fills.push(this.globalAlpha); },
    };
    const g = createIsoKit(raw as unknown as CanvasRenderingContext2D,
      {x: 0, y: 0, w: 800, h: 600, dpr: 1, scale: 1},
      {P: (x, y, z = 0) => [(x-y)*32, (x+y)*16-z], shade: color => color});
    const pad = {x: 1, y: 2, z: 4, rx: 80, ry: 40, color: '#0a192e', alpha: 0.92};
    g.glowEllipse(pad);
    assert.deepEqual(raw.ellipses[0], [-32, 44, 80, 40, 0, 0, Math.PI * 2]);
    assert.deepEqual(raw.fills, [0.92], 'pads retain uniform opacity through their full radius');
    assert.equal(raw.draws.length, 0, 'legacy custom skins must not silently acquire radial falloff');
    g.softGlow(pad);
    assert.equal(raw.gradientFills, 1, 'a glow wider than its cached sprite paints a native gradient');
    assert.equal(raw.draws.length, 0);
    assert.equal(raw.fills.length, 1, 'soft light must not add a hard-edged surface');
    close(raw.globalAlpha, 0.4);
  } finally { globalThis.OffscreenCanvas = original; }
});

test('neighbour crate shadows precede filled selection and activity plates on each floor', async () => {
  const { pushVillageActors } = await import('../src/village-render');
  const original = globalThis.OffscreenCanvas;
  globalThis.OffscreenCanvas = Surface as unknown as typeof OffscreenCanvas;
  try {
    // Skins differ here only in colour, so one skin covers the ordering rule.
    const skinId = 'world';
    const marks: {kind: string; color: string}[] = [];
    const raw = {...context(), fillStyle: '', strokeStyle: '', clip() {},
      fill() { marks.push({kind: 'fill', color: this.fillStyle}); },
      stroke() { marks.push({kind: 'stroke', color: this.strokeStyle}); },
      drawImage(canvas: Surface) { marks.push({kind: 'image', color: (canvas.ctx as unknown as {fillStyle: string}).fillStyle}); },
    };
    const ctx = raw as unknown as CanvasRenderingContext2D;
    const g = testGeometry(ctx);
    setLightingTheme(ctx, skinId);
    const node = (path: string, at: number) => ({townId: '0', kind: 'file' as const, id: path, path, label: path,
      wx: at, wy: at, worldR: 0.2, worldScale: 1, loc: 100, files: 1, tier: 2, alpha: 1, depth: 1,
      hot: true, agents: [], activeFiles: [], interior: {style: 'crate' as const, rx: 0.15, ry: 0.15, floorZ: 3}});
    const nodes = [node('room/a.ts', 0), node('room/b.ts', 0.4)];
    const frame = {townId: '0', repo: 'lighting', districtUnfold: new Map<string, number>(),
      zones: [], roads: [], overflows: [], missing: [], prefetch: false, transitioning: false, nodes, shells: [{key: 'room', path: 'room', label: 'room', cx: 0, cy: 0, rx: 2, ry: 2,
      baseZ: 3, tall: 16, cutaway: 1, arch: 'house', townStyle: 'default', masonry: 0, roof: 'gable', hot: false, ruin: 0, rooms: []}]};
    const env = g._env;
    env.state.activeSkin = worldSkin as unknown as typeof env.state.activeSkin;
    env.cam.scale = 10;
    env.reducedMotion = true;
    env.state.inspect = {kind: 'file', townId: '0', filePath: nodes[0].path};
    env.state.hovered = null;
    const actors: import('../src/world-types').DrawItem[] = [];
    pushVillageActors(env, AOE_BASE_HOOKS, g,
      {comp: world.compounds[0], frame, skinId, t: 0}, actors);
    actors.sort((a,b) => a.d-b.d).forEach(a => a.draw());
    const selection = 'rgb(226,163,38)';
    const firstPlate = marks.findIndex(m => m.kind === 'stroke' && m.color === selection);
    const lastShadow = marks.findLastIndex(m => m.kind === 'image' && m.color === LIGHTING.world.color);
    assert.ok(lastShadow >= 0 && lastShadow < firstPlate, 'a neighbouring shadow must not darken selection');
    assert.ok(marks.some(m => m.kind === 'fill' && m.color === selection.replace('rgb(', 'rgba(').replace(')', ',0.20)')));
    const hot = 'rgba(46,184,114,0.20)';
    assert.equal(marks.filter(m => m.kind === 'fill' && m.color === hot).length, 2, 'both activity plates retain their fill');
  } finally { globalThis.OffscreenCanvas = original; }
});
