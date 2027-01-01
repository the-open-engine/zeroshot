/** World (Illuminated Atlas) open-air foundry: masonry plinth, brick north arcade, stone piers, raised gantry, chimney and gates. */
import { P, box, poly } from '../../iso-primitives';
import { drawDoorway, drawWallWindows } from '../../iso-facades';
import { shade } from '../../math';
import { drawSmoke } from '../../render-town-walls';
import { AOE_TOKENS } from '../../skins/world';
import type { CanvasTokens } from '../../skin-types';
import { factoryArchetype } from './central';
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

/** Archetype-specific interior materials so every factory looks distinct inside as well as from its closed roof. */
function interiorPalette(p: WorldPaint, item: ProfileFactory) {
  const arch = factoryArchetype(item);
  if (arch === 'conservatory') {
    return {
      arch, plinth: '#cfc8b8', floor: '#d9e4de', seam: '#96b1a8', curb: '#b8c8c0',
      north: '#d5cebc', west: '#c9c1af', deck: '#cddad3', frame: '#e6f0ec',
      activeWin: '#dcf7ee', idleWin: '#7eaeb0', arched: true,
    };
  }
  if (arch === 'sorting') {
    return {
      arch, plinth: '#b59d7e', floor: '#dec39a', seam: '#a88154', curb: '#b99b73',
      north: '#be8557', west: '#ae784d', deck: '#ceb086', frame: '#6e472b',
      activeWin: '#ffe08f', idleWin: '#5c5247', arched: false,
    };
  }
  return {
    arch, plinth: PLINTH, floor: p.floor, seam: p.floorSeam, curb: STONE,
    north: BRICK, west: shade(p.wall, 4), deck: '#cbbfa6', frame: FRAME,
    activeWin: '#ffd98a', idleWin: '#5f6f6a', arched: true,
  };
}

/** Flagstone / gallery tile / oak plank floor tailored to each factory archetype. */
export function worldGround(p: WorldPaint, item: ProfileFactory) {
  const { ctx } = p;
  const pal = interiorPalette(p, item);
  box(ctx, { x: 0, y: 0, rx: X, ry: Y, tall: YARD_Z, colour: pal.plinth, shadow: false });
  poly(ctx, quad(-X, -Y, X, Y, YARD_Z), pal.floor);
  const { top, bottom } = item.courtyard;
  ctx.save();
  ctx.strokeStyle = pal.seam;
  ctx.globalAlpha *= pal.arch === 'sorting' ? .48 : .55;
  ctx.lineWidth = .7;
  ctx.beginPath();
  const yStep = pal.arch === 'sorting' ? .22 : .3;
  for (let y = top + yStep; y < bottom; y += yStep) {
    const [a, b] = [P(-X + .1, y, YARD_Z), P(X - .1, y, YARD_Z)];
    ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
  }
  if (pal.arch === 'conservatory') {
    for (let x = -X + .42; x < X - .1; x += .42) {
      const [a, b] = [P(x, top, YARD_Z), P(x, bottom, YARD_Z)];
      ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
    }
  }
  ctx.stroke();
  ctx.restore();
  for (const x of bayCurbs(item)) {
    box(ctx, { x, y: (top + bottom) / 2, z: YARD_Z, rx: .025, ry: (bottom - top) / 2, tall: 1.4, colour: pal.curb, shadow: false });
  }
}

function pier(ctx: Canvas, x: number, y: number, tall: number, colour = STONE) {
  box(ctx, { x, y, z: YARD_Z, rx: .11, ry: .11, tall, colour, shadow: false });
  box(ctx, { x, y, z: YARD_Z + tall, rx: .14, ry: .14, tall: 2, colour: shade(colour, 8), shadow: false });
}

/** North arcade and lower west wall with archetype-matched stone/brick, beam trim, and windows. */
export function worldBackWalls(p: WorldPaint, item: ProfileFactory, state: CompoundState) {
  const { ctx, scale } = p;
  const pal = interiorPalette(p, item);
  const tall = backShell(ctx, { north: pal.north, west: pal.west, westHeight: .62 });
  if (pal.arch === 'sorting') {
    // Timber cornice beam running along the sandstone north wall
    box(ctx, { x: 0, y: -Y + .05, z: WALL_Z - 1.5, rx: X, ry: .07, tall: 2.2, colour: '#6e472b', shadow: false });
  } else if (pal.arch === 'conservatory') {
    // Pale stone coping sill along the glass conservatory wall
    box(ctx, { x: 0, y: -Y + .05, z: WALL_Z - 1.2, rx: X, ry: .06, tall: 1.6, colour: '#e9e4d7', shadow: false });
  }
  const glow = state.active ? pal.activeWin : pal.idleWin;
  drawWallWindows(ctx, { a: [-X + .1, -Y + .1], b: [X - .1, -Y + .1], z0: GANTRY_Z + 3, z1: WALL_Z - 3, count: 7, fill: glow, frame: pal.frame, arched: pal.arched, lit: state.active }, scale);
  const gate = (item.courtyard.top + item.courtyard.bottom) / 2;
  drawDoorway(ctx, { a: [-X + .1, Y], b: [-X + .1, -Y], z0: YARD_Z, height: tall * .5, fill: '#3f3a31', u: (Y - gate) / (2 * Y), width: .14 }, scale);
  pier(ctx, -X + .05, -Y + .05, tall + 1, pal.curb);
  pier(ctx, X - .05, -Y + .05, tall + 1, pal.curb);
  pier(ctx, -X + .05, Y - .05, tall * .62 + 1, pal.curb);
}

