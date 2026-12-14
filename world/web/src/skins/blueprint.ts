import { drawCrewWorkFeedback } from '../render-sites';
import { drawStagePips } from '../render-stage-pips';
import { expeditionStageSummary, isVerifierStep, memberHarnessColor, siteStageSummary, visibleExpeditionCrew } from '../zeroshot-stages';
import { feedbackHooks } from './feedback';
import theme from './blueprint-theme.js';
import { drawBlueprintClearing } from '../clearing-render.js';
import { BLUEPRINT_LAYER_HOOKS, BLUEPRINT_PIPELINE_HOOKS } from '../layers/skins';
import { isoScreenDir } from '../agent-path.js';
import { strokeCachedPath, strokeMapBand, walkRoadSamples, withFlattenedRoad, withIsoGround } from '../road-surface';
import { siteBuilders } from '../site-builders';
import { fieldWagonStatus } from '../layers/profiles/units';
import { blueprintFieldUnit } from '../layers/profiles/skins-blueprint';
import type { DistrictItem, RoadFocus, RoadHighlight, RoadLayer, SkinHooks, SkinnedAgent, SkinnedCrewWorker } from '../skin-types.js';
import type { Position } from '../layout/types.js';
import type { Compound, DrawItem, RepoRoad, TerrainPass, World } from '../world-types.js';
import type { SkinGeometry } from '../skin-geometry.js';
/**
 * Blueprint (CAD / Presentation Mode) — Crisp dark-navy isometric technical wireframe.
 *
 * Demonstrates minimal-override skin authoring: overrides terrain, roads, structures,
 * props, and units with clean architectural linework while inheriting base hooks cleanly.
 */

import {hqRoleFromStyle} from '../skin-contract.js';

function strokeGridLine(tctx: CanvasRenderingContext2D, a: number[], b: number[], major: boolean, invScale: number) {
  tctx.strokeStyle = major ? 'rgba(92,196,255,.22)' : 'rgba(92,196,255,.08)';
  tctx.lineWidth = (major ? 1 : 0.65) * invScale;
  tctx.beginPath();
  tctx.moveTo(a[0], a[1]);
  tctx.lineTo(b[0], b[1]);
  tctx.stroke();
}

function drawMajorCrosshairs(tctx: CanvasRenderingContext2D, b: { x0: number; x1: number; y0: number; y1: number }, inv: number) {
  const startX = Math.ceil(b.x0 / 4) * 4;
  const startY = Math.ceil(b.y0 / 4) * 4;
  const arm = 3.2 * inv;
  tctx.strokeStyle = 'rgba(130,214,255,.32)';
  tctx.lineWidth = 0.85 * inv;
  tctx.beginPath();
  for (let x = startX; x <= b.x1; x += 4) {
    for (let y = startY; y <= b.y1; y += 4) {
      const sx = (x - y) * 32, sy = (x + y) * 16;
      tctx.moveTo(sx - arm, sy); tctx.lineTo(sx + arm, sy);
      tctx.moveTo(sx, sy - arm * 0.65); tctx.lineTo(sx, sy + arm * 0.65);
    }
  }
  tctx.stroke();
}

function drawTerrain(g: SkinGeometry, cache: TerrainPass) {
  const {tctx, bounds: b} = g.beginTerrainPass(cache, '#0a192e');
  const inv = 1 / Math.max(1, g.cam.scale);
  for (let x = b.x0; x <= b.x1; x++) {
    strokeGridLine(tctx, [(x - b.y0) * 32, (x + b.y0) * 16], [(x - b.y1) * 32, (x + b.y1) * 16], x % 4 === 0, inv);
  }
  for (let y = b.y0; y <= b.y1; y++) {
    strokeGridLine(tctx, [(b.x0 - y) * 32, (b.x0 + y) * 16], [(b.x1 - y) * 32, (b.x1 + y) * 16], y % 4 === 0, inv);
  }
  drawMajorCrosshairs(tctx, b, inv);
}

