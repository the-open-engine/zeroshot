/** Handcrafted sunlit isometric ground-plane roads for the default Age of Empires skin. */
import type { RepoRoad } from './world-types.js';
import { hash2 } from './math.js';
import {
  fillCachedPath,
  fillJunctionFillets,
  sampleRoadPoints,
  strokeCachedPath,
  strokeMapBand,
  walkRoadSamples,
  withFlattenedRoad,
  withIsoGround,
} from './road-surface.js';

function drawAshlarJoints(
  ctx: CanvasRenderingContext2D,
  pts: number[][],
  spec: { halfW: number; spacing: number; color: string; lineWidth: number; stagger: boolean; tint?: string },
) {
  const { halfW, spacing, color, lineWidth, stagger, tint } = spec;
  const keyBase = `ashlar:${halfW}:${spacing}:${stagger ? 1 : 0}`;
  if (tint) {
    fillCachedPath(ctx, pts, keyBase + ':t', tint, path => {
      const samples = sampleRoadPoints(pts, spacing, spacing * 0.55);
      for (let i = 0; i < samples.length - 1; i++) {
        const a = samples[i], b = samples[i + 1];
        if (hash2(Math.round(a.x * 5), Math.round(a.y * 5)) < 0.64) continue;
        const w0 = i % 2 === 0 ? 0.02 : -halfW;
        const w1 = i % 2 === 0 ? halfW : -0.02;
        path.moveTo(a.x + a.nx * w0, a.y + a.ny * w0);
        path.lineTo(b.x + b.nx * w0, b.y + b.ny * w0);
        path.lineTo(b.x + b.nx * w1, b.y + b.ny * w1);
        path.lineTo(a.x + a.nx * w1, a.y + a.ny * w1);
        path.closePath();
      }
    });
  }
  strokeCachedPath(ctx, pts, keyBase + ':s', { width: lineWidth, color, cap: 'butt' }, path => {
    const samples = sampleRoadPoints(pts, spacing, spacing * 0.55);
    for (let i = 0; i < samples.length; i++) {
      const a = samples[i];
      path.moveTo(a.x - a.nx * halfW, a.y - a.ny * halfW);
      path.lineTo(a.x + a.nx * halfW, a.y + a.ny * halfW);
      if (!stagger || i >= samples.length - 1) continue;
      const b = samples[i + 1];
      const off = (i % 2 === 0 ? -0.34 : 0.34) * halfW;
      path.moveTo(a.x + a.nx * off, a.y + a.ny * off);
      path.lineTo(b.x + b.nx * off, b.y + b.ny * off);
    }
  });
}

function drawCurbBlocks(ctx: CanvasRenderingContext2D, pts: number[][], spec: { inner: number; outer: number; spacing: number; color: string }) {
  const key = `curb:${spec.inner}:${spec.outer}:${spec.spacing}`;
  strokeCachedPath(ctx, pts, key, { width: 0.028, color: spec.color, cap: 'butt' }, path => {
    walkRoadSamples(pts, spec.spacing, s => {
      for (const side of [-1, 1]) {
        path.moveTo(s.x + s.nx * side * spec.inner, s.y + s.ny * side * spec.inner);
        path.lineTo(s.x + s.nx * side * spec.outer, s.y + s.ny * side * spec.outer);
      }
    }, spec.spacing * 0.6);
  });
}

function drawRoadsidePebbles(ctx: CanvasRenderingContext2D, pts: number[][], edge: number, spacing: number, color: string) {
  fillCachedPath(ctx, pts, `peb:${edge}:${spacing}`, color, path => {
    walkRoadSamples(pts, spacing, s => {
      const h = hash2(Math.round(s.x * 7), Math.round(s.y * 7));
      if (h < 0.45) return;
      const side = h > 0.72 ? 1 : -1;
      const dist = edge + (h - 0.5) * 0.14;
      const px = s.x + s.nx * side * dist, py = s.y + s.ny * side * dist;
      const r = 0.045 + (h % 0.03);
      path.moveTo(px + r, py);
      path.arc(px, py, r, 0, Math.PI * 2);
    }, 0.5);
  });
}

