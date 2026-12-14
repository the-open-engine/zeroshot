/** Trees, builders/workers, campfires, benches, lantern posts, and external coding agents. */
import { type TownId } from './repository-bindings.js';
import { groundShadow, radialGlow } from './lighting/index';
import type { Camp, Seat } from './layout/types.js';
import type { AgentMotionVisual, SkinnedAgent } from './skin-types.js';
import type { AppState, Compound, RenderEnv } from './world-types.js';
import { isoScreenDir } from './agent-path.js';
import { TONE } from './constants.js';
import { harnessMeta } from './format.js';
import { box, P, poly } from './iso-primitives.js';
import { mixHex, shade } from './math.js';

export function drawTree(ctx: CanvasRenderingContext2D, x: number, y: number, variant: number) {
  const [sx, sy] = P(x + 0.5, y + 0.5);
  groundShadow(ctx, {x: x + 0.5, y: y + 0.5, rx: 0.18, ry: 0.18, height: variant ? 33 : 42});
  ctx.fillStyle = '#68472b'; ctx.fillRect(sx - 2, sy - 11, 4, 11);
  if (variant) {
    ctx.fillStyle = '#3d7440'; ctx.beginPath(); ctx.arc(sx - 5, sy - 18, 9, 0, 7); ctx.arc(sx + 6, sy - 17, 8, 0, 7); ctx.fill();
    ctx.fillStyle = '#4f8c4e'; ctx.beginPath(); ctx.arc(sx, sy - 23, 10, 0, 7); ctx.fill();
  } else {
    poly(ctx, [[sx - 12, sy - 9], [sx + 12, sy - 9], [sx, sy - 32]], '#3b7341');
    poly(ctx, [[sx - 9, sy - 22], [sx + 9, sy - 22], [sx, sy - 42]], '#4a874d');
  }
}

interface WalkPose {
  walking: boolean;
  hop: number;
  tilt: number;
  sx: number;
  sy: number;
  footL: number;
  footR: number;
  footShift: number;
  cloakSway: number;
  faceSign: number;
  settle: number;
}

function computeWalkPose(motion: AgentMotionVisual | undefined, idleLift: number, reducedMotion: boolean): WalkPose {
  if (motion?.walking) {
    const faceSign = motion.faceX < -0.05 ? -1 : 1;
    if (reducedMotion) {
      return { walking: true, hop: 0, tilt: 0, sx: 1, sy: 1, footL: 0, footR: 0, footShift: 0, cloakSway: 0, faceSign, settle: 0 };
    }
    const amp = Math.max(0, Math.min(1, motion.speedNorm));
    const s = Math.sin(motion.stepPhase);
    const absS = Math.abs(s);
    return {
      walking: true,
      hop: absS * 2.6 * amp,
      tilt: (0.08 + s * 0.14) * amp,
      sx: 1 - absS * 0.06 * amp,
      sy: 1 + absS * 0.07 * amp,
      footL: Math.max(0, s) * 2.3 * amp,
      footR: Math.max(0, -s) * 2.3 * amp,
      footShift: s * 0.95 * amp,
      cloakSway: Math.sin(motion.stepPhase - 0.55) * 1.15 * amp,
      faceSign,
      settle: 0,
    };
  }
  if (motion && motion.settle < 1 && !reducedMotion) {
    const u = motion.settle;
    const bump = Math.sin(u * Math.PI * 1.5) * (1 - u);
    return {
      walking: false,
      hop: Math.max(0, -bump) * 1.1,
      tilt: 0,
      sx: 1 + bump * 0.16,
      sy: 1 - bump * 0.14,
      footL: 0,
      footR: 0,
      footShift: 0,
      cloakSway: 0,
      faceSign: motion.faceX < -0.05 ? -1 : 1,
      settle: u,
    };
  }
  return { walking: false, hop: idleLift, tilt: 0, sx: 1, sy: 1, footL: 0, footR: 0, footShift: 0, cloakSway: 0, faceSign: 1, settle: 1 };
}

function drawGroundShadow(ctx: CanvasRenderingContext2D, hop: number, baseRx = 6.8) {
  const rx = Math.max(4.4, baseRx - hop * 0.55);
  const alpha = Math.max(0.11, 0.22 - hop * 0.028);
  ctx.fillStyle = `rgba(0,0,0,${alpha.toFixed(2)})`;
  ctx.beginPath();
  ctx.ellipse(0, 0, rx, rx * 0.48, 0, 0, 7);
  ctx.fill();
}