function drawOrganicRoad(g: SkinGeometry, item: RoadLayer) {
  const grade = item.grade ?? 0;
  const ruined = (item.ruin ?? 0) >= 0.5;
  withFlattenedRoad(g.ctx, item.pts, pts => {
    const col = ruined ? 'rgba(128,158,186,.35)' : grade >= 2 ? 'rgba(86,204,255,.72)' : 'rgba(86,204,255,.42)';
    if (grade >= 2 && !ruined) {
      strokeMapBand(g.ctx, pts, { width: 0.42, color: 'rgba(86,204,255,.06)' });
      strokeMapBand(g.ctx, pts, { width: 0.024, color: 'rgba(86,204,255,.32)', offsets: [-0.21, 0.21] });
    }
    strokeMapBand(g.ctx, pts, { width: grade >= 2 ? 0.052 : 0.036, color: col, cap: 'butt', dash: ruined ? [0.28, 0.28] : undefined });
  });
}

function drawBlueprintCorridor(ctx: CanvasRenderingContext2D, raw: number[][], spec: { halfW: number; edge: string; center: string; fill: string; centerW: number; dash?: number[]; ticks: boolean }) {
  withFlattenedRoad(ctx, raw, pts => {
    strokeMapBand(ctx, pts, { width: spec.halfW * 2, color: spec.fill, cap: 'butt' });
    strokeMapBand(ctx, pts, { width: 0.032, color: spec.edge, offsets: [-spec.halfW, spec.halfW], cap: 'butt', dash: spec.dash });
    strokeMapBand(ctx, pts, { width: spec.centerW, color: spec.center, cap: 'butt', dash: spec.dash });
    if (!spec.ticks) return;
    strokeCachedPath(ctx, pts, `bp-ticks:${spec.halfW}`, { width: 0.026, color: spec.edge, cap: 'butt' }, path => {
      walkRoadSamples(pts, 1.35, s => {
        for (const side of [-1, 1]) {
          const a = spec.halfW * side, b = (spec.halfW + 0.11) * side;
          path.moveTo(s.x + s.nx * a, s.y + s.ny * a);
          path.lineTo(s.x + s.nx * b, s.y + s.ny * b);
        }
      }, 0.8);
    });
  });
}

function blueprintRoadPalette(road: RepoRoad) {
  if (road.kind === 'submodule') {
    return { center: '#56ccff', edge: 'rgba(86,204,255,.46)', fill: 'rgba(86,204,255,.08)', ticks: true };
  }
  if (road.grade >= 2) {
    return { center: '#ffc44a', edge: 'rgba(255,196,74,.44)', fill: 'rgba(255,196,74,.06)', ticks: true };
  }
  return { center: 'rgba(130,206,255,.72)', edge: 'rgba(110,188,240,.34)', fill: 'rgba(86,204,255,.05)', ticks: false };
}

function drawRegionalRoad(g: SkinGeometry, road: RepoRoad, state: RoadHighlight) {
  const pts = road.renderPts && road.renderPts.length >= 2 ? road.renderPts : road.pts;
  if (!pts || pts.length < 2) return;
  g.ctx.save();
  if (state.dimmed) g.ctx.globalAlpha = 0.25;
  const pal = blueprintRoadPalette(road);
  drawBlueprintCorridor(g.ctx, pts, {
    halfW: 0.48, ...pal,
    centerW: state.highlight ? 0.085 : 0.048,
    dash: (road.ruin || 0) >= 0.5 ? [0.35, 0.32] : undefined,
  });
  g.ctx.restore();
}

function drawWorkPaths(g: SkinGeometry, comp: Compound) {
  const ruin = comp.ruin;
  for (const pts of comp.approaches) drawOrganicRoad(g, {pts, grade: 0, ruin});
  if (comp.camp?.road) drawOrganicRoad(g, {pts: comp.camp.renderRoad ?? comp.camp.road, grade: 0, ruin});
  for (const site of comp.sites) {
    for (const pts of site.renderRoads ?? site.allRoads) {
      drawBlueprintCorridor(g.ctx, pts, {
        halfW: 0.17, edge: 'rgba(255,196,74,.34)', center: 'rgba(255,196,74,.48)', fill: 'rgba(255,196,74,.05)',
        centerW: 0.032, dash: [0.24, 0.24], ticks: false,
      });
    }
    if (site.camp?.road) drawOrganicRoad(g, {pts: site.camp.renderRoad ?? site.camp.road, grade: 0, ruin});
  }
}

