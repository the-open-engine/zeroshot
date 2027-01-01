/** Town Center rendering (OCP facade & crown registries; reads precomputed comp.peakZ). */
import type { RoofSpec } from './skin-types.js';
import type { Factory } from './factory-types.js';
import type { Compound, RenderEnv } from './world-types.js';
import { groundShadow } from './lighting/index';
import { PALETTES, SETTLEMENT_ARCH, TONE } from './constants.js';
import { drawAwning, drawColonnade, drawConicalRoof, drawDome, drawTimberFrame, drawWallWindows } from './iso-facades.js';
import { box, cylinder, FACADE_LOD, faceAt, P, poly } from './iso-primitives.js';
import { shade, strSeed, townRx, townTall, weatherHex } from './math.js';
import { drawBlueprintCage, drawBreachedRoof, drawRoof } from './render-roofs.js';
import { drawRuinedCylinderTop, drawRuinedTop, drawWallCracksAndVines } from './render-ruins.js';
import { drawFactoryGantry, drawFactoryGear, drawFactoryStack, drawSmoke } from './render-town-walls.js';
import { townCentralSignals } from './layers/profiles/central';
import { isRepo } from './selectors.js';

export { drawTownSelection } from './render-selection';

type TownRenderSpec = ReturnType<typeof townRenderSpec>;

function drawCornerTowerShaft(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, tower: { x: number; y: number; r: number; h?: number; roofShift?: number; }) {
  const { x: tx, y: ty, r } = tower;
  const h = tc.plinth + tc.tall;
  const shadow = (tower.h || h) + 16 + Math.round(tc.maturity * 9);
  if (tc.style === 'citadel' || tc.style === 'guildhall') cylinder(ctx, { x: tx, y: ty, z: 0, rx: r, ry: r, tall: h, shadow, colour: tc.towerWall, bandHex: '#999286' }, tc.lodScale);
  else if (tc.style === 'foundry') box(ctx, { x: tx, y: ty, z: 0, rx: r * 0.92, ry: r * 0.92, tall: h, shadow, colour: shade(tc.wall, -10) });
  else if (tc.style === 'atelier') box(ctx, { x: tx, y: ty, z: 0, rx: r * 0.92, ry: r * 0.92, tall: h, shadow, colour: shade(tc.wall, 4) });
  else cylinder(ctx, { x: tx, y: ty, z: 0, rx: r, ry: r, tall: Math.round(h * 0.92), shadow, colour: weatherHex('#e2dccd', tc.ruin, '#c2beb1', 0.85), bandHex: '#b0a898' }, tc.lodScale);
}

function drawCornerTowerCrown(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, tower: { x: number; y: number; r: number; h: number; roofShift: number; }, seedKey: string) {
  const { x: tx, y: ty, r, h: tH, roofShift } = tower;
  const baseZ = tc.plinth + tc.tall;
  const capH = Math.max(8, tc.ruin >= 0.58 ? Math.round((tH - baseZ) * 0.65) : (tH - baseZ));
  const topZ = baseZ + capH;
  if (tc.style === 'citadel' || tc.style === 'guildhall') {
    cylinder(ctx, { x: tx, y: ty, z: baseZ, rx: r, ry: r, tall: capH, colour: shade(tc.towerWall, 6), bandHex: '#999286' }, tc.lodScale);
    if (tc.ruin >= 0.58) drawRuinedCylinderTop(ctx, { x: tx, y: ty, rx: r, ry: r, topZ, wallCol: shade(tc.towerWall, 6), seedKey });
    else drawConicalRoof(ctx, { x: tx, y: ty, rx: r + 0.08, ry: r + 0.08, baseZ: topZ, height: 16 + Math.round(tc.maturity * 9), roofHex: shade(tc.roof, roofShift) });
  } else if (tc.style === 'foundry') {
    box(ctx, { x: tx, y: ty, z: baseZ, rx: r * 0.92, ry: r * 0.92, tall: capH, colour: shade(tc.wall, -6) });
    if (tc.ruin >= 0.58) drawRuinedTop(ctx, { x: tx, y: ty, rx: r * 0.92, ry: r * 0.92, topZ, wallCol: shade(tc.wall, -6), seedKey });
    else drawRoof(ctx, { x: tx, y: ty, rx: r, ry: r, baseZ: topZ, height: 7, roofHex: shade(tc.roof, roofShift - 8), style: 'parapet', wallHex: shade(tc.wall, -4) }, tc.lodScale);
  } else if (tc.style === 'atelier') {
    const ah = Math.max(6, capH - 4);
    box(ctx, { x: tx, y: ty, z: baseZ, rx: r * 0.92, ry: r * 0.92, tall: ah, colour: shade(tc.wall, 6) });
    if (tc.ruin >= 0.58) drawRuinedTop(ctx, { x: tx, y: ty, rx: r * 0.92, ry: r * 0.92, topZ: baseZ + ah, wallCol: shade(tc.wall, 6), seedKey });
    else drawRoof(ctx, { x: tx, y: ty, rx: r + 0.06, ry: r + 0.06, baseZ: topZ - 4, height: 13 + Math.round(tc.maturity * 6), roofHex: shade(tc.roof, roofShift), style: 'mansard', wallHex: tc.wall, lit: tc.alive }, tc.lodScale);
  } else {
    const dh = Math.round(capH * 0.72);
    const col = weatherHex('#e7e1d2', tc.ruin, '#c2beb1', 0.85);
    cylinder(ctx, { x: tx, y: ty, z: baseZ, rx: r, ry: r, tall: dh, colour: col, bandHex: '#b0a898' }, tc.lodScale);
    if (tc.ruin >= 0.58) drawRuinedCylinderTop(ctx, { x: tx, y: ty, rx: r, ry: r, topZ: baseZ + dh, wallCol: col, seedKey });
    else drawDome(ctx, { x: tx, y: ty, rx: r + 0.04, ry: r + 0.04, baseZ: baseZ + dh, height: 14 + Math.round(tc.maturity * 7), roofHex: shade(tc.roof, roofShift), finial: true });
  }
}