function drawSteppingBoots(ctx: CanvasRenderingContext2D, pose: WalkPose, col = '#4a3b2f') {
  ctx.fillStyle = col;
  ctx.beginPath();
  ctx.roundRect(-2.7 + pose.footShift, -5.4 - pose.footL, 2.35, 5.2, 1.1);
  ctx.roundRect(0.35 - pose.footShift, -5.4 - pose.footR, 2.35, 5.2, 1.1);
  ctx.fill();
}

function drawAnimatedHumanoid(
  ctx: CanvasRenderingContext2D,
  pose: WalkPose,
  opts: { shadowRx: number; bootCol: string },
  drawBody: () => void,
) {
  drawGroundShadow(ctx, pose.hop, opts.shadowRx);
  ctx.save();
  ctx.translate(0, -pose.hop);
  if (pose.faceSign < 0) ctx.scale(-1, 1);
  ctx.scale(pose.sx, pose.sy);
  ctx.rotate(pose.tilt);
  drawSteppingBoots(ctx, pose, opts.bootCol);
  drawBody();
  ctx.restore();
}

function drawFigureProps(ctx: CanvasRenderingContext2D, top: number, opts: { verifier?: boolean; harnessColor?: string | null; workPhase?: number; carry?: string | null; reducedMotion: boolean }) {
  if (opts.harnessColor) {
    ctx.fillStyle = opts.harnessColor;
    ctx.beginPath(); ctx.roundRect(-4.6, top - 0.3, 9.2, 3.1, 1.3); ctx.fill();
  }
  if (opts.verifier) {
    ctx.fillStyle = '#38bdf8';
    ctx.fillRect(-3.1, top - 4.2, 6.2, 1.5);
    ctx.fillStyle = '#f6f0df'; ctx.strokeStyle = '#1b4d63'; ctx.lineWidth = 0.85;
    ctx.fillRect(3.4, top + 0.5, 4.8, 6.2); ctx.strokeRect(3.4, top + 0.5, 4.8, 6.2);
    ctx.fillStyle = '#38bdf8'; ctx.fillRect(4.1, top + 1.4, 3.4, 1.2);
  } else if (opts.workPhase != null && !opts.reducedMotion) {
    const strike = Math.max(0, Math.sin(opts.workPhase));
    ctx.strokeStyle = '#5c4931'; ctx.lineWidth = 1.8;
    ctx.beginPath(); ctx.moveTo(3, -10); ctx.lineTo(6, -10 - strike * 4); ctx.stroke();
  }
  if (opts.carry) { ctx.fillStyle = opts.carry === 'stone' ? '#b8b2a6' : '#a8743e'; ctx.fillRect(3.2, top + 1, 5, 4); }
}

export function drawFigure(ctx: CanvasRenderingContext2D, spec: { x: number; y: number; colour: string; lift: number; alertMark?: boolean; hair?: string; carry?: string | null; motion?: AgentMotionVisual; reducedMotion?: boolean; workPhase?: number; verifier?: boolean; harnessColor?: string | null }) {
  const { x, y, colour, lift = 0, carry = null, alertMark = false, hair = '#4a3728', motion, reducedMotion = false, verifier, harnessColor } = spec;
  const pose = computeWalkPose(motion, lift, reducedMotion);
  const [sx, sy] = P(x, y);
  const top = -14;
  ctx.save();
  ctx.translate(sx, sy);
  drawAnimatedHumanoid(ctx, pose, { shadowRx: 6.5, bootCol: '#4a3b2f' }, () => {
    ctx.fillStyle = colour; ctx.beginPath(); ctx.roundRect(-4.2, top, 8.4, 10, 2.5); ctx.fill();
    ctx.fillStyle = '#f0cfa8'; ctx.beginPath(); ctx.arc(0, top - 3.2, 3.7, 0, 7); ctx.fill();
    ctx.fillStyle = hair; ctx.beginPath(); ctx.arc(0, top - 4.1, 3.5, Math.PI, Math.PI * 2); ctx.fill();
    drawFigureProps(ctx, top, { verifier, harnessColor, workPhase: spec.workPhase, carry, reducedMotion });
  });
  ctx.restore();
  if (alertMark) { ctx.fillStyle = TONE.bad; ctx.font = 'bold 13px sans-serif'; ctx.textAlign = 'center'; ctx.fillText('!', sx, sy + top - pose.hop - 10); }
}

