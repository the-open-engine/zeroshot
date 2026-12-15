/**
 * Paints a quiet `+N -M` tabular chip beside its agent, below its pill, easing gently in place and fading.
 * Skins only restyle the colors. It shows only at the detail tier and never over a placed label: it moves
 * clear or is not drawn.
 */
import { liveAgentPose } from '../../agent-motion';
import { settleFloaters } from '../../clip-feedback';
import { LABEL_CONFIG } from '../../constants';
import type { ExclusionBox } from '../../label-dom';
import { drawCanvasRoundedRect, toScreen } from '../../iso-primitives';
import type { LayerGeometry } from '../types';
import { floaterProgress, type EditFloater } from './model';

export interface FloaterStyle { added: string; removed: string; bg: string; border: string; font: string }

const MONO_FONT = 'ui-monospace, "SFMono-Regular", Menlo, monospace';

export const WORLD_FLOATER: FloaterStyle = {
  added: '#2d6e44',
  removed: '#a8443c',
  bg: 'rgba(250,247,241,.9)',
  border: 'rgba(23,20,17,.14)',
  font: MONO_FONT,
};

/** Height above the agent's feet where a chip starts, and its gentle upward drift below the agent's pill. */
const START_Z = 6;
const RISE_PX = 4;

/** Font sizes snap to half pixels: text is set at its real size, never scaled afterwards. */
const px = (size: number) => Math.max(8, Math.round(size * 2) / 2);

/** Opacity over a chip's life: a gentle fade in, a calm hold, then a smooth fade out. */
export function floaterAlpha(progress: number) {
  return Math.min(1, progress / 0.12, (1 - progress) / 0.38);
}

/** Floaters belong to the detail tier, where pills name files; at overview they would be specks over the town. */
export function floatersShown(labelMode: string | undefined, scale: number) {
  return labelMode !== 'off' && scale >= LABEL_CONFIG.zoom.detail;
}

/** Beside the agent first, then further right or below it: above sits the agent's own pill and its neighbours'. */
const SPOT_NUDGES: readonly (readonly [number, number])[] = [[0, 0], [1, 0], [0, 1], [1, 1], [-1, 1], [-1, 0], [2, 0], [0, -1]];

/**
 * Where a floater of `w`×`h` starting at `start` (left edge, vertical middle) can rise `rise` pixels without crossing any
 * placed label: its own spot, the nearest clear nudge of the box covering its whole path, or null when none is clear.
 */
export function floaterSpot(start: { x: number; y: number }, size: { w: number; h: number }, rise: number, labels: readonly ExclusionBox[]) {
  const path = { x: start.x + size.w / 2, y: start.y - rise / 2, w: size.w, h: size.h + rise };
  const [spot] = settleFloaters([path], labels, SPOT_NUDGES);
  return spot ? { x: spot.x - size.w / 2, y: spot.y + rise / 2 } : null;
}

function floaterParts(item: EditFloater, style: FloaterStyle) {
  const parts: { text: string; color: string }[] = [];
  if (item.added) parts.push({ text: `+${item.added}`, color: style.added });
  if (item.removed) parts.push({ text: `-${item.removed}`, color: style.removed });
  return parts;
}

export function paintFloater(g: LayerGeometry, item: EditFloater, style: FloaterStyle) {
  const env = g._env;
  const progress = floaterProgress(item, env.nowMs);
  if (progress === null || !floatersShown(env.state.labelMode, g.cam.scale)) return;
  // Under reduced motion it neither rises nor fades: a still tag for its window.
  const still = env.reducedMotion;
  const at = liveAgentPose(env.state, item.agentId) ?? item;
  const s = Math.max(0.8, Math.min(1.25, g.cam.scale));
  const [sx, sy] = toScreen(g.cam, at.x, at.y, START_Z);
  const fullRise = still ? 0 : RISE_PX * s;
  const parts = floaterParts(item, style);
  const ctx = g.ctx;
  ctx.save();
  ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0);
  const size = px(9.5 * s), gap = 4 * s, padX = 5 * s;
  const h = Math.round(size + 5 * s);
  ctx.font = `500 ${size}px ${style.font}`;
  const widths = parts.map(part => ctx.measureText(part.text).width);
  const w = Math.round(widths.reduce((sum, width) => sum + width, 0) + gap * (parts.length - 1) + padX * 2);
  const spot = floaterSpot({ x: sx + 9 * s - padX, y: sy }, { w, h }, fullRise, env.state.lastPlacedLabels ?? []);
  if (spot) {
    ctx.globalAlpha *= still ? 1 : floaterAlpha(progress);
    ctx.textBaseline = 'middle'; ctx.textAlign = 'left';
    const y = Math.round(spot.y - fullRise * (1 - (1 - progress) ** 2));
    drawCanvasRoundedRect(ctx, { x: Math.round(spot.x) + 0.5, y: Math.round(y - h / 2) + 0.5, w, h, r: 3.5 * s });
    ctx.fillStyle = style.bg; ctx.fill();
    ctx.strokeStyle = style.border; ctx.lineWidth = 1; ctx.stroke();
    let x = Math.round(spot.x + padX);
    parts.forEach((part, i) => {
      ctx.fillStyle = part.color; ctx.fillText(part.text, x, y + 0.5);
      x = Math.round(x + widths[i] + gap);
    });
  }
  ctx.restore();
}

export function drawEditFloater(g: LayerGeometry, item: EditFloater, _t: number) {
  paintFloater(g, item, WORLD_FLOATER);
}