function wingRoofOpts(tc: TownRenderSpec, wrx: number, wry: number) {
  const m = tc.maturity;
  const map: Record<string, Pick<RoofSpec, "rx" | "ry" | "height" | "style" | "wallHex" | "lit">> = {
    citadel: { rx: wrx + 0.04, ry: wry + 0.04, height: 7, style: 'battlements', wallHex: shade(tc.wall, -4) },
    archive: { rx: wrx + 0.08, ry: wry + 0.08, height: 12 + Math.round(m * 6), style: 'hip' },
    atelier: { rx: wrx + 0.06, ry: wry + 0.06, height: 11 + Math.round(m * 6), style: 'mansard', wallHex: tc.wall, lit: tc.alive },
    foundry: { rx: wrx + 0.06, ry: wry + 0.06, height: 12 + Math.round(m * 6), style: 'gableX', wallHex: shade(tc.wall, -8) },
  };
  return map[tc.style] || { rx: wrx + 0.08, ry: wry + 0.08, height: 13 + Math.round(m * 7), style: tc.variant === 1 ? 'gableY' : 'gableX', wallHex: tc.wall };
}

interface Wing { wx: number; wy: number; wrx: number; wry: number; wH: number; roofShift: number; seedKey: string }
function drawWing(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, w: Wing) {
  const { wx, wy, wrx, wry, wH, roofShift, seedKey } = w;
  const col = shade(tc.wall, tc.style === 'atelier' ? 2 : -6);
  box(ctx, { x: wx, y: wy, z: 0, rx: wrx, ry: wry, tall: wH, colour: col });
  if (tc.ruin >= 0.6) drawRuinedTop(ctx, { x: wx, y: wy, rx: wrx, ry: wry, topZ: wH, wallCol: col, seedKey });
  else drawRoof(ctx, { x: wx, y: wy, baseZ: wH, roofHex: shade(tc.roof, roofShift), ...wingRoofOpts(tc, wrx, wry) }, tc.lodScale);
  drawWallCracksAndVines(ctx, { x: wx, y: wy, rx: wrx, ry: wry, baseZ: 0, tall: wH, ruin: tc.ruin, seedKey: seedKey + ':v' });
}

function drawTownDoor(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, col: string, pointed = false) {
  const { S, E, cx, cy, rx, plinth, tall, ruin, wall } = tc;
  const doorH = Math.min(34, Math.round(tall * 0.52));
  if (ruin >= 0.55) {
    poly(ctx, [faceAt(S, E, 0.36, plinth), faceAt(S, E, 0.64, plinth), faceAt(S, E, 0.64, plinth + doorH * 0.78),
      faceAt(S, E, 0.56, plinth + doorH), faceAt(S, E, 0.44, plinth + doorH * 0.96), faceAt(S, E, 0.36, plinth + doorH * 0.74)], '#24292e');
    box(ctx, { x: cx + rx + 0.24, y: cy + 0.08, z: 0, rx: 0.16, ry: 0.22, tall: 4.5, colour: shade(wall, -14) });
  } else if (pointed) {
    const archMid = plinth + Math.round(doorH * 0.74);
    poly(ctx, [faceAt(S, E, 0.35, plinth), faceAt(S, E, 0.65, plinth), faceAt(S, E, 0.65, archMid),
      faceAt(S, E, 0.50, plinth + doorH + 2), faceAt(S, E, 0.35, archMid)], col);
  } else {
    poly(ctx, [faceAt(S, E, 0.38, plinth), faceAt(S, E, 0.62, plinth), faceAt(S, E, 0.62, plinth + doorH), faceAt(S, E, 0.38, plinth + doorH)], col);
  }
  return doorH;
}

function drawTownWindowRows(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, opts: { a: number[]; b: number[]; arched: boolean; frame: string | null; }) {
  const { plinth, tall, winRows, winCount, winFill, lodScale } = tc;
  for (let wr = 0; wr < winRows; wr++) {
    const z0 = plinth + Math.max(5, Math.round(tall * 0.16)) + wr * Math.max(14, Math.round(tall * 0.28));
    const wH = Math.min(11, Math.max(5, Math.round(tall * 0.22)));
    if (z0 + wH > plinth + tall - 3) continue;
    drawWallWindows(ctx, { a: opts.a, b: opts.b, z0, z1: z0 + wH, count: winCount, lit: tc.alive, fill: winFill, arched: opts.arched, frame: opts.frame }, lodScale);
  }
}

