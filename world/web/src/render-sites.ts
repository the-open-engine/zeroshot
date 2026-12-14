import { type TownId } from './repository-bindings.js';
import { buildProgress, type BuildEffect } from './build-lifecycle';
export { hasBuildAnimations, milestoneComplete, milestoneKey, siteEffectKey } from './build-lifecycle';
/** Active construction sites, secondary scaffolds, and multi-directory arcs. */
import { radialGlow } from './lighting/index';
import type { Position, Site, SiteLayout } from './layout/types.js';
import type { SkinnedCrewWorker } from './skin-types.js';
import type { AppState, Compound, RenderEnv, Selection } from './world-types.js';
import { PALETTES } from './constants.js';
import { agentColor, hairColor } from './format.js';
import { box, P } from './iso-primitives.js';
import { drawFigure, drawSelectionRing } from './render-figures.js';
import { drawRoof } from './render-roofs.js';
import { drawStagePips } from './render-stage-pips.js';
import { isVerifierStep, memberHarnessColor, siteStageSummary } from './zeroshot-stages.js';

function drawScaffoldRail(ctx: CanvasRenderingContext2D, boxSpec: Position & { rx: number; ry: number }, z: number) {
  const { x, y, rx, ry } = boxSpec;
  const p1 = P(x - rx, y + ry, z);
  const p2 = P(x + rx, y + ry, z);
  const p3 = P(x + rx, y - ry, z);
  ctx.beginPath(); ctx.moveTo(p1[0], p1[1]); ctx.lineTo(p2[0], p2[1]); ctx.lineTo(p3[0], p3[1]); ctx.stroke();
}

function drawScaffoldPosts(ctx: CanvasRenderingContext2D, boxSpec: Position & { rx: number; ry: number }, height: number, width: number) {
  const { x, y, rx, ry } = boxSpec;
  ctx.strokeStyle = '#7f582c'; ctx.lineWidth = width;
  for (const [dx, dy] of [[-rx, -ry], [rx, -ry], [rx, ry], [-rx, ry]]) {
    const a = P(x + dx, y + dy, 0);
    const b = P(x + dx, y + dy, height);
    ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
  }
}

export function drawSecondaryScaffold(ctx: CanvasRenderingContext2D, sc: SiteLayout['secondaryScaffolds'][number]) {
  const { x, y } = sc;
  const spec = { x, y, rx: 0.24, ry: 0.24 };
  box(ctx, { ...spec, z: 0, tall: 3, shadow: 13, colour: '#b58148' });
  ctx.save();
  drawScaffoldPosts(ctx, spec, 13, 1.4);
  ctx.strokeStyle = '#a87a44';
  drawScaffoldRail(ctx, spec, 8);
  ctx.restore();
}

const SITE_ROOF_STYLES = new Set(['sawtooth', 'mansard', 'gambrel', 'gableX', 'gableY', 'hip']);

function drawSiteScaffolding(ctx: CanvasRenderingContext2D, site: Site, comp: Compound, builtH: number, lodScale: number) {
  const { x, y, progress } = site;
  const rx = 0.56;
  const ry = 0.56;
  box(ctx, { x: x - 0.85, y: y + 0.45, z: 0, rx: 0.2, ry: 0.14, tall: 4, colour: '#b58148' });
  box(ctx, { x: x - 0.82, y: y + 0.42, z: 4, rx: 0.16, ry: 0.12, tall: 3, colour: '#c8955a' });
  box(ctx, { x, y, z: 0, rx: rx + 0.06, ry: ry + 0.06, tall: 4, shadow: Math.max(18, builtH + 10), colour: '#9a9386' });
  if (progress >= 0.2) box(ctx, { x, y, z: 4, rx: rx - 0.04, ry: ry - 0.04, tall: builtH, colour: progress >= 0.65 ? '#dfd5c0' : '#cfa877' });
  if (progress >= 0.72) {
    const tRoof = site.district?.subs?.[0]?.roofStyle;
    const style = tRoof && SITE_ROOF_STYLES.has(tRoof) ? tRoof : 'pyramid';
    drawRoof(ctx, { x, y, rx: rx + 0.06, ry: ry + 0.06, baseZ: 4 + builtH, height: Math.round(14 * ((progress - 0.6) / 0.4)), roofHex: PALETTES.roofs[comp.appearanceSeed % PALETTES.roofs.length], style, wallHex: '#dfd5c0' }, lodScale);
  }
  const scafH = Math.max(18, builtH + 10);
  const frameSpec = { x, y, rx: rx + 0.08, ry: ry + 0.08 };
  ctx.save();
  drawScaffoldPosts(ctx, frameSpec, scafH, 1.8);
  ctx.strokeStyle = '#a87a44'; ctx.lineWidth = 1.4;
  for (const z of [10, Math.min(scafH - 3, 22)]) drawScaffoldRail(ctx, frameSpec, z);
  if (progress >= 0.35) {
    const topP = P(x + rx + 0.08, y - ry - 0.08, scafH + 5);
    const tipP = P(x - 0.2, y + 0.25, scafH + 11);
    ctx.strokeStyle = '#6f4b23'; ctx.lineWidth = 1.9; ctx.beginPath(); ctx.moveTo(topP[0], topP[1]); ctx.lineTo(tipP[0], tipP[1]); ctx.stroke();
    ctx.strokeStyle = '#d4c4a2'; ctx.lineWidth = 1; ctx.beginPath(); ctx.moveTo(tipP[0], tipP[1]); ctx.lineTo(tipP[0], tipP[1] + 10); ctx.stroke();
  }
  ctx.restore();
  return scafH;
}