function drawSubmoduleCauseway(ctx: CanvasRenderingContext2D, pts: number[][]) {
  strokeMapBand(ctx, pts, { width: 1.38, color: 'rgba(84,104,58,.44)' });
  ctx.save();
  ctx.translate(0.04, 0.04);
  strokeMapBand(ctx, pts, { width: 1.16, color: 'rgba(36,44,50,.28)' });
  ctx.restore();
  strokeMapBand(ctx, pts, { width: 1.16, color: '#556270' });
  strokeMapBand(ctx, pts, { width: 0.98, color: '#cac8be' });
  strokeMapBand(ctx, pts, { width: 0.42, color: 'rgba(238,236,228,.40)' });
  drawAshlarJoints(ctx, pts, {
    halfW: 0.44, spacing: 0.46, color: 'rgba(68,80,92,.28)', lineWidth: 0.03, stagger: true,
    tint: 'rgba(92,104,116,.11)',
  });
  drawCurbBlocks(ctx, pts, { inner: 0.48, outer: 0.58, spacing: 0.72, color: 'rgba(34,42,50,.36)' });
  strokeMapBand(ctx, pts, { width: 0.055, color: 'rgba(244,242,234,.52)', offset: -0.465 });
  strokeMapBand(ctx, pts, { width: 0.055, color: 'rgba(54,66,78,.36)', offset: 0.465 });
  strokeMapBand(ctx, pts, { width: 0.072, color: 'rgba(62,92,122,.50)' });
}

function drawCobbledHighway(ctx: CanvasRenderingContext2D, pts: number[][]) {
  strokeMapBand(ctx, pts, { width: 1.32, color: 'rgba(96,118,58,.42)' });
  ctx.save();
  ctx.translate(0.035, 0.035);
  strokeMapBand(ctx, pts, { width: 1.12, color: 'rgba(54,48,34,.22)' });
  ctx.restore();
  strokeMapBand(ctx, pts, { width: 1.12, color: '#8e7f61' });
  strokeMapBand(ctx, pts, { width: 0.96, color: '#d5c9ac' });
  strokeMapBand(ctx, pts, { width: 0.42, color: 'rgba(240,232,212,.45)' });
  drawAshlarJoints(ctx, pts, {
    halfW: 0.44, spacing: 0.38, color: 'rgba(116,102,76,.26)', lineWidth: 0.028, stagger: true,
    tint: 'rgba(136,120,90,.10)',
  });
  drawCurbBlocks(ctx, pts, { inner: 0.47, outer: 0.56, spacing: 0.64, color: 'rgba(84,72,50,.28)' });
  strokeMapBand(ctx, pts, { width: 0.05, color: 'rgba(246,240,224,.48)', offset: -0.46 });
  strokeMapBand(ctx, pts, { width: 0.05, color: 'rgba(96,84,60,.30)', offset: 0.46 });
  strokeMapBand(ctx, pts, { width: 0.13, color: 'rgba(170,154,122,.22)', offsets: [-0.35, 0.35] });
}

function drawTradeRoad(ctx: CanvasRenderingContext2D, pts: number[][], withEdge = true) {
  if (withEdge) {
    strokeMapBand(ctx, pts, { width: 1.24, color: 'rgba(104,128,62,.32)' });
    strokeMapBand(ctx, pts, { width: 1.04, color: '#a18d64' });
  }
  strokeMapBand(ctx, pts, { width: 0.90, color: '#cbb687' });
  strokeMapBand(ctx, pts, { width: 0.16, color: 'rgba(122,150,76,.22)' });
  strokeMapBand(ctx, pts, { width: 0.11, color: 'rgba(142,118,74,.20)', offsets: [-0.34, 0.34] });
  strokeMapBand(ctx, pts, { width: 0.04, color: 'rgba(232,216,178,.24)', offsets: [-0.24, 0.24] });
  drawRoadsidePebbles(ctx, pts, 0.56, 0.85, 'rgba(124,108,76,.42)');
}

function drawDirtTrack(ctx: CanvasRenderingContext2D, pts: number[][], withEdge = true) {
  if (withEdge) strokeMapBand(ctx, pts, { width: 1.12, color: 'rgba(108,134,64,.28)' });
  strokeMapBand(ctx, pts, { width: 0.92, color: '#bea678' });
  strokeMapBand(ctx, pts, { width: 0.26, color: 'rgba(112,150,76,.42)' });
  strokeMapBand(ctx, pts, { width: 0.12, color: 'rgba(134,110,68,.24)', offsets: [-0.32, 0.32] });
  drawRoadsidePebbles(ctx, pts, 0.50, 1.05, 'rgba(120,104,72,.34)');
}

