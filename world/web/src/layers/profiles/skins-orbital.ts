/** Orbital (Tactical HUD) profile compound: elevated alloy fab deck, energy conduits, lit magnetic docking bays and hover chassis. */
import { box, P, poly } from '../../iso-primitives';
import { radialGlow } from '../../lighting/index';
import { strSeed } from '../../math';
import type { SkinGeometry } from '../../skin-geometry';
import { factoryArchetype } from './central';
import { paintProfileFactory, type Canvas, type CompoundState, type FactorySkinPainter, type PlaqueStyle } from './floor-common';
import { backShell, beltPacketPosition, drawBeltChevron, gantrySpan, paveYard, quad, strokeGround, strokePath } from './paint-kit';
import type { FloorStation, ProfileFactory } from './model';
import { DOCK } from './output';
import type { Belt } from './routes';
import type { RunStatus, WagonUnit } from './units';
import { GANTRY_Z, HALF_X as X, HALF_Y as Y, YARD_Z } from './zoom';

/** Steps glow violet: amber is reserved for returns and repairs. */
const STEP = '#b18cff';

const ORBITAL_PLAQUE: PlaqueStyle = {
  bg: 'rgba(10,17,29,.90)',
  border: 'rgba(56,217,245,.34)',
  activeBorder: 'rgba(56,224,137,.62)',
  warnBorder: 'rgba(245,182,56,.72)',
  ink: '#9ab4cc',
  activeInk: '#e5f5ff',
  warnInk: '#ffd06b',
  roleColors: { step: '#b18cff', verifier: '#38d9f5', delivery: '#38e089' },
  radius: 3,
  font: '"Spline Sans", system-ui, sans-serif',
};

function orbitalGround(ctx: Canvas, item: ProfileFactory) {
  box(ctx, { x: 0, y: 0, rx: X, ry: Y, tall: YARD_Z, colour: '#223142', shadow: false });
  const bays = paveYard(ctx, item, { floor: '#101c2b', grid: 'rgba(56,217,245,.12)' });
  // Recessed docking bays, one per stage, rimmed with a cool magnetic strip.
  for (const [x0, y0, x1, y1] of bays) {
    poly(ctx, quad(x0, y0, x1, y1, YARD_Z), '#0b1522', 'rgba(56,217,245,.42)', .9);
    poly(ctx, quad(x0 + .05, y0 + .05, x1 - .05, y0 + .1, YARD_Z), 'rgba(56,217,245,.5)');
  }
}

function conduitStrip(ctx: Canvas, y: number, z: number, lit: boolean) {
  poly(ctx, [P(-X + .1, y, z), P(X - .1, y, z), P(X - .1, y, z + 1.6), P(-X + .1, y, z + 1.6)], lit ? '#38d9f5' : '#233649');
}

function drawIonVent(ctx: Canvas, spec: { x: number; y: number; state: CompoundState }) {
  const { x, y, state } = spec;
  box(ctx, { x, y, z: GANTRY_Z, rx: .14, ry: .14, tall: 24, colour: '#3e5266', shadow: false });
  box(ctx, { x, y, z: GANTRY_Z + 24, rx: .17, ry: .17, tall: 2.5, colour: state.active ? '#38d9f5' : '#2a3c4f', shadow: false });
  if (!state.smoke) return;
  const [mx, my] = P(x, y, GANTRY_Z + 28);
  radialGlow(ctx, { x: mx, y: my, rx: 14, ry: 8, color: '#38d9f5', alpha: .42 });
  ctx.save();
  ctx.strokeStyle = '#7ef0ff';
  ctx.lineWidth = 1.25;
  for (let k = 0; k < 4; k++) {
    const age = state.still ? (k + .5) / 4 : (state.t * .8 + k * .25) % 1;
    ctx.globalAlpha = (1 - age) * .75;
    const dx = Math.sin(age * 6 + k * 2) * 4;
    ctx.beginPath();
    ctx.moveTo(mx + dx, my - age * 28);
    ctx.lineTo(mx + dx * 1.1, my - age * 28 - 4);
    ctx.stroke();
  }
  ctx.restore();
}

function orbitalBackWalls(ctx: Canvas, item: ProfileFactory, state: CompoundState) {
  const tall = backShell(ctx, { north: '#2d4258', west: '#25374a', westHeight: .55 });
  for (const z of [GANTRY_Z + 4, GANTRY_Z + 9]) conduitStrip(ctx, -Y + .1, z, state.active);
  const gate = (item.courtyard.top + item.courtyard.bottom) / 2;
  poly(ctx, [P(-X + .1, gate - .26, YARD_Z), P(-X + .1, gate + .26, YARD_Z), P(-X + .1, gate + .26, YARD_Z + 9), P(-X + .1, gate - .26, YARD_Z + 9)],
    '#14202e', '#38d9f5', .8);
  for (const [x, y] of [[-X + .05, -Y + .05], [X - .05, -Y + .05], [-X + .05, Y - .05]]) {
    box(ctx, { x, y, z: YARD_Z, rx: .09, ry: .09, tall: tall + 2, colour: '#3e5166', shadow: false });
  }
}

