import { drawCrewWorkFeedback } from '../render-sites';
import { drawStagePips } from '../render-stage-pips';
import { expeditionStageSummary, isVerifierStep, memberHarnessColor, siteStageSummary, visibleExpeditionCrew } from '../zeroshot-stages';
import { feedbackHooks } from './feedback';
import { fieldWagonStatus } from '../layers/profiles/units';
import { orbitalUnit } from '../layers/profiles/skins-orbital';
import { poly } from '../iso-primitives';
import theme from './orbital-theme.js';
import { ORBITAL_LAYER_HOOKS, STARCRAFT_PIPELINE_HOOKS } from '../layers/skins';
import type { Camp, Seat, Site, SiteLayout } from '../layout/types.js';
import type { AgentMotionVisual, SkinnedAgent, SkinnedCrewWorker } from '../skin-types.js';
import type { Compound } from '../world-types.js';
import type { SkinGeometry } from '../skin-geometry.js';
/** Orbital — Dark tactical sci-fi outpost theme manifest & unit hooks. */
import { isoScreenDir } from '../agent-path.js';
import {hqRoleFromStyle} from '../skin-contract.js';
import {isProtossRole, SC_GROUND_HOOKS} from './orbital-ground.js';
import {
  drawDistrictStructure,
  drawEpicMonument,
  drawMetaTower,
  drawStation,
  drawTownCenter,
  pushTownWalls,
} from './orbital-structures.js';

function drawHoverHull(ctx: CanvasRenderingContext2D, color: string, isProbe: boolean) {
  ctx.fillStyle = color;
  ctx.strokeStyle = isProbe ? '#e6c56d' : '#18222e';
  ctx.lineWidth = isProbe ? 1.2 : 1;
  ctx.beginPath();
  if (isProbe) {
    ctx.moveTo(0, -5.2); ctx.lineTo(5.2, 0); ctx.lineTo(0, 4.4); ctx.lineTo(-5.2, 0);
    ctx.closePath();
  } else {
    ctx.roundRect(-4.5, -4, 9, 7, 2);
  }
  ctx.fill();
  ctx.stroke();
  ctx.fillStyle = '#62f0ff';
  ctx.beginPath();
  ctx.arc(1.2, -0.5, 1.8, 0, Math.PI * 2);
  ctx.fill();
}

function drawHoverUnit(g: SkinGeometry, spec: { x: number; y: number; color: string; isProbe?: boolean; working?: boolean; scale?: number; motion?: AgentMotionVisual; }, t: number) {
  const {x, y, color, isProbe = false, working = false, scale = 1, motion} = spec;
  const amp = motion?.walking && !g.still.matches ? Math.min(1, motion.speedNorm) : 0;
  const bank = amp > 0 ? (motion!.faceX < -0.05 ? -1 : 1) * 0.16 * amp : 0;
  const hover = (g.still.matches ? 4 : 4 + Math.sin(t * 5.2 + x * 3 + y) * 1.8 + amp * 1.3) * scale;
  g.softGlow({x, y, rx: (6.5 - amp * 0.8) * scale, ry: (3.2 - amp * 0.4) * scale, color: '#0a0f18', alpha: 0.45});
  g.softGlow({x, y, z: hover - 2 * scale, rx: 5.5 * scale, ry: 2.8 * scale, color: '#38d9f5', alpha: 0.45});
  const [px, py] = g.P(x, y, hover);
  const {ctx} = g;
  ctx.save();
  ctx.translate(px, py);
  ctx.scale(scale, scale);
  if (bank) ctx.rotate(bank);
  drawHoverHull(ctx, color, isProbe);
  ctx.restore();
  if (working && scale >= 0.7 && !g.still.matches) g.sparkBurst({x: x + 0.16, y: y + 0.1, z: hover + 2, t, seed: x * 5 + y, color: '#62f0ff', count: 4});
}

