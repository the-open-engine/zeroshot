/** Architectural roof-cutaway building shells, interior partition rooms, and 3D file crates across World, Orbital, and Blueprint. */
import { groundShadow, radialGlow } from './lighting/index';
import type { CanvasStyle } from './skin-types.js';
import type { BuildingShell, FloorRect, InteriorRoom, QuarterNode } from './village-types.js';
import { districtMaterial } from './archetypes.js';
import { box, P, poly } from './iso-primitives.js';
import { shade } from './math.js';

interface QuadStyle { fill?: string | null; stroke?: string | null; lw?: number }
interface CrateDrawArgs { rx: number; ry: number; z: number; inv: number }

const CRATE_EXT_PALETTE: { re: RegExp; wood: string; trim: string }[] = [
  { re: /(^|\/)(tests?|specs?|fixtures?)(\/|$)|\.(test|spec)\./i, wood: '#8f8b82', trim: '#535861' },
  { re: /\.(md|txt|rst|adoc)$/i, wood: '#c4b187', trim: '#547a6f' },
  { re: /\.(tsx|jsx|css|scss|vue|svelte|html|svg)$/i, wood: '#b58d5e', trim: '#4b7a89' },
  { re: /\.(json|toml|csv|sql|yml|yaml)$/i, wood: '#9e7044', trim: '#c7963c' },
  { re: /\.(sh|tf|dockerfile)$/i, wood: '#9b7b5c', trim: '#5c6e72' },
];

function cratePalette(path: string, tier: number) {
  const hit = CRATE_EXT_PALETTE.find(r => r.re.test(path));
  if (hit) return hit;
  return tier >= 4 ? { wood: '#9e6c3b', trim: '#49505a' } : { wood: '#bd874e', trim: '#754e26' };
}

function drawIsoQuad(ctx: CanvasRenderingContext2D, r: FloorRect, z: number, style: QuadStyle) {
  poly(
    ctx,
    [P(r.x0, r.y0, z), P(r.x1, r.y0, z), P(r.x1, r.y1, z), P(r.x0, r.y1, z)],
    style.fill ?? null,
    style.stroke ?? null,
    style.lw ?? 1,
  );
}

function rectOf(cx: number, cy: number, rx: number, ry: number): FloorRect {
  return { x0: cx - rx, y0: cy - ry, x1: cx + rx, y1: cy + ry };
}

function drawWallPrism(
  ctx: CanvasRenderingContext2D,
  pts: { ax: number; ay: number; bx: number; by: number; thick: number; z0: number; z1: number; alongX: boolean },
  cols: { side: string; face: string; top: string; stroke?: string; lw?: number },
) {
  const { ax, ay, bx, by, thick, z0, z1, alongX } = pts;
  const x0 = Math.min(ax, bx), x1 = Math.max(ax, bx);
  const y0 = Math.min(ay, by), y1 = Math.max(ay, by);
  const ox = alongX ? 0 : thick;
  const oy = alongX ? thick : 0;
  poly(ctx, [P(x0, y1 + oy, z0), P(x1 + ox, y1 + oy, z0), P(x1 + ox, y1 + oy, z1), P(x0, y1 + oy, z1)], cols.face);
  poly(ctx, [P(x1 + ox, y0, z0), P(x1 + ox, y1 + oy, z0), P(x1 + ox, y1 + oy, z1), P(x1 + ox, y0, z1)], cols.side);
  poly(ctx, [P(x0, y0, z1), P(x1 + ox, y0, z1), P(x1 + ox, y1 + oy, z1), P(x0, y1 + oy, z1)], cols.top, cols.stroke || null, cols.lw || 1);
}

function floorSkinStyle(style: CanvasStyle, inv: number) {
  if (style === 'cad') {
    return { fill: 'rgba(10,28,52,0.88)', stroke: 'rgba(86,204,255,0.85)', lw: 1.2 * inv, seam: 'rgba(86,204,255,0.20)' };
  }
  if (style === 'tactical') {
    return { fill: '#152230', stroke: 'rgba(72,196,240,0.45)', lw: 1.0 * inv, seam: 'rgba(72,196,240,0.14)' };
  }
  return { fill: '#cbb58c', stroke: '#8c7450', lw: 1.0 * inv, seam: 'rgba(128,98,58,0.22)' };
}