/** Raised gantry deck + archetype landmark on the east corner:
 * assembly = brick smokestack, conservatory = glass intake lantern, sorting/meta = clock & signal tower. */
export function worldGantry(p: WorldPaint, item: ProfileFactory, state: CompoundState) {
  const { ctx } = p;
  const pal = interiorPalette(p, item);
  const { front, deck } = gantrySpan(item);
  box(ctx, { ...deck, colour: pal.deck });
  ctx.save();
  ctx.strokeStyle = pal.seam;
  ctx.lineWidth = .7;
  ctx.globalAlpha *= .6;
  const [a, b] = [P(-X + .14, front, YARD_Z + 3), P(X - .14, front, YARD_Z + 3)];
  ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
  ctx.restore();

  const lx = X - .3, ly = -Y + .28;
  if (pal.arch === 'conservatory') {
    // Glass lantern turret instead of a smokestack
    box(ctx, { x: lx, y: ly, z: GANTRY_Z, rx: .18, ry: .18, tall: 12, colour: '#d3ccba', shadow: false });
    box(ctx, { x: lx, y: ly, z: GANTRY_Z + 12, rx: .16, ry: .16, tall: 11, colour: state.active ? '#c4f0e4' : '#7fb4b0', shadow: false });
    const apex = P(lx, ly, GANTRY_Z + 31);
    poly(ctx, [P(lx - .18, ly + .18, GANTRY_Z + 23), P(lx + .18, ly + .18, GANTRY_Z + 23), apex], '#5e9691', '#355c5a', .8);
    poly(ctx, [P(lx + .18, ly - .18, GANTRY_Z + 23), P(lx + .18, ly + .18, GANTRY_Z + 23), apex], '#427370', '#2b4d4b', .8);
    return;
  }
  if (pal.arch === 'sorting') {
    // Sandstone & timber clock/signal tower instead of a smokestack (ideal for Coach -> Referee / Issue triage!)
    box(ctx, { x: lx, y: ly, z: GANTRY_Z, rx: .2, ry: .2, tall: 22, colour: '#c99362', shadow: false });
    box(ctx, { x: lx, y: ly, z: GANTRY_Z + 22, rx: .24, ry: .24, tall: 2.5, colour: '#6e472b', shadow: false });
    const apex = P(lx, ly, GANTRY_Z + 36);
    poly(ctx, [P(lx - .24, ly + .24, GANTRY_Z + 24.5), P(lx + .24, ly + .24, GANTRY_Z + 24.5), apex], '#b85c3a', '#6d311d', .8);
    poly(ctx, [P(lx + .24, ly - .24, GANTRY_Z + 24.5), P(lx + .24, ly + .24, GANTRY_Z + 24.5), apex], '#8d3f26', '#592414', .8);
    // Brass finial + small cream clock face
    ctx.save();
    ctx.strokeStyle = '#5c4330'; ctx.lineWidth = 1.3;
    ctx.beginPath(); ctx.moveTo(apex[0], apex[1]); ctx.lineTo(apex[0], apex[1] - 7); ctx.stroke();
    const [fx, fy] = P(lx, ly + .21, GANTRY_Z + 16);
    ctx.fillStyle = '#f8f0d8'; ctx.strokeStyle = '#6e472b'; ctx.lineWidth = 1;
    ctx.beginPath(); ctx.arc(fx, fy, 3.6, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
    ctx.beginPath(); ctx.moveTo(fx, fy - 2.2); ctx.lineTo(fx, fy); ctx.lineTo(fx + 1.8, fy + 1); ctx.stroke();
    ctx.restore();
    return;
  }
  const stack = { x: lx, y: ly, rx: .15, ry: .15 };
  box(ctx, { ...stack, z: GANTRY_Z, tall: 34, colour: '#a86448' });
  box(ctx, { ...stack, z: GANTRY_Z + 34, rx: .19, ry: .19, tall: 3, colour: '#755342' });
  if (state.smoke) drawSmoke(ctx, P(stack.x, stack.y, GANTRY_Z + 38), state.t, 0, state.still);
}

/** Low sills keep the south and east sides open; the east output gate frames the dock. */
export function worldFrontWalls(p: WorldPaint, item: ProfileFactory) {
  const { ctx } = p;
  const pal = interiorPalette(p, item);
  const sill = { z: YARD_Z, tall: 2.6, colour: shade(pal.west, 6), shadow: false as const };
  box(ctx, { ...sill, x: 0, y: Y - .04, rx: X, ry: .04 });
  const gy = DOCK.y, gap = .3;
  box(ctx, { ...sill, x: X - .04, y: (-Y + gy - gap) / 2, rx: .04, ry: (gy - gap + Y) / 2 });
  box(ctx, { ...sill, x: X - .04, y: (gy + gap + Y) / 2, rx: .04, ry: (Y - gy - gap) / 2 });
  for (const dy of [-gap, gap]) pier(ctx, X - .04, gy + dy, 15, pal.curb);
  const [l, r] = [P(X - .04, gy - gap, YARD_Z + 17), P(X - .04, gy + gap, YARD_Z + 17)];
  ctx.save();
  ctx.strokeStyle = shade(pal.curb, -18);
  ctx.lineWidth = 2.4;
  ctx.beginPath();
  ctx.moveTo(l[0], l[1]);
  ctx.quadraticCurveTo((l[0] + r[0]) / 2, (l[1] + r[1]) / 2 - 7, r[0], r[1]);
  ctx.stroke();
  ctx.restore();
  pier(ctx, X - .05, Y - .05, 6, pal.curb);
}

/** Closed full-height enclosure walls + distinct architectural roof for quiet idle hosted factories. */
export function worldRoof({ ctx, scale }: WorldPaint, item: ProfileFactory) {
  const arch = factoryArchetype(item);
  const tall = WALL_Z - YARD_Z;
  const wallCol = arch === 'conservatory' ? '#cfc4af' : arch === 'sorting' ? '#be835a' : BRICK;
  const winCol = arch === 'conservatory' ? '#7eb0ad' : '#53625e';
  const roofBase = WALL_Z + 1;

  // Close south and east walls neatly to form a complete enclosed building when idle.
  box(ctx, { x: 0, y: Y - .05, z: YARD_Z, rx: X, ry: .05, tall, colour: shade(wallCol, -4), shadow: false });
  box(ctx, { x: X - .05, y: 0, z: YARD_Z, rx: .05, ry: Y, tall, colour: shade(wallCol, -12), shadow: false });
  drawWallWindows(ctx, { a: [-X + .14, Y - .02], b: [X - .14, Y - .02], z0: GANTRY_Z + 2, z1: WALL_Z - 4, count: 6, fill: winCol, frame: FRAME, arched: arch !== 'sorting', lit: false }, scale);
  drawWallWindows(ctx, { a: [X - .02, -Y + .14], b: [X - .02, Y - .14], z0: GANTRY_Z + 2, z1: WALL_Z - 4, count: 4, fill: winCol, frame: FRAME, arched: arch !== 'sorting', lit: false }, scale);
  pier(ctx, X - .05, Y - .05, tall + 1);
  // Parapet cornice ring
  box(ctx, { x: 0, y: 0, z: WALL_Z - 1, rx: X + .06, ry: Y + .06, tall: 2.5, colour: STONE, shadow: false });

  if (arch === 'conservatory') {
    // Vaulted sea-glass intake conservatory roof with iron ribs
    const ribs = 6;
    const rx = X - .12, ry = Y - .12, rise = 18;
    for (let i = 0; i < ribs; i++) {
      const a0 = (i / ribs) * Math.PI, a1 = ((i + 1) / ribs) * Math.PI;
      const y0 = -Math.cos(a0) * ry, z0 = roofBase + Math.sin(a0) * rise;
      const y1 = -Math.cos(a1) * ry, z1 = roofBase + Math.sin(a1) * rise;
      const glass = ['#5c928e', '#7db3ac', '#a7d3c6', '#bedfd1', '#88bcb7', '#4f8384'][i];
      poly(ctx, [P(-rx, y0, z0), P(rx, y0, z0), P(rx, y1, z1), P(-rx, y1, z1)], glass, '#3a6664', .85);
      // South-east curved glass gable
      poly(ctx, [P(rx, y0, z0), P(rx, y1, z1), P(rx, 0, roofBase)], '#9cc9be', '#3a6664', .6);
    }
    // Iron mullion arches across the vault
    ctx.save();
    ctx.strokeStyle = '#365a58';
    ctx.lineWidth = 1.1;
    for (let k = -2; k <= 2; k++) {
      const x = (k / 2.5) * rx;
      ctx.beginPath();
      for (let i = 0; i <= 10; i++) {
        const a = (i / 10) * Math.PI;
        const pt = P(x, -Math.cos(a) * ry, roofBase + Math.sin(a) * rise);
        if (i === 0) ctx.moveTo(pt[0], pt[1]); else ctx.lineTo(pt[0], pt[1]);
      }
      ctx.stroke();
    }
    ctx.restore();
    return;
  }

  if (arch === 'sorting') {
    // Terracotta hipped sorting roof + raised central lantern cupola
    const rx = X + .02, ry = Y + .02, cx = X * .46, cy = Y * .46, hipZ = roofBase + 13;
    poly(ctx, [P(-rx, -ry, roofBase), P(rx, -ry, roofBase), P(cx, -cy, hipZ), P(-cx, -cy, hipZ)], '#a8593a');
    poly(ctx, [P(-rx, -ry, roofBase), P(-rx, ry, roofBase), P(-cx, cy, hipZ), P(-cx, -cy, hipZ)], '#c4724e');
    poly(ctx, [P(-rx, ry, roofBase), P(rx, ry, roofBase), P(cx, cy, hipZ), P(-cx, cy, hipZ)], '#b56140', '#7e3f28', .7);
    poly(ctx, [P(rx, -ry, roofBase), P(rx, ry, roofBase), P(cx, cy, hipZ), P(cx, -cy, hipZ)], '#8f472e', '#69321f', .7);
    poly(ctx, [P(-cx, -cy, hipZ), P(cx, -cy, hipZ), P(cx, cy, hipZ), P(-cx, cy, hipZ)], '#9b5236');
    // Raised sorting cupola lantern
    const cr = .56, cupH = 12, capBase = hipZ + cupH;
    box(ctx, { x: 0, y: 0, z: hipZ, rx: cr, ry: cr * .88, tall: cupH, colour: '#d19a6c', shadow: false });
    drawWallWindows(ctx, { a: [-cr + .08, cr * .88], b: [cr - .08, cr * .88], z0: hipZ + 3, z1: capBase - 3, count: 3, fill: '#4b453a', frame: '#7d5233', arched: false, lit: false }, scale);
    const apex = P(0, 0, capBase + 13);
    poly(ctx, [P(-cr - .06, cr * .88 + .06, capBase), P(cr + .06, cr * .88 + .06, capBase), apex], '#c7773f', '#783c24', .7);
    poly(ctx, [P(cr + .06, -cr * .88 - .06, capBase), P(cr + .06, cr * .88 + .06, capBase), apex], '#97452a', '#682c1a', .7);
    ctx.save();
    ctx.strokeStyle = '#5c4330';
    ctx.lineWidth = 1.4;
    ctx.beginPath(); ctx.moveTo(apex[0], apex[1]); ctx.lineTo(apex[0], apex[1] - 9); ctx.stroke();
    ctx.restore();
    return;
  }

  // Sawtooth industrial assembly roof (3 slate-teal bays with clerestory skylights)
  const spans = 3;
  const spanW = (X * 2 - .12) / spans;
  const ry = Y - .04, peakH = 16;
  for (let i = 0; i < spans; i++) {
    const x0 = -X + .06 + i * spanW;
    const x1 = x0 + spanW;
    const xPeak = x0 + spanW * .3;
    // Pale skylight glass facing west/north-west
    poly(ctx, [P(x0, -ry, roofBase), P(x0, ry, roofBase), P(xPeak, ry, roofBase + peakH), P(xPeak, -ry, roofBase + peakH)], '#7fa39a', '#4a6864', .7);
    // Slate-teal main roof slope facing east
    poly(ctx, [P(xPeak, -ry, roofBase + peakH), P(xPeak, ry, roofBase + peakH), P(x1, ry, roofBase), P(x1, -ry, roofBase)], '#496865', '#2e4543', .8);
    // Brick gable end facing south
    poly(ctx, [P(x0, ry, roofBase), P(xPeak, ry, roofBase + peakH), P(x1, ry, roofBase)], '#b97755', '#6e4230', .7);
  }
  // Brick smokestack rising above the east rear bay
  const stack = { x: X - .32, y: -Y + .3, rx: .15, ry: .15 };
  box(ctx, { ...stack, z: roofBase + 2, tall: 24, colour: '#a86448', shadow: false });
  box(ctx, { ...stack, z: roofBase + 26, rx: .19, ry: .19, tall: 3, colour: '#755342', shadow: false });
}