function drawCompoundRoads(g: SkinGeometry, comp: Compound) {
  const ruin = comp.ruin || 0;
  for (const d of comp.districts) drawOrganicRoad(g, {pts: d.renderRoad ?? d.road, grade: d.roadGrade, ruin});
  drawWorkPaths(g, comp);
  comp.pipelineRoads?.forEach(pts => drawOrganicRoad(g, {pts, grade: 0, ruin}));
  comp.outpostRoads?.forEach(pts => drawOrganicRoad(g, {pts, grade: 0, ruin}));
  if (!comp.junctions?.length) return;
  withIsoGround(g.ctx, () => {
    g.ctx.fillStyle = '#0a192e';
    g.ctx.strokeStyle = 'rgba(86,204,255,.68)';
    g.ctx.lineWidth = 0.036;
    for (const j of comp.junctions!) {
      g.ctx.beginPath(); g.ctx.arc(j.x, j.y, 0.16, 0, Math.PI * 2); g.ctx.fill(); g.ctx.stroke();
    }
  });
}

function drawCompoundDrafting(g: SkinGeometry, comp: Compound) {
  const {cx, cy, maturity, snap} = comp;
  const ruin = comp.ruin || 0;
  const padR = 54 * (g.townRx(maturity) + 0.65);
  const stroke = ruin >= 0.5 ? 'rgba(132,162,190,.35)' : !g.isRepo(comp.f) ? 'rgba(255,196,74,.65)' : 'rgba(86,204,255,.52)';
  g.glowEllipse({x: cx, y: cy, rx: padR, ry: padR * 0.5, color: '#0a192e', alpha: 0.92});
  g.energyRing({x: cx, y: cy, rx: padR, ry: padR * 0.5, color: stroke, lw: 1.3, dash: snap.founded ? null : [4, 4]});
  if (snap.founded && maturity >= 0.55) {
    g.energyRing({x: cx, y: cy, rx: padR * 0.78, ry: padR * 0.39, color: 'rgba(86,204,255,.28)', lw: 0.9, dash: [3, 4]});
  }
  for (const s of comp.sites) {
    g.glowEllipse({x: s.x, y: s.y, rx: 28, ry: 14, color: '#0a192e', alpha: 0.88});
    g.energyRing({x: s.x, y: s.y, rx: 28, ry: 14, color: '#ffc44a', lw: 1.3, dash: [4, 3]});
  }
}

function drawGroundLayers(g: SkinGeometry, world: World | null, focus: RoadFocus) {
  g.renderWorldGround(world, focus, {
    clearing: comp => drawBlueprintClearing(g.ctx, comp),
    compoundRoads: comp => drawCompoundRoads(g, comp),
    regionalRoad: (road, state) => drawRegionalRoad(g, road, state),
    compound: comp => drawCompoundDrafting(g, comp),
    organicRoad: item => drawOrganicRoad(g, item),
  });
}

function drawTree(g: SkinGeometry, prop: Position & { variant: number }) {
  const [px, py] = g.P(prop.x, prop.y, 0);
  g.ctx.strokeStyle = 'rgba(92,196,255,.16)';
  g.ctx.lineWidth = 0.8;
  g.ctx.beginPath();
  g.ctx.moveTo(px - 3, py);
  g.ctx.lineTo(px + 3, py);
  g.ctx.moveTo(px, py - 2);
  g.ctx.lineTo(px, py + 2);
  g.ctx.stroke();
}

function noop() {}

