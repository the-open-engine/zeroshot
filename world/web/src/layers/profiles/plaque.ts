/** Station name plaques on the gantry, drawn in screen pixels at the station's foot. */
import { P, toScreen } from '../../iso-primitives';
import { verdictAt, type Focus, type Verdict } from './focus';
import type { FloorStation, ProfileFactory } from './model';
import { GANTRY_Z } from './zoom';
import { plainNodeLabel } from '../../hud/run-live/run-story';

type Canvas = CanvasRenderingContext2D;

export interface PlaqueStyle {
  bg: string;
  border: string;
  activeBorder: string;
  warnBorder: string;
  ink: string;
  activeInk: string;
  warnInk: string;
  roleColors: { step: string; verifier: string; delivery: string };
  radius: number;
  font: string;
}

/** Verdict marks are drawn, not typed, so ✓ ✗ ↻ never depend on the installed fonts. */
function drawBadge(ctx: Canvas, verdict: Verdict, x: number) {
  ctx.save();
  ctx.translate(x, .5);
  ctx.lineWidth = 1.7;
  ctx.lineCap = 'round';
  ctx.beginPath();
  if (verdict === 'accepted') {
    ctx.moveTo(-3.2, 0); ctx.lineTo(-1, 2.6); ctx.lineTo(3.4, -2.8);
  } else if (verdict === 'rejected') {
    ctx.moveTo(-2.8, -2.8); ctx.lineTo(2.8, 2.8); ctx.moveTo(2.8, -2.8); ctx.lineTo(-2.8, 2.8);
  } else {
    ctx.arc(0, 0, 3.2, -Math.PI * .35, Math.PI * 1.25);
    ctx.moveTo(3.4, -4.4); ctx.lineTo(2, -1.6); ctx.lineTo(-.6, -3.1);
  }
  ctx.stroke();
  ctx.restore();
}

const BADGED = new Set<Verdict>(['accepted', 'rejected', 'repairing']);

function roleColor(kind: string, colors: PlaqueStyle['roleColors']) {
  if (kind === 'verifier') return colors.verifier;
  if (kind === 'delivery') return colors.delivery;
  return colors.step;
}

function plaqueTheme(node: FloorStation, verdict: Verdict, style: PlaqueStyle) {
  const warn = verdict === 'rejected' || verdict === 'repairing';
  const active = verdict !== '' || node.runs.length > 0;
  return {
    active, warn, badge: BADGED.has(verdict),
    border: warn ? style.warnBorder : active ? style.activeBorder : style.border,
    ink: warn ? style.warnInk : active ? style.activeInk : style.ink,
    verdictInk: warn ? style.warnInk : roleColor(node.kind, style.roleColors),
  };
}

type Measure = (text: string) => number;

function plaqueText(measure: Measure, node: FloorStation, pixels: number) {
  const available = 46 * pixels;
  let label = plainNodeLabel(node.name);
  // On a phone, keep the part that distinguishes parallel reviewers.
  if (pixels < 2 && node.kind === 'verifier') label = label.replace(/ review$/i, '');
  if (measure(label) > available) label = label.slice(0, Math.max(2, Math.floor(available / 7.5) - 1)) + '…';
  return label;
}

/** Dense graphs keep resting plaques small, so they do not staircase over crews and crates. */
const DENSE = 6;

/** One plaque's screen-pixel box below its station's foot, shared by painting and tooltip placement. */
function plaqueFrame(opts: { node: FloorStation; item: ProfileFactory; scale: number; strong: boolean; badge: boolean; full: boolean }, font: string, measure: (css: string, size: number) => Measure) {
  const { node, item, scale, strong, badge } = opts;
  const pixels = scale * item.size;
  const compact = !opts.full && item.stations.length >= DENSE;
  const fontSize = compact ? Math.min(11, Math.max(9, pixels * 3)) : Math.min(13, Math.max(10, pixels * 3.6));
  const css = `${strong ? 600 : 500} ${fontSize}px ${font}`;
  const width = measure(css, fontSize);
  const text = plaqueText(width, node, pixels);
  const padX = compact ? 4 : 6;
  const w = padX * 2 + width(text) + (badge ? 13 : 0);
  const h = fontSize + (compact ? 4 : 6);
  return { css, text, padX, w, h, top: (compact ? 5 : 7) * item.size * scale };
}

