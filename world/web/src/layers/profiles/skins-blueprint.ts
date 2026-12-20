/** Blueprint (Swiss CAD) profile compound: vector gantry schematic along the north edge, payload column tracks and wireframe run tokens. */
import { P, poly } from '../../iso-primitives';
import { radialGlow } from '../../lighting/index';
import type { SkinGeometry } from '../../skin-geometry';
import { factoryArchetype } from './central';
import { paintProfileFactory } from './floor-common';
import type { Canvas, CompoundState, FactorySkinPainter, PlaqueStyle } from './floor-common';
import type { FloorStation, ProfileFactory } from './model';
import { DOCK } from './output';
import { beltPacketPosition, drawBeltChevron, gantrySpan, paveYard, quad, strokeGround, strokePath } from './paint-kit';
import type { Belt } from './routes';
import type { RunStatus, WagonUnit } from './units';
import { GANTRY_Z, HALF_X as X, HALF_Y as Y, WALL_Z, YARD_Z } from './zoom';

const BLUEPRINT_PLAQUE: PlaqueStyle = {
  bg: 'rgba(7,20,39,.94)',
  border: 'rgba(112,212,255,.48)',
  activeBorder: '#4ae89a',
  warnBorder: '#ffc44a',
  ink: '#9cc4e4',
  activeInk: '#e4f5ff',
  warnInk: '#ffd670',
  roleColors: { step: '#56ccff', verifier: '#4ae89a', delivery: '#ffc44a' },
  radius: 2,
  font: 'ui-monospace, "SFMono-Regular", Menlo, monospace',
};

const LINE = 'rgba(86,204,255,.78)';

function cadPrism(ctx: Canvas, spec: { x: number; y: number; z: number; rx: number; ry: number; h: number; stroke: string; fill?: string; lw?: number }) {
  const { x, y, z, rx, ry, h, stroke, fill = 'rgba(20,56,96,.22)', lw = 1 } = spec;
  const top = [[-rx, -ry], [rx, -ry], [rx, ry], [-rx, ry]].map(([dx, dy]) => P(x + dx, y + dy, z + h));
  const bot = [[rx, -ry], [rx, ry], [-rx, ry]].map(([dx, dy]) => P(x + dx, y + dy, z));
  poly(ctx, [top[3], top[2], bot[1], bot[2]], fill, stroke, lw);
  poly(ctx, [top[2], top[1], bot[0], bot[1]], fill, stroke, lw);
  poly(ctx, top, 'rgba(32,96,156,.16)', stroke, lw);
}

/** Dashed payload tracks: one lane outline per stage with its centre line. */
function blueprintGround(ctx: Canvas, item: ProfileFactory) {
  cadPrism(ctx, { x: 0, y: 0, z: 0, rx: X, ry: Y, h: YARD_Z, stroke: 'rgba(86,204,255,.55)', fill: 'rgba(8,24,46,.65)', lw: .9 });
  const bays = paveYard(ctx, item, { floor: 'rgba(8,24,46,.92)', edge: 'rgba(86,204,255,.85)', grid: 'rgba(86,204,255,.14)' });
  ctx.save();
  ctx.setLineDash([3, 3]);
  item.columns.forEach((x, col) => {
    const [x0, y0, x1, y1] = bays[col];
    poly(ctx, quad(x0, y0, x1, y1, YARD_Z), null, 'rgba(86,204,255,.5)', .9);
    strokePath(ctx, [P(x, y0, YARD_Z), P(x, y1, YARD_Z)], 0, .7, 'rgba(86,204,255,.3)');
  });
  ctx.restore();
}

