/** District structures with OCP shape renderer registry. */
import type { Building, District } from './layout/types.js';
import type { DistrictItem, RoofSpec } from './skin-types.js';
import type { RenderEnv } from './world-types.js';
import { radialGlow, withGroundShadow } from './lighting/index';
import { districtMaterial, drawnStories } from './archetypes.js';
import { drawAwning, drawColonnade, drawConicalRoof, drawDome, drawDoorway, drawTimberFrame, drawWallWindows } from './iso-facades.js';
import { box, cylinder, FACADE_LOD, P, poly } from './iso-primitives.js';
import { shade, strSeed, weatherHex } from './math.js';
import { drawBreachedRoof, drawRoof } from './render-roofs.js';
import { drawRuinedCylinderTop, drawRuinedTop, drawWallCracksAndVines } from './render-ruins.js';

type DistrictRenderContext = ReturnType<typeof districtRenderContext>;

/**
 * Window glass: lit while agents work, otherwise a dark slate pane. A fixed tone, not a darker wall
 * shade, so panes still stand out on the shaded south-west wall of a pale or brick building.
 */
function paneFill(dc: DistrictRenderContext) {
  return dc.litWin || (dc.ruin >= 0.45 ? '#2b3137' : '#4f5965');
}

/** Panes along a wall: more across a wider wall and one row per storey, so a large hall is not a blank face. */
function drawPaneGrid(ctx: CanvasRenderingContext2D, dc: DistrictRenderContext, spec: { a: number[]; b: number[]; half: number; z0: number; tall: number; arched?: boolean; frame?: string | null }) {
  const { a, b, half, z0, tall, arched = false, frame = null } = spec;
  const count = Math.max(1, Math.min(4, Math.ceil(half * 4.5)));
  const rows = Math.max(1, Math.min(4, Math.floor((tall - 4) / 13)));
  for (let i = 0; i < rows; i++) {
    const w0 = z0 + 4 + i * 13;
    drawWallWindows(ctx, { a, b, z0: w0, z1: Math.min(w0 + 7, z0 + tall - 2), count, lit: Boolean(dc.litWin), fill: paneFill(dc), arched, frame }, dc.lodScale);
  }
}

/** Front door on the south-east wall, shown once a town fits the screen. */
function drawFrontDoor(ctx: CanvasRenderingContext2D, dc: DistrictRenderContext, s: number[], e: number[], u = 0.5) {
  if (!dc.lod) return;
  const height = Math.min(8, Math.round(dc.effTall * 0.45));
  drawDoorway(ctx, { a: s, b: e, z0: dc.baseZ, height, u, fill: weatherHex(shade(dc.wall, -62), dc.ruin, '#2a3035', 0.85) }, dc.lodScale);
}

function drawWeatheredBoxRoof(ctx: CanvasRenderingContext2D, dc: DistrictRenderContext, spec: RoofSpec, key: string) {
  if (dc.ruin >= 0.42 && dc.rStyleIdx === 1) {
    drawBreachedRoof(ctx, { ...spec, seedKey: key, heavy: dc.ruin >= 0.65 }, dc.lodScale);
  } else if (dc.ruin >= 0.68) {
    drawBreachedRoof(ctx, { ...spec, seedKey: key + ':s2', heavy: false }, dc.lodScale);
  } else {
    drawRoof(ctx, spec, dc.lodScale);
  }
}

function drawRuinBoxRoof(ctx: CanvasRenderingContext2D, dc: DistrictRenderContext, opts: RoofSpec & { key: string }) {
  const { x, y, rx, ry, baseZ, height, roofHex, style, wallHex, key } = opts;
  const wCol = wallHex || dc.wall;
  if (!dc.isHot && dc.ruin >= 0.48 && dc.rStyleIdx === 0) {
    drawRuinedTop(ctx, { x, y, rx, ry, topZ: baseZ, wallCol: wCol, seedKey: key });
    return;
  }
  const spec = { x, y, rx: rx + 0.08, ry: ry + 0.08, baseZ, height, roofHex, style: style || 'pyramid', wallHex: wCol, lit: Boolean(dc.litWin) };
  if (dc.isHot) drawRoof(ctx, spec, dc.lodScale);
  else drawWeatheredBoxRoof(ctx, dc, spec, key);
}

function drawCylinderDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH, roofStyle } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, litWin, isHot, ruin, rStyleIdx, lodScale, bSeed, name } = dc;

  if (baseZ) cylinder(ctx, { x, y, z: 0, rx: rx + 0.05, ry: ry + 0.05, tall: baseZ, colour: plinthCol }, lodScale);
  cylinder(ctx, { x, y, z: baseZ, rx, ry, tall: effTall, colour: wall, bandHex: shade(wall, -26) }, lodScale);
  if (!isHot && ruin >= 0.5 && rStyleIdx !== 2) drawRuinedCylinderTop(ctx, { x, y, rx, ry, topZ: baseZ + effTall, wallCol: wall, seedKey: `${name}:${bSeed}` });
  else drawRoof(ctx, { x, y, rx: rx + 0.08, ry: ry + 0.08, baseZ: baseZ + effTall, height: roofH, roofHex, style: roofStyle || 'conical', wallHex: wall, lit: Boolean(litWin) }, lodScale);
  const pane = paneFill(dc);
  const zTop = baseZ + Math.min(11, effTall - 2);
  if (litWin) {
    const [wx, wy] = P(x, y + ry * 0.92, (baseZ + 4 + zTop) / 2);
    radialGlow(ctx, {x: wx, y: wy, rx: 8, ry: 8, color: litWin, alpha: 0.3});
  }
  poly(ctx, [P(x - rx * 0.24, y + ry * 0.92, baseZ + 4), P(x + rx * 0.24, y + ry * 0.92, baseZ + 4),
    P(x + rx * 0.24, y + ry * 0.92, zTop), P(x - rx * 0.24, y + ry * 0.92, zTop)], pane);
  if (effTall >= 26) {
    poly(ctx, [P(x - rx * 0.22, y + ry * 0.92, baseZ + 17), P(x + rx * 0.22, y + ry * 0.92, baseZ + 17),
      P(x + rx * 0.22, y + ry * 0.92, baseZ + 24), P(x - rx * 0.22, y + ry * 0.92, baseZ + 24)], pane);
  }
}

function drawRotundaCrown(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH } = sub;
  const { baseZ, effTall, wall, roofHex, isHot, ruin, rStyleIdx, lodScale, bSeed, name } = dc;
  if (!isHot && ruin >= 0.52 && rStyleIdx === 0) {
    drawRuinedTop(ctx, { x, y, rx, ry, topZ: baseZ + effTall, wallCol: wall, seedKey: `${name}:${bSeed}` });
    return;
  }
  cylinder(ctx, { x, y, z: baseZ + effTall, rx: rx * 0.72, ry: ry * 0.72, tall: 5, colour: shade(wall, 6) }, lodScale);
  if (!isHot && ruin >= 0.52) drawRuinedCylinderTop(ctx, { x, y, rx: rx * 0.72, ry: ry * 0.72, topZ: baseZ + effTall + 5, wallCol: shade(wall, 6), seedKey: `${name}:d:${bSeed}` });
  else drawDome(ctx, { x, y, rx: rx * 0.76, ry: ry * 0.76, baseZ: baseZ + effTall + 5, height: roofH, roofHex, finial: true });
}

function drawPlinthBox(ctx: CanvasRenderingContext2D, dc: DistrictRenderContext, spec: { x: number; y: number; rx: number; ry: number; }) {
  const { x, y, rx, ry } = spec;
  if (dc.baseZ) box(ctx, { x, y, z: 0, rx: rx + 0.06, ry: ry + 0.06, tall: dc.baseZ, colour: dc.plinthCol });
  box(ctx, { x, y, z: dc.baseZ, rx, ry, tall: dc.effTall, colour: dc.wall });
}

function drawCappedSilo(ctx: CanvasRenderingContext2D, dc: DistrictRenderContext, spec: { x: number; y: number; r: number; tall: number; col: string; ruinCut: number; roofH: number; roofHex: string; key: string; z?: number; }) {
  const { x, y, z = 0, r, tall, col, ruinCut, roofH, roofHex, key } = spec;
  cylinder(ctx, { x, y, z, rx: r, ry: r, tall, colour: col, bandHex: '#8d7f6c' }, dc.lodScale);
  if (!dc.isHot && dc.ruin >= ruinCut) {
    drawRuinedCylinderTop(ctx, { x, y, rx: r, ry: r, topZ: z + tall, wallCol: col, seedKey: key });
  } else {
    drawConicalRoof(ctx, { x, y, rx: r + 0.05, ry: r + 0.05, baseZ: z + tall, height: roofH, roofHex });
  }
}

function drawRotundaDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry } = sub;
  const { baseZ, effTall, litWin, ruin, lod, lodScale } = dc;
  drawPlinthBox(ctx, dc, { x, y, rx, ry });
  const W = [x - rx, y + ry];
  const S = [x + rx, y + ry];
  if (lod && effTall >= 14) drawColonnade(ctx, { a: W, b: S, z0: baseZ, z1: baseZ + Math.round(effTall * 0.45), count: rx >= 0.5 ? 3 : 2, fill: weatherHex('#534d44', ruin, '#31363a', 0.85) });
  drawWallWindows(ctx, { a: W, b: S, z0: baseZ + Math.round(effTall * 0.5), z1: baseZ + Math.min(effTall - 2, Math.round(effTall * 0.85)), count: 2, lit: Boolean(litWin), fill: paneFill(dc), arched: true }, lodScale);
  drawRotundaCrown(ctx, sub, dc);
}

function drawKeepDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH, tier } = sub;
  const { baseZ, effTall, wall, roofHex, litWin, isHot, ruin, lodScale, bSeed, name } = dc;
  if (tier >= 2) {
    const bx = x - rx * 0.78;
    const by = y - ry * 0.16;
    const bH = Math.round(effTall * 0.56);
    box(ctx, { x: bx, y: by, z: 0, rx: rx * 0.56, ry: ry * 0.62, tall: bH, colour: shade(wall, -8) });
    if (!isHot && ruin >= 0.55) drawRuinedTop(ctx, { x: bx, y: by, rx: rx * 0.56, ry: ry * 0.62, topZ: bH, wallCol: shade(wall, -8), seedKey: `${name}:kb:${bSeed}` });
    else drawRoof(ctx, { x: bx, y: by, rx: rx * 0.60, ry: ry * 0.66, baseZ: bH, height: 6, roofHex: shade(roofHex, -10), style: 'parapet', wallHex: shade(wall, -6) }, lodScale);
  }
  drawPlinthBox(ctx, dc, { x, y, rx, ry });
  drawWallWindows(ctx, { a: [x - rx, y + ry], b: [x + rx, y + ry], z0: baseZ + Math.round(effTall * 0.55), z1: baseZ + Math.min(effTall - 3, Math.round(effTall * 0.82)), count: 2, lit: Boolean(litWin), fill: litWin || (ruin >= 0.45 ? '#2b3137' : '#4a4e58'), arched: true }, lodScale);
  if (!isHot && ruin >= 0.48) drawRuinedTop(ctx, { x, y, rx, ry, topZ: baseZ + effTall, wallCol: wall, seedKey: `${name}:${bSeed}` });
  else drawRoof(ctx, { x, y, rx: rx + 0.05, ry: ry + 0.05, baseZ: baseZ + effTall, height: roofH, roofHex, style: 'battlements', wallHex: wall }, lodScale);
}

function drawSiloBarnDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH, tier } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, bSeed, name } = dc;
  const sr = Math.min(0.32, rx * 0.44);
  const sH = Math.round(effTall * 1.25);
  drawCappedSilo(ctx, dc, { x: x - rx * 0.56, y: y - ry * 0.48, r: sr, tall: sH, col: shade(wall, -4), ruinCut: 0.52, roofH: 9, roofHex: shade(roofHex, -10), key: `${name}:s1:${bSeed}` });
  if (tier >= 2) {
    drawCappedSilo(ctx, dc, { x: x + rx * 0.52, y: y - ry * 0.54, r: sr * 0.92, tall: Math.round(sH * 0.9), col: shade(wall, 2), ruinCut: 0.65, roofH: 8, roofHex: shade(roofHex, 6), key: `${name}:s2:${bSeed}` });
  }
  const bx = x + rx * 0.08;
  const by = y + ry * 0.14;
  if (baseZ) box(ctx, { x: bx, y: by, z: 0, rx: rx + 0.04, ry: ry + 0.04, tall: baseZ, colour: plinthCol });
  box(ctx, { x: bx, y: by, z: baseZ, rx, ry, tall: effTall, colour: wall });
  drawRuinBoxRoof(ctx, dc, { x: bx, y: by, rx, ry, baseZ: baseZ + effTall, height: roofH, roofHex, style: 'gambrel', wallHex: wall, key: `${name}:sb:${bSeed}` });
  drawPaneGrid(ctx, dc, { a: [bx - rx, by + ry], b: [bx + rx, by + ry], half: rx, z0: baseZ, tall: effTall });
}

function drawWatertowerDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry } = sub;
  const { effTall, wall, roofHex, litWin, isHot, ruin, lod, lodScale, bSeed, name } = dc;
  const px0 = x - rx * 0.46;
  const py0 = y - ry * 0.24;
  const pH = Math.max(9, Math.round(effTall * 0.68));
  box(ctx, { x: px0, y: py0, z: 0, rx: rx * 0.56, ry: ry * 0.54, tall: pH, colour: wall });
  if (!isHot && ruin >= 0.55) drawRuinedTop(ctx, { x: px0, y: py0, rx: rx * 0.56, ry: ry * 0.54, topZ: pH, wallCol: wall, seedKey: `${name}:wp:${bSeed}` });
  else drawRoof(ctx, { x: px0, y: py0, rx: rx * 0.60, ry: ry * 0.58, baseZ: pH, height: 7, roofHex: shade(roofHex, -8), style: 'parapet', wallHex: wall }, lodScale);
  const tx = x + rx * 0.22;
  const ty = y + ry * 0.16;
  const tr = Math.max(0.24, Math.min(0.40, rx * 0.62));
  const legH = Math.max(12, Math.round(effTall * 0.85));
  const tankH = Math.max(10, Math.round(effTall * 0.56));

  ctx.save(); ctx.strokeStyle = '#62564a'; ctx.lineWidth = 1.6;
  for (const [dx, dy] of [[-tr * 0.68, -tr * 0.68], [tr * 0.68, -tr * 0.68], [tr * 0.68, tr * 0.68], [-tr * 0.68, tr * 0.68]]) {
    const a = P(tx + dx, ty + dy, 0);
    const b = P(tx + dx * 0.82, ty + dy * 0.82, legH);
    ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.stroke();
  }
  if (lod) {
    ctx.lineWidth = 1.0;
    const m0 = P(tx - tr * 0.6, ty + tr * 0.6, legH * 0.5);
    const m1 = P(tx + tr * 0.6, ty + tr * 0.6, legH * 0.5);
    const m2 = P(tx + tr * 0.6, ty - tr * 0.6, legH * 0.5);
    ctx.beginPath(); ctx.moveTo(m0[0], m0[1]); ctx.lineTo(m1[0], m1[1]); ctx.lineTo(m2[0], m2[1]); ctx.stroke();
  }
  ctx.restore();
  cylinder(ctx, { x: tx, y: ty, z: legH, rx: tr, ry: tr, tall: tankH, colour: isHot ? '#88d4e8' : weatherHex('#a9855a', ruin, '#94938a', 0.85), bandHex: '#4f463e' }, lodScale);
  if (!isHot && ruin >= 0.58) drawRuinedCylinderTop(ctx, { x: tx, y: ty, rx: tr, ry: tr, topZ: legH + tankH, wallCol: '#94938a', seedKey: `${name}:wt:${bSeed}` });
  else drawConicalRoof(ctx, { x: tx, y: ty, rx: tr + 0.05, ry: tr + 0.05, baseZ: legH + tankH, height: 9, roofHex });
  if (litWin) {
    const [wx, wy] = P(px0, py0 + ry * 0.54, 5.5);
    radialGlow(ctx, {x: wx, y: wy, rx: 8, ry: 8, color: litWin, alpha: 0.3});
    poly(ctx, [P(px0 - rx * 0.2, py0 + ry * 0.54, 3), P(px0 + rx * 0.2, py0 + ry * 0.54, 3),
      P(px0 + rx * 0.2, py0 + ry * 0.54, 8), P(px0 - rx * 0.2, py0 + ry * 0.54, 8)], litWin);
  }
}

function drawAssayDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, litWin, isHot, ruin, lod, lodScale, bSeed, name } = dc;
  const spx = x - rx * 0.42;
  const spy = y - ry * 0.42;
  const spR = Math.max(0.20, rx * 0.42);
  const spH = effTall + (ruin >= 0.6 ? 7 : 14);
  box(ctx, { x: spx, y: spy, z: 0, rx: spR, ry: spR, tall: spH, colour: shade(wall, -4) });
  if (!isHot && ruin >= 0.55) drawRuinedTop(ctx, { x: spx, y: spy, rx: spR, ry: spR, topZ: spH, wallCol: shade(wall, -4), seedKey: `${name}:as:${bSeed}` });
  else drawRoof(ctx, { x: spx, y: spy, rx: spR + 0.05, ry: spR + 0.05, baseZ: spH, height: 13, roofHex: shade(roofHex, 8), style: 'pyramid' }, lodScale);
  if (lod && ruin < 0.6) {
    const [cx0, cy0] = P(spx, spy + spR, spH - 5);
    ctx.fillStyle = litWin || '#f3e5b8'; ctx.beginPath(); ctx.arc(cx0, cy0, 2.4, 0, 7); ctx.fill();
  }
  const hx = x + rx * 0.14;
  const hy = y + ry * 0.14;
  if (baseZ) box(ctx, { x: hx, y: hy, z: 0, rx: rx * 0.92, ry: ry * 0.92, tall: baseZ, colour: plinthCol });
  box(ctx, { x: hx, y: hy, z: baseZ, rx: rx * 0.86, ry: ry * 0.86, tall: effTall, colour: wall });
  drawRuinBoxRoof(ctx, dc, { x: hx, y: hy, rx: rx * 0.86, ry: ry * 0.86, baseZ: baseZ + effTall, height: roofH, roofHex, style: 'hip', wallHex: wall, key: `${name}:ah:${bSeed}` });
  drawPaneGrid(ctx, dc, { a: [hx - rx * 0.86, hy + ry * 0.86], b: [hx + rx * 0.86, hy + ry * 0.86], half: rx * 0.86, z0: baseZ, tall: effTall });
}

function drawCloisterDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, litWin, ruin, lod, lodScale, bSeed, name } = dc;
  const ax = x - rx * 0.30;
  const ay = y - ry * 0.24;
  const bx = x + rx * 0.26;
  const by = y + ry * 0.22;
  if (baseZ) {
    box(ctx, { x: ax, y: ay, z: 0, rx: rx * 0.72, ry: ry * 0.50, tall: baseZ, colour: plinthCol });
    box(ctx, { x: bx, y: by, z: 0, rx: rx * 0.52, ry: ry * 0.72, tall: baseZ, colour: plinthCol });
  }
  box(ctx, { x: ax, y: ay, z: baseZ, rx: rx * 0.68, ry: ry * 0.46, tall: effTall, colour: shade(wall, -3) });
  drawRuinBoxRoof(ctx, dc, { x: ax, y: ay, rx: rx * 0.68, ry: ry * 0.46, baseZ: baseZ + effTall, height: roofH, roofHex: shade(roofHex, -8), style: 'hip', wallHex: shade(wall, -3), key: `${name}:ca:${bSeed}` });
  const bTall = Math.round(effTall * 0.94);
  box(ctx, { x: bx, y: by, z: baseZ, rx: rx * 0.48, ry: ry * 0.68, tall: bTall, colour: wall });
  const W = [bx - rx * 0.48, by + ry * 0.68];
  const S = [bx + rx * 0.48, by + ry * 0.68];
  if (lod && effTall >= 13) drawColonnade(ctx, { a: W, b: S, z0: baseZ, z1: baseZ + Math.round(effTall * 0.44), count: 2, fill: weatherHex('#534d44', ruin, '#31363a', 0.85) });
  drawWallWindows(ctx, { a: W, b: S, z0: baseZ + Math.round(effTall * 0.50), z1: baseZ + Math.min(effTall - 3, Math.round(effTall * 0.84)), count: 2, lit: Boolean(litWin), fill: paneFill(dc), arched: true }, lodScale);
  drawRuinBoxRoof(ctx, dc, { x: bx, y: by, rx: rx * 0.48, ry: ry * 0.68, baseZ: baseZ + bTall, height: Math.round(roofH * 0.92), roofHex, style: 'hip', wallHex: wall, key: `${name}:cb:${bSeed}` });
}

function drawTwinSiloDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry } = sub;
  const { baseZ, effTall, wall, roofHex, litWin, isHot, ruin, lodScale, bSeed, name } = dc;
  const sr = Math.max(0.24, Math.min(0.42, rx * 0.52));
  const s1x = x - rx * 0.36;
  const s1y = y - ry * 0.28;
  const s2x = x + rx * 0.32;
  const s2y = y + ry * 0.24;
  const h1 = Math.round(effTall * 1.08);
  const h2 = Math.round(effTall * 0.92);

  drawCappedSilo(ctx, dc, { x: s1x, y: s1y, z: baseZ, r: sr, tall: h1, col: shade(wall, -4), ruinCut: 0.52, roofH: 10, roofHex: shade(roofHex, -8), key: `${name}:ts1:${bSeed}` });
  box(ctx, { x, y, z: baseZ + Math.round(h2 * 0.45), rx: rx * 0.26, ry: ry * 0.16, tall: 4, colour: weatherHex('#9a8060', ruin, '#8d8c84', 0.8) });
  drawCappedSilo(ctx, dc, { x: s2x, y: s2y, z: baseZ, r: sr * 0.94, tall: h2, col: wall, ruinCut: 0.64, roofH: 9, roofHex, key: `${name}:ts2:${bSeed}` });
  if (litWin) {
    const [wx, wy] = P(s2x, s2y + sr * 0.92, baseZ + 7);
    radialGlow(ctx, {x: wx, y: wy, rx: 8, ry: 8, color: litWin, alpha: 0.3});
    poly(ctx, [P(s2x - sr * 0.22, s2y + sr * 0.92, baseZ + 4), P(s2x + sr * 0.22, s2y + sr * 0.92, baseZ + 4),
      P(s2x + sr * 0.22, s2y + sr * 0.92, baseZ + 10), P(s2x - sr * 0.22, s2y + sr * 0.92, baseZ + 10)], litWin);
  }
}

function drawLShapeDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH } = sub;
  const { baseZ, effTall, wall, roofHex, bSeed, name } = dc;
  const ax = x - rx * 0.28;
  const ay = y - ry * 0.22;
  const bx = x + rx * 0.24;
  const by = y + ry * 0.24;
  box(ctx, { x: ax, y: ay, z: baseZ, rx: rx * 0.72, ry: ry * 0.52, tall: effTall, colour: shade(wall, -4) });
  // The back wing's panes go on before the front wing, which hides the part of its wall it stands before.
  drawPaneGrid(ctx, dc, { a: [ax - rx * 0.72, ay + ry * 0.52], b: [ax + rx * 0.72, ay + ry * 0.52], half: rx * 0.72, z0: baseZ, tall: effTall });
  drawRuinBoxRoof(ctx, dc, { x: ax, y: ay, rx: rx * 0.72, ry: ry * 0.52, baseZ: baseZ + effTall, height: roofH, roofHex: shade(roofHex, -8), style: 'gableX', wallHex: shade(wall, -4), key: `${name}:la:${bSeed}` });
  const bTall = Math.round(effTall * 0.92);
  box(ctx, { x: bx, y: by, z: baseZ, rx: rx * 0.54, ry: ry * 0.72, tall: bTall, colour: wall });
  drawPaneGrid(ctx, dc, { a: [bx - rx * 0.54, by + ry * 0.72], b: [bx + rx * 0.54, by + ry * 0.72], half: rx * 0.54, z0: baseZ, tall: bTall });
  drawFrontDoor(ctx, dc, [bx + rx * 0.54, by + ry * 0.72], [bx + rx * 0.54, by - ry * 0.72]);
  drawRuinBoxRoof(ctx, dc, { x: bx, y: by, rx: rx * 0.54, ry: ry * 0.72, baseZ: baseZ + bTall, height: Math.round(roofH * 0.9), roofHex, style: 'gableY', wallHex: wall, key: `${name}:lb:${bSeed}` });
}

function drawAtelierFacade(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext, edges: Record<"W" | "E" | "S", number[]>) {
  const { rx, isMain } = sub;
  const { baseZ, effTall, roofHex, litWin, ruin, lod, lodScale } = dc;
  const glass = litWin || (ruin >= 0.45 ? '#2d343a' : '#85b0c0');
  drawWallWindows(ctx, { a: edges.W, b: edges.S, z0: baseZ + 4, z1: baseZ + Math.max(9, Math.min(effTall - 3, Math.round(effTall * 0.76))), count: rx >= 0.45 ? 3 : 2, lit: Boolean(litWin), fill: glass, frame: lod ? '#6b675f' : null }, lodScale);
  if (lod && isMain && ruin < 0.65) {
    drawAwning(ctx, { a: edges.S, b: edges.E, z: baseZ + Math.min(11, Math.round(effTall * 0.55)), ox: 0.16, oy: 0, col: roofHex, stripeCol: weatherHex('#f2ead8', ruin, '#c2beb1', 0.8) }, lodScale);
  }
}

function drawBoxWindows(ctx: CanvasRenderingContext2D, edges: Record<"W" | "E" | "S", number[]>, sub: Building, dc: DistrictRenderContext) {
  drawPaneGrid(ctx, dc, { a: edges.W, b: edges.S, half: sub.rx, z0: dc.baseZ, tall: dc.effTall, arched: sub.arch === 'archive' || sub.arch === 'belfry' });
}

function drawFoundryBoxFacade(ctx: CanvasRenderingContext2D, edges: Record<"W" | "E" | "S", number[]>, sub: Building, dc: DistrictRenderContext) {
  const fill = paneFill(dc);
  const z1 = dc.baseZ + Math.max(9, Math.min(dc.effTall - 3, Math.round(dc.effTall * 0.74)));
  drawWallWindows(ctx, { a: edges.W, b: edges.S, z0: dc.baseZ + 4, z1, count: sub.rx >= 0.48 ? 3 : 2, lit: Boolean(dc.litWin), fill, arched: true, frame: '#4b433d' }, dc.lodScale);
}

function drawBoxFacadeDetails(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, arch } = sub;
  const edges = { W: [x - rx, y + ry], S: [x + rx, y + ry], E: [x + rx, y - ry] };
  if (arch === 'atelier') drawAtelierFacade(ctx, sub, dc, edges);
  else if (arch === 'foundry' && dc.lod) drawFoundryBoxFacade(ctx, edges, sub, dc);
  else if (!dc.litWin && dc.lod && arch === 'civic_gableY' && dc.effTall >= 13) drawTimberFrame(ctx, { a: edges.W, b: edges.S, z0: dc.baseZ, z1: dc.baseZ + dc.effTall, posts: 2 }, dc.lodScale);
  else drawBoxWindows(ctx, edges, sub, dc);
  drawFrontDoor(ctx, dc, edges.S, edges.E);
}

function drawBoxChimneys(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  if (!sub.chimney || dc.ruin >= 0.6) return;
  const { x, y, rx, ry, arch, variant } = sub;
  const industrial = arch === 'foundry' || arch === 'powerhouse';
  box(ctx, { x: x + rx * 0.45, y: y - ry * 0.3, z: dc.baseZ + dc.effTall + 3, rx: 0.09, ry: 0.09, tall: industrial ? 13 : 9, colour: dc.chimCol });
  if (industrial && variant === 1) box(ctx, { x: x + rx * 0.05, y: y - ry * 0.42, z: dc.baseZ + dc.effTall + 3, rx: 0.08, ry: 0.08, tall: 11, colour: dc.chimCol });
}

function drawBoxDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH, roofStyle, stories } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, bSeed, name } = dc;
  if (baseZ) box(ctx, { x, y, z: 0, rx: rx + 0.05, ry: ry + 0.05, tall: baseZ, colour: plinthCol });
  box(ctx, { x, y, z: baseZ, rx, ry, tall: effTall, colour: wall });
  drawBoxFacadeDetails(ctx, sub, dc);
  const tiers = drawnStories(stories, effTall);
  if (tiers >= 3) {
    const k1H = Math.round(effTall * 0.32);
    const k2H = Math.round(effTall * 0.24);
    box(ctx, { x, y, z: baseZ + effTall, rx: rx * 0.72, ry: ry * 0.72, tall: k1H, colour: shade(wall, 5) });
    box(ctx, { x, y, z: baseZ + effTall + k1H, rx: rx * 0.46, ry: ry * 0.46, tall: k2H, colour: shade(wall, 10) });
    drawRuinBoxRoof(ctx, dc, { x, y, rx: rx * 0.46, ry: ry * 0.46, baseZ: baseZ + effTall + k1H + k2H, height: Math.round(roofH * 0.95), roofHex: shade(roofHex, 12), style: roofStyle, wallHex: shade(wall, 10), key: `${name}:k2:${bSeed}` });
  } else if (tiers >= 2) {
    const kH = Math.round(effTall * 0.34);
    box(ctx, { x, y, z: baseZ + effTall, rx: rx * 0.68, ry: ry * 0.68, tall: kH, colour: shade(wall, 6) });
    drawWallWindows(ctx, { a: [x - rx * 0.68, y + ry * 0.68], b: [x + rx * 0.68, y + ry * 0.68], z0: baseZ + effTall + 3, z1: baseZ + effTall + kH - 2, count: rx >= 0.5 ? 2 : 1, lit: Boolean(dc.litWin), fill: paneFill(dc) }, dc.lodScale);
    drawRuinBoxRoof(ctx, dc, { x, y, rx: rx * 0.68, ry: ry * 0.68, baseZ: baseZ + effTall + kH, height: Math.round(roofH * 0.9), roofHex: shade(roofHex, 8), style: roofStyle, wallHex: shade(wall, 6), key: `${name}:k1:${bSeed}` });
  } else {
    drawRuinBoxRoof(ctx, dc, { x, y, rx, ry, baseZ: baseZ + effTall, height: roofH, roofHex, style: roofStyle, wallHex: wall, key: `${name}:${bSeed}` });
  }
  drawBoxChimneys(ctx, sub, dc);
}

/** Works hall with a brick smokestack rising behind it. */
function drawForgeDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH, roofStyle } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, litWin, ruin, lod, lodScale, bSeed, name } = dc;
  const sr = Math.max(0.08, Math.min(0.16, rx * 0.2));
  const sx = x - rx * 0.86, sy = y - ry * 0.86;
  const stackH = Math.round((baseZ + effTall + roofH + 10 + rx * 10) * (ruin >= 0.6 ? 0.6 : 1));
  cylinder(ctx, { x: sx, y: sy, z: 0, rx: sr, ry: sr, tall: stackH, colour: weatherHex(shade(wall, -26), ruin, '#8d8c84', 0.8), bandHex: shade(wall, -48) }, lodScale);
  if (ruin < 0.6) cylinder(ctx, { x: sx, y: sy, z: stackH, rx: sr * 1.2, ry: sr * 1.2, tall: 2, colour: dc.chimCol }, lodScale);
  const hx = x + rx * 0.1, hy = y + ry * 0.1, hrx = rx * 0.9, hry = ry * 0.9;
  if (baseZ) box(ctx, { x: hx, y: hy, z: 0, rx: hrx + 0.05, ry: hry + 0.05, tall: baseZ, colour: plinthCol });
  box(ctx, { x: hx, y: hy, z: baseZ, rx: hrx, ry: hry, tall: effTall, colour: wall });
  const S = [hx + hrx, hy + hry];
  drawWallWindows(ctx, { a: [hx - hrx, hy + hry], b: S, z0: baseZ + 4, z1: baseZ + Math.max(9, Math.min(effTall - 3, Math.round(effTall * 0.72))), count: Math.max(2, Math.min(4, Math.round(hrx * 4))), lit: Boolean(litWin), fill: paneFill(dc), arched: true, frame: lod ? '#4b433d' : null }, lodScale);
  drawRuinBoxRoof(ctx, dc, { x: hx, y: hy, rx: hrx, ry: hry, baseZ: baseZ + effTall, height: roofH, roofHex, style: roofStyle, wallHex: wall, key: `${name}:fg:${bSeed}` });
  drawFrontDoor(ctx, dc, S, [hx + hrx, hy - hry], 0.4);
}