function drawFloorPlanks(ctx: CanvasRenderingContext2D, s: BuildingShell, style: CanvasStyle, inv: number) {
  const { cx, cy, rx, ry, baseZ } = s;
  const r = rectOf(cx, cy, rx, ry);
  const st = floorSkinStyle(style, inv);
  drawIsoQuad(ctx, r, baseZ, { fill: st.fill, stroke: st.stroke, lw: st.lw });
  const steps = Math.max(3, Math.min(8, Math.round((rx + ry) * 3.2)));
  ctx.save();
  ctx.strokeStyle = st.seam;
  ctx.lineWidth = 0.85 * inv;
  ctx.beginPath();
  for (let i = 1; i < steps; i++) {
    const f = i / steps;
    const gx = r.x0 + (r.x1 - r.x0) * f;
    const [a0, a1] = P(gx, r.y0, baseZ);
    const [b0, b1] = P(gx, r.y1, baseZ);
    ctx.moveTo(a0, a1); ctx.lineTo(b0, b1);
    const gy = r.y0 + (r.y1 - r.y0) * f;
    const [c0, c1] = P(r.x0, gy, baseZ);
    const [d0, d1] = P(r.x1, gy, baseZ);
    ctx.moveTo(c0, c1); ctx.lineTo(d0, d1);
  }
  ctx.stroke();
  ctx.restore();
}

function shellWallColors(s: BuildingShell, style: CanvasStyle) {
  if (style === 'cad') {
    return { side: 'rgba(16,44,78,0.82)', face: 'rgba(20,56,96,0.88)', top: 'rgba(24,70,118,0.92)', stroke: 'rgba(86,204,255,0.92)' };
  }
  if (style === 'tactical') {
    return { side: '#233242', face: '#32455a', top: '#4b657d', stroke: 'rgba(56,217,245,0.68)' };
  }
  const wall = districtMaterial(s.arch, s.masonry, s.townStyle);
  return { side: shade(wall, -28), face: shade(wall, -12), top: shade(wall, 16), stroke: '#6c563a' };
}

function drawMiniCrate(ctx: CanvasRenderingContext2D, spec: { cx: number; cy: number; crx: number; z: number; idx: number }, style: CanvasStyle, inv: number) {
  const { cx, cy, crx, z, idx } = spec;
  const tall = Math.max(1.2, crx * 16);
  if (style === 'cad') {
    box(ctx, { x: cx, y: cy, z, rx: crx, ry: crx, tall, colour: 'rgba(38,118,176,0.34)' });
    drawIsoQuad(ctx, rectOf(cx, cy, crx, crx), z + tall, { stroke: 'rgba(86,204,255,0.72)', lw: 0.75 * inv });
    return;
  }
  if (style === 'tactical') {
    box(ctx, { x: cx, y: cy, z, rx: crx, ry: crx, tall, colour: idx % 2 ? '#364d63' : '#2a3d52' });
    drawIsoQuad(ctx, rectOf(cx, cy, crx * 0.7, crx * 0.7), z + tall, { fill: 'rgba(56,217,245,0.48)' });
    return;
  }
  const colHex = idx % 2 ? '#b8834b' : '#a3713c';
  box(ctx, { x: cx, y: cy, z, rx: crx, ry: crx, tall, colour: colHex });
  drawIsoQuad(ctx, rectOf(cx, cy, crx, crx), z + tall, { stroke: '#6b451f', lw: 0.75 * inv });
}

function drawRoomPreviewCrates(ctx: CanvasRenderingContext2D, r: InteriorRoom, z: number, style: CanvasStyle, inv: number) {
  const w = r.x1 - r.x0;
  const h = r.y1 - r.y0;
  const count = Math.max(1, Math.min(4, Math.ceil(Math.sqrt(Math.max(1, r.files)))));
  const cols = count >= 3 ? 2 : count;
  const rows = Math.ceil(count / cols);
  const padX = w * 0.16;
  const padY = h * 0.16;
  const cw = (w - padX * 2) / cols;
  const ch = (h - padY * 2) / rows;
  for (let i = 0; i < count; i++) {
    const cx = r.x0 + padX + ((i % cols) + 0.5) * cw;
    const cy = r.y0 + padY + (Math.floor(i / cols) + 0.5) * ch;
    drawMiniCrate(ctx, { cx, cy, crx: Math.min(cw, ch) * 0.28, z, idx: i }, style, inv);
  }
}