function pushTownWalls(g: SkinGeometry, comp: Compound, things: DrawItem[]) {
  const {cx, cy, maturity, snap, f} = comp;
  if (!snap.founded || f.error) return;
  const wr = g.townWallR(maturity);
  if (wr <= 0) return;
  const col = (comp.ruin || 0) >= 0.5 ? 'rgba(132,162,190,.4)' : 'rgba(86,204,255,.55)';
  things.push({
    d: cx + cy - 0.5,
    draw: () => g.wireBox({x: cx, y: cy, rx: wr, ry: wr, h: 10, stroke: col, fill: 'rgba(86,204,255,.04)', lw: 1}),
  });
}

function hqColors(role: string, ruin: number) {
  if (ruin >= 0.5) return {stroke: '#6d8aa6', fill: 'rgba(109,138,166,.1)'};
  if (role === 'autonomous') return {stroke: '#ffc44a', fill: 'rgba(255,196,74,.14)'};
  if (role === 'docs') return {stroke: '#4ae89a', fill: 'rgba(74,232,154,.12)'};
  return {stroke: '#56ccff', fill: 'rgba(86,204,255,.14)'};
}

function drawTownCenter(g: SkinGeometry, comp: Compound) {
  const {cx, cy, maturity, snap} = comp;
  if (!snap.founded) {
    g.wireBox({x: cx, y: cy, rx: 0.5, ry: 0.5, h: 12, stroke: 'rgba(86,204,255,.45)', lw: 1});
    comp.peakZ = 16;
    return;
  }
  const rx = g.townRx(maturity), ry = g.townRy(maturity);
  const tall = Math.round(18 + maturity * 28);
  const role = hqRoleFromStyle(comp.archStyle);
  const {stroke, fill} = hqColors(role, comp.ruin || 0);
  g.wireBox({x: cx, y: cy, rx, ry, h: tall, shadow: tall * (maturity >= 0.42 ? 1.48 : 1), stroke, fill, lw: 1.35});
  const crown = maturity >= 0.42 ? Math.round(tall * 0.48) : 0;
  if (crown) g.wireBox({x: cx, y: cy, z: tall, rx: rx * 0.58, ry: ry * 0.58, h: crown, stroke, fill, lw: 1.1});
  if (role === 'docs') g.energyRing({x: cx, y: cy, z: tall + 8, rx: rx * 24, ry: ry * 12, color: '#4ae89a', lw: 1.3});
  comp.peakZ = tall + crown + 10;
}

function drawDistrictStructure(g: SkinGeometry, item: DistrictItem) {
  const {sub, isHot, ruin = 0} = item;
  const stroke = isHot ? '#ffc44a' : ruin >= 0.5 ? '#5b7a99' : '#56ccff';
  const fill = isHot ? 'rgba(255,196,74,.18)' : 'rgba(86,204,255,.11)';
  const lw = 1.15 / Math.max(1, g.cam.scale * 0.72);
  g.wireBox({x: sub.x, y: sub.y, rx: sub.rx, ry: sub.ry, h: Math.max(8, sub.tall), stroke, fill, lw});
}

function drawNodeDot(g: SkinGeometry, x: number, y: number, color: string, opts: { r?: number; diamond?: boolean } = {}) {
  const { r = 4.2, diamond = false } = opts;
  const [px, py] = g.P(x, y, r * 1.4);
  g.ctx.fillStyle = color;
  g.ctx.beginPath();
  if (diamond) {
    g.ctx.moveTo(px, py - r - 0.6); g.ctx.lineTo(px + r + 0.6, py);
    g.ctx.lineTo(px, py + r + 0.6); g.ctx.lineTo(px - r - 0.6, py);
    g.ctx.closePath();
  } else {
    g.ctx.arc(px, py, r, 0, Math.PI * 2);
  }
  g.ctx.fill();
  g.ctx.strokeStyle = '#e4f3ff';
  g.ctx.lineWidth = Math.max(0.45, r / 4.2);
  g.ctx.stroke();
}