export function drawCampfire(ctx: CanvasRenderingContext2D, camp: Camp, t: number, reducedMotion: boolean) {
  const { x, y, lit, compact } = camp;
  const [sx, sy] = P(x, y);
  const padR = compact ? 28 : 38;
  ctx.fillStyle = 'rgba(168,144,104,.46)';
  ctx.beginPath(); ctx.ellipse(sx, sy, padR, padR * 0.5, 0, 0, 7); ctx.fill();
  if (lit) {
    const glowR = 24 + (reducedMotion ? 0 : Math.sin(t * 5) * 2.2);
    radialGlow(ctx, {x: sx, y: sy, rx: glowR * 1.5, ry: glowR * 0.75, color: '#ffc45c', alpha: 0.44});
    radialGlow(ctx, {x: sx, y: sy - 5, rx: 12, ry: 15, color: '#ffb445', alpha: 0.38});
  }
  for (let i = 0; i < 6; i++) {
    const a = i * Math.PI / 3 + 0.3;
    const [px, py] = P(x + Math.cos(a) * 0.22, y + Math.sin(a) * 0.22);
    ctx.fillStyle = i % 2 ? '#9a9387' : '#857f74';
    ctx.beginPath(); ctx.ellipse(px, py, 3.2, 2.1, 0, 0, 7); ctx.fill();
  }
  ctx.strokeStyle = '#5c3c22'; ctx.lineWidth = 2.6; ctx.lineCap = 'round';
  ctx.beginPath(); ctx.moveTo(sx - 6, sy - 1); ctx.lineTo(sx + 6, sy + 2); ctx.moveTo(sx - 5, sy + 2.5); ctx.lineTo(sx + 5, sy - 1.5); ctx.stroke();
  if (!lit) return;
  const fl = reducedMotion ? 0 : Math.sin(t * 11) * 1.4;
  poly(ctx, [[sx - 4, sy], [sx + 4, sy], [sx + fl * 0.4, sy - 10 - Math.abs(fl)]], '#e87928');
  poly(ctx, [[sx - 2.2, sy], [sx + 2.2, sy], [sx - fl * 0.3, sy - 6.5]], '#ffe078');
  for (let k = 0; k < 2; k++) {
    const age = reducedMotion ? 0.3 + k * 0.35 : ((t * 0.24 + k * 0.5) % 1);
    ctx.fillStyle = `rgba(246,244,236,${(0.32 * (1 - age)).toFixed(2)})`;
    ctx.beginPath(); ctx.arc(sx + Math.sin(age * 4 + k) * 3, sy - 10 - age * 22, 2 + age * 3.5, 0, 7); ctx.fill();
  }
}

export function drawBenchLog(ctx: CanvasRenderingContext2D, pts: number[][], stone = false) {
  if (!pts || !pts.length) return;
  const drawSeg = (a: number[], b: number[]) => {
    const [ax, ay] = P(a[0], a[1]);
    const [bx, by] = P(b[0], b[1]);
    ctx.save(); ctx.lineCap = 'round';
    ctx.strokeStyle = 'rgba(0,0,0,.18)'; ctx.lineWidth = 6;
    ctx.beginPath(); ctx.moveTo(ax, ay + 2); ctx.lineTo(bx, by + 2); ctx.stroke();
    ctx.strokeStyle = stone ? '#8f897e' : '#704c28'; ctx.lineWidth = 5.5;
    ctx.beginPath(); ctx.moveTo(ax, ay - 2.5); ctx.lineTo(bx, by - 2.5); ctx.stroke();
    ctx.strokeStyle = stone ? '#c7c0b3' : '#a97a46'; ctx.lineWidth = 3.2;
    ctx.beginPath(); ctx.moveTo(ax, ay - 4); ctx.lineTo(bx, by - 4); ctx.stroke();
    ctx.restore();
  };
  if (pts.length === 1) {
    const [px, py] = pts[0];
    drawSeg([px - 0.16, py + 0.12], [px + 0.16, py - 0.12]);
  } else {
    for (let i = 0; i < pts.length - 1; i++) drawSeg(pts[i], pts[i + 1]);
  }
}

