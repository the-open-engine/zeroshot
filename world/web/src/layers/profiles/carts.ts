/** World (Illuminated Atlas) run units: handcrafted foundry carts whose body, canopy and cue tell the run's state without text. */
import { P, box } from '../../iso-primitives';
import { radialGlow } from '../../lighting/index';
import { strSeed } from '../../math';
import type { RunStatus, WagonUnit } from './units';

type Canvas = CanvasRenderingContext2D;

const BODY: Record<RunStatus, string> = { healthy: '#9a7650', repairing: '#c98a34', awaiting: '#9a7650', stalled: '#8e3a33' };
const CANOPY: Record<RunStatus, string> = { healthy: '#76ad9b', repairing: '#f2bd62', awaiting: '#83b5a0', stalled: '#5e403a' };

function wheels(ctx: Canvas) {
  ctx.fillStyle = '#3d3226';
  for (const x of [-.12, .12]) {
    const [wx, wy] = P(x, .15, 1.8);
    ctx.beginPath(); ctx.ellipse(wx, wy, 1.9, 2.2, 0, 0, Math.PI * 2); ctx.fill();
  }
}

/** A tall swallowtail pennant on a finialed pole: the run is waiting for you. */
function pennant(ctx: Canvas, t: number, seed: number) {
  const [x, foot] = P(.12, -.1, 9);
  const top = foot - 19;
  const flutter = t ? Math.sin(t * 5 + seed) * 1.5 : 0;
  ctx.strokeStyle = '#4a3a28';
  ctx.lineWidth = 1.1;
  ctx.beginPath(); ctx.moveTo(x, foot); ctx.lineTo(x, top); ctx.stroke();
  ctx.fillStyle = '#f3d46b';
  ctx.beginPath(); ctx.arc(x, top - 1, 1.3, 0, Math.PI * 2); ctx.fill();
  ctx.beginPath();
  ctx.moveTo(x, top + .5);
  ctx.lineTo(x + 11, top + 1.5 + flutter);
  ctx.lineTo(x + 7.5, top + 4 + flutter * .6);
  ctx.lineTo(x + 11, top + 6.5 + flutter);
  ctx.lineTo(x, top + 7.5);
  ctx.closePath();
  ctx.fillStyle = '#e7b416';
  ctx.fill();
}

function sparks(ctx: Canvas, t: number, seed: number) {
  const [x, y] = P(0, 0, 13);
  radialGlow(ctx, { x, y, rx: 9, ry: 5, color: '#ffb347', alpha: .35 });
  ctx.fillStyle = '#ffd27a';
  for (let k = 0; k < 4; k++) {
    const age = t ? (t * 1.3 + k / 4 + seed) % 1 : (k + .5) / 4;
    ctx.globalAlpha = 1 - age;
    ctx.fillRect(x + Math.sin(k * 2.3 + seed) * 5 * age - .6, y - age * 9 - .6, 1.3, 1.3);
  }
  ctx.globalAlpha = 1;
}

function darkSmoke(ctx: Canvas, t: number, seed: number) {
  const [x, y] = P(0, 0, 13);
  for (let k = 0; k < 3; k++) {
    const age = t ? (t * .35 + k / 3 + seed) % 1 : k / 3;
    ctx.fillStyle = `rgba(52,44,40,${(.5 * (1 - age)).toFixed(2)})`;
    ctx.beginPath(); ctx.arc(x + Math.sin(age * 5 + k) * 3, y - age * 18, 2.4 + age * 4, 0, Math.PI * 2); ctx.fill();
  }
}

/** Sparks for repair, dark smoke for a stall, a pennant for input; nothing while healthy. */
function statusCue(ctx: Canvas, unit: WagonUnit, time: number) {
  const seed = (strSeed(unit.run.run) % 100) / 100;
  ctx.save();
  if (unit.status === 'repairing') sparks(ctx, time, seed);
  else if (unit.status === 'stalled') darkSmoke(ctx, time, seed);
  else if (unit.status === 'awaiting') pennant(ctx, time, seed * 7);
  ctx.restore();
}

export function worldCart(ctx: Canvas, unit: WagonUnit, t: number, still: boolean) {
  const time = still ? 0 : t;
  wheels(ctx);
  box(ctx, { x: 0, y: 0, z: 1.5, rx: .19, ry: .15, tall: 5, colour: BODY[unit.status], shadow: false });
  box(ctx, { x: -.02, y: .01, z: 6.5, rx: .15, ry: .12, tall: 3.2, colour: CANOPY[unit.status], shadow: false });
  statusCue(ctx, unit, time);
}

/** Field Wagon size in tiles: a foundry cart grown to stand on open ground. */
const BED = { rx: .4, ry: .23, z: 5, tall: 5.5 };
const WHEEL = { r: .11, z: 4.6, spokes: 3 };