/** Hit-side width estimate where no canvas is at hand; close enough to keep a card off a plaque. */
const estimate = (_css: string, size: number): Measure => text => text.length * size * .56;

/** Resting plaque boxes on screen, so a hover card can sit clear of a neighbour's name. */
export function plaqueRects(cam: { scale: number; x: number; y: number }, item: ProfileFactory, pose?: { x: number; y: number; scale: number }) {
  const s = pose?.scale ?? 1;
  const effScale = cam.scale * s;
  if (effScale * item.size < 1.1) return [];
  const bx = pose?.x ?? item.x, by = pose?.y ?? item.y;
  return item.stations.map(node => {
    const f = plaqueFrame({ node, item, scale: effScale, strong: node.runs.length > 0, badge: false, full: false }, '', estimate);
    const [x, y] = toScreen(cam, bx + node.x * s, by + node.y * s, GANTRY_Z * s);
    return { left: x - f.w / 2, right: x + f.w / 2, top: y + f.top, bottom: y + f.top + f.h };
  });
}

type Frame = ReturnType<typeof plaqueFrame>;
type Theme = ReturnType<typeof plaqueTheme>;

/** Box, name and verdict mark, centered on the origin in screen pixels. */
function paintPlaque(ctx: Canvas, frame: Frame, theme: Theme, style: PlaqueStyle, verdict: Verdict) {
  const { w, h, padX } = frame;
  ctx.fillStyle = style.bg;
  ctx.strokeStyle = theme.border;
  ctx.lineWidth = theme.active || theme.warn ? 1.25 : 1;
  ctx.beginPath();
  ctx.roundRect(-w / 2, -h / 2, w, h, style.radius);
  ctx.fill();
  ctx.stroke();
  ctx.fillStyle = theme.ink;
  ctx.fillText(frame.text, -w / 2 + padX, .5);
  if (theme.badge) {
    ctx.strokeStyle = theme.verdictInk;
    drawBadge(ctx, verdict, w / 2 - padX - 4);
  }
}

/** Outside a traced run a plaque fades well back; a resting plaque on a dense graph a little. */
function plaqueAlpha(lit: boolean, quiet: boolean) {
  if (!lit) return .3;
  return quiet ? .75 : 1;
}

/** A plaque names the station. Run counts live in the courtyard, never as ×N here. `lit` is
 * false for a station outside a traced run, which dims to let that run's own stations read. */
export function drawStationPlaque(ctx: Canvas, opts: { node: FloorStation; item: ProfileFactory; scale: number; style: PlaqueStyle; focus: Focus; lit: boolean }) {
  const { node, item, scale, style, focus, lit } = opts;
  if (scale * item.size < 1.1) return;
  const verdict = verdictAt(focus, node);
  const theme = plaqueTheme(node, verdict, style);
  const traced = lit && !!(focus.unit || focus.station);
  // A traced run's stations and a verdict keep full size; other plaques on a dense graph stay compact.
  const frame = plaqueFrame({ node, item, scale, strong: theme.active || traced, badge: theme.badge, full: traced || theme.badge }, style.font,
    css => { ctx.font = css; return text => ctx.measureText(text).width; });
  ctx.save();
  ctx.globalAlpha *= plaqueAlpha(lit, !theme.active && !traced && item.stations.length >= DENSE);
  ctx.font = frame.css;
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  const [x, y] = P(node.x, node.y, GANTRY_Z);
  ctx.translate(x, y);
  ctx.scale(1 / scale, 1 / scale);
  ctx.translate(0, frame.top + frame.h / 2);
  paintPlaque(ctx, frame, theme, style, verdict);
  ctx.restore();
}