function drawRuinedRegionalRoad(ctx: CanvasRenderingContext2D, pts: number[][], isSub: boolean) {
  strokeMapBand(ctx, pts, { width: 1.06, color: 'rgba(106,126,76,.32)' });
  strokeMapBand(ctx, pts, { width: 0.76, color: 'rgba(154,158,136,.36)', cap: 'butt', dash: [0.9, 0.65] });
  const halfW = isSub ? 0.44 : 0.39;
  fillCachedPath(ctx, pts, `ruin:${halfW}`, '#b5bab1', path => {
    const samples = sampleRoadPoints(pts, 0.42, 0.3);
    for (let i = 0; i < samples.length - 1; i++) {
      const a = samples[i], b = samples[i + 1];
      const h = hash2(Math.round(a.x * 6), Math.round(a.y * 6));
      if (h < 0.34) continue;
      const shift = (h - 0.65) * 0.12;
      const hw = halfW * (0.58 + (h % 0.32));
      path.moveTo(a.x + a.nx * (shift - hw), a.y + a.ny * (shift - hw));
      path.lineTo(b.x + b.nx * (shift - hw), b.y + b.ny * (shift - hw));
      path.lineTo(b.x + b.nx * (shift + hw), b.y + b.ny * (shift + hw));
      path.lineTo(a.x + a.nx * (shift + hw), a.y + a.ny * (shift + hw));
      path.closePath();
    }
  });
}

function drawAoeRegionalBody(ctx: CanvasRenderingContext2D, road: RepoRoad, pts: number[][], highlight: boolean, withEdge: boolean) {
  if (!highlight && (road.ruin || 0) >= 0.5) drawRuinedRegionalRoad(ctx, pts, road.kind === 'submodule');
  else if (road.kind === 'submodule') drawSubmoduleCauseway(ctx, pts);
  else if (road.grade >= 2) drawCobbledHighway(ctx, pts);
  else if (road.grade === 1) drawTradeRoad(ctx, pts, withEdge);
  else drawDirtTrack(ctx, pts, withEdge);
}

/** Paint soft grass verges and earth borders for dirt/trade highways before local lane fills fuse into them. */
export function drawAoeRegionalRoadBase(ctx: CanvasRenderingContext2D, road: RepoRoad, dimmed: boolean) {
  if ((road.ruin || 0) >= 0.5 || road.kind === 'submodule' || road.grade >= 2) return;
  const raw = road.renderPts && road.renderPts.length >= 2 ? road.renderPts : road.pts;
  withFlattenedRoad(ctx, raw, pts => {
    if (dimmed) ctx.globalAlpha = 0.42;
    if (road.grade === 1) {
      strokeMapBand(ctx, pts, { width: 1.24, color: 'rgba(104,128,62,.32)' });
      strokeMapBand(ctx, pts, { width: 1.04, color: '#a18d64' });
    } else {
      strokeMapBand(ctx, pts, { width: 1.12, color: 'rgba(108,134,64,.28)' });
    }
  });
}

export function drawAoeRegionalRoad(ctx: CanvasRenderingContext2D, road: RepoRoad, highlight: boolean, dimmed: boolean, skipDirtBase = false) {
  const raw = road.renderPts && road.renderPts.length >= 2 ? road.renderPts : road.pts;
  const isSub = road.kind === 'submodule';
  withFlattenedRoad(ctx, raw, pts => {
    if (dimmed) ctx.globalAlpha = 0.42;
    if (highlight) strokeMapBand(ctx, pts, { width: 1.56, color: isSub ? 'rgba(62,134,196,.34)' : 'rgba(232,174,48,.36)' });
    drawAoeRegionalBody(ctx, road, pts, highlight, !skipDirtBase);
    if (!highlight) return;
    strokeMapBand(ctx, pts, { width: 0.07, color: isSub ? 'rgba(56,124,186,.86)' : 'rgba(224,162,36,.88)', offsets: [-0.56, 0.56] });
  });
}