export function drawSelectionRing(ctx: CanvasRenderingContext2D, sx: number, sy: number, picked: boolean, radius: number) {
  ctx.save();
  ctx.strokeStyle = picked ? '#f5d67b' : 'rgba(252,250,245,.88)';
  ctx.lineWidth = picked ? 1.8 : 1.4;
  ctx.beginPath(); ctx.ellipse(sx, sy, radius, radius * 0.5, 0, 0, 7); ctx.stroke();
  ctx.restore();
}

function drawSleepZ(ctx: CanvasRenderingContext2D, headX: number, top: number, t: number, seed: number) {
  const phase = (t * 0.28 + (seed % 11) * 0.23) % 1;
  if (phase >= 0.72) return;
  const u = phase / 0.72;
  const alpha = Math.sin(u * Math.PI) * 0.82;
  ctx.save();
  ctx.font = 'italic 700 8.5px Georgia, serif'; ctx.textAlign = 'center';
  ctx.fillStyle = `rgba(38,34,26,${(alpha * 0.45).toFixed(2)})`;
  ctx.fillText('z', headX + 4.5 + u * 4.5, top - 6 - u * 13 + 0.8);
  ctx.fillStyle = `rgba(252,250,245,${alpha.toFixed(2)})`;
  ctx.fillText('z', headX + 4.5 + u * 4.5, top - 6 - u * 13);
  ctx.restore();
}

function isWorkerSelected(state: AppState, townId: TownId, k: number, step: string) {
  return state.inspect?.kind === 'site' && state.inspect.townId === townId && state.inspect.k === k && state.selectedStep === step;
}

function isWorkerHovered(state: AppState, townId: TownId, k: number, step: string) {
  return state.hovered?.kind === 'worker' && state.hovered.townId === townId && state.hovered.k === k && state.hovered.step === step;
}

function drawSeatedAgentBody(ctx: CanvasRenderingContext2D, sx: number, sy: number, top: number, seat: Seat) {
  const { color, hair, m, laneIdle } = seat;
  ctx.fillStyle = '#46382c';
  ctx.fillRect(sx - 3.6, top + 6.8, 3.2, 2.3); ctx.fillRect(sx + 0.4, top + 6.8, 3.2, 2.3);
  ctx.fillRect(sx - 3.4, top + 8.6, 2.1, 3.2); ctx.fillRect(sx + 1.3, top + 8.6, 2.1, 3.2);
  ctx.fillStyle = color; ctx.beginPath(); ctx.roundRect(sx - 4.0, top, 8.0, 8.2, 2.4); ctx.fill();
  ctx.fillStyle = shade(color, -22); ctx.fillRect(sx - 3.4, top + 4.8, 6.8, 2.0);
  if (m.graphKind === 'verifier') {
    ctx.fillStyle = '#f6f0df'; ctx.fillRect(sx - 2.2, top + 5.2, 4.4, 2.1);
  } else {
    ctx.strokeStyle = '#75512c'; ctx.lineWidth = 1.2;
    ctx.beginPath(); ctx.moveTo(sx + 4.5, sy + 0.5); ctx.lineTo(sx + 8.5, sy - 1.5); ctx.stroke();
    ctx.fillStyle = '#9e978b'; ctx.fillRect(sx + 7.5, sy - 2.6, 2.6, 2.2);
  }
  const headX = laneIdle ? sx + 0.6 : sx;
  ctx.fillStyle = '#f0cfa8'; ctx.beginPath(); ctx.arc(headX, top - 2.8, 3.5, 0, 7); ctx.fill();
  ctx.fillStyle = hair; ctx.beginPath(); ctx.arc(headX, top - 3.7, 3.3, Math.PI, Math.PI * 2); ctx.fill();
  return headX;
}