function orbitalGantry(ctx: Canvas, item: ProfileFactory, state: CompoundState) {
  const { front, deck } = gantrySpan(item);
  box(ctx, { ...deck, colour: '#1a2a3c' });
  poly(ctx, [P(-X + .14, front, GANTRY_Z - 1.4), P(X - .14, front, GANTRY_Z - 1.4), P(X - .14, front, GANTRY_Z - .4), P(-X + .14, front, GANTRY_Z - .4)],
    state.active ? '#38d9f5' : '#2a4660');
  drawIonVent(ctx, { x: X - .3, y: -Y + .28, state });
}

function hazardSill(ctx: Canvas, a: number[], b: number[]) {
  const n = 8;
  for (let i = 0; i < n; i++) {
    const u0 = i / n, u1 = (i + 1) / n;
    const p = (u: number, z: number) => P(a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u, z);
    poly(ctx, [p(u0, YARD_Z), p(u1, YARD_Z), p(u1, YARD_Z + 2.6), p(u0, YARD_Z + 2.6)], i % 2 ? '#18222e' : '#f0b429');
  }
}

function orbitalFrontWalls(ctx: Canvas) {
  hazardSill(ctx, [-X, Y], [X, Y]);
  hazardSill(ctx, [X, -Y], [X, DOCK.y - .3]);
  hazardSill(ctx, [X, DOCK.y + .3], [X, Y]);
  for (const dy of [-.3, .3]) {
    box(ctx, { x: X - .04, y: DOCK.y + dy, z: YARD_Z, rx: .07, ry: .07, tall: 14, colour: '#3e5166', shadow: false });
    box(ctx, { x: X - .04, y: DOCK.y + dy, z: YARD_Z + 14, rx: .08, ry: .08, tall: 1.6, colour: '#38d9f5', shadow: false });
  }
}

function drawEnergyPacket(ctx: Canvas, x: number, y: number, size: number, color: string) {
  const s = 3.2 * size;
  radialGlow(ctx, { x, y: y - 1.5, rx: s * 2.4, ry: s * 1.4, color, alpha: .42 });
  poly(ctx, [[x, y - 1.5 - s], [x + s * 1.15, y - 1.5], [x, y - 1.5 + s], [x - s * 1.15, y - 1.5]], '#e8fbff', color, .9);
}

function conduitStyle(loop: boolean, active: boolean) {
  const lit = active || loop;
  return {
    width: loop ? 2.6 : 3.6,
    lit,
    line: loop ? '#f5b638' : active ? '#38d9f5' : '#283d52',
    chevron: lit ? '#e8fbff' : '#7393b0',
    packet: loop ? '#f5b638' : '#38e089',
  };
}

function orbitalConduit(ctx: Canvas, belt: Belt, size: number, t: number) {
  const { points, loop, active } = belt;
  const st = conduitStyle(loop, active);
  const width = st.width * size;
  strokeGround(ctx, points, .6, width + 1.4 * size, '#162435');
  strokeGround(ctx, points, 1.5, width, st.line);
  if (size > .55 && st.lit) {
    ctx.save();
    ctx.lineCap = 'butt';
    ctx.setLineDash([2.2 * size, 4.4 * size]);
    ctx.lineDashOffset = -t * 10 * size;
    strokeGround(ctx, points, 1.5, width * .45, '#e8fbff');
    ctx.restore();
  }
  drawBeltChevron(ctx, belt, width, st.chevron);
  const pos = beltPacketPosition(belt, t, loop ? .65 : .42);
  if (pos) drawEnergyPacket(ctx, pos[0], pos[1], size, st.packet);
}

function drawFabPad(ctx: Canvas, active: boolean, accent: string) {
  const pts: number[][] = [];
  for (let i = 0; i < 6; i++) {
    const a = (i / 6) * Math.PI * 2 + Math.PI / 6;
    pts.push([Math.cos(a) * 9.2, Math.sin(a) * 4.8]);
  }
  poly(ctx, pts, active ? '#1d3247' : '#162535', active ? accent : 'rgba(56,217,245,.34)', 1.1);
}