function blueprintBackWalls(ctx: Canvas, item: ProfileFactory, state: CompoundState) {
  const stroke = state.active ? '#ffc44a' : LINE;
  cadPrism(ctx, { x: 0, y: -Y + .045, z: YARD_Z, rx: X, ry: .045, h: WALL_Z - YARD_Z - 6, stroke, fill: 'rgba(18,52,92,.36)', lw: .9 });
  cadPrism(ctx, { x: -X + .045, y: 0, z: YARD_Z, rx: .045, ry: Y, h: 9, stroke: LINE, fill: 'rgba(18,52,92,.36)', lw: .9 });
  // Dimension ticks along the gantry: one per stage column.
  ctx.save();
  ctx.strokeStyle = 'rgba(86,204,255,.6)';
  ctx.lineWidth = .8;
  ctx.beginPath();
  for (const x of item.columns) {
    const [a, b] = [P(x, -Y + .09, WALL_Z - 6), P(x, -Y + .09, WALL_Z - 1)];
    ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
  }
  ctx.stroke();
  ctx.restore();
}

function blueprintGantry(ctx: Canvas, item: ProfileFactory, state: CompoundState) {
  const { deck } = gantrySpan(item);
  cadPrism(ctx, { ...deck, h: deck.tall, stroke: LINE, fill: 'rgba(14,40,72,.55)', lw: .9 });
  if (!state.smoke) return;
  const [mx, my] = P(X - .3, -Y + .28, GANTRY_Z + 26);
  const pulse = state.still ? 1 : .85 + .15 * Math.sin(state.t * 3.5);
  ctx.save();
  ctx.strokeStyle = '#ffc44a';
  ctx.lineWidth = 1.1;
  ctx.setLineDash([3, 3]);
  ctx.beginPath(); ctx.ellipse(mx, my, 9 * pulse, 4.5 * pulse, 0, 0, Math.PI * 2); ctx.stroke();
  ctx.restore();
}

function blueprintFrontWalls(ctx: Canvas) {
  const stroke = 'rgba(86,204,255,.85)', fill = 'rgba(18,52,92,.58)', thick = .045;
  cadPrism(ctx, { x: 0, y: Y - thick, z: YARD_Z, rx: X, ry: thick, h: 2.6, stroke, fill, lw: .85 });
  const north = (DOCK.y - .3 + Y) / 2, south = (Y - DOCK.y - .3) / 2;
  cadPrism(ctx, { x: X - thick, y: -Y + north, z: YARD_Z, rx: thick, ry: north, h: 2.6, stroke, fill, lw: .85 });
  cadPrism(ctx, { x: X - thick, y: Y - south, z: YARD_Z, rx: thick, ry: south, h: 2.6, stroke, fill, lw: .85 });
}

function blueprintBeltColor(loop: boolean, active: boolean) {
  if (loop) return '#ffc44a';
  return active ? '#4ae89a' : 'rgba(86,204,255,.46)';
}

function blueprintConduit(ctx: Canvas, belt: Belt, size: number, t: number) {
  const { points, loop, active } = belt;
  const width = (loop ? 1.8 : 2.2) * size;
  const col = blueprintBeltColor(loop, active);
  ctx.save();
  if (loop) {
    ctx.setLineDash([4 * size, 3 * size]);
    if (active && t > 0) ctx.lineDashOffset = -t * 9 * size;
  }
  strokeGround(ctx, points, 1.5, width, col);
  ctx.restore();
  drawBeltChevron(ctx, belt, width * 1.4, col);
  const pos = beltPacketPosition(belt, t, loop ? .58 : .38);
  if (pos) {
    const s = 3.1 * size;
    poly(ctx, [[pos[0], pos[1] - 1.5 - s], [pos[0] + s, pos[1] - 1.5], [pos[0], pos[1] - 1.5 + s], [pos[0] - s, pos[1] - 1.5]], '#08182e', col, 1.3);
  }
}

function blueprintNodeColors(node: FloorStation) {
  const active = node.runs.length > 0;
  const warn = node.rejected || node.repairing;
  if (warn) return { active, lit: true, stroke: '#ffc44a', fill: 'rgba(255,196,74,.20)' };
  if (active) return { active: true, lit: true, stroke: '#4ae89a', fill: 'rgba(74,232,154,.18)' };
  return { active: false, lit: false, stroke: 'rgba(86,204,255,.68)', fill: 'rgba(16,44,78,.42)' };
}

