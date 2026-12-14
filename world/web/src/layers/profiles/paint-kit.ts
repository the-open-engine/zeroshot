/** Leaf drawing helpers shared by the three profile compound skins: projected strokes, belt cues, yard grid and shell spans. */
import { sampleRoad } from '../../ground-route';
import { P, box, poly } from '../../iso-primitives';
import { strSeed } from '../../math';
import type { ProfileFactory } from './model';
import type { Belt } from './routes';
import { HALF_X, HALF_Y, GANTRY_Z, WALL_Z, YARD_Z } from './zoom';

type Canvas = CanvasRenderingContext2D;

/** Stroke projected screen-space points. */
export function strokePath(ctx: Canvas, points: number[][], z: number, width: number, color: string) {
  ctx.beginPath();
  points.forEach(([x, y], i) => i ? ctx.lineTo(x, y - z) : ctx.moveTo(x, y - z));
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.stroke();
}

/** Stroke local tile points on the ground plane at height z. */
export function strokeGround(ctx: Canvas, points: number[][], z: number, width: number, color: string) {
  strokePath(ctx, points.map(([x, y]) => P(x, y, z)), 0, width, color);
}

export function drawBeltChevron(ctx: Canvas, belt: Belt, width: number, color: string) {
  const pts = belt.points.map(([x, y]) => P(x, y));
  let best = 1, length = 0;
  for (let j = 1; j < pts.length; j++) {
    const d = Math.hypot(pts[j][0] - pts[j - 1][0], pts[j][1] - pts[j - 1][1]);
    if (d > length) { best = j; length = d; }
  }
  if (length < 2 * width) return;
  const [x, y] = pts[best - 1], [u, v] = pts[best];
  ctx.save();
  ctx.translate((x + u) / 2, (y + v) / 2 - 1.5);
  ctx.rotate(Math.atan2(v - y, u - x));
  ctx.scale(width * .25, width * .25);
  strokePath(ctx, [[-.5, -1], [.6, 0], [-.5, 1]], 0, .65, color);
  ctx.restore();
}

/** Projected position of an animated packet gliding along an active belt, or null when idle/still. */
export function beltPacketPosition(belt: Belt, t: number, speed: number): [number, number] | null {
  if (!belt.active || t <= 0 || !belt.points.length) return null;
  const seed = (strSeed(belt.from + ':' + belt.to) % 100) / 100;
  const u = (((t * speed + seed) % 1) + 1) % 1;
  const pt = sampleRoad(belt.points, u);
  return P(pt.x, pt.y);
}

/** Seams across the courtyard: one curb between neighbouring stage bays. */
export function bayCurbs(item: ProfileFactory) {
  return item.columns.slice(1).map(x => x - item.step / 2);
}

export function quad(x0: number, y0: number, x1: number, y1: number, z: number) {
  return [P(x0, y0, z), P(x1, y0, z), P(x1, y1, z), P(x0, y1, z)];
}

/** Ground grid across the whole footprint at height z. */
function drawYardGrid(ctx: Canvas, z: number, color: string, step = .41) {
  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = .75;
  ctx.beginPath();
  for (let x = -HALF_X + step; x < HALF_X - .05; x += step) {
    const [a, b] = [P(x, -HALF_Y, z), P(x, HALF_Y, z)];
    ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
  }
  for (let y = -HALF_Y + step; y < HALF_Y - .05; y += step) {
    const [a, b] = [P(-HALF_X, y, z), P(HALF_X, y, z)];
    ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
  }
  ctx.stroke();
  ctx.restore();
}

/** Pave the whole footprint with a grid, and return each stage bay as [x0, y0, x1, y1] in local tiles. */
export function paveYard(ctx: Canvas, item: ProfileFactory, paint: { floor: string; grid: string; edge?: string }) {
  poly(ctx, quad(-HALF_X, -HALF_Y, HALF_X, HALF_Y, YARD_Z), paint.floor, paint.edge ?? null, 1.1);
  drawYardGrid(ctx, YARD_Z, paint.grid);
  return stageBays(item);
}

function stageBays(item: ProfileFactory) {
  const { top, bottom } = item.courtyard;
  const half = item.step / 2 - .06;
  return item.columns.map(x => [x - half, top, x + half, bottom]);
}

/** The raised gantry deck spans from just inside the north wall to the courtyard's edge. */
export function gantrySpan(item: ProfileFactory) {
  const front = item.courtyard.top - .1;
  const ry = (front + HALF_Y - .12) / 2;
  return { front, deck: { x: 0, y: -HALF_Y + .12 + ry, z: YARD_Z, rx: HALF_X - .14, ry, tall: GANTRY_Z - YARD_Z, shadow: false as const } };
}

/** The full-height north wall and the lower west wall behind the courtyard. */
export function backShell(ctx: Canvas, colours: { north: string; west: string; westHeight: number }) {
  const tall = WALL_Z - YARD_Z;
  box(ctx, { x: 0, y: -HALF_Y + .05, z: YARD_Z, rx: HALF_X, ry: .05, tall, colour: colours.north, shadow: false });
  box(ctx, { x: -HALF_X + .05, y: 0, z: YARD_Z, rx: .05, ry: HALF_Y, tall: tall * colours.westHeight, colour: colours.west, shadow: false });
  return tall;
}