/** A spoked wheel standing on its rim, turning along the wagon's length (x). */
function fieldWheel(ctx: Canvas, x: number, y: number) {
  const at = (a: number, k = 1) => P(x + Math.cos(a) * WHEEL.r * k, y, WHEEL.z + Math.sin(a) * WHEEL.z * k);
  ctx.beginPath();
  for (let i = 0; i <= 16; i++) ctx.lineTo(...at(i / 16 * Math.PI * 2));
  ctx.fillStyle = '#6b5238';
  ctx.fill();
  ctx.strokeStyle = '#33281d';
  ctx.lineWidth = 1.5;
  ctx.stroke();
  ctx.beginPath();
  for (let i = 0; i < WHEEL.spokes; i++) {
    const a = i / WHEEL.spokes * Math.PI;
    ctx.moveTo(...at(a, .8)); ctx.lineTo(...at(a + Math.PI, .8));
  }
  ctx.lineWidth = .8;
  ctx.stroke();
}

/** A canvas cover over hoops: a half tube along the bed, its near end open to show the hoop. */
function fieldCanopy(ctx: Canvas, colour: string) {
  const base = BED.z + BED.tall, rise = 11, half = BED.rx - .05, ry = BED.ry - .02;
  const arc = (x: number) => Array.from({ length: 13 }, (_, i) => {
    const a = i / 12 * Math.PI;
    return P(x, Math.cos(a) * ry, base + Math.sin(a) * rise);
  });
  const back = arc(-half), front = arc(half);
  ctx.beginPath();
  [...back, ...front.reverse()].forEach(([x, y], i) => i ? ctx.lineTo(x, y) : ctx.moveTo(x, y));
  ctx.closePath();
  ctx.fillStyle = colour;
  ctx.fill();
  ctx.strokeStyle = 'rgba(40,32,24,.55)';
  ctx.lineWidth = .9;
  ctx.stroke();
  for (const x of [-half / 3, half / 3]) {
    ctx.beginPath();
    arc(x).forEach(([u, v], i) => i ? ctx.lineTo(u, v) : ctx.moveTo(u, v));
    ctx.strokeStyle = 'rgba(40,32,24,.32)';
    ctx.stroke();
  }
  ctx.beginPath();
  arc(half).forEach(([u, v], i) => i ? ctx.lineTo(u, v) : ctx.moveTo(u, v));
  ctx.fillStyle = 'rgba(40,32,24,.38)';
  ctx.fill();
  ctx.strokeStyle = '#4a3a28';
  ctx.lineWidth = 1.2;
  ctx.stroke();
}

/** A run with no configured foundry, parked as a covered Field Wagon on trampled ground. Body,
 * canopy and cue share the foundry cart palette, so the two read as the same kind of thing. */
export function worldFieldWagon(ctx: Canvas, unit: WagonUnit, t: number, still: boolean) {
  const time = still ? 0 : t;
  const [px, py] = P(0, 0);
  ctx.fillStyle = 'rgba(126,100,66,.22)';
  ctx.beginPath(); ctx.ellipse(px, py, 34, 17, 0, 0, Math.PI * 2); ctx.fill();
  ctx.strokeStyle = 'rgba(92,70,44,.28)';
  ctx.lineWidth = 1.4;
  for (const y of [-BED.ry, BED.ry]) {
    ctx.beginPath(); ctx.moveTo(...P(-1.05, y)); ctx.lineTo(...P(-BED.rx, y)); ctx.stroke();
  }
  for (const x of [-BED.rx + .1, BED.rx - .1]) fieldWheel(ctx, x, -BED.ry);
  box(ctx, { x: 0, y: 0, z: BED.z, rx: BED.rx, ry: BED.ry, tall: BED.tall, colour: BODY[unit.status], shadow: 14 });
  ctx.strokeStyle = 'rgba(40,30,20,.35)';
  ctx.lineWidth = .8;
  ctx.beginPath(); ctx.moveTo(...P(-BED.rx, BED.ry, BED.z + 2.7)); ctx.lineTo(...P(BED.rx, BED.ry, BED.z + 2.7)); ctx.stroke();
  ctx.strokeStyle = '#4a3a28';
  ctx.lineWidth = 1.3;
  ctx.beginPath(); ctx.moveTo(...P(BED.rx, 0, BED.z + 1)); ctx.lineTo(...P(BED.rx + .38, 0, 1.5)); ctx.stroke();
  for (const x of [-BED.rx + .1, BED.rx - .1]) fieldWheel(ctx, x, BED.ry);
  fieldCanopy(ctx, CANOPY[unit.status]);
  ctx.save();
  ctx.translate(0, -BED.z - 2);
  ctx.scale(1.6, 1.6);
  statusCue(ctx, unit, time);
  ctx.restore();
}