function drawBlueprintNodeFrame(ctx: Canvas, kind: string, fill: string, stroke: string, lw: number) {
  if (kind === 'verifier') {
    poly(ctx, [[0, -7.2], [9.5, 0], [0, 7.2], [-9.5, 0]], fill, stroke, lw);
    return;
  }
  poly(ctx, [[-8, -5.5], [8, -5.5], [8, 5.5], [-8, 5.5]], fill, stroke, lw);
  if (kind === 'delivery') poly(ctx, [[-5.5, -3.4], [5.5, -3.4], [5.5, 3.4], [-5.5, 3.4]], null, stroke, .9);
}

function blueprintStation(ctx: Canvas, node: FloorStation, size: number, t: number) {
  const col = blueprintNodeColors(node);
  if (col.lit) radialGlow(ctx, { x: 0, y: 0, rx: 16 * size, ry: 8.5 * size, color: col.stroke, alpha: .24 });
  ctx.save();
  ctx.scale(size, size);
  ctx.translate(0, -4);
  drawBlueprintNodeFrame(ctx, node.kind, col.fill, col.stroke, col.active ? 1.45 : 1.05);
  if (col.active) {
    const rPulse = 3.2 + (t ? Math.sin(t * 4.2) * .7 : 0);
    ctx.strokeStyle = col.stroke;
    ctx.lineWidth = 1.1;
    ctx.beginPath(); ctx.arc(0, 0, rPulse, 0, Math.PI * 2); ctx.stroke();
    ctx.fillStyle = col.stroke;
    ctx.beginPath(); ctx.arc(0, 0, 1.5, 0, Math.PI * 2); ctx.fill();
  } else {
    strokePath(ctx, [[-2.5, 0], [2.5, 0]], 0, .9, 'rgba(86,204,255,.45)');
  }
  ctx.restore();
}

const TOKEN: Record<RunStatus, string> = { healthy: '#4ae89a', repairing: '#ffc44a', awaiting: '#4ae89a', stalled: '#ff6b6b' };

/** A turning dashed ring for repair, a cross for a stall, or a flag for input, around a point. */
function blueprintCue(ctx: Canvas, status: RunStatus, at: { x: number; y: number; k: number; spin: number }) {
  const { x: cx, y: cy, k } = at;
  const stroke = TOKEN[status];
  ctx.save();
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1.1;
  if (status === 'repairing') {
    ctx.setLineDash([2.5, 2]);
    ctx.beginPath(); ctx.ellipse(cx, cy, 7 * k, 3.6 * k, 0, at.spin, at.spin + Math.PI * 1.5); ctx.stroke();
  } else if (status === 'stalled') {
    strokePath(ctx, [[cx - 3 * k, cy - 1.5 * k], [cx + 3 * k, cy + 1.5 * k]], 0, 1.3, stroke);
    strokePath(ctx, [[cx + 3 * k, cy - 1.5 * k], [cx - 3 * k, cy + 1.5 * k]], 0, 1.3, stroke);
  } else if (status === 'awaiting') {
    const fx = cx + 4 * k;
    strokePath(ctx, [[fx, cy], [fx, cy - 18 * k]], 0, 1.2, '#ffe066');
    poly(ctx, [[fx, cy - 18 * k], [fx + 9 * k, cy - 15 * k], [fx, cy - 12 * k]], 'rgba(255,224,102,.25)', '#ffe066', 1.1);
  }
  ctx.restore();
}

