/** Epics, meta-factory towers, queue carts/barns, yard stacks/crates, and Field Wagons for unconfigured runs. */
import { type TownId } from './repository-bindings.js';
import { strSeed } from './math';
import { radialGlow } from './lighting/index';
import type { AppState, Compound, MetaTower, RenderEnv, Selection } from './world-types.js';
import { TONE } from './constants.js';
import { agentColor, hairColor } from './format.js';
import { drawConicalRoof, drawWallWindows } from './iso-facades.js';
import { box, cylinder, P, poly } from './iso-primitives.js';
import { drawFigure, drawSelectionRing } from './render-figures.js';
import { drawAoeQueuedCart } from './render-cart.js';
import { drawRoof } from './render-roofs.js';
import { drawStagePips } from './render-stage-pips.js';
import { drawSmoke } from './render-town-walls.js';
import { quiet } from './time.js';
import { viewRefNow } from './timeline-state.js';
import { expeditionStageSummary, visibleExpeditionCrew } from './zeroshot-stages.js';
import { worldFieldWagon } from './layers/profiles/carts';
import { fieldWagonStatus } from './layers/profiles/units';

export function drawEpicMonument(env: RenderEnv, ep: Compound['epics'][number]) {
  const { ctx } = env;
  const total = (ep.open != null && ep.closed != null) ? Math.max(1, ep.open + ep.closed) : 4;
  const done = ep.closed != null ? ep.closed : 1;
  const frac = Math.min(1, done / total);
  const floors = Math.max(1, Math.round(frac * 4));
  box(ctx, { x: ep.x, y: ep.y, z: 0, rx: 0.56, ry: 0.56, tall: 5, shadow: 5 + floors * 7, colour: '#b6a88d' });
  for (let k = 0; k < floors; k++) {
    box(ctx, { x: ep.x, y: ep.y, z: 5 + k * 7, rx: 0.44 - k * 0.04, ry: 0.44 - k * 0.04, tall: 6, colour: '#e2b657' });
  }
  if (frac < 1) {
    const topZ = 5 + 4 * 7 + 4;
    ctx.save(); ctx.strokeStyle = '#7c5c32'; ctx.lineWidth = 1.6;
    for (const [dx, dy] of [[-0.52, -0.52], [0.52, -0.52], [0.52, 0.52], [-0.52, 0.52]]) {
      const a = P(ep.x + dx, ep.y + dy, 0);
      const b = P(ep.x + dx, ep.y + dy, topZ);
      ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
    }
    const jibA = P(ep.x + 0.52, ep.y - 0.52, topZ);
    const jibB = P(ep.x - 0.55, ep.y + 0.45, topZ + 6);
    ctx.beginPath(); ctx.moveTo(jibA[0], jibA[1]); ctx.lineTo(jibB[0], jibB[1]); ctx.stroke();
    ctx.restore();
  }
}

function drawMetaTowerBody(ctx: CanvasRenderingContext2D, meta: MetaTower, tall: number, lodScale: number) {
  const { x, y, depth, on } = meta;
  if (depth >= 2) {
    box(ctx, { x, y, z: 0, rx: 0.96, ry: 0.96, tall: 5, shadow: tall + 44, colour: '#958da6' });
    box(ctx, { x, y, z: 5, rx: 0.84, ry: 0.84, tall, colour: '#d5cbe8' });
    drawWallWindows(ctx, { a: [x - 0.84, y + 0.84], b: [x + 0.84, y + 0.84], z0: 12, z1: Math.min(tall, 24), count: 2, lit: on, fill: on ? '#ffe599' : '#655c82', arched: true }, lodScale);
    drawRoof(ctx, { x, y, rx: 0.90, ry: 0.90, baseZ: 5 + tall, height: 7, roofHex: on ? '#6c4bc4' : '#7f67c2', style: 'battlements', wallHex: '#cbc0e0' }, lodScale);
    cylinder(ctx, { x, y, z: 10 + tall, rx: 0.52, ry: 0.52, tall: 12, colour: '#dcd3ee' }, lodScale);
    return drawConicalRoof(ctx, { x, y, rx: 0.62, ry: 0.62, baseZ: 22 + tall, height: 22, roofHex: on ? '#603ec2' : '#7a61c0' });
  }
  cylinder(ctx, { x, y, z: 0, rx: 0.92, ry: 0.92, tall: 4, shadow: tall + 30, colour: '#9b94a8' }, lodScale);
  cylinder(ctx, { x, y, z: 4, rx: 0.76, ry: 0.76, tall, colour: '#d5cbe8', bandHex: '#aca0c8' }, lodScale);
  poly(ctx, [P(x - 0.18, y + 0.74, 11), P(x + 0.18, y + 0.74, 11), P(x + 0.18, y + 0.74, 21), P(x - 0.18, y + 0.74, 21)], on ? '#ffe599' : '#655c82');
  return drawConicalRoof(ctx, { x, y, rx: 0.90, ry: 0.90, baseZ: 4 + tall, height: 26, roofHex: on ? '#6c4bc4' : '#7f67c2' });
}