const FACADE_RENDERERS: Record<string, (ctx: CanvasRenderingContext2D, tc: TownRenderSpec) => void> = {
  archive(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const { W, S, E, plinth, tall, ruin, winCount, winFill, lodScale } = tc;
    if (lodScale >= 0.65 && tall >= 22) {
      const z1 = plinth + Math.min(26, Math.round(tall * 0.40));
      drawColonnade(ctx, { a: W, b: S, z0: plinth, z1, count: Math.max(3, winCount), fill: weatherHex('#4e4941', ruin, '#31363a', 0.85) });
      drawColonnade(ctx, { a: S, b: E, z0: plinth, z1, count: 3, fill: weatherHex('#5c554b', ruin, '#393f43', 0.85) });
    } else drawTownDoor(ctx, tc, weatherHex('#544a3c', ruin, '#2a3035', 0.85));
    drawWallWindows(ctx, { a: W, b: S, z0: plinth + Math.round(tall * 0.54), z1: plinth + Math.min(tall - 3, Math.round(tall * 0.82)), count: winCount, lit: tc.alive, fill: winFill, arched: true }, lodScale);
  },
  atelier(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const { W, S, E, plinth, tall, ruin, roof, winFill, lodScale } = tc;
    const doorH = drawTownDoor(ctx, tc, weatherHex('#4f463e', ruin, '#2a3035', 0.85));
    drawTownWindowRows(ctx, tc, { a: W, b: S, arched: false, frame: '#6e6a61' });
    if (lodScale >= FACADE_LOD) {
      drawWallWindows(ctx, { a: S, b: E, z0: plinth + Math.round(tall * 0.54), z1: plinth + Math.min(tall - 3, Math.round(tall * 0.80)), count: 2, lit: tc.alive, fill: winFill, frame: '#6e6a61' }, lodScale);
      if (ruin < 0.65) drawAwning(ctx, { a: S, b: E, z: plinth + doorH + 2, ox: 0.24, oy: 0, col: roof, stripeCol: weatherHex('#f3ebd8', ruin, '#c2beb1', 0.8) }, lodScale);
    }
  },
  foundry(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const { W, S, E, plinth, tall, ruin, winFill, lodScale } = tc;
    drawTownDoor(ctx, tc, weatherHex('#423934', ruin, '#282d32', 0.85));
    drawTownWindowRows(ctx, tc, { a: W, b: S, arched: true, frame: '#4e4640' });
    if (lodScale >= FACADE_LOD && tall >= 24) {
      drawWallWindows(ctx, { a: S, b: E, z0: plinth + Math.round(tall * 0.46), z1: plinth + Math.round(tall * 0.74), count: 2, lit: tc.alive, fill: winFill, frame: '#4e4640' }, lodScale);
    }
  },
  citadel(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    drawTownDoor(ctx, tc, weatherHex('#443c35', tc.ruin, '#262b30', 0.85), true);
    drawTownWindowRows(ctx, tc, { a: tc.W, b: tc.S, arched: true, frame: '#5c5850' });
  },
  guildhall(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    if (tc.maturity < 0.42) drawTimberFrame(ctx, { a: tc.W, b: tc.S, z0: tc.plinth, z1: tc.plinth + tc.tall, posts: 3, cross: tc.maturity >= 0.24 }, tc.lodScale);
    drawTownDoor(ctx, tc, weatherHex('#543824', tc.ruin, '#262b30', 0.85));
    drawTownWindowRows(ctx, tc, { a: tc.W, b: tc.S, arched: false, frame: null });
  },
};

function drawRuinedTownCrown(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
  const { cx, cy, rx, ry, plinth, tall, wall, maturity, ruin, style, factoryName } = tc;
  let apex: number[] = drawRuinedTop(ctx, { x: cx, y: cy, rx, ry, topZ: plinth + tall, wallCol: wall, seedKey: factoryName + ':main' });
  if (maturity < 0.78) return apex;
  const keepH = Math.round(18 + Math.min(0.8, maturity - 0.78) * 26);
  const kr = rx * 0.48;
  if (style === 'archive' || style === 'atelier') {
    cylinder(ctx, { x: cx, y: cy, z: plinth + tall, rx: kr, ry: kr, tall: keepH, colour: shade(wall, 4), bandHex: '#9e978a' }, tc.lodScale);
    apex = drawRuinedCylinderTop(ctx, { x: cx, y: cy, rx: kr, ry: kr, topZ: plinth + tall + keepH, wallCol: shade(wall, 4), seedKey: factoryName + ':keep' });
  } else {
    box(ctx, { x: cx, y: cy, z: plinth + tall, rx: kr, ry: kr, tall: keepH, colour: shade(wall, 4) });
    apex = drawRuinedTop(ctx, { x: cx, y: cy, rx: kr, ry: kr, topZ: plinth + tall + keepH, wallCol: shade(wall, 4), seedKey: factoryName + ':keep' });
    drawWallCracksAndVines(ctx, { x: cx, y: cy, rx: kr, ry: kr, baseZ: plinth + tall, tall: keepH, ruin, seedKey: factoryName + ':keepv' });
  }
  return apex;
}