/** A wireframe payload token; a flag marks a run that needs you, a cross one that stalled. */
function blueprintUnit(ctx: Canvas, unit: WagonUnit, t: number, still: boolean) {
  cadPrism(ctx, { x: 0, y: 0, z: 0, rx: .15, ry: .12, h: 7, stroke: TOKEN[unit.status], fill: 'rgba(8,24,46,.85)', lw: 1.1 });
  const [x, y] = P(0, 0, 7);
  blueprintCue(ctx, unit.status, { x, y, k: 1, spin: still ? .6 : t * 3 });
}

function wireWheel(ctx: Canvas, x: number, y: number, stroke: string) {
  const [cx, cy] = P(x, y, 3.6);
  ctx.beginPath(); ctx.ellipse(cx, cy, 3.4, 3.8, 0, 0, Math.PI * 2);
  ctx.fillStyle = 'rgba(8,24,46,.92)';
  ctx.fill();
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1;
  ctx.stroke();
}

/** A faint footprint plate under a field unit, in place of a dashed perimeter. */
function footprint(ctx: Canvas, rx: number, ry: number) {
  poly(ctx, quad(-rx, -ry, rx, ry, 0), 'rgba(86,204,255,.07)', 'rgba(86,204,255,.38)', .8);
}

/** A standalone CAD payload unit for a run without a configured foundry: chassis, payload and
 * axle wheels in wireframe on a footprint plate, with the courtyard token's cues so status never rests on colour. */
export function blueprintFieldUnit(ctx: Canvas, unit: WagonUnit, t: number, still: boolean) {
  const stroke = TOKEN[unit.status];
  footprint(ctx, .58, .42);
  for (const x of [-.26, .26]) wireWheel(ctx, x, -.24, stroke);
  cadPrism(ctx, { x: 0, y: 0, z: 4, rx: .38, ry: .24, h: 6, stroke, fill: 'rgba(8,24,46,.88)', lw: 1.1 });
  cadPrism(ctx, { x: -.04, y: 0, z: 10, rx: .26, ry: .18, h: 7, stroke, fill: 'rgba(8,24,46,.7)', lw: 1 });
  for (const x of [-.26, .26]) wireWheel(ctx, x, .24, stroke);
  const [x, y] = P(-.04, 0, 17);
  blueprintCue(ctx, unit.status, { x, y, k: 1.6, spin: still ? .6 : t * 3 });
}

function blueprintRoof(ctx: Canvas, item: ProfileFactory) {
  const arch = factoryArchetype(item);
  poly(ctx, quad(-X, -Y, X, Y, WALL_Z), 'rgba(232,240,248,.92)', '#1b4a7a', 1.2);
  ctx.save();
  ctx.strokeStyle = 'rgba(27,74,122,.35)';
  ctx.lineWidth = .8;
  ctx.setLineDash([3, 3]);
  if (arch === 'assembly') {
    for (let i = -1; i <= 1; i++) strokeGround(ctx, [[i * X * .55, -Y], [i * X * .55, Y]], WALL_Z + 2, .9, 'rgba(27,74,122,.45)');
  } else if (arch === 'conservatory') {
    strokeGround(ctx, [[-X + .2, 0], [X - .2, 0]], WALL_Z + 6, 1, 'rgba(27,74,122,.55)');
  } else {
    poly(ctx, quad(-X * .42, -Y * .42, X * .42, Y * .42, WALL_Z + 8), 'rgba(218,232,245,.92)', '#1b4a7a', 1);
  }
  ctx.restore();
}

const BLUEPRINT_PAINTER: FactorySkinPainter = {
  ground: blueprintGround,
  backWalls: blueprintBackWalls,
  gantry: blueprintGantry,
  belt: blueprintConduit,
  station: blueprintStation,
  unit: blueprintUnit,
  frontWalls: blueprintFrontWalls,
  roof: blueprintRoof,
  plaque: BLUEPRINT_PLAQUE,
};

export function drawBlueprintFactory(g: SkinGeometry, item: ProfileFactory, t: number) {
  paintProfileFactory(g, item, t, BLUEPRINT_PAINTER);
}
