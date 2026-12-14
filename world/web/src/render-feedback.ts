/** Bounded, canvas-only feedback. Hooks never change hit targets or layout. */
import type { BuildEffect } from './build-lifecycle';
import type { WorldPulseEvent } from './layers/pipeline/types';
import type { RenderEnv } from './world-types';
import { P } from './iso-primitives';
import type { CanvasStyle } from './skin-types';
export type FeedbackTheme = 'world' | 'orbital' | 'blueprint';
export type FeedbackStyle = CanvasStyle | FeedbackTheme;
const STYLE_MAP: Record<FeedbackStyle, CanvasStyle> = {
  atlas: 'atlas', tactical: 'tactical', cad: 'cad',
  world: 'atlas', orbital: 'tactical', blueprint: 'cad',
};
const ACCENTS: Record<CanvasStyle, string> = { atlas: '#ffe4a0', tactical: '#62f0ff', cad: '#56ccff' };
const BUILD_EFFECTS: Record<CanvasStyle, (ctx: CanvasRenderingContext2D, x: number, y: number, p: number) => void> = {
  atlas: drawDust, tactical: drawWarp, cad: drawSweep,
};
const GLINT_SHAPES: Record<CanvasStyle, (ctx: CanvasRenderingContext2D, x: number, y: number, r: number) => void> = {
  atlas: (ctx, x, y, r) => { ctx.moveTo(x - r, y); ctx.lineTo(x + r, y); ctx.moveTo(x, y - r); ctx.lineTo(x, y + r); },
  tactical: (ctx, x, y, r) => { ctx.arc(x, y, Math.max(0.1, r), 0, Math.PI * 2); },
  cad: (ctx, x, y, r) => { ctx.rect(x - r, y - r, r * 2, r * 2); },
};

/** Keep feedback readable even at the minimum overview zoom. */
export const feedbackScale = (zoom: number) => 1 / Math.min(1, zoom);

/** Lift the whole effect above occupied label bounds without moving its district anchor. */
export function feedbackDisplay(env: RenderEnv, ev: WorldPulseEvent): WorldPulseEvent {
  const { cam, state } = env;
  const scale = feedbackScale(cam.scale);
  let z = ev.z + 26 * scale;
  const labels = state.lastPlacedLabels;
  if (!labels.length) return { ...ev, z };
  const [px, py] = P(ev.x, ev.y, z);
  const x = px * cam.scale + cam.x;
  let y = py * cam.scale + cam.y;
  const unit = scale * cam.scale;
  const halfWidth = Math.max(28, ev.text.length * 11 * 0.62 / 2 + 4) * unit;
  // Include the entire text rise and the largest warning/glint extent.
  const above = 48 * unit, below = 20 * unit;
  for (let pass = 0; pass < labels.length; pass++) {
    const blockers = labels.filter(b => x + halfWidth > b.x - b.w / 2 - 4 && x - halfWidth < b.x + b.w / 2 + 4
      && y + below > b.y - b.h / 2 - 4 && y - above < b.y + b.h / 2 + 4);
    if (!blockers.length) break;
    const nextY = Math.min(...blockers.map(b => b.y - b.h / 2 - 6)) - below;
    z += (y - nextY) / cam.scale;
    y = nextY;
  }
  return { ...ev, z };
}