function drawActiveRig(ctx: Canvas, kind: string, accent: string, t: number) {
  const bob = t ? Math.sin(t * 4.5) * 1.8 : 0;
  poly(ctx, [[.5, -5.8], [4.8, -3.8], [4.8, .4], [.5, -1.6]], '#2b4258');
  poly(ctx, [[4.8, -3.8], [9, -5.8], [9, -1.6], [4.8, .4]], '#3b5874');
  poly(ctx, [[.5, -5.8], [4.8, -7.8], [9, -5.8], [4.8, -3.8]], '#52789a', accent, .8);
  const dx = -4.5, dy = -11.5 + bob;
  radialGlow(ctx, { x: dx, y: dy + 4, rx: 7, ry: 3.5, color: accent, alpha: .36 });
  if (kind === 'verifier') {
    poly(ctx, [[dx, dy - 4.8], [dx + 5.2, dy], [dx, dy + 4.2], [dx - 5.2, dy]], '#456078', '#38d9f5', 1.1);
    strokePath(ctx, [[dx + 2.5, dy + 1.5], [4.8, -5.8]], 0, 1.3, 'rgba(56,217,245,.75)');
  } else if (kind === 'delivery') {
    poly(ctx, [[dx - 4.5, dy - 3.5], [dx + 4.5, dy - 3.5], [dx + 3.5, dy + 3.5], [dx - 3.5, dy + 3.5]], '#355c58', '#38e089', 1.1);
    strokePath(ctx, [[dx + 3, dy], [4.8, -5.8]], 0, 1.3, 'rgba(56,224,137,.75)');
  } else {
    poly(ctx, [[dx - 4.8, dy - 3.6], [dx + 4.8, dy - 3.6], [dx + 4.8, dy + 3.2], [dx - 4.8, dy + 3.2]], '#4b5f74', STEP, 1.1);
    strokePath(ctx, [[dx + 3.5, dy + 1], [4.8, -5.8]], 0, 1.3, 'rgba(177,140,255,.82)');
  }
  ctx.fillStyle = accent;
  ctx.beginPath(); ctx.arc(dx + 1.2, dy - .5, 1.7, 0, Math.PI * 2); ctx.fill();
}

function drawIdlePod(ctx: Canvas) {
  poly(ctx, [[-4.2, -3.4], [4.2, -3.4], [4.2, 1.2], [-4.2, 1.2]], '#26394c', 'rgba(56,217,245,.32)', .85);
  ctx.fillStyle = '#537391';
  ctx.beginPath(); ctx.arc(0, -1.1, 1.4, 0, Math.PI * 2); ctx.fill();
}

function stationAccent(node: FloorStation) {
  if (node.rejected || node.repairing) return '#f5b638';
  if (node.kind === 'verifier') return '#38d9f5';
  if (node.kind === 'delivery') return '#38e089';
  return STEP;
}

function orbitalStation(ctx: Canvas, node: FloorStation, size: number, t: number) {
  const active = node.runs.length > 0;
  const lit = active || node.rejected || node.repairing;
  const accent = stationAccent(node);
  if (lit) {
    const pulse = t ? .8 + .2 * Math.sin(t * 4.5) : 1;
    radialGlow(ctx, { x: 0, y: .5, rx: 19 * size, ry: 10 * size, color: accent, alpha: .30 * pulse });
  }
  ctx.save();
  ctx.scale(size, size);
  drawFabPad(ctx, lit, accent);
  if (active) drawActiveRig(ctx, node.kind, accent, t ? t + (strSeed(node.name) % 40) / 10 : 0);
  else drawIdlePod(ctx);
  ctx.restore();
}

const CHASSIS: Record<RunStatus, { body: string; glow: string }> = {
  healthy: { body: '#2f8f86', glow: '#38e0c8' },
  repairing: { body: '#b8862c', glow: '#f5b638' },
  awaiting: { body: '#2f8f86', glow: '#38e0c8' },
  stalled: { body: '#a3364c', glow: '#ff5470' },
};

/** A segmented ring turning around the chassis, with sparks: the run is being repaired. */
function repairRing(ctx: Canvas, t: number) {
  const [x, y] = P(0, 0, 5);
  const turn = t * 2.4;
  ctx.save();
  ctx.strokeStyle = '#f5b638';
  ctx.lineWidth = 1.5;
  for (const start of [0, Math.PI * 2 / 3, Math.PI * 4 / 3]) {
    ctx.beginPath(); ctx.ellipse(x, y, 11, 5.6, 0, turn + start, turn + start + 1.4); ctx.stroke();
  }
  ctx.fillStyle = '#ffe2a0';
  for (let k = 0; k < 3; k++) {
    const age = t ? (t * 1.6 + k / 3) % 1 : (k + .5) / 3;
    ctx.globalAlpha = 1 - age;
    ctx.fillRect(x - 4 + k * 4, y - 12 - age * 8, 1.4, 1.4);
  }
  ctx.restore();
}