function roomSkinStyle(r: InteriorRoom, style: CanvasStyle) {
  if (style === 'cad') {
    return {
      fill: r.hot ? 'rgba(74,232,154,0.14)' : 'rgba(20,58,98,0.28)',
      stroke: r.hot ? '#4ae89a' : 'rgba(86,204,255,0.62)',
      partFill: 'rgba(86,204,255,0.12)',
      partStroke: 'rgba(86,204,255,0.58)',
    };
  }
  if (style === 'tactical') {
    return {
      fill: r.hot ? 'rgba(56,217,245,0.16)' : 'rgba(28,46,66,0.48)',
      stroke: r.hot ? '#38d9f5' : 'rgba(72,196,240,0.40)',
      partFill: '#3d5670',
      partStroke: null,
    };
  }
  return {
    fill: r.hot ? 'rgba(46,184,114,0.18)' : (r.expanded ? 'rgba(218,200,164,0.36)' : 'rgba(196,174,132,0.52)'),
    stroke: r.hot ? '#2eb872' : 'rgba(118,90,52,0.58)',
    partFill: '#9c7e54',
    partStroke: null,
  };
}

function drawInteriorRoom(ctx: CanvasRenderingContext2D, r: InteriorRoom, baseZ: number, style: CanvasStyle, inv: number) {
  ctx.save();
  ctx.globalAlpha *= r.alpha;
  const st = roomSkinStyle(r, style);
  drawIsoQuad(ctx, r, baseZ, { fill: st.fill, stroke: st.stroke, lw: (r.expanded ? 1.15 : 0.95) * inv });
  const partH = Math.max(0.8, Math.min(3.8, Math.min(r.x1 - r.x0, r.y1 - r.y0) * 7.5));
  const sideCol = st.partStroke ? st.partFill : shade(st.partFill, -12);
  poly(ctx, [P(r.x0, r.y0, baseZ), P(r.x1, r.y0, baseZ), P(r.x1, r.y0, baseZ + partH), P(r.x0, r.y0, baseZ + partH)], st.partFill, st.partStroke, 0.8 * inv);
  poly(ctx, [P(r.x0, r.y0, baseZ), P(r.x0, r.y1, baseZ), P(r.x0, r.y1, baseZ + partH), P(r.x0, r.y0, baseZ + partH)], sideCol, st.partStroke, 0.8 * inv);
  if (!r.expanded) drawRoomPreviewCrates(ctx, r, baseZ, style, inv);
  ctx.restore();
}

function withCutawayShell(
  ctx: CanvasRenderingContext2D,
  s: BuildingShell,
  fn: (b: { x0: number; x1: number; y0: number; y1: number; minR: number }) => void,
) {
  if (s.cutaway <= 0.03) return;
  ctx.save();
  ctx.globalAlpha *= s.cutaway;
  fn({ x0: s.cx - s.rx, x1: s.cx + s.rx, y0: s.cy - s.ry, y1: s.cy + s.ry, minR: Math.min(s.rx, s.ry) });
  ctx.restore();
}

/** Draw the back half of a cutaway building (shadow, plinth, floor, back two walls, and interior rooms). */
export function drawCutawayShellBack(ctx: CanvasRenderingContext2D, s: BuildingShell, style: CanvasStyle, inv: number) {
  withCutawayShell(ctx, s, ({ x0, x1, y0, y1, minR }) => {
    groundShadow(ctx, {x: s.cx, y: s.cy, rx: s.rx, ry: s.ry, height: s.baseZ + Math.max(6, Math.min(18, s.tall * 0.45))});
    if (s.baseZ > 0 && style !== 'cad') {
      box(ctx, { x: s.cx, y: s.cy, z: 0, rx: s.rx + 0.04, ry: s.ry + 0.04, tall: s.baseZ, shadow: false, colour: style === 'tactical' ? '#1e2c3a' : '#8b8375' });
    }
    drawFloorPlanks(ctx, s, style, inv);
    const thick = Math.max(0.03, minR * 0.11);
    const z1 = s.baseZ + Math.max(6, Math.min(18, s.tall * 0.45));
    const cols = { ...shellWallColors(s, style), lw: 0.9 * inv };
    drawWallPrism(ctx, { ax: x0, ay: y0, bx: x1 - thick, by: y0, thick, z0: s.baseZ, z1, alongX: true }, cols);
    drawWallPrism(ctx, { ax: x0, ay: y0, bx: x0, by: y1 - thick, thick, z0: s.baseZ, z1, alongX: false }, cols);
    for (const room of s.rooms) drawInteriorRoom(ctx, room, s.baseZ, style, inv);
  });
}

