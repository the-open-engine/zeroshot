import { drawOutput } from './output';
/** Shared open-compound orchestration for profile factory skins: courtyard, back walls, gantry, belts, stations, run units and trace. */
import { P } from '../../iso-primitives';
import { groundShadow } from '../../lighting/index';
import type { LayerGeometry } from '../types';
import { profileBayPose } from './central';
import { beltLit, factoryFocus, stationLit, unitLit, type Focus } from './focus';
import type { FloorStation, ProfileFactory } from './model';
import { drawStationPlaque, type PlaqueStyle } from './plaque';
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

/** Open-air compound lifecycle: viewport cull, ground, back walls, gantry, belts, stations, courtyard, trace, front curbs, dock, plaques. */
export function paintProfileFactory(g: LayerGeometry, item: ProfileFactory, t: number, painter: FactorySkinPainter) {
  const { ctx, cam, _env: env } = g;
  const pose = profileBayPose(item, env.state);
  if (!pose.visible) return;
  const [u, v] = P(pose.x, pose.y);
  if (offScreen(cam, u, v)) return;
  const still = env.reducedMotion || !item.live;
  const animT = still ? 0 : t;
  const focus = factoryFocus(env.state, item);
  const s = pose.scale;
  const effScale = cam.scale * s;
  ctx.save();
  if (pose.alpha < 0.99) ctx.globalAlpha *= pose.alpha;
  if (painter.shadowHeight) groundShadow(ctx, { x: pose.x, y: pose.y, rx: HALF_X * s, ry: HALF_Y * s, height: painter.shadowHeight * s });
  ctx.translate(u, v);
  if (s !== 1) ctx.scale(s, s);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  painter.ground(ctx, item);
  const state = { active: item.active, smoke: item.live && item.active, t, still };
  painter.backWalls(ctx, item, state);
  painter.gantry(ctx, item, state);
  ctx.save();
  ctx.translate(0, -GANTRY_Z);
  paintBelts(ctx, item, { animT, focus, painter });
  ctx.restore();
  paintStations(ctx, item, { animT, focus, painter });
  const close = effScale * unitSize(item) >= 1.4;
  paintUnits(ctx, item, { t: animT, still, focus, painter, close });
  if (focus.unit) drawSightlines(ctx, item, focus.unit, painter.plaque);
  painter.frontWalls(ctx, item);
  drawOutput(g, item);
  if (env.state.labelMode !== 'off') {
    for (const node of item.stations) drawStationPlaque(ctx, { node, item, scale: effScale, style: painter.plaque, focus, lit: stationLit(focus, node) });
  }
  ctx.restore();
}