export function drawRestingFigure(env: RenderEnv, seat: Seat, t: number) {
  const { ctx, state, reducedMotion } = env;
  const { x, y, townId, k, m, laneIdle, seed, stone } = seat;
  const [sx, sy] = P(x, y);
  if (stone) {
    ctx.fillStyle = 'rgba(0,0,0,.18)'; ctx.beginPath(); ctx.ellipse(sx, sy + 1, 8, 3.8, 0, 0, 7); ctx.fill();
    box(ctx, { x, y, z: 0, rx: 0.17, ry: 0.13, tall: 4.2, colour: '#bfb8aa' });
  }
  if (m.active) return;
  const picked = isWorkerSelected(state, townId, k, m.step);
  if (picked || isWorkerHovered(state, townId, k, m.step)) drawSelectionRing(ctx, sx, sy, picked, 11);
  const top = sy - 11.2 - (reducedMotion ? 0 : Math.sin(t * 1.6 + seed) * 0.55);
  const headX = drawSeatedAgentBody(ctx, sx, sy, top, seat);
  if (laneIdle && !reducedMotion) drawSleepZ(ctx, headX, top, t, seed);
}

export function drawLanternPost(ctx: CanvasRenderingContext2D, spec: { x: number; y: number; lit: boolean; glowColor: string | null; t: number; }, reducedMotion: boolean) {
  const { x, y, lit, glowColor, t } = spec;
  const [sx, sy] = P(x, y);
  groundShadow(ctx, {x, y, rx: 0.04, ry: 0.04, height: 13});
  ctx.strokeStyle = '#5a3f28'; ctx.lineWidth = 2; ctx.lineCap = 'round';
  ctx.beginPath(); ctx.moveTo(sx, sy); ctx.lineTo(sx, sy - 13); ctx.lineTo(sx + 3.8, sy - 13); ctx.stroke();
  if (!lit) {
    ctx.fillStyle = '#8b8374';
    ctx.fillRect(sx + 2.4, sy - 12.2, 2.8, 3.2);
    return;
  }
  const r = 13 + (reducedMotion ? 0 : Math.sin(t * 6.5) * 1.6);
  radialGlow(ctx, {x: sx + 3.5, y: sy - 1, rx: r * 1.5, ry: r * 0.75, color: glowColor || '#ffc45c', alpha: glowColor ? 1 : 0.3});
  radialGlow(ctx, {x: sx + 3.8, y: sy - 10.6, rx: 8, ry: 8, color: '#ffca57', alpha: 0.55});
  ctx.fillStyle = '#ffca57'; ctx.beginPath(); ctx.arc(sx + 3.8, sy - 10.6, 2.5, 0, 7); ctx.fill();
  ctx.fillStyle = '#fff5cc'; ctx.beginPath(); ctx.arc(sx + 3.8, sy - 10.6, 1.2, 0, 7); ctx.fill();
}

function drawExternalRing(ctx: CanvasRenderingContext2D, sx: number, sy: number, hs: NonNullable<SkinnedAgent["hs"]>, opts: { picked: boolean; isHov: boolean; pulse: number; }) {
  const { picked, isHov, pulse } = opts;
  ctx.fillStyle = hs.glow;
  ctx.beginPath(); ctx.ellipse(sx, sy, 15.5 + pulse, (15.5 + pulse) * 0.5, 0, 0, 7); ctx.fill();
  ctx.save();
  ctx.strokeStyle = picked ? '#f5d67b' : isHov ? 'rgba(252,250,245,.92)' : hs.color;
  ctx.lineWidth = picked ? 2.1 : isHov ? 1.6 : 1.15;
  ctx.globalAlpha = (picked || isHov) ? 1 : 0.72;
  ctx.beginPath(); ctx.ellipse(sx, sy, picked ? 14 : 11.5, picked ? 7 : 5.7, 0, 0, 7); ctx.stroke();
  ctx.restore();
}

function drawCloakedAgent(ctx: CanvasRenderingContext2D, sx: number, top: number, spec: { bodyCol: string; cloakCol: string; w: number; h: number; cloakW: number; cloakH: number; cloakOff: number; headR: number; hoodR: number; cloakSway?: number; }) {
  const { bodyCol, cloakCol, w, h, cloakW, cloakH, cloakOff, headR, hoodR, cloakSway = 0 } = spec;
  ctx.fillStyle = bodyCol; ctx.beginPath(); ctx.roundRect(sx - w * 0.5, top, w, h, 2.6); ctx.fill();
  ctx.fillStyle = cloakCol; ctx.beginPath(); ctx.roundRect(sx - cloakW * 0.5 + cloakSway * 0.45, top - cloakOff, cloakW, cloakH, 2.1); ctx.fill();
  ctx.fillStyle = '#f0cfa8'; ctx.beginPath(); ctx.arc(sx, top - headR + 0.3, headR, 0, 7); ctx.fill();
  ctx.fillStyle = cloakCol; ctx.beginPath(); ctx.arc(sx, top - hoodR + 0.1, hoodR, Math.PI * 0.92, Math.PI * 2.08); ctx.fill();
}