/** Draw the low front cutaway wall sill AFTER interior crates so crates sit inside all four walls cleanly. */
export function drawCutawayShellFront(ctx: CanvasRenderingContext2D, s: BuildingShell, style: CanvasStyle, inv: number) {
  withCutawayShell(ctx, s, ({ x0, x1, y0, y1, minR }) => {
    const thick = Math.max(0.025, minR * 0.09);
    const z1 = s.baseZ + Math.max(2.2, Math.min(5.2, minR * 8));
    const cols = { ...shellWallColors(s, style), lw: 0.85 * inv };
    const halfGap = (x1 - x0) * 0.11;
    const midX = (x0 + x1) * 0.5;
    drawWallPrism(ctx, { ax: x0, ay: y1 - thick, bx: midX - halfGap, by: y1 - thick, thick, z0: s.baseZ, z1, alongX: true }, cols);
    drawWallPrism(ctx, { ax: midX + halfGap, ay: y1 - thick, bx: x1 - thick, by: y1 - thick, thick, z0: s.baseZ, z1, alongX: true }, cols);
    drawWallPrism(ctx, { ax: x1 - thick, ay: y0, bx: x1 - thick, by: y1 - thick, thick, z0: s.baseZ, z1, alongX: false }, cols);
  });
}

function drawCrateFloorGlow(ctx: CanvasRenderingContext2D, r: FloorRect, z: number, opts: { color: string; inv: number; pulse: number }) {
  ctx.save();
  ctx.globalAlpha *= 0.85 * opts.pulse;
  const [x, y] = P((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2, z);
  const radius = (r.x1 - r.x0 + r.y1 - r.y0) * 20;
  radialGlow(ctx, {x, y, rx: radius, ry: radius * 0.5, color: opts.color, alpha: 0.28});
  const fill = opts.color.replace(')', ',0.20)').replace('rgb(', 'rgba(');
  drawIsoQuad(ctx, r, z, { fill, stroke: opts.color, lw: 1.8 * opts.inv });
  ctx.restore();
}

function drawAoeCrate(ctx: CanvasRenderingContext2D, node: QuarterNode, a: CrateDrawArgs) {
  const { wx: x, wy: y, tier, path } = node;
  const { rx, ry, z, inv } = a;
  const pal = cratePalette(path, tier);
  const tall = Math.max(1.4, Math.min(rx, ry) * (14 + tier * 2.0));
  box(ctx, { x, y, z, rx, ry, tall, shadow: false, colour: pal.wood });
  drawIsoQuad(ctx, rectOf(x, y, rx, ry), z + tall, { stroke: pal.trim, lw: 0.9 * inv });
  drawIsoQuad(ctx, rectOf(x, y, rx * 0.72, ry * 0.72), z + tall, { fill: shade(pal.wood, 12), stroke: pal.trim, lw: 0.65 * inv });
  ctx.strokeStyle = pal.trim;
  ctx.lineWidth = 0.95 * inv;
  const [f0x, f0y] = P(x - rx, y + ry, z + tall * 0.14);
  const [f1x, f1y] = P(x + rx, y + ry, z + tall * 0.86);
  const [s0x, s0y] = P(x + rx, y - ry, z + tall * 0.14);
  const [s1x, s1y] = P(x + rx, y + ry, z + tall * 0.86);
  ctx.beginPath(); ctx.moveTo(f0x, f0y); ctx.lineTo(f1x, f1y); ctx.moveTo(s0x, s0y); ctx.lineTo(s1x, s1y); ctx.stroke();
  if (tier >= 4) {
    const tr = rx * 0.54, ty = ry * 0.54, tH = tall * 0.45;
    const tx = x - rx * 0.14, tyy = y - ry * 0.14;
    box(ctx, { x: tx, y: tyy, z: z + tall, rx: tr, ry: ty, tall: tH, colour: shade(pal.wood, 16) });
    drawIsoQuad(ctx, rectOf(tx, tyy, tr, ty), z + tall + tH, { stroke: pal.trim, lw: 0.75 * inv });
  }
}

function crateHeight(a: CrateDrawArgs, tier: number, base: number, step: number) {
  return Math.max(1.4, Math.min(a.rx, a.ry) * (base + tier * step));
}

function drawStarcraftPod(ctx: CanvasRenderingContext2D, node: QuarterNode, a: CrateDrawArgs) {
  const tall = crateHeight(a, node.tier, 15, 2.2);
  box(ctx, { x: node.wx, y: node.wy, z: a.z, rx: a.rx, ry: a.ry, tall, shadow: false, colour: '#2e4156' });
  const led = node.hot ? '#38f5b8' : node.tier >= 4 ? '#f5b838' : '#38d9f5';
  drawIsoQuad(ctx, rectOf(node.wx, node.wy, a.rx * 0.74, a.ry * 0.74), a.z + tall, { fill: '#3e5874', stroke: led, lw: 0.9 * a.inv });
  poly(ctx, [
    P(node.wx - a.rx * 0.65, node.wy + a.ry, a.z + tall * 0.52), P(node.wx + a.rx * 0.65, node.wy + a.ry, a.z + tall * 0.52),
    P(node.wx + a.rx * 0.65, node.wy + a.ry, a.z + tall * 0.72), P(node.wx - a.rx * 0.65, node.wy + a.ry, a.z + tall * 0.72),
  ], led);
}

function drawBlueprintRack(ctx: CanvasRenderingContext2D, node: QuarterNode, a: CrateDrawArgs) {
  const tall = crateHeight(a, node.tier, 14, 2.0);
  const topZ = a.z + tall;
  const stroke = node.hot ? '#4ae89a' : 'rgba(86,204,255,0.92)';
  box(ctx, { x: node.wx, y: node.wy, z: a.z, rx: a.rx, ry: a.ry, tall, shadow: false, colour: node.hot ? 'rgba(74,232,154,0.24)' : 'rgba(32,102,158,0.28)' });
  drawIsoQuad(ctx, rectOf(node.wx, node.wy, a.rx, a.ry), topZ, { stroke, lw: 1.0 * a.inv });
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 0.75 * a.inv;
  const [a0, a1] = P(node.wx - a.rx, node.wy - a.ry, topZ);
  const [b0, b1] = P(node.wx + a.rx, node.wy + a.ry, topZ);
  const [c0, c1] = P(node.wx + a.rx, node.wy - a.ry, topZ);
  const [d0, d1] = P(node.wx - a.rx, node.wy + a.ry, topZ);
  ctx.beginPath(); ctx.moveTo(a0, a1); ctx.lineTo(b0, b1); ctx.moveTo(c0, c1); ctx.lineTo(d0, d1); ctx.stroke();
}

function crateAccentColors(style: CanvasStyle) {
  return {
    hot: style === 'tactical' ? 'rgb(56,217,245)' : style === 'cad' ? 'rgb(74,232,154)' : 'rgb(46,184,114)',
    sel: style === 'atlas' ? 'rgb(226,163,38)' : 'rgb(255,196,74)',
  };
}

/** Floor pass: cast before any crate bodies or interaction plates on this receiver. */
export function drawInteriorCrateShadow(ctx: CanvasRenderingContext2D, node: QuarterNode, style: CanvasStyle) {
  const rx = node.interior?.rx ?? node.worldR * 0.65;
  const ry = node.interior?.ry ?? node.worldR * 0.65;
  const tactical = style === 'tactical';
  const tall = Math.max(1.4, Math.min(rx, ry) * ((tactical ? 15 : 14) + node.tier * (tactical ? 2.2 : 2)));
  ctx.save();
  ctx.globalAlpha *= node.alpha;
  groundShadow(ctx, {x: node.wx, y: node.wy, rx, ry, height: tall, groundZ: node.interior?.floorZ ?? 0});
  ctx.restore();
}

/** Draw an individual file crate/chest/pod/rack sitting on the building's interior floor. */
export function drawInteriorCrate(
  ctx: CanvasRenderingContext2D,
  node: QuarterNode,
  opts: { style: CanvasStyle; inv: number; selected: boolean; alpha: number; t: number; reducedMotion: boolean; shadow?: boolean },
) {
  const rx = node.interior?.rx ?? node.worldR * 0.65;
  const ry = node.interior?.ry ?? node.worldR * 0.65;
  const z = node.interior?.floorZ ?? 0;
  const args: CrateDrawArgs = { rx, ry, z, inv: opts.inv };
  if (opts.shadow !== false) drawInteriorCrateShadow(ctx, {...node, alpha: opts.alpha}, opts.style);
  ctx.save();
  ctx.globalAlpha *= opts.alpha;
  const accent = crateAccentColors(opts.style);
  if (node.hot) {
    const pulse = opts.reducedMotion ? 1 : 0.76 + 0.24 * Math.sin(opts.t * 4.5);
    drawCrateFloorGlow(ctx, rectOf(node.wx, node.wy, rx * 1.38, ry * 1.38), z, { color: accent.hot, inv: opts.inv, pulse });
  }
  if (opts.selected) {
    drawCrateFloorGlow(ctx, rectOf(node.wx, node.wy, rx * 1.48, ry * 1.48), z, { color: accent.sel, inv: opts.inv, pulse: 1 });
  }
  if (opts.style === 'cad') drawBlueprintRack(ctx, node, args);
  else if (opts.style === 'tactical') drawStarcraftPod(ctx, node, args);
  else drawAoeCrate(ctx, node, args);
  ctx.restore();
}
