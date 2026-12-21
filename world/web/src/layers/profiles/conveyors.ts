/** World gantry conveyors: roller belts laid on the ground plane of the raised deck. */
import { box } from '../../iso-primitives';
import type { ProfileFactory } from './model';
import type { Belt } from './routes';

type Canvas = CanvasRenderingContext2D;
type Point = [number, number];

function toward(a: Point, b: Point, radius: number): Point {
  const dx = b[0] - a[0], dy = b[1] - a[1];
  const t = Math.min(.46, radius / (Math.hypot(dx, dy) || 1));
  return [a[0] + dx * t, a[1] + dy * t];
}

// Work in tile units on the ground plane, so a belt along x and one along y
// share one physical gauge after isometric foreshortening.
function trace(ctx: Canvas, belt: Belt) {
  const points = belt.points;
  ctx.moveTo(...points[0]);
  for (let i = 1; i + 1 < points.length; i++) {
    const p = points[i];
    ctx.lineTo(...toward(p, points[i - 1], .12));
    ctx.quadraticCurveTo(...p, ...toward(p, points[i + 1], .12));
  }
  ctx.lineTo(...points.at(-1)!);
}

function groundPlane(ctx: Canvas, lift: number) {
  ctx.translate(0, -lift);
  ctx.transform(32, 16, -32, 16, 0, 0);
}

function band(ctx: Canvas, width: number, colour: string) {
  ctx.strokeStyle = colour;
  ctx.lineWidth = width;
  ctx.stroke();
}

// Keep idle rollers low contrast so the moving crate is easy to follow.
const idle = { edge: '#6f7c74', rim: '#617572', bed: '#76847e', rollers: '#adbab1' };
const working = { edge: '#364946', rim: '#37877b', bed: '#394948', rollers: '#80c5ad' };
const returning = { ...working, rim: '#c47738', rollers: '#ffc887' };

function tracks(ctx: Canvas, belts: Belt[], size: number, t: number) {
  if (!belts.length) return;
  const { active, loop } = belts[0];
  const w = (loop ? .13 : .18) * size;
  const paint = loop ? returning : active ? working : idle;
  ctx.save();
  groundPlane(ctx, 0);
  ctx.beginPath();
  for (const belt of belts) trace(ctx, belt);
  band(ctx, w + .04, '#463d2b24');
  band(ctx, w, paint.edge);
  ctx.restore();
  ctx.save();
  groundPlane(ctx, 3 * size);
  ctx.beginPath();
  for (const belt of belts) trace(ctx, belt);
  band(ctx, w, paint.rim);
  band(ctx, w * .81, '#c1cbc2');
  band(ctx, w * .66, paint.bed);
  ctx.lineCap = 'butt';
  ctx.setLineDash([.036 * size, .021 * size]);
  ctx.lineDashOffset = active ? -t * .18 * size : 0;
  band(ctx, w * .6, paint.rollers);
  ctx.restore();
}

const GROUPS: ((belt: Belt) => boolean)[] = [b => !b.loop && !b.active, b => !b.loop && b.active, b => b.loop && b.active];

export function conveyors(ctx: Canvas, item: ProfileFactory, t: number, lit: (belt: Belt) => boolean) {
  const { size } = item;
  for (const pick of GROUPS) {
    const belts = item.belts.filter(pick);
    ctx.save();
    ctx.globalAlpha *= .3;
    tracks(ctx, belts.filter(b => !lit(b)), size, t);
    ctx.restore();
    tracks(ctx, belts.filter(lit), size, t);
  }
  for (const node of item.stations) {
    const colour = node.runs.length ? '#4b9687' : '#a4afa5';
    box(ctx, { x: node.x, y: node.y, rx: .17 * size, ry: .17 * size, tall: 1.5, colour, shadow: false });
  }
}
