/** Pipeline landmarks (Issues, Pull requests), couriers, and calm-by-default town health glow. */
import { type TownId } from '../../repository-bindings.js';
import { drawHorseCart } from './horse-cart';
import { TONE } from '../../constants.js';
import { drawAwning } from '../../iso-facades.js';
import { box, P, poly } from '../../iso-primitives.js';
import { townAttention } from '../../needs-you';
import { drawRoof } from '../../render-roofs.js';
import { drawSmoke } from '../../render-town-walls.js';
import type { Compound, RenderEnv } from '../../world-types.js';
import type { PipelineCourier } from './couriers';
import type { BacklogDepot, PipelinePr, PrYard } from './types';

function drawSelectionEllipse(ctx: CanvasRenderingContext2D, x: number, y: number, rx: number, picked: boolean) {
  if (!picked) return;
  const [px, py] = P(x, y);
  ctx.save();
  ctx.strokeStyle = '#f5d67b';
  ctx.lineWidth = 2.1;
  ctx.setLineDash([6, 4]);
  ctx.beginPath();
  ctx.ellipse(px, py, rx, rx * 0.5, 0, 0, Math.PI * 2);
  ctx.stroke();
  ctx.restore();
}

interface PennantSpec { x: number; y: number; baseZ: number; color: string; t: number; still: boolean }
function drawPennant(ctx: CanvasRenderingContext2D, spec: PennantSpec) {
  const { x, y, baseZ, color, t, still } = spec;
  const a = P(x, y, baseZ);
  const b = P(x, y, baseZ + 12);
  const wave = still ? 0 : Math.sin(t * 4.5 + x * 2) * 1.4;
  ctx.strokeStyle = '#4a3a28';
  ctx.lineWidth = 1.3;
  ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
  poly(ctx, [b, [b[0] + 9, b[1] + 2.5 + wave], [b[0], b[1] + 5.5]], color);
}

function drawSocketPad(env: RenderEnv, spec: { x: number; y: number; rx: number; fill: string; kind: string; townId: TownId }) {
  const { ctx, state } = env;
  const [px, py] = P(spec.x, spec.y);
  ctx.fillStyle = spec.fill;
  ctx.beginPath(); ctx.ellipse(px, py, spec.rx, spec.rx * 0.5, 0, 0, Math.PI * 2); ctx.fill();
  drawSelectionEllipse(ctx, spec.x, spec.y, spec.rx + 3, state.inspect?.kind === spec.kind && state.inspect.townId === spec.townId);
  return [px, py] as const;
}

export function drawBacklogDepot(env: RenderEnv, depot: BacklogDepot, townId: TownId, t: number) {
  const { ctx, cam, reducedMotion } = env;
  const { x, y, tier, items } = depot;
  drawSocketPad(env, { x, y, rx: 44, fill: 'rgba(176,156,118,.44)', kind: 'backlog', townId });

  const wTall = 11 + tier * 5;
  const rx = 0.54 + tier * 0.08;
  const ry = 0.44 + tier * 0.06;
  box(ctx, { x: x - 0.16, y: y - 0.14, z: 0, rx: rx + 0.06, ry: ry + 0.06, tall: 3, colour: '#9b917f' });
  box(ctx, { x: x - 0.16, y: y - 0.14, z: 3, rx, ry, tall: wTall, colour: '#c5a474' });
  drawRoof(ctx, { x: x - 0.16, y: y - 0.14, rx: rx + 0.09, ry: ry + 0.09, baseZ: 3 + wTall, height: 9 + tier * 2, roofHex: '#7d4d2c', style: 'gambrel', wallHex: '#c5a474' }, cam.scale);
  drawAwning(ctx, { a: [x - 0.62, y + ry - 0.12], b: [x + 0.34, y + ry - 0.12], z: 12, ox: 0, oy: 0.25, col: '#9b6434', stripeCol: '#d5b482' }, cam.scale);

  const bx = x + 0.58;
  const by = y + 0.36;
  box(ctx, { x: bx, y: by, z: 0, rx: 0.05, ry: 0.05, tall: 14, colour: '#624326' });
  box(ctx, { x: bx + 0.24, y: by - 0.16, z: 0, rx: 0.05, ry: 0.05, tall: 14, colour: '#624326' });
  const p0 = P(bx - 0.04, by + 0.04, 6);
  const p1 = P(bx + 0.28, by - 0.20, 6);
  poly(ctx, [p0, p1, [p1[0], p1[1] - 9], [p0[0], p0[1] - 9]], '#a67b4b', '#5a3d20', 1);
  for (let s = 0; s < Math.min(3, Math.max(1, items.length)); s++) {
    const sx = p0[0] + 3 + s * 4.2;
    const sy = p0[1] - 6.8 + s * 0.5;
    ctx.fillStyle = s === 0 && items[0]?.priorityRank === 0 ? '#fde0d9' : '#f7efd8';
    ctx.fillRect(sx, sy, 3.1, 4.2);
  }

  const carts = Math.min(4, Math.max(1, depot.readyCount));
  for (let i = 0; i < carts; i++) {
    const cx = x + 0.35 + (i % 2) * 0.44;
    const cy = y - 0.55 + Math.floor(i / 2) * 0.44;
    box(ctx, { x: cx, y: cy, z: 2.5, rx: 0.16, ry: 0.16, tall: 5, colour: '#b48a4f' });
    const rank = items[i]?.priorityRank;
    if (rank === 0 || rank === 1) {
      drawPennant(ctx, { x: cx, y: cy, baseZ: 7.5, color: rank === 0 ? TONE.bad : TONE.warn, t: t + i, still: reducedMotion });
    }
  }
}