function drawMainRoofOrBreach(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, spec: RoofSpec) {
  if (tc.ruin >= 0.42) return drawBreachedRoof(ctx, { ...spec, heavy: tc.ruin >= 0.6, seedKey: tc.factoryName + ':main' }, tc.lodScale);
  return drawRoof(ctx, spec, tc.lodScale);
}

function drawTieredBoxCrown(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, opts: { kBase: number; kH: number; kr: number; ryRatio: number; cH: number; cr: number; roofStyle: string; kRoofH: number; cRoofH: number; }) {
  const { cx, cy, wall, roof, ruin, maturity, factoryName, lodScale, alive } = tc;
  const { kBase, kH, kr, ryRatio, cH, cr, roofStyle, kRoofH, cRoofH } = opts;
  box(ctx, { x: cx, y: cy, z: kBase, rx: kr, ry: kr * ryRatio, tall: kH, colour: shade(wall, 4) });
  if (maturity >= 1.35) {
    const cBase = kBase + kH;
    box(ctx, { x: cx, y: cy, z: cBase, rx: cr, ry: cr * ryRatio, tall: cH, colour: shade(wall, 10) });
    if (ruin >= 0.48) return drawRuinedTop(ctx, { x: cx, y: cy, rx: cr, ry: cr * ryRatio, topZ: cBase + cH, wallCol: shade(wall, 10), seedKey: factoryName + ':crown' });
    return drawRoof(ctx, { x: cx, y: cy, rx: cr + 0.14, ry: cr * ryRatio + 0.1, baseZ: cBase + cH, height: cRoofH, roofHex: shade(roof, 14), style: roofStyle, wallHex: wall, lit: alive }, lodScale);
  }
  if (ruin >= 0.48) return drawRuinedTop(ctx, { x: cx, y: cy, rx: kr, ry: kr * ryRatio, topZ: kBase + kH, wallCol: shade(wall, 4), seedKey: factoryName + ':keep' });
  return drawRoof(ctx, { x: cx, y: cy, rx: kr + 0.12, ry: kr * ryRatio + 0.1, baseZ: kBase + kH, height: kRoofH, roofHex: shade(roof, 10), style: roofStyle, wallHex: wall, lit: alive }, lodScale);
}

function drawDomeDrumCrown(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, spec: { base: number; r: number; h: number; cR: number; cH: number; domeH: number; topDomeH: number; drumCol: string; topCol: string; band1: string; band2: string; }) {
  const { cx, cy, ruin, roof, factoryName, lodScale } = tc;
  const { base, r, h, cH, cR, domeH, topDomeH, drumCol, topCol, band1, band2 } = spec;
  cylinder(ctx, { x: cx, y: cy, z: base, rx: r, ry: r, tall: h, colour: weatherHex(drumCol, ruin, '#c2beb1', 0.85), bandHex: band1 }, lodScale);
  if (tc.maturity >= 1.35) {
    cylinder(ctx, { x: cx, y: cy, z: base + h, rx: cR, ry: cR, tall: cH, colour: weatherHex(topCol, ruin, '#c6c2b5', 0.85), bandHex: band2 }, lodScale);
    if (ruin >= 0.48) return drawRuinedCylinderTop(ctx, { x: cx, y: cy, rx: cR, ry: cR, topZ: base + h + cH, wallCol: '#c6c2b5', seedKey: factoryName + ':crown' });
    return drawDome(ctx, { x: cx, y: cy, rx: cR + 0.06, ry: cR + 0.06, baseZ: base + h + cH, height: topDomeH, roofHex: shade(roof, 14), finial: true });
  }
  if (ruin >= 0.48) return drawRuinedCylinderTop(ctx, { x: cx, y: cy, rx: r, ry: r, topZ: base + h, wallCol: '#c2beb1', seedKey: factoryName + ':keep' });
  return drawDome(ctx, { x: cx, y: cy, rx: r + 0.05, ry: r + 0.05, baseZ: base + h, height: domeH, roofHex: shade(roof, 10), finial: true });
}

function drawEavedTownRoof(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, height: number, style: string, lit = false) {
  return drawMainRoofOrBreach(ctx, tc, {
    x: tc.cx, y: tc.cy, rx: tc.rx + 0.18, ry: tc.ry + 0.18,
    baseZ: tc.plinth + tc.tall, height, roofHex: tc.roof, style, wallHex: tc.wall, lit,
  });
}