/** A row of two or three narrow houses of stepped heights sharing one front. */
function drawTerraceDistrict(ctx: CanvasRenderingContext2D, sub: Building, dc: DistrictRenderContext) {
  const { x, y, rx, ry, roofH, roofStyle } = sub;
  const { baseZ, effTall, wall, roofHex, plinthCol, bSeed, name } = dc;
  const n = rx >= 0.5 ? 3 : 2;
  const w = rx / n;
  for (let i = 0; i < n; i++) {
    const k = (i + bSeed) % 3;
    const ux = x - rx + w * (2 * i + 1);
    const uTall = Math.max(10, Math.round(effTall * [1, 0.82, 1.14][k]));
    const uWall = shade(wall, [0, 8, -7][k]);
    if (baseZ) box(ctx, { x: ux, y, z: 0, rx: w + 0.03, ry: ry + 0.05, tall: baseZ, colour: plinthCol });
    box(ctx, { x: ux, y, z: baseZ, rx: w * 0.98, ry, tall: uTall, colour: uWall });
    const a = [ux - w * 0.98, y + ry], b = [ux + w * 0.98, y + ry];
    drawPaneGrid(ctx, dc, { a, b, half: w, z0: baseZ, tall: uTall });
    drawRuinBoxRoof(ctx, dc, { x: ux, y, rx: w * 0.98, ry, baseZ: baseZ + uTall, height: Math.round(roofH * 0.82), roofHex: shade(roofHex, [0, -10, 8][i % 3]), style: roofStyle, wallHex: uWall, key: `${name}:t${i}:${bSeed}` });
  }
  drawFrontDoor(ctx, dc, [x + rx, y + ry], [x + rx, y - ry]);
}

export const DISTRICT_SHAPE_RENDERERS: Record<string, typeof drawBoxDistrict> = {
  cylinder: drawCylinderDistrict,
  rotunda: drawRotundaDistrict,
  keep: drawKeepDistrict,
  silo_barn: drawSiloBarnDistrict,
  watertower: drawWatertowerDistrict,
  assay: drawAssayDistrict,
  cloister: drawCloisterDistrict,
  twin_silo: drawTwinSiloDistrict,
  lshape: drawLShapeDistrict,
  forge: drawForgeDistrict,
  terrace: drawTerraceDistrict,
  box: drawBoxDistrict,
};

function districtColors(sub: Building, isHot: boolean, ruin: number) {
  const rawWall = isHot ? '#f2e8cc' : districtMaterial(sub.arch, sub.masonry, sub.townStyle);
  return {
    wall: isHot ? rawWall : weatherHex(rawWall, ruin, '#c2beb1', 0.86),
    roofHex: isHot ? '#3c8fa8' : weatherHex(sub.roof, ruin, '#5e6870', 0.84),
    plinthCol: weatherHex('#989184', ruin, '#878b85', 0.8),
    chimCol: weatherHex('#82766d', ruin, '#7d8280', 0.8),
    litWin: isHot ? '#88ebff' : (sub.fresh && ruin < 0.25) ? '#ffe082' : null,
  };
}

function districtRenderContext(sub: Building, d: District, isHot: boolean, ruin: number, scale: number) {
  const bSeed = strSeed(`${d.name}:${Math.round(sub.x * 10)}:${Math.round(sub.y * 10)}`);
  const rStyleIdx = bSeed % 3;
  const effTall = (!isHot && ruin >= 0.55 && rStyleIdx === 0) ? Math.max(6, Math.round(sub.tall * (0.72 + (1 - ruin) * 0.25))) : sub.tall;
  return {
    name: d.name, bSeed, rStyleIdx, effTall, isHot, ruin,
    baseZ: sub.masonry >= 0.45 ? 3 : 0,
    ...districtColors(sub, isHot, ruin),
    lod: scale >= FACADE_LOD, lodScale: scale,
  };
}

export function drawDistrictStructure(env: RenderEnv, opts: DistrictItem) {
  const { sub, d, isHot, ruin = 0 } = opts;
  const { ctx, cam } = env;
  const dc = districtRenderContext(sub, d, isHot, ruin, cam.scale);
  if (sub.isMain && isHot) {
    const [gx, gy] = P(sub.x, sub.y);
    radialGlow(ctx, {x: gx, y: gy, rx: 28 + sub.rx * 28, ry: 14 + sub.ry * 14, color: '#4cc9f0', alpha: 0.3});
  }
  withGroundShadow(ctx, { ...sub, height: dc.baseZ + Math.max(sub.peakZ - sub.tall + dc.effTall, dc.effTall + sub.roofH) }, () =>
    (DISTRICT_SHAPE_RENDERERS[sub.shape] || drawBoxDistrict)(ctx, sub, dc));
  if (!isHot) drawWallCracksAndVines(ctx, { x: sub.x, y: sub.y, rx: sub.rx, ry: sub.ry, baseZ: dc.baseZ, tall: dc.effTall, ruin, seedKey: `${d.name}:${dc.bSeed}` });
}
