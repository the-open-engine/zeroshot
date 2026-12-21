import { drawIsoWheel, drawOrientedBox, makeCartFrame, type CartFrame } from '../../render-cart';
import { poly } from '../../iso-primitives';
import type { PipelineCourier } from './couriers';

type Canvas = CanvasRenderingContext2D;
type Haul = NonNullable<PipelineCourier['haul']>;
type Point = [number, number];
const dark = '#34231f';
const coat = '#a75a32';
const light = '#cf8051';
const leather = '#4c2e21';
const cream = '#ffdfad';
const tau = Math.PI * 2;

function line(ctx: Canvas, pts: Point[], ink: string, width: number) {
  ctx.beginPath();
  ctx.moveTo(...pts[0]);
  for (let i = 1; i < pts.length; i++) ctx.lineTo(...pts[i]);
  ctx.strokeStyle = ink;
  ctx.lineWidth = width;
  ctx.stroke();
}

function dot(ctx: Canvas, [x, y]: Point, radius: number, fill: string) {
  ctx.beginPath();
  ctx.arc(x, y, radius, 0, tau);
  ctx.fillStyle = fill;
  ctx.fill();
}

function shadow(ctx: Canvas, f: CartFrame, length: number, width: number) {
  ctx.beginPath();
  for (let i = 0; i < 16; i++) ctx.lineTo(...f.pt(length * Math.cos(i * tau / 16), width * Math.sin(i * tau / 16)));
  ctx.fillStyle = 'rgba(47,29,14,.25)';
  ctx.fill();
}

interface Gait {
  f: CartFrame;
  stride: number;
  pace: number;
  rise: number;
}

// Diagonal pairs trot together. A planted hoof moves back in the team's
// frame at road speed, then clears the ground as its knee folds forward.
function leg(ctx: Canvas, g: Gait, side: number, front: number) {
  const { f, stride, pace, rise } = g;
  const phase = (stride + (side === front ? 0 : .5)) % 1;
  const step = phase < .5 ? .5 - phase * 2 : -.5 * Math.cos((phase - .5) * tau);
  const lift = Math.max(0, -Math.sin(phase * tau)) * pace;
  const u = front * .147, v = side * .069;
  const hoof = u + step * .31 * pace;
  const bend = front === 1 ? .085 * lift : -.04 - .028 * lift;
  const hip = f.pt(u, v, 13 + rise);
  const knee = f.pt(u + (hoof - u) * .44 + bend, v, 7 + lift * 2.7);
  const ankle = f.pt(hoof - .01, v, 2.3 + lift * 3.9);
  const toe = f.pt(hoof + .012, v, 1 + lift * 3.9);
  const near = side === f.nearSide;
  line(ctx, [hip, knee], near ? '#834126' : '#5a3224', 3.1);
  line(ctx, [knee, ankle], dark, 1.9);
  line(ctx, [ankle, toe], near ? cream : '#c8a581', 2);
  line(ctx, [toe, [toe[0], toe[1] + .57]], dark, 2.4);
}

function head(ctx: Canvas, { f, rise, stride, pace }: Gait) {
  const nod = Math.sin(stride * 2 * tau + .4) * pace * .85;
  const p = (u: number, v: number, z: number) => f.pt(u, v, z + rise + nod);
  const cheek = p(.254, 0, 22), nose = p(.365, 0, 18);
  for (const v of [-.04, .04]) {
    poly(ctx, [p(.207,v,24), p(.209,v * 1.6,28.5), p(.27,v,24)], dark);
  }
  line(ctx, [cheek, nose], '#783a25', 5);
  dot(ctx, cheek, 3.75, coat);
  dot(ctx, nose, 2.5, '#50342d');
  line(ctx, [p(.28,0,24), p(.36,0,19.7)], cream, 1.55);
  line(ctx, [p(.315,-.052,18.1), p(.33,0,21), p(.315,.052,18.1)], dark, 1.1);
  for (const v of [-.06, .06]) {
    dot(ctx, p(.275,v,22.7), .83, '#201816');
    line(ctx, [p(.107,v * 1.6,12), p(.319,v,18)], leather, .8);
  }
}