function drawConstructionSite(g: SkinGeometry, site: Site, comp: Compound, t: number) {
  const {x, y} = site;
  const isProtoss = isProtossRole(hqRoleFromStyle(comp.archStyle));
  const scafH = 22 + Math.min(18, (site.touchedDistricts.length || 1) * 5);
  if (isProtoss) {
    g.softGlow({x, y, rx: 26, ry: 13, color: '#38d9f5', alpha: 0.25});
    g.wireBox({x, y, rx: 0.56, ry: 0.56, h: scafH, stroke: '#52e8ff', fill: 'rgba(56,217,245,.18)', lw: 1.3});
  } else {
    g.wireBox({x, y, rx: 0.58, ry: 0.58, h: scafH, stroke: '#f5b638', fill: 'rgba(72,88,106,.28)', lw: 1.2});
  }
  const [bx, by] = g.P(x, y, scafH + 16);
  drawStagePips(g.ctx, { x: bx, y: by }, siteStageSummary(site), { theme: 'orbital', t, reducedMotion: g.still.matches });
}

function drawSecondaryScaffold(g: SkinGeometry, sc: SiteLayout['secondaryScaffolds'][number]) {
  g.wireBox({x: sc.x, y: sc.y, rx: 0.36, ry: 0.36, h: 14, stroke: 'rgba(56,217,245,.72)', fill: 'rgba(56,217,245,.14)'});
}

function drawCampfire(g: SkinGeometry, camp: Camp, t: number) {
  g.softGlow({x: camp.x, y: camp.y, rx: 22, ry: 11, color: '#38d9f5', alpha: 0.16});
  g.hexPrism({x: camp.x, y: camp.y, rx: 0.22, ry: 0.22, h: 10, color: '#4e5f72', stroke: '#1c232d'});
  const pulse = g.still.matches ? 1 : 0.85 + Math.sin(t * 4) * 0.15;
  g.softGlow({x: camp.x, y: camp.y, z: 11, rx: 7 * pulse, ry: 3.8 * pulse, color: '#f5b638', alpha: 0.65});
  g.energyRing({x: camp.x, y: camp.y, rx: 20, ry: 10, color: 'rgba(56,217,245,.34)', lw: 1, dash: [4, 4]});
}

function drawBenchLog(g: SkinGeometry, pts: number[][]) {
  if (!pts || pts.length < 2) return;
  const [ax, ay] = g.P(pts[0][0], pts[0][1], 2), [bx, by] = g.P(pts[1][0], pts[1][1], 2);
  g.ctx.save();
  g.ctx.strokeStyle = '#536578'; g.ctx.lineWidth = 4; g.ctx.lineCap = 'round';
  g.ctx.beginPath(); g.ctx.moveTo(ax, ay); g.ctx.lineTo(bx, by); g.ctx.stroke();
  g.ctx.strokeStyle = '#38d9f5'; g.ctx.lineWidth = 1; g.ctx.stroke();
  g.ctx.restore();
}

function drawRestingFigure(g: SkinGeometry, seat: Seat, t: number) {
  drawHoverUnit(g, {x: seat.x, y: seat.y, color: '#7b8fa4'}, t);
}

function drawThrusterPlume(g: SkinGeometry, item: Pick<SkinnedAgent, 'x' | 'y' | 'motion'>, scale: number) {
  const m = item.motion;
  if (!m?.walking || g.still.matches || m.speedNorm < 0.08) return;
  const amp = Math.min(1.15, m.speedNorm);
  const [ux, uy] = isoScreenDir(m.dx, m.dy);
  const reach = (m.transit ? 20 : 11) * amp * scale;
  const [px, py] = g.P(item.x, item.y, (4 + amp * 1.2) * scale);
  const {ctx} = g;
  ctx.save();
  ctx.strokeStyle = m.transit ? '#62f0ff' : '#38d9f5';
  ctx.globalAlpha = (m.transit ? 0.75 : 0.55) * Math.min(1, amp);
  ctx.lineWidth = (m.transit ? 2.5 : 1.7) * scale;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(px, py);
  ctx.lineTo(px - ux * reach, py - uy * reach);
  ctx.stroke();
  ctx.restore();
}

function drawCrewWorker(g: SkinGeometry, worker: SkinnedCrewWorker, t: number) {
  const verifier = isVerifierStep(worker.member);
  drawCrewWorkFeedback(g._env, worker, t, verifier ? '#62f0ff' : '#f5b638');
  const color = memberHarnessColor(worker.member) || (verifier ? '#38d9f5' : '#e8a832');
  drawThrusterPlume(g, worker, 1);
  drawHoverUnit(g, { x: worker.x, y: worker.y, color, isProbe: verifier, working: false, motion: worker.motion }, t);
}