function drawAoeOrganicPass(ctx: CanvasRenderingContext2D, raw: number[][], grade: number, ruin: number, pass: 'edge' | 'fill') {
  const ruined = ruin >= 0.48;
  const w = ruined ? (grade >= 2 ? 0.50 : 0.34) : grade >= 2 ? 0.56 : grade === 1 ? 0.44 : 0.30;
  withFlattenedRoad(ctx, raw, pts => {
    if (pass === 'edge') {
      if (ruined) { strokeMapBand(ctx, pts, { width: w + 0.1, color: 'rgba(98,116,74,.32)' }); return; }
      strokeMapBand(ctx, pts, { width: w + 0.14, color: 'rgba(98,126,64,.24)' });
      strokeMapBand(ctx, pts, { width: w, color: grade >= 2 ? '#8f8062' : '#a18d64' });
      return;
    }
    if (ruined) { strokeMapBand(ctx, pts, { width: w, color: 'rgba(186,188,178,.72)', cap: 'butt', dash: [0.45, 0.38] }); return; }
    if (grade >= 2) {
      strokeMapBand(ctx, pts, { width: 0.44, color: '#d5c9ad' });
      drawAshlarJoints(ctx, pts, { halfW: 0.21, spacing: 0.36, color: 'rgba(116,102,76,.26)', lineWidth: 0.025, stagger: false });
      return;
    }
    strokeMapBand(ctx, pts, { width: grade === 1 ? 0.34 : 0.21, color: '#cbb687' });
  });
}

export function drawAoeOrganicRoadEdge(ctx: CanvasRenderingContext2D, raw: number[][], grade: number, ruin = 0) {
  drawAoeOrganicPass(ctx, raw, grade, ruin, 'edge');
}

export function drawAoeOrganicRoadFill(ctx: CanvasRenderingContext2D, raw: number[][], grade: number, ruin = 0) {
  drawAoeOrganicPass(ctx, raw, grade, ruin, 'fill');
}

export function drawAoeOrganicRoad(ctx: CanvasRenderingContext2D, raw: number[][], grade: number, ruin = 0) {
  drawAoeOrganicRoadEdge(ctx, raw, grade, ruin);
  drawAoeOrganicRoadFill(ctx, raw, grade, ruin);
}

function fillHalfWidth(edgeHalfW: number) {
  if (edgeHalfW >= 0.50) return 0.45;
  if (edgeHalfW >= 0.44) return 0.46;
  if (edgeHalfW >= 0.26) return 0.22;
  return edgeHalfW >= 0.20 ? 0.17 : 0.105;
}

/** Paint concave C1-tangent curb turnouts on the inner corners of T/Y junctions and crossroads. */
export function drawAoeJunctionPads(
  ctx: CanvasRenderingContext2D,
  junctions: import('./world-types.js').Compound['junctions'],
  ruin: number,
  pass: 'edge' | 'fill',
) {
  if (!junctions?.length || ruin >= 0.48) return;
  withIsoGround(ctx, () => {
    for (const j of junctions) {
      if (j.onStone) continue;
      const reach = j.hostW >= 0.45 ? 0.34 : 0.24;
      if (pass === 'edge') {
        const vergeH = j.hostW >= 0.45 ? j.hostW + 0.10 : j.hostW + 0.07;
        ctx.fillStyle = 'rgba(98,126,64,.24)';
        fillJunctionFillets(ctx, j, vergeH, j.branchW + 0.07, reach);
        ctx.fillStyle = j.grade >= 2 ? '#8f8062' : '#a18d64';
        fillJunctionFillets(ctx, j, j.hostW, j.branchW, reach);
      } else {
        ctx.fillStyle = j.grade >= 2 ? '#d5c9ad' : '#cbb687';
        fillJunctionFillets(ctx, j, fillHalfWidth(j.hostW), fillHalfWidth(j.branchW), reach);
      }
    }
  });
}

export function drawAoeFootpath(ctx: CanvasRenderingContext2D, raw: number[][]) {
  withFlattenedRoad(ctx, raw, pts => {
    strokeMapBand(ctx, pts, { width: 0.24, color: 'rgba(114,98,70,.42)' });
    strokeMapBand(ctx, pts, { width: 0.16, color: 'rgba(222,208,178,.86)' });
  }, 0.35);
}