const CROWN_RENDERERS: Record<string, (ctx: CanvasRenderingContext2D, tc: TownRenderSpec) => number[]> = {
  foundry(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const rH = Math.round(12 + tc.maturity * 16);
    let apex = drawMainRoofOrBreach(ctx, tc, { x: tc.cx, y: tc.cy, rx: tc.rx + 0.14, ry: tc.ry + 0.14, baseZ: tc.plinth + tc.tall, height: rH, roofHex: tc.roof, style: 'sawtooth', wallHex: tc.wall, lit: tc.alive });
    if (tc.maturity >= 0.78) {
      const kr = tc.rx * 0.48;
      apex = drawTieredBoxCrown(ctx, tc, {
        kBase: tc.plinth + tc.tall + Math.round(rH * 0.65), kH: Math.round(24 + (tc.maturity - 0.78) * 34), kr, ryRatio: 0.86,
        cH: Math.round(22 + (tc.maturity - 1.35) * 26), cr: kr * 0.58, roofStyle: 'sawtooth', kRoofH: 16, cRoofH: 18,
      });
    }
    if (tc.isFactory) {
      const stBase = tc.plinth + tc.tall + 2;
      const stH1 = Math.round(40 + tc.maturity * 32);
      const stR = 0.21 + tc.maturity * 0.08;
      drawFactoryStack(ctx, { x: tc.cx + tc.rx * 0.46, y: tc.cy - tc.ry * 0.44, baseZ: stBase, height: stH1, r: stR, dorm: tc.ruin, active: tc.alive, stalled: tc.grey, t: tc.t, seed: tc.appearanceSeed }, tc.reducedMotion, tc.lodScale);
      drawFactoryStack(ctx, { x: tc.cx - tc.rx * 0.08, y: tc.cy - tc.ry * 0.50, baseZ: stBase, height: Math.round(stH1 * 0.78), r: stR * 0.90, dorm: tc.ruin, active: tc.alive, stalled: tc.grey, t: tc.t, seed: tc.appearanceSeed + 5 }, tc.reducedMotion, tc.lodScale);
    } else if (tc.maturity >= 0.15 && tc.ruin < 0.65) {
      const ch = 16 + Math.round(tc.maturity * 10);
      box(ctx, { x: tc.cx + tc.rx * 0.42, y: tc.cy - tc.ry * 0.40, z: tc.plinth + tc.tall + 4, rx: 0.16, ry: 0.16, tall: ch, colour: tc.chimneyCol });
      if (tc.smoking) drawSmoke(ctx, P(tc.cx + tc.rx * 0.42, tc.cy - tc.ry * 0.40, tc.plinth + tc.tall + 6 + ch), tc.t, tc.appearanceSeed, tc.reducedMotion);
    }
    return apex;
  },
  atelier(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const rH = Math.round(11 + tc.maturity * 18);
    const base = tc.plinth + tc.tall + rH;
    let apex = drawEavedTownRoof(ctx, tc, rH, tc.maturity >= 0.22 ? 'mansard' : 'hip', tc.alive);
    if (tc.maturity >= 0.78) {
      const kr = tc.rx * 0.46;
      apex = drawDomeDrumCrown(ctx, tc, {
        base, r: kr, h: Math.round(22 + (tc.maturity - 0.78) * 30), cR: kr * 0.60, cH: Math.round(20 + (tc.maturity - 1.35) * 24),
        domeH: Math.round(22 + tc.maturity * 12), topDomeH: Math.round(26 + tc.maturity * 12),
        drumCol: '#efe9db', topCol: '#f4efe2', band1: '#b8b09f', band2: '#c2baaa',
      });
    } else if (tc.maturity >= 0.42) {
      cylinder(ctx, { x: tc.cx, y: tc.cy, z: base, rx: 0.34, ry: 0.34, tall: 10, colour: weatherHex('#ebe5d7', tc.ruin, '#c2beb1', 0.85) }, tc.lodScale);
      apex = tc.ruin >= 0.48 ? drawRuinedCylinderTop(ctx, { x: tc.cx, y: tc.cy, rx: 0.34, ry: 0.34, topZ: base + 10, wallCol: '#c2beb1', seedKey: tc.factoryName + ':cup' })
        : drawDome(ctx, { x: tc.cx, y: tc.cy, rx: 0.36, ry: 0.36, baseZ: base + 10, height: 14, roofHex: shade(tc.roof, 12), finial: true });
    }
    if (tc.smoking) drawSmoke(ctx, P(tc.cx + tc.rx * 0.42, tc.cy - tc.ry * 0.34, base + 8), tc.t, tc.appearanceSeed, tc.reducedMotion);
    return apex;
  },
  archive(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const rH = Math.round(11 + tc.maturity * 14);
    const apex = drawEavedTownRoof(ctx, tc, rH, 'hip');
    if (tc.maturity < 0.24) return apex;
    const dr = 0.36 + tc.maturity * 0.32;
    const domeH = Math.round(14 + tc.maturity * 20);
    const drumH = tc.maturity >= 0.78 ? Math.round(22 + (tc.maturity - 0.78) * 28) : 9;
    return drawDomeDrumCrown(ctx, tc, {
      base: tc.plinth + tc.tall + Math.round(rH * 0.55), r: dr, h: drumH,
      cR: dr * 0.62, cH: Math.round(18 + (tc.maturity - 1.35) * 24), domeH, topDomeH: Math.round(domeH * 1.15),
      drumCol: '#ebe4d5', topCol: '#f2ece0', band1: '#b8b09e', band2: '#c2baaa',
    });
  },
  citadel(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    drawRoof(ctx, { x: tc.cx, y: tc.cy, rx: tc.rx + 0.06, ry: tc.ry + 0.06, baseZ: tc.plinth + tc.tall, height: 8, roofHex: tc.roof, style: 'battlements', wallHex: tc.wall }, tc.lodScale);
    const keepH = tc.maturity >= 0.78 ? Math.round(26 + (tc.maturity - 0.78) * 36) : Math.round(6 + tc.maturity * 12);
    const kr = tc.rx * (tc.maturity >= 0.78 ? 0.54 : 0.68);
    const apex = drawTieredBoxCrown(ctx, tc, {
      kBase: tc.plinth + tc.tall + 4, kH: keepH, kr, ryRatio: 1,
      cH: Math.round(24 + (tc.maturity - 1.35) * 28), cr: kr * 0.58, roofStyle: 'hip',
      kRoofH: Math.round(14 + tc.maturity * 18), cRoofH: Math.round(24 + tc.maturity * 14),
    });
    if (tc.maturity >= 0.15 && tc.ruin < 0.65) {
      box(ctx, { x: tc.cx + tc.rx * 0.36, y: tc.cy - tc.ry * 0.32, z: tc.plinth + tc.tall + 10 + keepH, rx: 0.16, ry: 0.16, tall: 16, colour: tc.chimneyCol });
      if (tc.smoking) drawSmoke(ctx, P(tc.cx + tc.rx * 0.36, tc.cy - tc.ry * 0.32, tc.plinth + tc.tall + 28 + keepH), tc.t, tc.appearanceSeed, tc.reducedMotion);
    }
    return apex;
  },
  guildhall(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
    const roofH = Math.round(10 + tc.maturity * 30);
    const rStyle = tc.variant === 0 ? 'gableY' : tc.variant === 1 ? 'gableX' : 'pyramid';
    let apex = drawMainRoofOrBreach(ctx, tc, { x: tc.cx, y: tc.cy, rx: tc.rx + 0.20, ry: tc.ry + 0.20, baseZ: tc.plinth + tc.tall, height: roofH, roofHex: tc.roof, style: rStyle, wallHex: tc.wall });
    if (tc.maturity >= 0.78) {
      const kr = tc.rx * 0.52;
      apex = drawTieredBoxCrown(ctx, tc, {
        kBase: tc.plinth + tc.tall + Math.round(roofH * 0.42), kH: Math.round(26 + (tc.maturity - 0.78) * 36), kr, ryRatio: 1,
        cH: Math.round(24 + (tc.maturity - 1.35) * 28), cr: kr * 0.58, roofStyle: 'pyramid',
        kRoofH: Math.round(24 + tc.maturity * 14), cRoofH: Math.round(26 + tc.maturity * 14),
      });
    }
    if (tc.maturity >= 0.15 && tc.ruin < 0.65) {
      box(ctx, { x: tc.cx + tc.rx * 0.44, y: tc.cy - tc.ry * 0.34, z: tc.plinth + tc.tall + 8, rx: 0.16, ry: 0.16, tall: 16, colour: tc.chimneyCol });
      if (tc.smoking) drawSmoke(ctx, P(tc.cx + tc.rx * 0.44, tc.cy - tc.ry * 0.34, tc.plinth + tc.tall + 26), tc.t, tc.appearanceSeed, tc.reducedMotion);
    } else if (tc.smoking) {
      drawSmoke(ctx, P(tc.cx, tc.cy, tc.plinth + tc.tall + roofH + 4), tc.t, tc.appearanceSeed, tc.reducedMotion);
    }
    return apex;
  },
};

