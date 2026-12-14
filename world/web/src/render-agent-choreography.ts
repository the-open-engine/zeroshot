/** File-doorstep relocation at L2 Village zoom, honest posture props, diegetic health, walk wakes, and sub-agent drones. */
import { liveAgentPose, type LiveExternalAgent } from './agent-motion';
import {
  collectExternalTargets,
  resolveAgentPose,
  resolveCompoundAgentPoses,
  type ResolvedAgentPose,
} from './agent-choreography-poses';
import { collisionTownId } from './layers/collisions/model';
import type { LiveDrone } from './drone-motion';
import { P, poly } from './iso-primitives';
import type { AgentHealthFlags, AgentPosture } from './layers/pipeline/types';
import type { CompoundVillageFrame } from './village-model';
import type { CanvasStyle } from './skin-types';
import type { Compound, RenderEnv } from './world-types';

export { collectExternalTargets, resolveAgentPose, resolveCompoundAgentPoses, type ResolvedAgentPose };

function zoomClamp(scale: number, ceiling: number, floor: number) {
  return Math.min(1, Math.max(floor, ceiling / Math.max(1, scale)));
}

function canvasStyleOf(env: RenderEnv): CanvasStyle {
  return env.state.activeSkin?.tokens?.canvas?.style ?? 'atlas';
}

function drawNeedsInputBeam(ctx: CanvasRenderingContext2D, sx: number, sy: number, opts: { t: number; still: boolean; style: CanvasStyle }) {
  const { t, still, style } = opts;
  const pulse = still ? 0.85 : 0.72 + 0.28 * Math.sin(t * 5);
  const grad = ctx.createLinearGradient(sx, sy - 6, sx, sy - 86);
  const hue = style === 'cad' ? '56,189,248' : '253,224,71';
  grad.addColorStop(0, `rgba(${hue},${(0.55 * pulse).toFixed(2)})`);
  grad.addColorStop(0.65, `rgba(${hue},${(0.22 * pulse).toFixed(2)})`);
  grad.addColorStop(1, `rgba(${hue},0)`);
  ctx.save();
  ctx.fillStyle = grad;
  ctx.fillRect(sx - 3.5, sy - 86, 7, 80);
  const dy = sy - 66 - (still ? 0 : Math.sin(t * 4.2) * 3);
  const diamond = style === 'cad'
    ? { fill: 'rgba(56,189,248,.16)', stroke: '#38bdf8', lw: 1 }
    : style === 'tactical'
      ? { fill: 'rgba(253,224,71,.28)', stroke: '#fde047', lw: 1.1 }
      : { fill: '#fde047', stroke: '#78350f', lw: 1.1 };
  poly(ctx, [[sx, dy - 6], [sx + 5, dy], [sx, dy + 6], [sx - 5, dy]], diamond.fill, diamond.stroke, diamond.lw);
  ctx.restore();
}

interface PostureCtx { sx: number; sy: number; ux: number; uy: number; dist: number; t: number; still: boolean }

const POSTURE_PAINTERS: Partial<Record<AgentPosture, (ctx: CanvasRenderingContext2D, p: PostureCtx) => void>> = {
  reading(ctx, { sx, sy, ux, uy, dist }) {
    const reach = Math.min(34, dist * 0.82);
    const ex = sx + ux * reach;
    const ey = sy - 10 + uy * reach;
    ctx.fillStyle = 'rgba(56,217,245,.20)';
    ctx.beginPath(); ctx.moveTo(sx, sy - 10); ctx.lineTo(ex - uy * 10, ey + ux * 10); ctx.lineTo(ex + uy * 10, ey - ux * 10); ctx.closePath(); ctx.fill();
  },
  editing(ctx, { sx, sy, ux, uy, t, still }) {
    if (still) return;
    for (let k = 0; k < 3; k++) {
      const ph = (t * 3.2 + k * 0.33) % 1;
      ctx.fillStyle = k === 0 ? '#fde047' : '#fb923c';
      ctx.globalAlpha = 1 - ph;
      ctx.beginPath(); ctx.arc(sx + ux * (6 + ph * 14) + Math.sin(ph * 9 + k) * 3, sy - 12 + uy * (6 + ph * 10) - ph * 8, 1.9, 0, Math.PI * 2); ctx.fill();
    }
  },
  testing(ctx, { sx, sy, t, still }) {
    const r = still ? 11 : 8 + ((t * 14) % 9);
    ctx.strokeStyle = 'rgba(74,222,128,.65)'; ctx.lineWidth = 1.4;
    ctx.beginPath(); ctx.ellipse(sx, sy, r, r * 0.5, 0, 0, Math.PI * 2); ctx.stroke();
  },
  planning(ctx, { sx, sy }) {
    ctx.fillStyle = '#f5eedc'; ctx.strokeStyle = '#38bdf8'; ctx.lineWidth = 1;
    ctx.fillRect(sx + 6, sy - 20, 7, 9); ctx.strokeRect(sx + 6, sy - 20, 7, 9);
  },
  thinking(ctx, { sx, sy, t, still }) {
    if (still) return;
    for (let i = 0; i < 3; i++) {
      const a = t * 3 + i * 2.1;
      ctx.fillStyle = 'rgba(196,181,253,.82)';
      ctx.beginPath(); ctx.arc(sx + Math.cos(a) * 6, sy - 24 + Math.sin(a) * 2.5, 1.5, 0, Math.PI * 2); ctx.fill();
    }
  },
};

