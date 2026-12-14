/** Orbital and Blueprint skin-native renderers for pipeline landmarks and town health glow. */
import { type TownId } from '../../repository-bindings.js';
import { townAttention } from '../../needs-you';
import type { SkinGeometry } from '../../skin-geometry';
import type { Compound } from '../../world-types';
import type { PipelineCourier } from './couriers';
import type { BacklogDepot, PipelinePr, PrYard } from './types';

const PR_COLORS: Record<PipelinePr['bayState'], string> = {
  draft: '#7b8fa4',
  checking: '#38d9f5',
  ready: '#38e089',
  failing: '#ff5c5c',
  blocked: '#f5b638',
  stale: '#64748b',
  open: '#56ccff',
};

function prBayCoords(yard: PrYard, idx: number): [number, number] {
  return [yard.x - 0.45 + (idx % 3) * 0.52, yard.y + 0.08 + Math.floor(idx / 3) * 0.48];
}

function drawSkinTownGlow(g: SkinGeometry, comp: Compound, t: number, dashed: boolean) {
  if (!comp.snap.founded) return;
  const attention = townAttention(g._env.state, comp.townId);
  if (attention === 'calm') return;
  const rx = Math.max(44, (comp.outerR || 3) * 24);
  const ry = rx * 0.5;
  const pulse = g.still.matches ? 1 : 0.8 + 0.2 * Math.sin(t * (attention === 'needs-you' ? 3.2 : 1.6));
  const color = attention === 'needs-you' ? '#f5b638' : '#fde047';
  g.softGlow({ x: comp.cx, y: comp.cy, z: 2, rx: rx * pulse, ry: ry * pulse, color, alpha: attention === 'needs-you' ? 0.22 : 0.12 });
  g.energyRing({ x: comp.cx, y: comp.cy, z: 2, rx, ry, color, lw: attention === 'needs-you' ? 2.1 : 1.4, dash: dashed ? [4, 3] : null });
}

export const STARCRAFT_PIPELINE_HOOKS = Object.freeze({
  drawBacklogDepot(g: SkinGeometry, depot: BacklogDepot, _townId: TownId, t: number) {
    const { x, y, tier, items } = depot;
    g.glowEllipse({ x, y, rx: 40, ry: 20, color: '#1b2b3d', alpha: 0.76 });
    g.energyRing({ x, y, rx: 40, ry: 20, color: 'rgba(56,217,245,.38)', lw: 1.1, dash: [4, 3] });
    g.slopedBox({ x: x - 0.14, y: y - 0.12, rx: 0.56 + tier * 0.06, ry: 0.46 + tier * 0.05, topRx: 0.42, topRy: 0.34, h: 12 + tier * 4, color: '#46586b', stroke: '#18222e' });
    g.hazardBand({ a: [x - 0.6, y + 0.38], b: [x + 0.32, y + 0.38], z0: 0, z1: 4, stripes: 4 });
    const count = Math.min(4, Math.max(1, depot.readyCount));
    for (let i = 0; i < count; i++) {
      const cx = x + 0.38 + (i % 2) * 0.42;
      const cy = y - 0.50 + Math.floor(i / 2) * 0.42;
      const urgent = items[i]?.priorityRank === 0;
      g.hexPrism({ x: cx, y: cy, rx: 0.16, ry: 0.16, h: 9, color: urgent ? '#ff5c5c' : '#38d9f5', stroke: '#102030' });
      g.glowEllipse({ x: cx, y: cy, z: 9.5, rx: 5, ry: 2.5, color: urgent ? '#ff5c5c' : '#62f0ff', alpha: g.still.matches ? 0.5 : 0.4 + 0.25 * Math.sin(t * 4 + i) });
    }
  },
  drawPrYard(g: SkinGeometry, yard: PrYard, _townId: TownId, t: number) {
    const { x, y, bays } = yard;
    g.glowEllipse({ x, y, rx: 48, ry: 24, color: '#162332', alpha: 0.8 });
    g.energyRing({ x, y, rx: 48, ry: 24, color: yard.hasFailing ? 'rgba(255,92,92,.55)' : 'rgba(56,217,245,.45)', lw: 1.3 });
    g.slopedBox({ x: x - 0.72, y: y - 0.56, rx: 0.38, ry: 0.32, topRx: 0.26, topRy: 0.22, h: 15, color: '#4f6278', stroke: '#18222e' });
    bays.forEach((pr, idx) => {
      const [wx, wy] = prBayCoords(yard, idx);
      const col = PR_COLORS[pr.bayState];
      g.energyRing({ x: wx, y: wy, rx: 11, ry: 5.5, color: col, lw: 1.1, dash: pr.bayState === 'draft' ? [3, 3] : null });
      g.slopedBox({ x: wx, y: wy, z: 2, rx: 0.20, ry: 0.15, topRx: 0.12, topRy: 0.10, h: 7, color: '#586d82', stroke: '#18222e' });
      g.glowEllipse({ x: wx, y: wy, z: 9.5, rx: 5, ry: 2.5, color: pr.ribbonColor || col, alpha: 0.78 });
      if (pr.bayState === 'checking' && !g.still.matches) {
        g.beam({ x1: wx, y1: wy, z1: 24, x2: wx, y2: wy, z2: 8, color: '#38d9f5', lw: 1.6, alpha: 0.55 });
      }
      if (pr.bayState === 'failing' && !g.still.matches) {
        g.sparkBurst({ x: wx, y: wy, z: 10, t, seed: pr.number, color: '#ff5c5c', count: 4 });
      }
    });
  },
  drawMainHealthAtmosphere(g: SkinGeometry, comp: Compound, t: number) {
    drawSkinTownGlow(g, comp, t, false);
  },
  drawPipelineCourier(g: SkinGeometry, courier: PipelineCourier, t: number) {
    const hover = g.still.matches ? 5 : 5 + Math.sin(t * 6 + courier.x * 3) * 1.5;
    g.softGlow({ x: courier.x, y: courier.y, rx: 7, ry: 3.5, color: courier.color, alpha: 0.35 });
    g.slopedBox({ x: courier.x, y: courier.y, z: hover, rx: 0.16, ry: 0.14, topRx: 0.1, topRy: 0.09, h: 4.5, color: '#586f86', stroke: '#141e2a' });
    g.glowEllipse({ x: courier.x, y: courier.y, z: hover + 5, rx: 4.2, ry: 2.1, color: courier.color, alpha: 0.9 });
  },
});