function matchesMetaWorker(obj: Selection | null, kind: string, townId: TownId, step: string) {
  return Boolean(obj && obj.kind === kind && obj.townId === townId && obj.k === 0 && (kind === 'worker' ? obj.step === step : true));
}

function metaWorkerRing(ctx: CanvasRenderingContext2D, state: AppState, target: { townId: TownId; step: string; wx: number; wy: number; }) {
  const { townId, step, wx, wy } = target;
  const picked = matchesMetaWorker(state.inspect, 'site', townId, step) && state.selectedStep === step;
  const isHov = matchesMetaWorker(state.hovered, 'worker', townId, step);
  if (!picked && !isHov) return;
  const [px, py] = P(wx, wy);
  drawSelectionRing(ctx, px, py, picked, 11);
}

function drawMetaActiveCrew(env: RenderEnv, meta: MetaTower, t: number) {
  const { ctx, state, reducedMotion, nowMs } = env;
  const { x, y, townId, activeCrew } = meta;
  const refNow = viewRefNow(state, nowMs);
  activeCrew.forEach(({ m, x: wx, y: wy }, idx) => {
    metaWorkerRing(ctx, state, { townId, step: m.step, wx, wy });
    const qm = quiet(m, refNow);
    drawFigure(ctx, { x: wx, y: wy, colour: agentColor(m, true), lift: reducedMotion ? 0 : Math.abs(Math.sin(t * 6 + idx)) * 2.2, alertMark: qm > 0, hair: hairColor(m.step) });
  });
}

function drawMetaLinksAndHalo(ctx: CanvasRenderingContext2D, state: AppState, meta: MetaTower) {
  const { x, y, townId, targets, on } = meta;
  for (const tgt of targets) {
    const a = P(x + 0.7, y - 0.2, 16);
    const b = P(tgt.cx - 1.2, tgt.cy + 0.3, 22);
    ctx.save(); ctx.strokeStyle = on ? 'rgba(108,75,196,.92)' : 'rgba(130,104,204,.5)';
    ctx.lineWidth = on ? 2.4 : 1.6; ctx.setLineDash([6, 5]);
    ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke(); ctx.restore();
  }
  const selected = state.inspect?.townId === townId && state.inspect.kind === 'factory';
  if (selected || state.focusTownId === townId) {
    const [sx, sy] = P(x, y);
    ctx.save(); ctx.setLineDash([6, 4]); ctx.strokeStyle = '#f5d67b'; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.ellipse(sx, sy, 54, 27, 0, 0, 7); ctx.stroke(); ctx.restore();
  }
}

export function drawMetaTower(env: RenderEnv, meta: MetaTower, t: number) {
  const { ctx, cam, state, reducedMotion } = env;
  const { x, y, townId, depth, on, failed } = meta;
  drawMetaLinksAndHalo(ctx, state, meta);
  const [px, py] = P(x, y);
  radialGlow(ctx, {x: px, y: py, rx: 50, ry: 25, color: '#cfc3e6', alpha: 0.36});
  const tall = 26 + (depth - 1) * 10;
  const apex = drawMetaTowerBody(ctx, meta, tall, cam.scale);
  const tip = [apex[0], apex[1] - 5];
  ctx.save(); ctx.strokeStyle = '#caa34a'; ctx.lineWidth = 1.4;
  ctx.beginPath(); ctx.moveTo(apex[0], apex[1]); ctx.lineTo(tip[0], tip[1]); ctx.stroke();
  ctx.fillStyle = on ? '#ffe588' : '#d2b46a'; ctx.beginPath(); ctx.arc(tip[0], tip[1], 1.8, 0, 7); ctx.fill(); ctx.restore();
  if (on) drawSmoke(ctx, P(x, y, tall + (depth >= 2 ? 46 : 32)), t, strSeed(townId) + 5, reducedMotion);
  if (failed) {
    ctx.strokeStyle = '#3a3128'; ctx.lineWidth = 1.6;
    ctx.beginPath(); ctx.moveTo(apex[0], apex[1] + 2); ctx.lineTo(apex[0], apex[1] - 22); ctx.stroke();
    poly(ctx, [[apex[0], apex[1] - 22], [apex[0] + 14, apex[1] - 17], [apex[0], apex[1] - 12]], TONE.bad);
  }
  drawMetaActiveCrew(env, meta, t);
}