function drawMotionChevron(g: SkinGeometry, it: Pick<SkinnedAgent, 'x' | 'y' | 'motion'>, color: string, r: number) {
  const m = it.motion;
  if (!m?.walking || m.speedNorm < 0.08) return;
  const amp = Math.min(1, m.speedNorm);
  const [ux, uy] = isoScreenDir(m.dx, m.dy);
  const [px, py] = g.P(it.x, it.y, r * 1.4);
  const {ctx} = g;
  ctx.save();
  ctx.globalAlpha = 0.25 + 0.75 * amp;
  ctx.strokeStyle = color;
  ctx.lineWidth = Math.max(0.7, r / 3.2);
  ctx.lineCap = 'round';
  const count = m.transit ? 2 : 1;
  for (let i = 0; i < count; i++) {
    const tip = r + 2.2 + amp * 1.4 + i * 4;
    const tx = px + ux * tip, ty = py + uy * tip;
    ctx.beginPath();
    ctx.moveTo(tx - ux * 3.2 - uy * 2.6, ty - uy * 3.2 + ux * 2.6);
    ctx.lineTo(tx, ty);
    ctx.lineTo(tx - ux * 3.2 + uy * 2.6, ty - uy * 3.2 - ux * 2.6);
    ctx.stroke();
  }
  ctx.restore();
}

function drawBlueprintCrew(g: SkinGeometry, w: SkinnedCrewWorker, t: number) {
  const verifier = isVerifierStep(w.member);
  drawCrewWorkFeedback(g._env, w, t, verifier ? '#56ccff' : '#ffc44a');
  const color = memberHarnessColor(w.member) || (verifier ? '#56ccff' : w.working ? '#ffc44a' : '#56ccff');
  drawNodeDot(g, w.x, w.y, color, { r: 3.8, diamond: verifier });
  drawMotionChevron(g, w, color, 3.8);
}

function drawBlueprintExternal(g: SkinGeometry, it: SkinnedAgent) {
  const color = (it.hs && it.hs.color) || '#4ae89a';
  const r = 4.5 * (it.indoor ? Math.min(0.88, Math.max(0.45, 2.7 / Math.max(1, g.cam.scale))) : 1);
  drawNodeDot(g, it.x, it.y, color, { r });
  drawMotionChevron(g, it, color, r);
}

function drawBlueprintSite(g: SkinGeometry, s: import('../layout/types.js').Site, t: number) {
  g.wireBox({ x: s.x, y: s.y, rx: 0.56, ry: 0.56, h: 24, stroke: '#ffc44a', fill: 'rgba(255,196,74,.16)', lw: 1.3 });
  const [bx, by] = g.P(s.x, s.y, 36);
  drawStagePips(g.ctx, { x: bx, y: by }, siteStageSummary(s), { theme: 'blueprint', t, reducedMotion: g.still.matches });
}

function drawBlueprintSeatedExternal(g: SkinGeometry, s: SkinnedAgent) {
  drawNodeDot(g, s.x, s.y, (s.hs && s.hs.color) || '#6d92b4', { r: 3.4 });
}

const BP_EXP_OFFSETS: [number, number][] = [[0.58, 0.44], [-0.52, 0.46], [0.06, 0.68]];

/** An unconfigured run's Field Wagon, drawn as a CAD payload unit with its crew and stage pips. */
function drawBlueprintExpedition(g: SkinGeometry, item: Compound['exps'][number], t: number) {
  const summary = expeditionStageSummary(item.e);
  const status = fieldWagonStatus(item.e, summary);
  g.ctx.save();
  g.ctx.translate(...g.P(item.x, item.y));
  blueprintFieldUnit(g.ctx, { run: item.e, status }, t, g.still.matches);
  g.ctx.restore();
  visibleExpeditionCrew(item.e).forEach(({ verifier, harnessColor }, idx) => {
    const [ox, oy] = BP_EXP_OFFSETS[idx];
    const col = harnessColor || (verifier ? '#56ccff' : '#4ae89a');
    drawNodeDot(g, item.x + ox, item.y + oy, col, { r: 3.5, diamond: verifier });
  });
  const [bx, by] = g.P(item.x, item.y, status === 'awaiting' ? 54 : 34);
  drawStagePips(g.ctx, { x: bx, y: by }, summary, { theme: 'blueprint', t, reducedMotion: g.still.matches });
}