function drawPostureCue(
  ctx: CanvasRenderingContext2D,
  pose: ResolvedAgentPose,
  at: { originX: number; originY: number; scale: number; t: number; still: boolean },
) {
  const painter = POSTURE_PAINTERS[pose.posture === 'running' ? 'testing' : pose.posture]; // Any shell command keeps the busy ring.
  if (!painter) return;
  const [tx, ty] = P(pose.targetX, pose.targetY, 10);
  const dx = tx - at.originX;
  const dy = ty - at.originY;
  const rawDist = Math.hypot(dx, dy) || 1;
  ctx.save();
  painter(ctx, { sx: 0, sy: 0, ux: dx / rawDist, uy: dy / rawDist, dist: rawDist / at.scale, t: at.t, still: at.still });
  ctx.restore();
}

function drawContextHighBadge(ctx: CanvasRenderingContext2D, sx: number, sy: number, style: CanvasStyle) {
  if (style === 'cad') {
    ctx.strokeStyle = '#fbbf24'; ctx.lineWidth = 1;
    ctx.strokeRect(sx - 9, sy - 14, 5.5, 6.5);
    return;
  }
  if (style === 'tactical') {
    ctx.fillStyle = 'rgba(245,158,11,.24)'; ctx.strokeStyle = '#fbbf24'; ctx.lineWidth = 1;
    ctx.beginPath(); ctx.roundRect(sx - 9, sy - 14, 5.5, 6.5, 1.5); ctx.fill(); ctx.stroke();
    return;
  }
  ctx.fillStyle = 'rgba(245,158,11,.32)';
  ctx.beginPath(); ctx.arc(sx - 6, sy - 11, 6.5, 0, Math.PI * 2); ctx.fill();
  ctx.fillStyle = '#f59e0b'; ctx.strokeStyle = '#78350f'; ctx.lineWidth = 1;
  ctx.beginPath(); ctx.roundRect(sx - 9, sy - 14.5, 6, 7, 1.8); ctx.fill(); ctx.stroke();
}