function drawExternalWorker(g: SkinGeometry, item: SkinnedAgent, t: number) {
  const scale = item.indoor ? Math.min(0.88, Math.max(0.45, 2.7 / Math.max(1, g.cam.scale))) : 1;
  const walking = Boolean(item.motion?.walking);
  const editing = !walking && (!item.posture || item.posture === 'editing');
  drawThrusterPlume(g, item, scale);
  drawHoverUnit(g, { x: item.x, y: item.y, color: (item.hs && item.hs.color) || '#38d9f5', isProbe: true, working: editing, scale, motion: item.motion }, t);
}

function drawExternalSeated(g: SkinGeometry, seat: SkinnedAgent, t: number) {
  const baseCol = (seat.hs && seat.hs.color) || '#71879e';
  drawHoverUnit(g, { x: seat.x, y: seat.y, color: baseCol, isProbe: true }, t);
}

function drawExternalBenchPad(g: SkinGeometry, bench: NonNullable<Compound['extBench']>) {
  g.glowEllipse({x: bench.x, y: bench.y, rx: 26, ry: 13, color: '#263649', alpha: 0.72});
  g.energyRing({x: bench.x, y: bench.y, rx: 26, ry: 13, color: 'rgba(56,217,245,.45)', lw: 1.2, dash: [4, 3]});
}

function drawCart(g: SkinGeometry, cart: Compound['carts'][number]) {
  g.softGlow({x: cart.x, y: cart.y, rx: 10, ry: 5, color: '#0a0f18', alpha: 0.45});
  g.slopedBox({x: cart.x, y: cart.y, rx: 0.25, ry: 0.23, topRx: 0.18, topRy: 0.17, h: 7.5, color: '#536578', stroke: '#18212b'});
  g.box({x: cart.x, y: cart.y, z: 7.5, rx: 0.14, ry: 0.12, h: 2.2, color: cart.priorityRank === 0 ? '#ff5f4d' : cart.priorityRank === 1 ? '#f5b638' : '#38d9f5', stroke: '#18212b'});
}

function drawBarn(g: SkinGeometry, barn: NonNullable<Compound['barn']>) {
  g.slopedBox({x: barn.x, y: barn.y, rx: 0.56, ry: 0.5, topRx: 0.42, topRy: 0.38, h: 14, color: '#4d5d6e', stroke: '#1c232d'});
  g.hazardBand({a: [barn.x - 0.52, barn.y + 0.5], b: [barn.x + 0.52, barn.y + 0.5], z0: 0, z1: 4, stripes: 4});
}

function drawCategoryStack(g: SkinGeometry, stack: Compound['yardStacks'][number]) {
  const h = Math.min(24, 6 + (stack.total || 1) * 2);
  g.box({x: stack.x, y: stack.y, rx: 0.34, ry: 0.34, h, color: '#4c5f72', stroke: '#1c232d'});
  g.box({x: stack.x, y: stack.y, z: h, rx: 0.28, ry: 0.28, h: 2.2, color: '#38e089'});
}

function drawCrate(g: SkinGeometry, item: Compound['yardCrates'][number]) {
  g.box({x: item.x, y: item.y, rx: 0.17, ry: 0.17, h: 7, color: '#587088', stroke: '#1c232d'});
}

const ORB_EXP_OFFSETS: [number, number][] = [[0.6, 0.5], [-0.56, 0.5], [0.06, 0.72]];
/** A Field Wagon pod is the courtyard hover chassis at this scale. */
const POD_SCALE = 1.8;

/** A hexagonal landing pad with lit corners, in place of a dashed perimeter. */
function drawPodPad(g: SkinGeometry, x: number, y: number, glow: string) {
  const [cx, cy] = g.P(x, y);
  const pts = Array.from({ length: 6 }, (_, i) => {
    const a = (i / 6) * Math.PI * 2 + Math.PI / 6;
    return [cx + Math.cos(a) * 30, cy + Math.sin(a) * 15];
  });
  poly(g.ctx, pts, '#14202e', 'rgba(56,217,245,.42)', 1);
  g.ctx.fillStyle = glow;
  for (const [px, py] of pts) g.ctx.fillRect(px - 1, py - 1, 2, 2);
}

/** An unconfigured run's Field Wagon: a standalone alloy hover pod over its landing pad. The
 * chassis cues (repair ring, input beacon, grounded with crossed bars) carry status beyond colour. */