const BP_HOOKS = Object.freeze<Partial<SkinHooks>>({
  ...feedbackHooks('blueprint'),
  layers: BLUEPRINT_LAYER_HOOKS,
  drawTerrain: (g, cache) => drawTerrain(g, cache),
  drawGroundLayers: (g, world, focus) => drawGroundLayers(g, world, focus),
  drawOrganicRoad: (g, item) => drawOrganicRoad(g, item),
  drawRegionalRoad: (g, road, state) => drawRegionalRoad(g, road, state),
  drawTree: (g, prop) => drawTree(g, prop),
  drawWildFlora: noop,
  drawRubbleStone: noop,
  drawRuinMist: noop,
  drawRuinCrows: noop,
  pushTownWalls: (g, comp, things) => pushTownWalls(g, comp, things),
  drawTownCenter: (g, comp) => drawTownCenter(g, comp),
  drawDistrictStructure: (g, item) => drawDistrictStructure(g, item),
  drawStation: (g, st) => g.wireBox({x: st.x, y: st.y, rx: 0.4, ry: 0.4, h: 14, stroke: st.group && st.group.state === 'running' ? '#4ae89a' : '#56ccff', fill: 'rgba(86,204,255,.12)'}),
  drawMetaTower: (g, m) => { g.wireBox({x: m.x, y: m.y, rx: 0.46, ry: 0.46, h: 40, stroke: '#c296ff', fill: 'rgba(194,150,255,.14)', lw: 1.3}); g.energyRing({x: m.x, y: m.y, z: 42, rx: 18, ry: 9, color: '#c296ff', lw: 1.2}); },
  drawConstructionSite: (g, s, _comp, t) => drawBlueprintSite(g, s, t),
  drawCampfire: (g, c) => g.energyRing({x: c.x, y: c.y, rx: 16, ry: 8, color: 'rgba(86,204,255,.45)', lw: 1.1, dash: [3, 3]}),
  drawBenchLog: (g, pts) => { if (pts && pts.length >= 2) g.beam({x1: pts[0][0], y1: pts[0][1], x2: pts[1][0], y2: pts[1][1], color: '#56ccff', lw: 2, alpha: 0.45}); },
  drawRestingFigure: (g, s) => drawNodeDot(g, s.x, s.y, '#6d92b4', { r: 3.2 }),
  drawCrewWorker: (g, w, t) => drawBlueprintCrew(g, w, t),
  drawExternalWorker: (g, it) => drawBlueprintExternal(g, it),
  drawExternalSeated: (g, s) => drawBlueprintSeatedExternal(g, s),
  drawExternalBenchPad: (g, b) => g.energyRing({x: b.x, y: b.y, rx: 22, ry: 11, color: 'rgba(86,204,255,.35)', lw: 1, dash: [3, 3]}),
  drawEpicMonument: (g, ep) => g.wireBox({x: ep.x, y: ep.y, rx: 0.3, ry: 0.3, h: 22, stroke: '#4ae89a', fill: 'rgba(74,232,154,.16)', lw: 1.2}),
  drawCart: (g, c) => g.wireBox({x: c.x, y: c.y, rx: 0.2, ry: 0.2, h: 7, stroke: '#ffc44a', fill: 'rgba(255,196,74,.14)', lw: 1}),
  drawBarn: (g, b) => g.wireBox({x: b.x, y: b.y, rx: 0.5, ry: 0.45, h: 13, stroke: '#56ccff', fill: 'rgba(86,204,255,.12)'}),
  drawExpeditionTent: (g, item, t) => drawBlueprintExpedition(g, item, t),
  ...BLUEPRINT_PIPELINE_HOOKS,
});

export default Object.freeze({
  ...theme,
  hooks: BP_HOOKS,
});
