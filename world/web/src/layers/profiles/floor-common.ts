import { drawOutput } from './output';
/** Shared open-compound orchestration for profile factory skins: courtyard, back walls, gantry, belts, stations, run units and trace. */
import { P } from '../../iso-primitives';
import { groundShadow, radialGlow } from '../../lighting/index';
import type { LayerGeometry } from '../types';
import { factoryRoofClosure, focusedProfileKey, profileHasAwaiting } from './central';
import { beltLit, factoryFocus, stationLit, unitLit, type Focus } from './focus';
import type { FloorStation, ProfileFactory } from './model';
import { drawStationPlaques, type PlaqueStyle } from './plaque';
import type { Belt } from './routes';
import { drawPips, drawSightlines, drawStationRing, drawUnitHalo } from './trace';
import { unitSize, type RunUnit } from './units';
import { GANTRY_Z, HALF_X, HALF_Y, YARD_Z } from './zoom';

export type Canvas = CanvasRenderingContext2D;
export type { PlaqueStyle } from './plaque';

export interface CompoundState {
  active: boolean;
  smoke: boolean;
  t: number;
  still: boolean;
}

export interface FactorySkinPainter {
  shadowHeight?: number;
  /** Plinth, courtyard paving and stage curbs. */
  ground(ctx: Canvas, item: ProfileFactory): void;
  /** Everything behind the gantry: north arcade, west wall, corner piers and chimney. */
  backWalls(ctx: Canvas, item: ProfileFactory, state: CompoundState): void;
  /** The raised north deck the stations stand on, and anything rising from it. */
  gantry(ctx: Canvas, item: ProfileFactory, state: CompoundState): void;
  belts?(ctx: Canvas, item: ProfileFactory, t: number, lit: (belt: Belt) => boolean): void;
  belt?(ctx: Canvas, belt: Belt, size: number, t: number): void;
  /** A station drawn around the origin, already moved onto its gantry spot. */
  station(ctx: Canvas, node: FloorStation, size: number, t: number): void;
  /** A run unit drawn full size around the origin, already moved onto its courtyard spot. */
  unit(ctx: Canvas, unit: RunUnit, t: number, still: boolean): void;
  /** Low curbs and gate posts along the open south and east sides. */
  frontWalls(ctx: Canvas, item: ProfileFactory): void;
  /** Optional closed roof drawn over quiet idle hosted factories, lifting smoothly as you zoom in. */
  roof?(ctx: Canvas, item: ProfileFactory): void;
  plaque: PlaqueStyle;
}

export function offScreen(cam: LayerGeometry['cam'], u: number, v: number) {
  const sx = u * cam.scale + cam.x, sy = v * cam.scale + cam.y;
  const pad = 170 * cam.scale;
  return sx < -pad || sy < -pad || sx > cam.w + pad || sy > cam.h + pad;
}

function dimmed(ctx: Canvas, lit: boolean, alpha: number, draw: () => void) {
  if (lit) return draw();
  ctx.save();
  ctx.globalAlpha *= alpha;
  draw();
  ctx.restore();
}

function paintBelts(ctx: Canvas, item: ProfileFactory, opts: { animT: number; focus: Focus; painter: FactorySkinPainter }) {
  const { animT, focus, painter } = opts;
  if (painter.belts) return painter.belts(ctx, item, animT, belt => beltLit(focus, belt));
  for (const belt of item.belts) {
    if (belt.loop && !belt.active) continue;
    dimmed(ctx, beltLit(focus, belt), .3, () => painter.belt?.(ctx, belt, item.size, animT));
  }
}

function paintStations(ctx: Canvas, item: ProfileFactory, opts: { animT: number; focus: Focus; painter: FactorySkinPainter }) {
  const { animT, focus, painter } = opts;
  for (const node of item.stations) {
    ctx.save();
    ctx.translate(...P(node.x, node.y, GANTRY_Z));
    if (node.name === focus.station) drawStationRing(ctx, item.size, painter.plaque, !!focus.selected);
    dimmed(ctx, stationLit(focus, node), .4, () => painter.station(ctx, node, item.size, animT));
    ctx.restore();
  }
}

function paintUnits(ctx: Canvas, item: ProfileFactory, opts: { t: number; still: boolean; focus: Focus; painter: FactorySkinPainter; close: boolean }) {
  const { focus, painter, close } = opts;
  const size = unitSize(item);
  const traced = focus.unit || focus.station;
  for (const unit of item.courtyard.order) {
    const lit = unitLit(focus, unit);
    ctx.save();
    ctx.translate(...P(unit.x, unit.y, YARD_Z));
    ctx.scale(size, size);
    if (traced && lit) drawUnitHalo(ctx, painter.plaque);
    dimmed(ctx, lit, .45, () => painter.unit(ctx, unit, opts.t, opts.still));
    if (close && unit.pips.length > 1) drawPips(ctx, unit, painter.plaque);
    ctx.restore();
  }
}

/** Compound lifecycle: viewport cull, ground, back walls, open floor (when active or approached), and closed roof when idle. */
export function paintProfileFactory(g: LayerGeometry, item: ProfileFactory, t: number, painter: FactorySkinPainter) {
  const { ctx, cam, _env: env } = g;
  const [u, v] = P(item.x, item.y);
  if (offScreen(cam, u, v)) return;
  const still = env.reducedMotion || !item.live;
  const animT = still ? 0 : t;
  const focus = factoryFocus(env.state, item);
  const closure = painter.roof ? factoryRoofClosure(item, cam, focusedProfileKey(env.state)) : 0;
  if (painter.shadowHeight) groundShadow(ctx, { x: item.x, y: item.y, rx: HALF_X, ry: HALF_Y, height: painter.shadowHeight + closure * 12 });
  ctx.save();
  ctx.translate(u, v);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  // Warm golden workshop glow spilling softly onto the village grass when a live factory is open.
  if (closure < 0.35 && (item.active || item.runs.length > 0)) {
    const pulse = profileHasAwaiting(item) && !still ? 0.05 * Math.sin(t * 2.6) : 0;
    radialGlow(ctx, { x: 0, y: 2, rx: (HALF_X + HALF_Y) * 40, ry: (HALF_X + HALF_Y) * 20, color: painter.plaque.activeBorder, alpha: 0.22 + pulse });
  }
  painter.ground(ctx, item);
  const state = { active: item.active, smoke: item.live && item.active, t, still };
  painter.backWalls(ctx, item, state);
  if (closure < 0.98) {
    painter.gantry(ctx, item, state);
    ctx.save();
    ctx.translate(0, -GANTRY_Z);
    paintBelts(ctx, item, { animT, focus, painter });
    ctx.restore();
    paintStations(ctx, item, { animT, focus, painter });
    const close = cam.scale * unitSize(item) >= 1.4;
    paintUnits(ctx, item, { t: animT, still, focus, painter, close });
    if (focus.unit) drawSightlines(ctx, item, focus.unit, painter.plaque);
    painter.frontWalls(ctx, item);
    drawOutput(g, item);
    if (env.state.labelMode !== 'off' && closure < 0.45) {
      drawStationPlaques(ctx, { item, scale: cam.scale, style: painter.plaque, focus, lit: node => stationLit(focus, node) });
    }
  } else {
    drawOutput(g, item);
  }
  if (painter.roof && closure > 0.02) {
    ctx.save();
    if (closure < 0.99) {
      ctx.globalAlpha *= closure;
      ctx.translate(0, -(1 - closure) * 18);
    }
    painter.roof(ctx, item);
    ctx.restore();
  }
  ctx.restore();
}