function externalAgentCtx(env: RenderEnv, entry: SkinnedAgent) {
  const { state } = env;
  const { a, x, y } = entry;
  const [sx, sy] = P(x, y);
  return {
    hs: harnessMeta(a), sx, sy,
    picked: state.inspect?.kind === 'external' && state.inspect.agentId === a.id,
    isHov: state.hovered?.kind === 'external' && state.hovered.agentId === a.id,
  };
}

function drawTransitStreaks(ctx: CanvasRenderingContext2D, motion: SkinnedAgent['motion'], color: string, reducedMotion: boolean) {
  if (!motion?.transit || reducedMotion || motion.speedNorm < 0.2) return;
  const [ux, uy] = isoScreenDir(motion.dx, motion.dy);
  const bx = -ux, by = -uy;
  const amp = Math.min(1, motion.speedNorm);
  const tail = 6 + 12 * amp;
  ctx.save();
  ctx.strokeStyle = color;
  ctx.globalAlpha = 0.45 * amp;
  ctx.lineWidth = 1.3;
  ctx.lineCap = 'round';
  for (const off of [-4, 1]) {
    ctx.beginPath();
    ctx.moveTo(bx * 6, -9 + off + by * 6);
    ctx.lineTo(bx * tail, -9 + off + by * tail);
    ctx.stroke();
  }
  ctx.restore();
}

function drawWorkerCampProps(
  ctx: CanvasRenderingContext2D,
  item: SkinnedAgent,
  hs: NonNullable<SkinnedAgent['hs']>,
  opts: { sx: number; sy: number; picked: boolean; isHov: boolean; pulse: number; alpha: number; t: number; reducedMotion: boolean },
) {
  const { x, y, seed } = item;
  ctx.save();
  ctx.globalAlpha *= opts.alpha;
  drawExternalRing(ctx, opts.sx, opts.sy, hs, { picked: opts.picked, isHov: opts.isHov, pulse: opts.pulse });
  box(ctx, { x: x - 0.34, y: y + 0.16, z: 0, rx: 0.15, ry: 0.12, tall: 4.4, colour: '#8d6640' });
  box(ctx, { x: x - 0.34, y: y + 0.16, z: 4.4, rx: 0.16, ry: 0.13, tall: 1.3, colour: hs.color });
  drawLanternPost(ctx, { x: x + 0.36, y: y - 0.18, lit: true, glowColor: 'rgba(255,204,104,.2)', t: opts.t + seed * 0.1 }, opts.reducedMotion);
  ctx.restore();
}

function drawWorkerSpark(ctx: CanvasRenderingContext2D, top: number, t: number, seed: number, active: boolean) {
  if (!active) return;
  const sp = (t * 2.4 + seed * 0.17) % 1;
  ctx.fillStyle = `rgba(255,232,148,${(Math.sin(sp * Math.PI) * 0.9).toFixed(2)})`;
  ctx.beginPath(); ctx.arc(5.6, top + 3.2 - sp * 5.5, 1.5, 0, 7); ctx.fill();
}

function drawWorkerFigure(ctx: CanvasRenderingContext2D, hs: NonNullable<SkinnedAgent['hs']>, pose: WalkPose) {
  const top = -14.5;
  drawAnimatedHumanoid(ctx, pose, { shadowRx: 6.8, bootCol: '#3f342b' }, () => {
    drawCloakedAgent(ctx, 0, top, {
      bodyCol: hs.color, cloakCol: hs.cloak, w: 9.6, h: 10.4, cloakW: 10.4, cloakH: 4.2,
      cloakOff: 0.4, headR: 3.6, hoodR: 3.9, cloakSway: pose.cloakSway,
    });
  });
  return top - pose.hop;
}