function siteHitMatches<K extends Selection['kind']>(obj: Selection | null, kind: K, townId: TownId, k: number): obj is Selection & { kind: K } {
  return Boolean(obj && obj.kind === kind && obj.townId === townId && obj.k === k);
}

function drawBuilderRing(ctx: CanvasRenderingContext2D, state: AppState, opts: { townId: TownId; k: number; step: string; wx: number; wy: number; }) {
  const { townId, k, step, wx, wy } = opts;
  const picked = siteHitMatches(state.inspect, 'site', townId, k) && state.selectedStep === step;
  const isHov = siteHitMatches(state.hovered, 'worker', townId, k) && state.hovered.step === step;
  if (!picked && !isHov) return;
  const [px, py] = P(wx, wy);
  drawSelectionRing(ctx, px, py, picked, 11);
}

function isCrewActivelyWorking(worker: SkinnedCrewWorker, reducedMotion: boolean) {
  if (reducedMotion || !worker.working || worker.site?.isQuiet) return false;
  const m = worker.motion;
  return !m?.walking && (m?.settle ?? 1) >= 0.6;
}

function drawVerifierScan(ctx: CanvasRenderingContext2D, pts: { wx: number; wy: number; sx: number; sy: number; dx: number; dy: number }, opts: { color: string; pulse: number }) {
  const { wx, wy, sx, sy, dx, dy } = pts;
  ctx.save();
  ctx.fillStyle = opts.color;
  ctx.globalAlpha *= opts.pulse * 0.28;
  ctx.beginPath();
  ctx.moveTo(wx, wy - 2);
  ctx.lineTo(sx - dy * 7, sy + dx * 7);
  ctx.lineTo(sx + dy * 7, sy - dx * 7);
  ctx.closePath();
  ctx.fill();
  ctx.globalAlpha = opts.pulse * 0.85;
  ctx.strokeStyle = opts.color; ctx.lineWidth = 1.2;
  ctx.beginPath(); ctx.moveTo(sx - 3, sy); ctx.lineTo(sx - 0.5, sy + 2.5); ctx.lineTo(sx + 4, sy - 3); ctx.stroke();
  ctx.restore();
}

function drawWorkerStrike(ctx: CanvasRenderingContext2D, pts: { sx: number; sy: number; dx: number; dy: number }, opts: { color: string; beat: number; reducedMotion: boolean }) {
  const pulse = opts.reducedMotion ? 0.7 : Math.sin(opts.beat * Math.PI * 4);
  const reach = opts.reducedMotion ? 3 : 3 + pulse * 5;
  radialGlow(ctx, { x: pts.sx, y: pts.sy, rx: 10, ry: 10, color: opts.color, alpha: pulse * 0.55 });
  ctx.save(); ctx.strokeStyle = opts.color; ctx.lineWidth = 1.4;
  ctx.globalAlpha *= pulse;
  ctx.beginPath(); ctx.moveTo(pts.sx - pts.dx * reach, pts.sy - pts.dy * reach); ctx.lineTo(pts.sx, pts.sy);
  ctx.moveTo(pts.sx - pts.dy * 3, pts.sy + pts.dx * 3); ctx.lineTo(pts.sx + pts.dy * 3, pts.sy - pts.dx * 3); ctx.stroke(); ctx.restore();
}

function workPoint({ workTarget, site, wi }: SkinnedCrewWorker) {
  if (workTarget) return P(workTarget.x, workTarget.y, workTarget.z);
  if (site) return P(site.x, site.y, 12 + (wi % 3) * 4);
}