const STYLE_FOOTPRINT: Record<string, number[]> = {
  foundry: [1.08, 0.88],
  citadel: [1.04, 1.0],
  archive: [1.03, 1.03],
};

function townDimensions(maturity: number, style: string, broken: boolean) {
  if (broken) return { rx: 1.1, ry: 1.1, tall: 14, plinth: 0 };
  const baseR = townRx(maturity);
  const [sx, sy] = STYLE_FOOTPRINT[style] || [1, 1];
  return {
    rx: baseR * sx,
    ry: baseR * sy,
    tall: townTall(maturity),
    plinth: maturity >= 0.24 ? Math.round(3 + maturity * 10) : 0,
  };
}

function baseWallTier(archDef: { walls: string[] }, maturity: number) {
  if (maturity >= 0.42) return archDef.walls[2];
  return maturity >= 0.24 ? archDef.walls[1] : archDef.walls[0];
}

function townColors(comp: Compound, style: string, broken: boolean, grey: boolean) {
  const archDef = SETTLEMENT_ARCH[style] || SETTLEMENT_ARCH.guildhall;
  const { maturity, ruin = 0, isWorking: alive } = comp;
  const muted = broken || grey;
  const rawRoof = grey ? '#8d8f95' : PALETTES.roofs[comp.appearanceSeed % PALETTES.roofs.length];
  const idleWin = ruin >= 0.45 ? '#2b3137' : (style === 'atelier' ? '#86b2c2' : '#58637a');
  return {
    wall: muted ? '#a9a9a2' : weatherHex(baseWallTier(archDef, maturity), ruin, '#c2beb1', 0.88),
    roof: grey ? rawRoof : weatherHex(rawRoof, ruin, '#5e6870', 0.86),
    towerWall: weatherHex('#ccc6b8', ruin, '#b5b2a6', 0.88),
    plinthCol: muted ? '#8f8f89' : weatherHex(archDef.plinth, ruin, '#888b85', 0.82),
    chimneyCol: weatherHex('#8b8177', ruin, '#7d8280', 0.8),
    winFill: alive ? '#ffd873' : idleWin,
  };
}

function townWinCount(m: number) {
  if (m >= 0.78) return 4;
  if (m >= 0.42) return 3;
  return m >= 0.20 ? 2 : 1;
}