/** Crossed warning bars on a grounded chassis, venting dark smoke: the run has stalled. */
function stallMarks(ctx: Canvas, t: number) {
  const [x, y] = P(0, 0, 8.6);
  strokePath(ctx, [[x - 4, y - 2], [x + 4, y + 2]], 0, 1.6, '#ffd0d8');
  strokePath(ctx, [[x + 4, y - 2], [x - 4, y + 2]], 0, 1.6, '#ffd0d8');
  for (let k = 0; k < 3; k++) {
    const age = t ? (t * .35 + k / 3) % 1 : k / 3;
    ctx.fillStyle = `rgba(20,24,32,${(.55 * (1 - age)).toFixed(2)})`;
    ctx.beginPath(); ctx.arc(x + Math.sin(age * 5 + k) * 3, y - 6 - age * 16, 2.2 + age * 3.6, 0, Math.PI * 2); ctx.fill();
  }
}

function awaitBeacon(ctx: Canvas, t: number) {
  const [bx, by] = P(.1, -.08, 9);
  radialGlow(ctx, { x: bx, y: by - 12, rx: 5, ry: 12, color: '#ffd84a', alpha: .4 });
  strokePath(ctx, [[bx, by], [bx, by - 20]], 0, 1.6, '#ffd84a');
  ctx.fillStyle = '#fff1a8';
  ctx.beginPath(); ctx.arc(bx, by - 21, 2.2 + (t ? Math.sin(t * 5) * .5 : 0), 0, Math.PI * 2); ctx.fill();
}

const CUE: Partial<Record<RunStatus, (ctx: Canvas, t: number) => void>> = { repairing: repairRing, stalled: stallMarks, awaiting: awaitBeacon };

/** A hover chassis over its docking bay. Each state adds its own shape, not only a colour:
 * a turning repair ring, a beacon for input, or a grounded chassis with crossed bars and smoke. */
export function orbitalUnit(ctx: Canvas, unit: WagonUnit, t: number, still: boolean) {
  const look = CHASSIS[unit.status];
  const time = still ? 0 : t;
  const grounded = unit.status === 'stalled';
  const bob = grounded || still ? 0 : Math.sin(t * 3 + strSeed(unit.run.run)) * .8;
  radialGlow(ctx, { x: 0, y: 0, rx: 10, ry: 5, color: look.glow, alpha: unit.status === 'healthy' ? .3 : .45 });
  ctx.save();
  ctx.translate(0, bob + (grounded ? 2.5 : 0));
  poly(ctx, [P(-.17, 0, 4), P(0, -.14, 4), P(.17, 0, 4), P(0, .14, 4)], '#18283a', look.glow, 1);
  box(ctx, { x: 0, y: 0, z: 4.5, rx: .12, ry: .1, tall: 4, colour: look.body, shadow: false });
  poly(ctx, quad(-.08, -.06, .08, .06, 8.6), look.glow);
  CUE[unit.status]?.(ctx, time);
  ctx.restore();
}

function orbitalRoof(ctx: Canvas, item: ProfileFactory) {
  const arch = factoryArchetype(item);
  box(ctx, { x: 0, y: 0, z: YARD_Z, rx: X, ry: Y, tall: 18, colour: '#232c3d', shadow: false });
  poly(ctx, quad(-X + .08, -Y + .08, X - .08, Y - .08, YARD_Z + 18.5), '#1b2434', '#4e6c8a', 1);
  if (arch === 'conservatory') {
    poly(ctx, quad(-X * .78, -Y * .62, X * .78, Y * .62, YARD_Z + 22), 'rgba(72,188,204,.28)', '#56c4d4', .9);
  } else if (arch === 'sorting') {
    box(ctx, { x: 0, y: 0, z: YARD_Z + 18.5, rx: .62, ry: .52, tall: 9, colour: '#2c384e', shadow: false });
    poly(ctx, quad(-.58, -.48, .58, .48, YARD_Z + 28), '#374863', '#8ca4c4', .85);
  } else {
    for (let i = -1; i <= 1; i++) {
      box(ctx, { x: i * X * .56, y: 0, z: YARD_Z + 18.5, rx: .24, ry: Y * .82, tall: 5, colour: '#2b374b', shadow: false });
    }
  }
}

const ORBITAL_PAINTER: FactorySkinPainter = {
  shadowHeight: 12,
  ground: orbitalGround,
  backWalls: orbitalBackWalls,
  gantry: orbitalGantry,
  belt: orbitalConduit,
  station: orbitalStation,
  unit: orbitalUnit,
  frontWalls: orbitalFrontWalls,
  roof: orbitalRoof,
  plaque: ORBITAL_PLAQUE,
};

export function drawOrbitalFactory(g: SkinGeometry, item: ProfileFactory, t: number) {
  paintProfileFactory(g, item, t, ORBITAL_PAINTER);
}