function drawExpeditionTent(g: SkinGeometry, item: Compound['exps'][number], t: number) {
  const summary = expeditionStageSummary(item.e);
  const status = fieldWagonStatus(item.e, summary);
  drawPodPad(g, item.x, item.y, status === 'stalled' ? '#ff5470' : status === 'repairing' ? '#f5b638' : '#38e0c8');
  g.ctx.save();
  g.ctx.translate(...g.P(item.x, item.y));
  g.ctx.scale(POD_SCALE, POD_SCALE);
  orbitalUnit(g.ctx, { run: item.e, status }, t, g.still.matches);
  g.ctx.restore();
  visibleExpeditionCrew(item.e).forEach(({ member: m, verifier, harnessColor }, idx) => {
    const [ox, oy] = ORB_EXP_OFFSETS[idx];
    const col = harnessColor || (verifier ? '#38d9f5' : '#f0b429');
    drawHoverUnit(g, { x: item.x + ox, y: item.y + oy, color: col, isProbe: verifier, working: m.active !== false && status !== 'stalled' }, t + idx * 1.1);
  });
  const [bx, by] = g.P(item.x, item.y, status === 'awaiting' ? 66 : 34);
  drawStagePips(g.ctx, { x: bx, y: by }, summary, { theme: 'orbital', t, reducedMotion: g.still.matches });
}

function drawRuinMist(g: SkinGeometry, comp: Compound, t: number) {
  const ruin = comp.ruin || 0;
  if (ruin < 0.45) return;
  const [px, py] = g.P(comp.cx, comp.cy, 8);
  g.ctx.save();
  for (let i = 0; i < 4; i++) {
    const phase = (t * 0.22 + i * 0.25 + comp.appearanceSeed * 0.13) % 1;
    g.ctx.globalAlpha = Math.sin(phase * Math.PI) * ruin * 0.32;
    g.ctx.fillStyle = '#9a54c4';
    g.ctx.beginPath();
    g.ctx.arc(px + (i - 1.5) * 18, py - phase * 26, 5 + phase * 6, 0, Math.PI * 2);
    g.ctx.fill();
  }
  g.ctx.restore();
}

function drawRuinCrows(g: SkinGeometry, comp: Compound, t: number) {
  const ruin = comp.ruin || 0;
  if (ruin < 0.58) return;
  g.ctx.save();
  g.ctx.strokeStyle = '#c07ee6';
  g.ctx.lineWidth = 1.4;
  for (let i = 0; i < 3; i++) {
    const ang = t * 0.8 + i * 2.1 + comp.appearanceSeed;
    const [px, py] = g.P(comp.cx + Math.cos(ang) * 1.9, comp.cy + Math.sin(ang) * 1.9, 54 + i * 6);
    const flap = Math.sin(t * 7 + i * 2) * 3;
    g.ctx.beginPath();
    g.ctx.moveTo(px - 4, py + flap); g.ctx.lineTo(px, py); g.ctx.lineTo(px + 4, py + flap);
    g.ctx.stroke();
  }
  g.ctx.restore();
}

const EXTRA_HOOKS = {layers: ORBITAL_LAYER_HOOKS, drawRuinMist, drawRuinCrows};
const STRUCTURE_HOOKS = {pushTownWalls, drawTownCenter, drawDistrictStructure, drawStation, drawMetaTower, drawEpicMonument};
const WORK_HOOKS = {
  drawConstructionSite, drawSecondaryScaffold, drawCampfire, drawBenchLog,
  drawRestingFigure, drawCrewWorker, drawExternalWorker, drawExternalSeated, drawExternalBenchPad,
  drawCart, drawBarn, drawCategoryStack, drawCrate, drawExpeditionTent,
};

export default Object.freeze({
  ...theme,
  nativeTerrain: 'canyon' as const,
  hooks: Object.freeze({
    ...feedbackHooks('orbital'), ...SC_GROUND_HOOKS, ...EXTRA_HOOKS, ...STRUCTURE_HOOKS, ...WORK_HOOKS,
    drawMainHealthAtmosphere: STARCRAFT_PIPELINE_HOOKS.drawMainHealthAtmosphere,
    drawPipelineCourier: STARCRAFT_PIPELINE_HOOKS.drawPipelineCourier,
  }),
});