function townWinRows(m: number) {
  if (m >= 1.15) return 3;
  return m >= 0.42 ? 2 : 1;
}

function townRenderSpec(env: RenderEnv, comp: Compound, t: number) {
  const { f, pf, townId, cx, cy, maturity, ruin = 0 } = comp;
  const eff = pf || f;
  const broken = Boolean(f.error);
  const central = townCentralSignals(comp);
  const alive = Boolean(comp.isWorking || central.active);
  const grey = Boolean(eff.stalled);
  const style = comp.archStyle || 'guildhall';
  const dim = townDimensions(maturity, style, broken);
  const cols = townColors({ ...comp, isWorking: alive }, style, broken, grey);
  const smoking = ruin < 0.6 && (alive || (!grey && comp.vitality >= 0.85));
  return {
    townId, appearanceSeed: comp.appearanceSeed, cx, cy, ...dim, ...cols, maturity, ruin, broken, alive, grey, style, eff, t, smoking,
    centralAwaiting: central.awaiting, centralStalled: central.stalled,
    factoryName: f.factory, isFactory: !isRepo(f) || central.hasHosted, variant: strSeed(f.factory || String(townId)) % 3,
    winCount: townWinCount(maturity), winRows: townWinRows(maturity),
    N: [cx - dim.rx, cy - dim.ry], E: [cx + dim.rx, cy - dim.ry], S: [cx + dim.rx, cy + dim.ry], W: [cx - dim.rx, cy + dim.ry],
    lodScale: env.cam.scale, reducedMotion: env.reducedMotion,
  };
}

function drawTownFlags(ctx: CanvasRenderingContext2D, tc: TownRenderSpec, apex: number[]) {
  const { eff, t, reducedMotion } = tc;
  const flags = [
    (eff.stalled || tc.centralStalled) && TONE.bad,
    (eff.paused || tc.centralAwaiting) && TONE.warn,
    (eff.ownerAlerts || []).length && '#e05246',
    eff.lastRunFailed && TONE.bad,
  ].filter((color): color is string => Boolean(color));
  flags.forEach((colour, k) => {
    const fx = apex[0] + (k - (flags.length - 1) / 2) * 13;
    const fy = apex[1] + 2;
    ctx.strokeStyle = '#4a3d30'; ctx.lineWidth = 1.5; ctx.beginPath(); ctx.moveTo(fx, fy); ctx.lineTo(fx, fy - 22); ctx.stroke();
    ctx.fillStyle = '#d4a23a'; ctx.beginPath(); ctx.arc(fx, fy - 22.5, 1.5, 0, Math.PI * 2); ctx.fill();
    const wave = reducedMotion ? 0 : Math.sin(t * 3 + k) * 1.6;
    poly(ctx, [[fx, fy - 21], [fx + 14, fy - 18.5 + wave], [fx + 10.5, fy - 16.5 + wave * .6], [fx + 14, fy - 14 + wave], [fx, fy - 13]], colour);
  });
}

function drawTownBadgesAndExtras(ctx: CanvasRenderingContext2D, comp: Compound, tc: TownRenderSpec, apex: number[]) {
  const { cx, cy, rx, ry, plinth, tall, ruin, alive, t, eff, lodScale, reducedMotion } = tc;
  if (tc.isFactory && lodScale >= 0.45) {
    const wheelSize = Math.max(8, Math.min(15, 5.5 + rx * 4.4));
    drawFactoryGear(ctx, { x: cx - rx * 0.66, y: cy + ry + 0.06, z: plinth + Math.max(10, Math.round(tall * 0.44)), angle: alive && !reducedMotion ? t * 1.6 : 0.4, active: alive, size: wheelSize });
    drawFactoryGantry(ctx, { x: cx + rx + 0.95, y: cy + ry * 0.12, h: Math.max(30, Math.round(tall * 0.82 + 12)), dorm: ruin, active: alive, t }, reducedMotion);
  }
  const keptCount = lodScale >= 0.45 ? Math.min(5, comp.snap.keptChanges || 0) : 0;
  for (let bi = 0; bi < keptCount; bi++) {
    const bx = cx - rx + 0.35 + bi * 0.48;
    const base = P(bx, cy + ry + 0.32, 0);
    const top = P(bx, cy + ry + 0.32, 16);
    ctx.strokeStyle = '#524436'; ctx.lineWidth = 1.3; ctx.beginPath(); ctx.moveTo(base[0], base[1]); ctx.lineTo(top[0], top[1]); ctx.stroke();
    poly(ctx, [top, [top[0] + 7, top[1] + 2.5], [top[0], top[1] + 5.5]], weatherHex('#7c5cd6', ruin, '#747a80', 0.8));
  }
  if (eff.changeUnderEvaluation || comp.metaActive) drawBlueprintCage(ctx, { x: cx, y: cy, rx: rx + 0.3, ry: ry + 0.3, tall: plinth + tall + 26, t }, reducedMotion);
  drawTownFlags(ctx, tc, apex);
}