export const BLUEPRINT_PIPELINE_HOOKS = Object.freeze({
  drawBacklogDepot(g: SkinGeometry, depot: BacklogDepot) {
    const { x, y, tier } = depot;
    g.wireBox({ x, y, rx: 0.62, ry: 0.50, h: 10 + tier * 4, stroke: '#ffc44a', fill: 'rgba(255,196,74,.10)', lw: 1.2 });
    const bars = Math.min(4, Math.max(1, depot.readyCount));
    for (let i = 0; i < bars; i++) {
      g.wireBox({ x: x + 0.48 + (i % 2) * 0.34, y: y - 0.32 + Math.floor(i / 2) * 0.34, rx: 0.13, ry: 0.13, h: 6 + i, stroke: '#56ccff', fill: 'rgba(86,204,255,.16)', lw: 1 });
    }
  },
  drawPrYard(g: SkinGeometry, yard: PrYard) {
    const { x, y, bays } = yard;
    g.wireBox({ x, y, rx: 1.15, ry: 0.90, h: 3, stroke: 'rgba(86,204,255,.65)', fill: 'rgba(86,204,255,.06)', lw: 1 });
    bays.forEach((pr, idx) => {
      const [wx, wy] = prBayCoords(yard, idx);
      g.wireBox({ x: wx, y: wy, z: 3, rx: 0.18, ry: 0.15, h: 8, stroke: PR_COLORS[pr.bayState], fill: 'rgba(86,204,255,.12)', lw: 1.15 });
    });
  },
  drawMainHealthAtmosphere(g: SkinGeometry, comp: Compound, t: number) {
    drawSkinTownGlow(g, comp, t, true);
  },
  drawPipelineCourier(g: SkinGeometry, courier: PipelineCourier) {
    const [px, py] = g.P(courier.x, courier.y, 6);
    g.ctx.save();
    g.ctx.fillStyle = courier.color;
    g.ctx.strokeStyle = '#e4f3ff';
    g.ctx.lineWidth = 1.1;
    g.ctx.beginPath();
    g.ctx.moveTo(px, py - 4.5); g.ctx.lineTo(px + 5, py); g.ctx.lineTo(px, py + 4.5); g.ctx.lineTo(px - 5, py);
    g.ctx.closePath(); g.ctx.fill(); g.ctx.stroke();
    g.ctx.restore();
  },
});

export { pipelineSkin } from './skin-hooks';