export function drawCart(env: RenderEnv, cart: Compound['carts'][number]) {
  drawAoeQueuedCart(env, cart);
}

export function drawBarn(env: RenderEnv, barn: NonNullable<Compound['barn']>) {
  const { ctx, cam } = env;
  box(ctx, { x: barn.x, y: barn.y, z: 0, rx: 0.48, ry: 0.42, tall: 14, shadow: 25, colour: '#9d7648' });
  drawRoof(ctx, { x: barn.x, y: barn.y, rx: 0.58, ry: 0.52, baseZ: 14, height: 11, roofHex: '#7a4d2c', style: 'gambrel', wallHex: '#9d7648' }, cam.scale);
}

export function drawCategoryStack(env: RenderEnv, stack: Compound['yardStacks'][number], townId: TownId) {
  const { ctx, state } = env;
  const { x, y, name, total, delivered, color } = stack;
  const picked = state.inspect?.kind === 'category' && state.inspect.townId === townId && state.inspect.category === name;
  if (picked) {
    const [gx, gy] = P(x, y);
    ctx.strokeStyle = '#f5d67b'; ctx.lineWidth = 2; ctx.beginPath(); ctx.ellipse(gx, gy, 17, 8.5, 0, 0, 7); ctx.stroke();
  }
  const layers = Math.max(1, Math.min(5, Math.ceil(Math.log2(total + 1))));
  box(ctx, { x, y, z: 0, rx: 0.32, ry: 0.32, tall: 2.5, shadow: 4.8 + layers * 5, colour: '#b6a88d' });
  for (let k = 0; k < layers; k++) {
    const z = 2.5 + k * 5;
    box(ctx, { x, y, z, rx: 0.22, ry: 0.22, tall: 4.2, colour: '#c79a5b' });
    if (k === layers - 1) box(ctx, { x, y, z: z + 4.2, rx: 0.23, ry: 0.23, tall: 2.3, colour: color });
  }
  const topZ = 2.5 + layers * 5 + 2.3;
  if (delivered > 0) box(ctx, { x: x + 0.08, y: y - 0.08, z: topZ, rx: 0.08, ry: 0.08, tall: 2.2, colour: '#5fc48c' });
}

export function drawCrate(env: RenderEnv, item: Compound['yardCrates'][number]) {
  const { ctx } = env;
  const { h, x, y } = item;
  if (h.delivered) {
    box(ctx, { x, y, z: 0, rx: 0.18, ry: 0.18, tall: 8.5, colour: '#c79a5b' });
    box(ctx, { x, y, z: 8.5, rx: 0.19, ry: 0.19, tall: 2.3, colour: '#5fc48c' });
  } else if (h.bad) {
    box(ctx, { x, y, z: 0, rx: 0.2, ry: 0.2, tall: 3, colour: '#5d5750' });
  } else {
    box(ctx, { x, y, z: 0, rx: 0.16, ry: 0.16, tall: 7.5, colour: '#6f8fc0' });
  }
}

const EXP_OFFSETS: [number, number][] = [[0.6, 0.5], [-0.62, 0.46], [0.02, 0.74]];

/** An unconfigured run's Field Wagon: the foundry cart grown to stand outdoors, its crew working
 * beside it and its stage pips above. The hook keeps its old name for custom skins. */
export function drawExpeditionTent(env: RenderEnv, item: Compound['exps'][number], t: number) {
  const { ctx, reducedMotion } = env;
  const { x, y, e } = item;
  const summary = expeditionStageSummary(e);
  const status = fieldWagonStatus(e, summary);
  ctx.save();
  ctx.translate(...P(x, y));
  worldFieldWagon(ctx, { run: e, status }, t, reducedMotion);
  ctx.restore();
  visibleExpeditionCrew(e).forEach(({ member: m, verifier, harnessColor }, idx) => {
    const [ox, oy] = EXP_OFFSETS[idx];
    const active = m.active !== false && status !== 'stalled';
    drawFigure(ctx, {
      x: x + ox, y: y + oy, colour: agentColor(m, false),
      lift: reducedMotion || !active ? 0 : Math.abs(Math.sin(t * 6.5 + idx * 1.9)) * 2.1,
      verifier, harnessColor,
      alertMark: Boolean(summary.isQuiet && m.active !== false),
      hair: hairColor(m.step),
    });
  });
  const [bx, by] = P(x, y, status === 'awaiting' ? 60 : 38);
  drawStagePips(ctx, { x: bx, y: by }, summary, { theme: 'world', t, reducedMotion });
}