function drawWorkerGroundCue(
  ctx: CanvasRenderingContext2D,
  hs: NonNullable<SkinnedAgent['hs']>,
  opts: { walking: boolean; indoor: boolean; picked: boolean; isHov: boolean; pulse: number },
) {
  if (opts.walking) {
    if (opts.picked || opts.isHov) drawSelectionRing(ctx, 0, 0, opts.picked, 11.5);
    return;
  }
  if (opts.indoor) drawExternalRing(ctx, 0, 0, hs, { picked: opts.picked, isHov: opts.isHov, pulse: opts.pulse * 0.6 });
}

function externalIdleLift(item: SkinnedAgent, t: number, reducedMotion: boolean) {
  if (reducedMotion || item.posture === 'waiting' || item.posture === 'stalled') return 0;
  return Math.abs(Math.sin(t * 6.2 + item.seed)) * 1.9;
}

function shouldSparkWorker(item: SkinnedAgent, pose: WalkPose, reducedMotion: boolean) {
  const editing = !item.posture || item.posture === 'editing';
  return editing && !pose.walking && pose.settle >= 0.6 && !reducedMotion;
}

export function drawExternalWorker(env: RenderEnv, item: SkinnedAgent, t: number) {
  const { ctx, reducedMotion, cam } = env;
  const { seed, indoor, motion } = item;
  const pose = computeWalkPose(motion, externalIdleLift(item, t, reducedMotion), reducedMotion);
  const { hs, sx, sy, picked, isHov } = externalAgentCtx(env, item);
  const pulse = reducedMotion ? 0 : Math.sin(t * 4.2 + seed) * 1.4;
  if (!indoor && !pose.walking && pose.settle > 0.02) {
    drawWorkerCampProps(ctx, item, hs, { sx, sy, picked, isHov, pulse, alpha: pose.settle, t, reducedMotion });
  }
  const scale = indoor ? Math.min(0.88, Math.max(0.48, 2.7 / Math.max(1, cam.scale))) : 1;
  ctx.save();
  ctx.translate(sx, sy);
  ctx.scale(scale, scale);
  drawWorkerGroundCue(ctx, hs, { walking: pose.walking, indoor: Boolean(indoor), picked, isHov, pulse });
  drawTransitStreaks(ctx, motion, hs.color, reducedMotion);
  const top = drawWorkerFigure(ctx, hs, pose);
  drawWorkerSpark(ctx, top, t, seed, shouldSparkWorker(item, pose, reducedMotion));
  ctx.restore();
}

export function drawExternalSeated(env: RenderEnv, seat: SkinnedAgent, t: number) {
  const { ctx, reducedMotion } = env;
  const { seed } = seat;
  const { hs, sx, sy, picked, isHov } = externalAgentCtx(env, seat);
  if (picked || isHov) drawSelectionRing(ctx, sx, sy, picked, 10.5);
  const top = sy - 11.0 - (reducedMotion ? 0 : Math.sin(t * 1.5 + seed) * 0.5);
  ctx.fillStyle = '#46382c';
  ctx.fillRect(sx - 3.3, top + 6.8, 3.0, 2.2); ctx.fillRect(sx + 0.3, top + 6.8, 3.0, 2.2);
  ctx.fillRect(sx - 3.1, top + 8.5, 2.0, 3.0); ctx.fillRect(sx + 1.1, top + 8.5, 2.0, 3.0);
  const fade = seat.a.unread ? 0.08 : 0.34;
  drawCloakedAgent(ctx, sx, top, { bodyCol: mixHex(hs.color, '#8c887e', fade), cloakCol: mixHex(hs.cloak, '#6e6a62', fade), w: 8.4, h: 8.2, cloakW: 9.0, cloakH: 3.4, cloakOff: 0.2, headR: 3.4, hoodR: 3.6 });
}

export function drawExternalBenchPad(ctx: CanvasRenderingContext2D, bench: NonNullable<Compound['extBench']>, t: number, reducedMotion: boolean) {
  const [sx, sy] = P(bench.x, bench.y);
  ctx.fillStyle = 'rgba(156,140,112,.34)';
  ctx.beginPath(); ctx.ellipse(sx, sy, 28, 14, 0, 0, 7); ctx.fill();
  drawLanternPost(ctx, { x: bench.postX, y: bench.postY, lit: false, glowColor: null, t }, reducedMotion);
}
