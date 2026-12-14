/** World (Illuminated Atlas) open-air foundry: masonry plinth, brick north arcade, stone piers, raised gantry, chimney and gates. */
import { P, box, poly } from '../../iso-primitives';
import { drawDoorway, drawWallWindows } from '../../iso-facades';
import { shade } from '../../math';
import { drawSmoke } from '../../render-town-walls';
import { AOE_TOKENS } from '../../skins/world';
import type { CanvasTokens } from '../../skin-types';
import type { Canvas, CompoundState } from './floor-common';
import { backShell, bayCurbs, gantrySpan, quad } from './paint-kit';
import type { ProfileFactory } from './model';
import { DOCK } from './output';
import { GANTRY_Z, HALF_X as X, HALF_Y as Y, WALL_Z, YARD_Z } from './zoom';

export interface WorldPaint {
  ctx: Canvas;
  scale: number;
  wall: string;
  floor: string;
  floorSeam: string;
}

export function worldPaint(ctx: Canvas, scale: number, tokens?: Readonly<CanvasTokens>): WorldPaint {
  const c = tokens ?? AOE_TOKENS.canvas;
  return { ctx, scale, wall: c.wall, floor: c.floor, floorSeam: c.floorSeam };
}

const BRICK = '#b07a5c', STONE = '#c4b8a1', PLINTH = '#b1a695', FRAME = '#e9d8af';

/** Flagstone seams running across the courtyard, plus one stone curb between neighbouring stage bays. */
export function worldGround({ ctx, floor, floorSeam }: WorldPaint, item: ProfileFactory) {
  box(ctx, { x: 0, y: 0, rx: X, ry: Y, tall: YARD_Z, colour: PLINTH, shadow: false });
  poly(ctx, quad(-X, -Y, X, Y, YARD_Z), floor);
  const { top, bottom } = item.courtyard;
  ctx.save();
  ctx.strokeStyle = floorSeam;
  ctx.globalAlpha *= .55;
  ctx.lineWidth = .7;
  ctx.beginPath();
  for (let y = top + .3; y < bottom; y += .3) {
    const [a, b] = [P(-X + .1, y, YARD_Z), P(X - .1, y, YARD_Z)];
    ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
  }
  ctx.stroke();
  ctx.restore();
  for (const x of bayCurbs(item)) {
    box(ctx, { x, y: (top + bottom) / 2, z: YARD_Z, rx: .025, ry: (bottom - top) / 2, tall: 1.4, colour: STONE, shadow: false });
  }
}

function pier(ctx: Canvas, x: number, y: number, tall: number) {
  box(ctx, { x, y, z: YARD_Z, rx: .11, ry: .11, tall, colour: STONE, shadow: false });
  box(ctx, { x, y, z: YARD_Z + tall, rx: .14, ry: .14, tall: 2, colour: shade(STONE, 8), shadow: false });
}

/** The brick arcade along the north wall and the lower west wall with its arched intake gate. */
export function worldBackWalls({ ctx, scale, wall }: WorldPaint, item: ProfileFactory, state: CompoundState) {
  const tall = backShell(ctx, { north: BRICK, west: shade(wall, 4), westHeight: .62 });
  const glow = state.active ? '#ffd98a' : '#5f6f6a';
  drawWallWindows(ctx, { a: [-X + .1, -Y + .1], b: [X - .1, -Y + .1], z0: GANTRY_Z + 3, z1: WALL_Z - 3, count: 7, fill: glow, frame: FRAME, arched: true, lit: state.active }, scale);
  const gate = (item.courtyard.top + item.courtyard.bottom) / 2;
  drawDoorway(ctx, { a: [-X + .1, Y], b: [-X + .1, -Y], z0: YARD_Z, height: tall * .5, fill: '#3f3a31', u: (Y - gate) / (2 * Y), width: .14 }, scale);
  pier(ctx, -X + .05, -Y + .05, tall + 1);
  pier(ctx, X - .05, -Y + .05, tall + 1);
  pier(ctx, -X + .05, Y - .05, tall * .62 + 1);
}

/** A raised stone gallery for the graph, with the brick chimney rising from its east end. */
export function worldGantry({ ctx, floorSeam }: WorldPaint, item: ProfileFactory, state: CompoundState) {
  const { front, deck } = gantrySpan(item);
  box(ctx, { ...deck, colour: '#cbbfa6' });
  ctx.save();
  ctx.strokeStyle = floorSeam;
  ctx.lineWidth = .7;
  ctx.globalAlpha *= .6;
  const [a, b] = [P(-X + .14, front, YARD_Z + 3), P(X - .14, front, YARD_Z + 3)];
  ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
  ctx.restore();
  const stack = { x: X - .3, y: -Y + .28, rx: .15, ry: .15 };
  box(ctx, { ...stack, z: GANTRY_Z, tall: 34, colour: '#a86448' });
  box(ctx, { ...stack, z: GANTRY_Z + 34, rx: .19, ry: .19, tall: 3, colour: '#755342' });
  if (state.smoke) drawSmoke(ctx, P(stack.x, stack.y, GANTRY_Z + 38), state.t, 0, state.still);
}

/** Low sills keep the south and east sides open; the east output gate frames the dock. */
export function worldFrontWalls({ ctx, wall }: WorldPaint) {
  const sill = { z: YARD_Z, tall: 2.6, colour: shade(wall, 6), shadow: false as const };
  box(ctx, { ...sill, x: 0, y: Y - .04, rx: X, ry: .04 });
  const gy = DOCK.y, gap = .3;
  box(ctx, { ...sill, x: X - .04, y: (-Y + gy - gap) / 2, rx: .04, ry: (gy - gap + Y) / 2 });
  box(ctx, { ...sill, x: X - .04, y: (gy + gap + Y) / 2, rx: .04, ry: (Y - gy - gap) / 2 });
  for (const dy of [-gap, gap]) pier(ctx, X - .04, gy + dy, 15);
  const [l, r] = [P(X - .04, gy - gap, YARD_Z + 17), P(X - .04, gy + gap, YARD_Z + 17)];
  ctx.save();
  ctx.strokeStyle = shade(STONE, -18);
  ctx.lineWidth = 2.4;
  ctx.beginPath();
  ctx.moveTo(l[0], l[1]);
  ctx.quadraticCurveTo((l[0] + r[0]) / 2, (l[1] + r[1]) / 2 - 7, r[0], r[1]);
  ctx.stroke();
  ctx.restore();
  pier(ctx, X - .05, Y - .05, 6);
}