function drawTownWingsAndTowers(ctx: CanvasRenderingContext2D, tc: TownRenderSpec) {
  const { cx, cy, rx, ry, plinth, tall, maturity, factoryName } = tc;
  const eTower = maturity >= 0.42 ? { x: cx + rx * 0.90, y: cy - ry * 0.90, r: 0.34 + maturity * 0.14, h: plinth + tall + 20 + Math.round(maturity * 22), roofShift: 10 } : null;
  const wTower = maturity >= 0.58 ? { x: cx - rx * 0.90, y: cy + ry * 0.90, r: 0.34 + maturity * 0.14, h: plinth + tall + 22 + Math.round(maturity * 22), roofShift: 14 } : null;
  if (maturity >= 0.28) {
    const wrx = 0.42 + maturity * 0.24;
    const wry = 0.48 + maturity * 0.22;
    drawWing(ctx, tc, { wx: cx - rx - wrx * 0.56, wy: cy - ry * 0.24, wrx, wry, wH: Math.round(tall * 0.54 + plinth), roofShift: -10, seedKey: factoryName + ':w1' });
  }
  if (maturity >= 0.42) {
    const wrx = 0.46 + maturity * 0.22;
    const wry = 0.38 + maturity * 0.18;
    drawWing(ctx, tc, { wx: cx - rx * 0.24, wy: cy - ry - wry * 0.56, wrx, wry, wH: Math.round(tall * 0.48 + plinth), roofShift: -6, seedKey: factoryName + ':w2' });
  }
  if (eTower) drawCornerTowerShaft(ctx, tc, eTower);
  if (wTower) drawCornerTowerShaft(ctx, tc, wTower);
  return { eTower, wTower };
}

function drawHealthyTownBody(ctx: CanvasRenderingContext2D, comp: Compound, tc: TownRenderSpec) {
  const { cx, cy, rx, ry, plinth, tall, wall, ruin, factoryName } = tc;
  const { eTower, wTower } = drawTownWingsAndTowers(ctx, tc);
  poly(ctx, [faceAt(tc.W, tc.S, 0, plinth), faceAt(tc.W, tc.S, 1, plinth), faceAt(tc.W, tc.S, 1, plinth + tall), faceAt(tc.W, tc.S, 0, plinth + tall)], shade(wall, -34));
  poly(ctx, [faceAt(tc.S, tc.E, 0, plinth), faceAt(tc.S, tc.E, 1, plinth), faceAt(tc.S, tc.E, 1, plinth + tall), faceAt(tc.S, tc.E, 0, plinth + tall)], shade(wall, -10));
  (FACADE_RENDERERS[tc.style] || FACADE_RENDERERS.guildhall)(ctx, tc);
  const apex = ruin >= 0.72 ? drawRuinedTownCrown(ctx, tc) : (CROWN_RENDERERS[tc.style] || CROWN_RENDERERS.guildhall)(ctx, tc);
  if (eTower) drawCornerTowerCrown(ctx, tc, eTower, factoryName + ':et');
  if (wTower) drawCornerTowerCrown(ctx, tc, wTower, factoryName + ':wt');
  drawWallCracksAndVines(ctx, { x: cx, y: cy, rx, ry, baseZ: plinth, tall, ruin, seedKey: factoryName + ':tc' });
  drawTownBadgesAndExtras(ctx, comp, tc, apex);
}

export function drawTownCenter(env: RenderEnv, comp: Compound, t: number) {
  const { ctx } = env;
  const { cx, cy, snap } = comp;
  if (!snap.founded) {
    for (const [dx, dy] of [[-0.6, -0.6], [0.6, -0.6], [0.6, 0.6], [-0.6, 0.6]]) box(ctx, { x: cx + dx, y: cy + dy, z: 0, rx: 0.06, ry: 0.06, tall: 9, colour: '#9c7244' });
    return;
  }
  const tc = townRenderSpec(env, comp, t);
  groundShadow(ctx, {x: cx, y: cy, rx: tc.rx, ry: tc.ry, height: comp.peakZ});
  if (tc.plinth) box(ctx, { x: cx, y: cy, z: 0, rx: tc.rx + 0.18, ry: tc.ry + 0.18, tall: tc.plinth, colour: tc.plinthCol, shadow: false });
  if (tc.broken) {
    poly(ctx, [faceAt(tc.W, tc.S, 0, 0), faceAt(tc.W, tc.S, 1, 0), faceAt(tc.W, tc.S, 1, tc.tall), faceAt(tc.W, tc.S, 0, tc.tall)], shade(tc.wall, -30));
    poly(ctx, [faceAt(tc.S, tc.E, 0, 0), faceAt(tc.S, tc.E, 1, 0), faceAt(tc.S, tc.E, 1, tc.tall), faceAt(tc.S, tc.E, 0, tc.tall)], shade(tc.wall, -8));
    poly(ctx, [P(tc.N[0], tc.N[1], tc.tall), P(tc.E[0], tc.E[1], tc.tall), P(tc.S[0], tc.S[1], tc.tall), P(tc.W[0], tc.W[1], tc.tall)], shade(tc.wall, -48));
    const [qx, qy] = P(cx, cy, 42); ctx.fillStyle = TONE.bad; ctx.font = 'bold 30px sans-serif'; ctx.textAlign = 'center'; ctx.fillText('?', qx, qy);
  } else {
    drawHealthyTownBody(ctx, comp, tc);
  }
}