function drawRateLimitAura(ctx: CanvasRenderingContext2D, at: { sx: number; sy: number; t: number; still: boolean; style: CanvasStyle }) {
  const { sx, sy, t, still, style } = at;
  const pulse = still ? 1 : 0.88 + 0.12 * Math.sin(t * 4);
  ctx.fillStyle = style === 'cad' ? 'rgba(251,191,36,.06)' : 'rgba(251,191,36,.13)';
  ctx.strokeStyle = style === 'tactical' ? 'rgba(56,217,245,.82)' : 'rgba(251,191,36,.82)';
  ctx.lineWidth = style === 'cad' ? 0.9 : 1.25;
  ctx.setLineDash([3, 3]);
  ctx.beginPath(); ctx.ellipse(sx, sy - 9, 11 * pulse, 13.5 * pulse, 0, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
  ctx.setLineDash([]);
}

function drawHealthBodyLanguage(
  ctx: CanvasRenderingContext2D,
  flags: AgentHealthFlags,
  at: { sx: number; sy: number; t: number; still: boolean; style: CanvasStyle },
) {
  const { sx, sy, t, still, style } = at;
  ctx.save();
  if (flags.contextHigh) drawContextHighBadge(ctx, sx, sy, style);
  if (flags.rateLimited) drawRateLimitAura(ctx, at);
  if (flags.retrying && !still) {
    const a = t * 5.2;
    ctx.strokeStyle = '#f97316'; ctx.lineWidth = 1.4;
    ctx.beginPath(); ctx.arc(sx, sy - 18, 7.5, a, a + Math.PI * 1.2); ctx.stroke();
  }
  if (flags.stalled) {
    ctx.fillStyle = '#fbbf24'; ctx.font = 'bold 11px sans-serif'; ctx.textAlign = 'center';
    ctx.fillText('?', sx, sy - 25);
  }
  if (flags.needsInput) drawNeedsInputBeam(ctx, sx, sy, { t, still, style });
  ctx.restore();
}

export function drawAgentWalkWake(env: RenderEnv, agent: LiveExternalAgent, _skinId = 'world') {
  const { wake } = agent;
  if (!wake.length) return;
  const { ctx, nowMs } = env;
  const style = canvasStyleOf(env);
  ctx.save();
  for (let i = 0; i < wake.length; i++) {
    const p = wake[i];
    const age = Math.max(0, Math.min(1, (nowMs - p.atMs) / 850));
    const fade = (1 - age) * (1 - age);
    if (fade <= 0.03) continue;
    const [px, py] = P(p.x, p.y, 1);
    const driftX = Math.sin(i * 2.3 + p.atMs * 0.01) * 1.9 * age;
    const driftY = -age * 4.4;
    if (style === 'tactical') {
      ctx.globalAlpha = fade * 0.72;
      ctx.fillStyle = '#62f0ff';
      ctx.beginPath(); ctx.arc(px + driftX, py - 2 + driftY, Math.max(0.6, 2.2 * (1 - age * 0.7)), 0, Math.PI * 2); ctx.fill();
    } else if (style === 'cad') {
      ctx.globalAlpha = fade * 0.65;
      ctx.strokeStyle = '#56ccff';
      ctx.lineWidth = 0.9;
      ctx.beginPath(); ctx.arc(px, py, 1.5 + age * 1.8, 0, Math.PI * 2); ctx.stroke();
    } else {
      const r = 1.8 + age * 3.1;
      ctx.globalAlpha = fade * 0.42;
      ctx.fillStyle = i % 2 ? '#e8dec9' : '#d5c5a8';
      ctx.beginPath(); ctx.arc(px + driftX, py + driftY, r, 0, Math.PI * 2); ctx.fill();
    }
  }
  ctx.restore();
}

export function drawAgentScanPulse(env: RenderEnv, agent: LiveExternalAgent) {
  const pulse = agent.scanPulse;
  if (!pulse) return;
  const u = (env.nowMs - pulse.atMs) / Math.max(1, pulse.durationMs);
  if (u < 0 || u >= 1) return;
  const alpha = Math.sin(u * Math.PI) * 0.72;
  const { ctx } = env;
  const [ax, ay] = P(pulse.fromX, pulse.fromY, 11);
  const [bx, by] = P(pulse.toX, pulse.toY, 8);
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.strokeStyle = '#38d9f5';
  ctx.lineWidth = 1.4;
  ctx.setLineDash([4, 3]);
  ctx.beginPath(); ctx.moveTo(ax, ay); ctx.lineTo(bx, by); ctx.stroke();
  ctx.setLineDash([]);
  ctx.beginPath(); ctx.ellipse(bx, by + 6, 4 + u * 10, (4 + u * 10) * 0.5, 0, 0, Math.PI * 2); ctx.stroke();
  ctx.restore();
}
function drawRibbonFlag(ctx: CanvasRenderingContext2D, color: string, style: CanvasStyle, wave: number) {
  if (style === 'cad') {
    ctx.strokeStyle = color; ctx.lineWidth = 0.9;
    ctx.beginPath(); ctx.moveTo(5, -12); ctx.lineTo(5, -22); ctx.lineTo(12, -19.5); ctx.lineTo(5, -17); ctx.stroke();
    return;
  }
  ctx.strokeStyle = style === 'tactical' ? '#94a3b8' : '#3a2e22';
  ctx.lineWidth = 1;
  ctx.beginPath(); ctx.moveTo(5, -12); ctx.lineTo(5, -23); ctx.stroke();
  poly(ctx, [[5, -23], [12.5, -20.5 + wave], [5, -18]], color);
}

export function drawAgentOverlays(env: RenderEnv, pose: ResolvedAgentPose, t: number, _skinId = 'world') {
  const { ctx, reducedMotion, cam } = env;
  const style = canvasStyleOf(env);
  const [sx, sy] = P(pose.x, pose.y);
  const s = pose.onFile ? zoomClamp(cam.scale, 2.7, 0.48) : zoomClamp(cam.scale, 2.8, 0.65);
  ctx.save();
  ctx.translate(sx, sy);
  ctx.scale(s, s);
  if (pose.ribbonColor) {
    const wave = reducedMotion ? 0 : Math.sin(t * 5 + pose.x) * 1.1;
    drawRibbonFlag(ctx, pose.ribbonColor, style, wave);
  }
  if (!pose.walking) drawPostureCue(ctx, pose, { originX: sx, originY: sy, scale: s, t, still: reducedMotion });
  drawHealthBodyLanguage(ctx, pose.flags, { sx: 0, sy: 0, t, still: reducedMotion, style });
  ctx.restore();
}

export function drawCrewHealthOverlays(
  env: RenderEnv,
  spec: { x: number; y: number; flags: AgentHealthFlags; skinId: string },
  t: number,
) {
  const { flags } = spec;
  if (!flags.contextHigh && !flags.rateLimited && !flags.retrying && !flags.stalled && !flags.needsInput) return;
  const { ctx, reducedMotion, cam } = env;
  const style = canvasStyleOf(env);
  const [sx, sy] = P(spec.x, spec.y);
  const s = zoomClamp(cam.scale, 2.8, 0.65);
  ctx.save();
  ctx.translate(sx, sy);
  ctx.scale(s, s);
  drawHealthBodyLanguage(ctx, flags, { sx: 0, sy: 0, t, still: reducedMotion, style });
  ctx.restore();
}

const DRONE_PALETTES: Record<CanvasStyle, { line: string; body: string; edge: string; core: string }> = {
  atlas: { line: 'rgba(56,189,248,.62)', body: '#38bdf8', edge: '#0f172a', core: '#ffffff' },
  tactical: { line: 'rgba(98,240,255,.70)', body: '#38d9f5', edge: '#0f172a', core: '#ffffff' },
  cad: { line: 'rgba(98,240,255,.70)', body: 'rgba(74,232,154,.18)', edge: '#4ae89a', core: '#4ae89a' },
};

function dronePalette(action: string | undefined, style: CanvasStyle) {
  const base = DRONE_PALETTES[style];
  if (!action) return base;
  if (/\b(?:edit|write|patch|replace|create|modify|save)\b/i.test(action)) {
    return { ...base, line: 'rgba(251,146,60,.68)', body: style === 'cad' ? 'rgba(251,146,60,.22)' : '#fb923c', edge: style === 'cad' ? '#fb923c' : base.edge };
  }
  if (/\b(?:test|pytest|vitest|cargo|npm|jest|lint|check|build)\b/i.test(action)) {
    return { ...base, line: 'rgba(74,222,128,.68)', body: style === 'cad' ? 'rgba(74,222,128,.22)' : '#4ade80', edge: style === 'cad' ? '#4ade80' : base.edge };
  }
  return base;
}

export function drawLiveDrone(env: RenderEnv, drone: LiveDrone, _skinId: string, t: number) {
  const { ctx, reducedMotion, cam } = env;
  const k = zoomClamp(cam.scale, 2.0, 0.36);
  const [px, py] = P(drone.parentX, drone.parentY, 12 * k);
  const pal = dronePalette(drone.action, canvasStyleOf(env));
  const r = 4.2 * k;
  const bob = reducedMotion ? 7 : 7 + Math.sin(t * 6 + drone.index * 1.7) * 1.6;
  const hover = (bob + drone.arcLift) * k;
  const [sx, sy] = P(drone.x, drone.y, hover);
  ctx.save();
  ctx.globalAlpha *= drone.alpha;
  ctx.strokeStyle = pal.line; ctx.lineWidth = 1.15 * k; ctx.setLineDash([3 * k, 3 * k]);
  ctx.beginPath(); ctx.moveTo(px, py); ctx.lineTo(sx, sy); ctx.stroke();
  ctx.setLineDash([]);
  poly(ctx, [[sx, sy - r], [sx + r, sy], [sx, sy + r * 0.9], [sx - r, sy]], pal.body, pal.edge, Math.max(0.45, k));
  ctx.fillStyle = pal.core;
  ctx.beginPath(); ctx.arc(sx, sy - 0.3 * k, 1.2 * k, 0, Math.PI * 2); ctx.fill();
  ctx.restore();
}

function drawGhostCopyRing(ctx: CanvasRenderingContext2D, sx: number, sy: number, opts: { style: CanvasStyle; k: number }) {
  const { style, k } = opts;
  ctx.fillStyle = style === 'cad' ? 'rgba(251,191,36,.06)' : 'rgba(245,158,11,.13)';
  ctx.strokeStyle = 'rgba(245,158,11,.85)';
  ctx.lineWidth = 1.25 * k;
  ctx.setLineDash([3.2 * k, 2.6 * k]);
  ctx.beginPath(); ctx.ellipse(sx, sy, 12.5 * k, 6.2 * k, 0, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
  ctx.setLineDash([]);
}

function drawGhostCopyBadge(ctx: CanvasRenderingContext2D, cx: number, cy: number, opts: { style: CanvasStyle; k: number }) {
  const { style, k } = opts;
  const stroke = style === 'atlas' ? '#92400e' : '#fbbf24';
  const backFill = style === 'cad' ? 'rgba(251,191,36,.12)' : 'rgba(251,191,36,.42)';
  const frontFill = style === 'cad' ? 'rgba(251,191,36,.22)' : 'rgba(253,224,71,.86)';
  ctx.fillStyle = backFill;
  ctx.strokeStyle = stroke;
  ctx.lineWidth = Math.max(0.45, 0.95 * k);
  ctx.beginPath(); ctx.roundRect(cx - 5.5 * k, cy - 4.5 * k, 6.5 * k, 8 * k, 1.2 * k); ctx.fill(); ctx.stroke();
  ctx.fillStyle = frontFill;
  ctx.beginPath(); ctx.roundRect(cx - 1.5 * k, cy - 2.5 * k, 6.5 * k, 8 * k, 1.2 * k); ctx.fill(); ctx.stroke();
}

export function drawWorktreeSoftOverlaps(
  env: RenderEnv,
  spec: { comp: Compound; frame?: CompoundVillageFrame; skinId: string },
  t: number,
) {
  const { ctx, state, reducedMotion, cam } = env;
  if (!state.tlLive) return;
  const soft = (state.collisions || []).filter(
    (c) => c.scope === 'crossWorktree' && c.severity === 'file' && collisionTownId(state.factories, c) === spec.comp.townId,
  );
  if (!soft.length) return;
  const style = canvasStyleOf(env);
  const poses = new Map(resolveCompoundAgentPoses(spec.comp, spec.frame).map(({ item, pose }) => {
    const live = liveAgentPose(state, item.a.id);
    return [item.a.id, live ? { ...pose, x: live.x, y: live.y } : pose];
  }));
  const pulse = reducedMotion ? 0.8 : 0.6 + 0.35 * Math.sin(t * 4);
  const k = zoomClamp(cam.scale, 2.0, 0.36);
  ctx.save();
  for (const c of soft) {
    const pts = c.agents.map((a) => (a.agentId ? poses.get(a.agentId) : undefined)).filter((p): p is ResolvedAgentPose => Boolean(p));
    if (pts.length < 2) continue;
    const [ax, ay] = P(pts[0].x, pts[0].y, 9 * k);
    const [bx, by] = P(pts[1].x, pts[1].y, 9 * k);
    const mx = (ax + bx) * 0.5;
    const my = (ay + by) * 0.5 - 24 * k;
    ctx.strokeStyle = `rgba(245,158,11,${pulse.toFixed(2)})`;
    ctx.lineWidth = 1.6 * k;
    ctx.setLineDash([4.5 * k, 3.5 * k]);
    ctx.beginPath(); ctx.moveTo(ax, ay); ctx.quadraticCurveTo(mx, my, bx, by); ctx.stroke();
    ctx.setLineDash([]);
    drawGhostCopyBadge(ctx, 0.25 * ax + 0.5 * mx + 0.25 * bx, 0.25 * ay + 0.5 * my + 0.25 * by, { style, k });
    for (const p of pts) {
      const [px, py] = P(p.x, p.y, 0);
      drawGhostCopyRing(ctx, px, py, { style, k });
    }
  }
  ctx.restore();
}