/** One short stroke or verifier scan toward the work once the crew arrives. */
export function drawCrewWorkFeedback(env: RenderEnv, worker: SkinnedCrewWorker, t: number, color = '#ffe082') {
  const { ctx, reducedMotion, cam } = env;
  if (worker.wi > 3 || cam.scale < 0.55 || !isCrewActivelyWorking(worker, false)) return;
  const verifier = isVerifierStep(worker.member);
  const beat = (t * 0.85 + worker.wi * 0.35 + worker.k * 0.17) % 1;
  if (!reducedMotion && !verifier && beat > 0.25) return;
  const target = workPoint(worker);
  if (!target) return;
  const [sx, sy] = target;
  const [wx, wy] = P(worker.x, worker.y, 8);
  const len = Math.max(1, Math.hypot(sx - wx, sy - wy));
  const dx = (sx - wx) / len, dy = (sy - wy) / len;
  if (verifier) {
    const pulse = reducedMotion ? 0.55 : 0.42 + 0.35 * Math.sin(t * 4.2 + worker.wi);
    drawVerifierScan(ctx, { wx, wy, sx, sy, dx, dy }, { color, pulse });
    return;
  }
  drawWorkerStrike(ctx, { sx, sy, dx, dy }, { color, beat, reducedMotion });
}

/** The visual rises around its ground anchor; layout and click geometry remain fixed. */
export function drawBuildingLifecycle(env: RenderEnv, spec: { comp: Compound; key: string; item: Position; complete: boolean }, draw: () => void, effect: (e: BuildEffect) => void) {
  const p = buildProgress(env.state, spec.comp, spec.key, env.nowMs, env.reducedMotion);
  if (p >= 1) { draw(); return; }
  const ease = 1 - Math.pow(1 - p, 3);
  const [x, y] = P(spec.item.x, spec.item.y);
  env.ctx.save();
  env.ctx.translate(x, y); env.ctx.scale(1, 0.15 + ease * 0.85); env.ctx.translate(-x, -y);
  env.ctx.globalAlpha *= ease;
  draw(); env.ctx.restore();
  effect({ ...spec.item, progress: p, completion: spec.complete });
}

export function drawCrewWorker(env: RenderEnv, worker: SkinnedCrewWorker, t: number) {
  const { ctx, state, reducedMotion } = env;
  const { member: bm, x: wx, y: wy, townId, k, wi, site, motion } = worker;
  drawBuilderRing(ctx, state, { townId, k, step: bm.step, wx, wy });
  const activeMotion = isCrewActivelyWorking(worker, reducedMotion);
  const verifier = isVerifierStep(bm);
  const phase = t * 7 + wi * 2 + k;
  drawFigure(ctx, {
    x: wx, y: wy, colour: agentColor(bm, false), lift: activeMotion ? Math.abs(Math.sin(phase)) * 0.7 : 0,
    workPhase: activeMotion && !verifier ? phase : undefined,
    verifier, harnessColor: memberHarnessColor(bm),
    alertMark: Boolean(worker.working && site?.isQuiet), hair: hairColor(bm.step), motion, reducedMotion,
  });
  drawCrewWorkFeedback(env, worker, t, verifier ? '#88ebff' : '#ffe082');
}

export function drawConstructionSite(env: RenderEnv, site: Site, comp: Compound, t: number) {
  const { ctx, cam, reducedMotion } = env;
  const builtH = Math.max(3, Math.round(28 * Math.min(1, site.progress * 1.05)));
  const scafH = drawSiteScaffolding(ctx, site, comp, builtH, cam.scale);
  const [bx, by] = P(site.x, site.y, scafH + 17);
  drawStagePips(ctx, { x: bx, y: by }, siteStageSummary(site), { theme: 'world', t, reducedMotion });
}

function siteSelectedOrHovered(state: AppState, townId: TownId, k: number) {
  const match = (obj: Selection | null) => obj && (obj.kind === 'site' || obj.kind === 'worker') && obj.townId === townId && obj.k === k;
  return match(state.inspect) || match(state.hovered);
}

export function drawMultiDirArcs(env: RenderEnv, comp: Compound) {
  const { ctx, state } = env;
  for (const site of comp.sites) {
    if (site.touchedDistricts.length <= 1 || !siteSelectedOrHovered(state, comp.townId, site.k)) continue;
    const a = P(site.x, site.y, 18);
    ctx.save(); ctx.strokeStyle = 'rgba(25,130,168,.8)'; ctx.lineWidth = 1.6; ctx.setLineDash([4, 4]);
    site.touchedDistricts.slice(1).forEach(d => {
      const b = P(d.x, d.y, 18);
      ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.quadraticCurveTo((a[0] + b[0]) / 2, (a[1] + b[1]) / 2 - 30, b[0], b[1]); ctx.stroke();
    });
    ctx.restore();
  }
}