const WAGON_BODY: Record<PipelinePr['bayState'], string> = {
  failing: '#8c4b42', ready: '#4a8a62', draft: '#928e84', stale: '#928e84', checking: '#b88f54', blocked: '#a06048', open: '#b88f54',
};
const WAGON_TOP: Record<PipelinePr['bayState'], string> = {
  draft: '#c8c0ad', ready: '#70d69b', failing: '#d99b90', stale: '#b4afa4', checking: '#dfcfa8', blocked: '#dfc29e', open: '#dfcfa8',
};

function drawPrWagonBadge(ctx: CanvasRenderingContext2D, spec: { sx: number; sy: number; pr: PipelinePr; t: number; still: boolean }) {
  const { sx, sy, pr, t, still } = spec;
  if (pr.bayState === 'checking') {
    const ang = still ? 0.5 : t * 4.2 + pr.slot;
    ctx.save(); ctx.strokeStyle = '#38bdf8'; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.arc(sx, sy - 2, 5.5, ang, ang + Math.PI * 1.35); ctx.stroke(); ctx.restore();
  } else if (pr.bayState === 'ready') {
    ctx.fillStyle = 'rgba(72,222,138,.28)'; ctx.beginPath(); ctx.ellipse(sx, sy + 4, 12, 6, 0, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#4ade80'; ctx.beginPath(); ctx.arc(sx, sy - 2, 3, 0, Math.PI * 2); ctx.fill();
  } else if (pr.bayState === 'failing') {
    drawSmoke(ctx, [sx, sy - 2], t * 1.4 + pr.slot, pr.slot + 3, still);
    ctx.fillStyle = TONE.bad; ctx.beginPath(); ctx.arc(sx, sy - 1, 3.2, 0, Math.PI * 2); ctx.fill();
  } else if (pr.bayState === 'blocked') {
    ctx.strokeStyle = TONE.bad; ctx.lineWidth = 2.1;
    ctx.beginPath(); ctx.moveTo(sx - 5, sy - 5); ctx.lineTo(sx + 5, sy + 3); ctx.moveTo(sx + 5, sy - 5); ctx.lineTo(sx - 5, sy + 3); ctx.stroke();
  }
}

function drawPrWagon(ctx: CanvasRenderingContext2D, spec: { wx: number; wy: number; pr: PipelinePr; t: number; still: boolean }) {
  const { wx, wy, pr, t, still } = spec;
  box(ctx, { x: wx, y: wy, z: 3, rx: 0.20, ry: 0.17, tall: 6.5, colour: WAGON_BODY[pr.bayState] });
  box(ctx, { x: wx, y: wy, z: 9.5, rx: 0.17, ry: 0.14, tall: pr.bayState === 'draft' ? 2.2 : 3.2, colour: WAGON_TOP[pr.bayState] });
  if (pr.ribbonColor) drawPennant(ctx, { x: wx + 0.12, y: wy - 0.1, baseZ: 11, color: pr.ribbonColor, t: t + pr.slot, still });
  const [sx, sy] = P(wx, wy, 15);
  drawPrWagonBadge(ctx, { sx, sy, pr, t, still });
}

export function drawPrYard(env: RenderEnv, yard: PrYard, townId: TownId, t: number) {
  const { ctx, cam, reducedMotion } = env;
  const { x, y, bays, overflow } = yard;
  drawSocketPad(env, { x, y, rx: 52, fill: 'rgba(170,152,120,.46)', kind: 'pr', townId });

  box(ctx, { x, y, z: 0, rx: 1.15, ry: 0.92, tall: 3, colour: '#9f8760' });
  box(ctx, { x: x - 0.72, y: y - 0.56, z: 3, rx: 0.36, ry: 0.32, tall: 13, colour: '#dfd3b8' });
  drawRoof(ctx, { x: x - 0.72, y: y - 0.56, rx: 0.44, ry: 0.40, baseZ: 16, height: 10, roofHex: yard.hasFailing ? '#9a4337' : '#3a6f82', style: 'hip', wallHex: '#dfd3b8' }, cam.scale);

  bays.forEach((pr, idx) => {
    const col = idx % 3;
    const row = Math.floor(idx / 3);
    const wx = x - 0.45 + col * 0.52;
    const wy = y + 0.08 + row * 0.48;
    drawPrWagon(ctx, { wx, wy, pr, t, still: reducedMotion });
  });
  if (overflow > 0) {
    box(ctx, { x: x + 0.76, y: y - 0.52, z: 3, rx: 0.28, ry: 0.24, tall: 9, colour: '#a47e4e' });
    drawRoof(ctx, { x: x + 0.76, y: y - 0.52, rx: 0.34, ry: 0.30, baseZ: 12, height: 6, roofHex: '#6c5234', style: 'gableX', wallHex: '#a47e4e' }, cam.scale);
  }
}

/** Healthy towns stay calm; warm gold marks ready finished work, amber/crimson glows when an agent needs you. */
export function drawMainHealthAtmosphere(env: RenderEnv, comp: Compound, t: number) {
  const { ctx, state, reducedMotion } = env;
  if (!comp.snap.founded) return;
  const attention = townAttention(state, comp.townId);
  if (attention === 'calm') return;
  const [sx, sy] = P(comp.cx, comp.cy, 2);
  const rx = Math.max(46, (comp.outerR || 3) * 26);
  const ry = rx * 0.5;
  const pulse = reducedMotion ? 1 : 0.78 + 0.22 * Math.sin(t * (attention === 'needs-you' ? 3.2 : 1.6));
  ctx.save();
  if (attention === 'needs-you') {
    ctx.strokeStyle = `rgba(245,158,11,${(0.75 * pulse).toFixed(2)})`;
    ctx.fillStyle = `rgba(245,158,11,${(0.14 * pulse).toFixed(2)})`;
    ctx.lineWidth = 2.4;
  } else {
    ctx.strokeStyle = `rgba(250,204,21,${(0.45 * pulse).toFixed(2)})`;
    ctx.fillStyle = `rgba(250,204,21,${(0.08 * pulse).toFixed(2)})`;
    ctx.lineWidth = 1.6;
  }
  ctx.beginPath();
  ctx.ellipse(sx, sy, rx, ry, 0, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();
  ctx.restore();
}

export function drawPipelineCourier(env: RenderEnv, courier: PipelineCourier, t: number) {
  const { ctx, reducedMotion } = env;
  if (courier.haul) return drawHorseCart(ctx, courier, courier.haul);
  const { x, y, color, carry } = courier;
  const bob = reducedMotion ? 0 : Math.abs(Math.sin(t * 7 + x * 2)) * 1.4;
  const [sx, sy] = P(x, y);
  ctx.save();
  ctx.fillStyle = 'rgba(0,0,0,.22)';
  ctx.beginPath(); ctx.ellipse(sx, sy, 8.5, 4.2, 0, 0, Math.PI * 2); ctx.fill();
  if (carry === 'orb') {
    ctx.fillStyle = color;
    ctx.globalAlpha = 0.28;
    ctx.beginPath(); ctx.ellipse(sx, sy - 4 - bob, 11, 5.5, 0, 0, Math.PI * 2); ctx.fill();
    ctx.globalAlpha = 1;
  }
  box(ctx, { x, y, z: 2.2 + bob * 0.4, rx: 0.16, ry: 0.14, tall: 4.5, colour: '#9c7442' });
  box(ctx, { x, y, z: 6.7 + bob * 0.4, rx: 0.12, ry: 0.11, tall: 3.2, colour: color });
  drawPennant(ctx, { x: x + 0.08, y: y - 0.06, baseZ: 9 + bob * 0.4, color, t, still: reducedMotion });
  ctx.restore();
}