export function drawBuildEffect(env: RenderEnv, effect: BuildEffect, theme: FeedbackStyle = 'atlas') {
  if (env.reducedMotion || effect.progress >= 1) return;
  const { ctx } = env;
  const style = STYLE_MAP[theme] || 'atlas';
  const p = effect.progress;
  const [x, y] = P(effect.x, effect.y);
  ctx.save();
  ctx.globalAlpha *= Math.sin(Math.PI * p) * 0.65;
  ctx.strokeStyle = effect.completion ? '#a8f0b5' : ACCENTS[style];
  ctx.fillStyle = ACCENTS[style];
  ctx.lineWidth = 1.5 / Math.max(0.65, env.cam.scale);
  BUILD_EFFECTS[style](ctx, x, y, p);
  ctx.restore();
}
function drawDust(ctx: CanvasRenderingContext2D, x: number, y: number, p: number) {
  for (let i = 0; i < 4; i++) {
    ctx.beginPath(); ctx.ellipse(x + (i - 1.5) * (9 + p * 8), y - p * 7, 2 + p * 3, 1 + p * 2, 0, 0, Math.PI * 2); ctx.fill();
  }
}
function drawWarp(ctx: CanvasRenderingContext2D, x: number, y: number, p: number) {
  const w = 20 * (1 - p) + 2;
  ctx.globalAlpha *= 0.3;
  ctx.fillRect(x - w, y - 76, w * 2, 76);
  ctx.globalAlpha *= 3;
  ctx.beginPath(); ctx.ellipse(x, y - 38 * p, 26 * (1 - p) + 4, 8, 0, 0, Math.PI * 2); ctx.stroke();
}
function drawSweep(ctx: CanvasRenderingContext2D, x: number, y: number, p: number) {
  const top = y - p * 42;
  ctx.beginPath(); ctx.moveTo(x - 32, y); ctx.lineTo(x - 32, top); ctx.lineTo(x, top - 16); ctx.lineTo(x + 32, top); ctx.lineTo(x + 32, y); ctx.stroke();
  ctx.beginPath(); ctx.moveTo(x - 32, top); ctx.lineTo(x, top + 16); ctx.lineTo(x + 32, top); ctx.stroke();
}

export function drawDeliveryEffect(env: RenderEnv, ev: WorldPulseEvent, theme: FeedbackStyle = 'atlas') {
  const { ctx, nowMs, reducedMotion, cam } = env;
  const u = (nowMs - ev.atMs) / ev.durationMs;
  if (u < 0 || u >= 1) return;
  const style = STYLE_MAP[theme];
  if (ev.kind === 'milestone') drawBuildEffect(env, { x: ev.x, y: ev.y, progress: Math.min(1, u * ev.durationMs / 1200), completion: true }, style);
  const warning = ev.tone === 'bad' || ev.kind === 'stall';
  const [x, y] = P(ev.x, ev.y, ev.z);
  const scale = 1 / Math.min(1.4, cam.scale);
  ctx.save(); ctx.translate(x, y); ctx.scale(scale, scale);
  ctx.globalAlpha *= reducedMotion ? 1 : Math.min(1, (1 - u) * 4);
  ctx.strokeStyle = warning ? '#ffb06a' : ACCENTS[style];
  ctx.lineWidth = 1.8;
  if (warning) drawWarning(ctx, reducedMotion ? 0 : Math.sin(u * Math.PI * 4) * 3, ev.kind === 'stall');
  else drawGlints(ctx, reducedMotion ? 0 : u, style, reducedMotion);
  ctx.restore();
}
function drawWarning(ctx: CanvasRenderingContext2D, pulse: number, stalled: boolean) {
  const r = 10 + pulse;
  ctx.setLineDash(stalled ? [3, 2] : []);
  ctx.beginPath(); ctx.moveTo(0, -r); ctx.lineTo(r, r * 0.7); ctx.lineTo(-r, r * 0.7); ctx.closePath(); ctx.stroke();
  ctx.setLineDash([]);
  ctx.beginPath(); ctx.moveTo(0, -4); ctx.lineTo(0, 1); ctx.moveTo(0, 4); ctx.lineTo(0, 5); ctx.stroke();
}
function drawGlints(ctx: CanvasRenderingContext2D, u: number, style: CanvasStyle, still: boolean) {
  if (still) {
    ctx.beginPath(); ctx.moveTo(-5, 0); ctx.lineTo(-1, 4); ctx.lineTo(7, -5); ctx.stroke(); return;
  }
  const shape = GLINT_SHAPES[style];
  for (let i = 0; i < 3; i++) {
    const a = i * Math.PI * 2 / 3 - Math.PI / 2;
    const x = Math.cos(a) * (10 + u * 15), y = Math.sin(a) * (8 + u * 10);
    const r = 3 * Math.sin(Math.PI * u);
    ctx.beginPath();
    shape(ctx, x, y, r);
    ctx.stroke();
  }
}