function tail(ctx: Canvas, { f, rise, stride, pace }: Gait) {
  const swish = .075 * Math.sin(stride * tau) * pace;
  const root = f.pt(-.19, 0, 16 + rise), tip = f.pt(-.33, swish, 6 + pace * 2);
  line(ctx, [root, f.pt(-.275, 0, 14), f.pt(-.29, swish, 9 + pace), tip], dark, 2.4);
}

function horse(ctx: Canvas, g: Gait) {
  const { f, rise } = g;
  const p = (u: number, z: number) => f.pt(u, 0, z + rise);
  if (f.df < 0) head(ctx, g);
  if (f.df >= 0) tail(ctx, g);
  for (const end of [-1, 1]) leg(ctx, g, -f.nearSide, end);
  line(ctx, [p(-.148,14), p(.126,14)], '#753b26', 10);
  for (const end of [-1, 1]) leg(ctx, g, f.nearSide, end);
  line(ctx, [p(-.14,15), p(.129,15)], coat, 9);
  line(ctx, [p(-.135,18), p(.122,18)], light, 2.1);
  line(ctx, [p(.129,15), p(.223,22)], coat, 6.3);
  line(ctx, [p(.063,19), p(.19,24.3), p(.23,24)], dark, 2.5);
  const s = f.nearSide;
  line(ctx, [f.pt(.13,-s*.094,12+rise), p(.065,19.4), f.pt(.13,s*.094,12+rise)], leather, 2);
  dot(ctx, f.pt(.119,s*.105,13.1+rise), 1.25, '#efbf63');
  if (f.df >= 0) head(ctx, g);
  if (f.df < 0) tail(ctx, g);
}

function wagon(ctx: Canvas, f: CartFrame, spin: number) {
  const wheel = (v: number) => drawIsoWheel(ctx, f, { u: 0, v, z: 5, rU: .11, rZ: 5, spin });
  wheel(-f.nearSide * .192);
  drawOrientedBox(ctx, f, { u0: -.237, u1: .226, v0: -.156, v1: .156, z0: 4.3, z1: 9, colour: '#a87343', flare: .018 });
  drawOrientedBox(ctx, f, { u0: -.241, u1: .23, v0: -.18, v1: .18, z0: 8.3, z1: 9.4, colour: '#d9a366' });
  drawOrientedBox(ctx, f, { u0: -.15, u1: .15, v0: -.125, v1: .125, z0: 9.4, z1: 15, colour: '#cd8942' });
  drawOrientedBox(ctx, f, { u0: -.155, u1: .155, v0: -.13, v1: .13, z0: 15, z1: 17, colour: '#ffbb43' });
  for (const v of [-.09, .09]) line(ctx, [f.pt(-.15,v,17), f.pt(.15,v,17)], '#916034', 1.2);
  wheel(f.nearSide * .192);
}

export function drawHorseCart(ctx: Canvas, cart: PipelineCourier, haul: Haul) {
  const f = makeCartFrame(cart.x, cart.y, cart.dx, cart.dy);
  const team = makeCartFrame(haul.x, haul.y, haul.dx, haul.dy);
  const { pace, distance } = haul;
  const stride = distance / .62;
  const rise = .86 * pace * Math.sin(stride * tau) ** 2;
  ctx.save();
  ctx.lineCap = ctx.lineJoin = 'round';
  shadow(ctx, f, .29, .222);
  shadow(ctx, team, .31, .135);
  const shaft = (s: number) => line(ctx, [f.pt(.17,s * .14,6), team.pt(.12,s * .11,12 + rise)], '#674224', 1.45);
  if (f.df > 0) wagon(ctx, f, -distance / .11);
  shaft(-team.nearSide);
  horse(ctx, { f: team, pace, rise, stride });
  shaft(team.nearSide);
  if (f.df <= 0) wagon(ctx, f, -distance / .11);
  ctx.restore();
}
