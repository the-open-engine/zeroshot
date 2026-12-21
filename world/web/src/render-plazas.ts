/** Sunlit 3D-beveled AoE settlement plazas, citadel courtyards, factory aprons, and district yards. */
import type { Compound } from './world-types.js';
import { P, poly } from './iso-primitives.js';
import { prng, shade, strSeed, townWallR, weatherHex } from './math.js';
import { isRepo } from './selectors.js';
import { townPlazaPx } from './tree-clearing.js';

function sunlitGrad(
  ctx: CanvasRenderingContext2D,
  spec: { px: number; py: number; r: number; lit: string; dark: string },
) {
  const { px, py, r, lit, dark } = spec;
  const g = ctx.createLinearGradient?.(px + r * 0.72, py - r * 0.36, px - r * 0.72, py + r * 0.36);
  if (!g?.addColorStop) return lit;
  g.addColorStop(0, lit);
  g.addColorStop(1, dark);
  return g;
}

function drawSoftVerge(ctx: CanvasRenderingContext2D, px: number, py: number, rx: number, tint: string) {
  ctx.fillStyle = tint;
  ctx.beginPath();
  ctx.ellipse(px, py, rx * 1.14, rx * 0.57, 0, 0, Math.PI * 2);
  ctx.fill();
  ctx.fillStyle = 'rgba(42,36,24,.12)';
  ctx.beginPath();
  ctx.ellipse(px - 1.6, py + 2.4, rx * 1.015, rx * 0.51, 0, 0, Math.PI * 2);
  ctx.fill();
}

function drawBeveledCurb(
  ctx: CanvasRenderingContext2D,
  spec: { px: number; py: number; r: number; width: number; lit: string; shadeCol: string },
) {
  const { px, py, r, width, lit, shadeCol } = spec;
  ctx.lineWidth = width;
  ctx.lineCap = 'round';
  ctx.strokeStyle = lit;
  ctx.beginPath();
  ctx.ellipse(px, py, r, r * 0.5, 0, -Math.PI * 0.88, Math.PI * 0.08);
  ctx.stroke();
  ctx.strokeStyle = shadeCol;
  ctx.beginPath();
  ctx.ellipse(px, py, r, r * 0.5, 0, Math.PI * 0.08, Math.PI * 1.12);
  ctx.stroke();
}

function drawBrokenStoneRim(
  ctx: CanvasRenderingContext2D,
  spec: { px: number; py: number; r: number; color: string; width: number },
) {
  const { px, py, r, color, width } = spec;
  const rnd = prng(Math.round(px * 13 + py * 29 + r * 7));
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.lineCap = 'round';
  const segs = 12;
  for (let i = 0; i < segs; i++) {
    if (rnd() < 0.28) continue;
    const a0 = (i / segs) * Math.PI * 2 + rnd() * 0.12;
    const a1 = a0 + (0.38 + rnd() * 0.38) * ((Math.PI * 2) / segs);
    ctx.beginPath();
    ctx.ellipse(px, py, r, r * 0.5, 0, a0, a1);
    ctx.stroke();
  }
}

function drawPlazaFlagstones(ctx: CanvasRenderingContext2D, px: number, py: number, r: number, ruin: number) {
  const spokes = r > 115 ? 18 : 12;
  const col = ruin >= 0.4 ? 'rgba(66,76,74,.16)' : 'rgba(110,98,74,.16)';
  ctx.strokeStyle = col;
  ctx.lineWidth = 0.85;
  ctx.beginPath();
  for (let i = 0; i < spokes; i++) {
    const a = (i / spokes) * Math.PI * 2;
    const r0 = i % 2 === 0 ? 0.38 : 0.62;
    ctx.moveTo(px + Math.cos(a) * r * r0, py + Math.sin(a) * r * r0 * 0.5);
    ctx.lineTo(px + Math.cos(a) * r * 0.98, py + Math.sin(a) * r * 0.49);
  }
  ctx.stroke();
  ctx.strokeStyle = ruin >= 0.4 ? 'rgba(66,76,74,.14)' : 'rgba(124,112,86,.15)';
  ctx.beginPath();
  ctx.ellipse(px, py, r * 0.62, r * 0.31, 0, 0, Math.PI * 2);
  ctx.stroke();
  if (r > 95) {
    ctx.beginPath();
    ctx.ellipse(px, py, r * 0.82, r * 0.41, 0, 0, Math.PI * 2);
    ctx.stroke();
  }
}

function drawFactoryApron(ctx: CanvasRenderingContext2D, px: number, py: number, plazaR: number, ruin: number) {
  const base = weatherHex('#cfc8ba', ruin, '#bcc0b8', 0.72);
  ctx.fillStyle = sunlitGrad(ctx, { px, py, r: plazaR * 0.84, lit: shade(base, 11), dark: shade(base, -13) });
  ctx.beginPath(); ctx.ellipse(px, py, plazaR * 0.84, plazaR * 0.42, 0, 0, Math.PI * 2); ctx.fill();
  ctx.strokeStyle = 'rgba(68,74,80,.18)';
  ctx.lineWidth = 0.9;
  ctx.beginPath();
  ctx.moveTo(px - plazaR * 0.74, py); ctx.lineTo(px + plazaR * 0.74, py);
  ctx.moveTo(px, py - plazaR * 0.37); ctx.lineTo(px, py + plazaR * 0.37);
  ctx.stroke();
  drawBeveledCurb(ctx, {
    px, py, r: plazaR * 0.84, width: 1.8,
    lit: 'rgba(244,240,230,.46)', shadeCol: 'rgba(58,64,70,.52)',
  });
  ctx.strokeStyle = 'rgba(196,154,72,.38)'; ctx.lineWidth = 1.1; ctx.setLineDash([6, 5]);
  ctx.beginPath(); ctx.ellipse(px, py, plazaR * 0.94, plazaR * 0.47, 0, 0, Math.PI * 2); ctx.stroke(); ctx.setLineDash([]);
}

function drawPlazaOutline(ctx: CanvasRenderingContext2D, p: { px: number; py: number; plazaR: number; ruin: number; isFactory: boolean; maturity: number }) {
  const { px, py, plazaR, ruin, isFactory, maturity } = p;
  if (isFactory) {
    drawFactoryApron(ctx, px, py, plazaR, ruin);
  } else if (maturity >= 0.42) {
    const base = weatherHex('#e5ddc7', ruin, '#c2c6be', 0.72);
    ctx.fillStyle = sunlitGrad(ctx, { px, py, r: plazaR * 0.80, lit: shade(base, 10), dark: shade(base, -11) });
    ctx.beginPath(); ctx.ellipse(px, py, plazaR * 0.80, plazaR * 0.40, 0, 0, Math.PI * 2); ctx.fill();
    drawPlazaFlagstones(ctx, px, py, plazaR * 0.80, ruin);
    if (ruin >= 0.45) {
      drawBrokenStoneRim(ctx, { px, py, r: plazaR * 0.80, color: 'rgba(78,88,88,.44)', width: 1.5 });
    } else {
      drawBeveledCurb(ctx, {
        px, py, r: plazaR * 0.80, width: 1.45,
        lit: 'rgba(255,250,238,.52)', shadeCol: 'rgba(98,88,68,.42)',
      });
    }
  }
  if (maturity >= 0.58) {
    if (ruin >= 0.45) {
      drawBrokenStoneRim(ctx, { px, py, r: plazaR * 0.96, color: 'rgba(72,82,84,.44)', width: 1.8 });
    } else {
      drawBeveledCurb(ctx, {
        px, py, r: plazaR * 0.96, width: 1.85,
        lit: 'rgba(250,244,228,.48)', shadeCol: 'rgba(86,78,60,.46)',
      });
    }
  }
}

function drawPlazaRings(ctx: CanvasRenderingContext2D, comp: Compound, px: number, py: number, plazaR: number) {
  const { maturity, ruin = 0 } = comp;
  const isFactory = !isRepo(comp.f);
  drawSoftVerge(ctx, px, py, plazaR, ruin >= 0.35
    ? `rgba(48,74,44,${(0.14 + ruin * 0.20).toFixed(2)})`
    : 'rgba(116,128,74,.20)');
  ctx.globalAlpha = ruin >= 0.2 ? Math.max(0.76, 1 - ruin * 0.18) : 1;
  const base = isFactory ? weatherHex('#9e998e', ruin, '#a6aaa4', 0.72)
    : maturity >= 0.42 ? weatherHex('#c8bda2', ruin, '#b2b6ae', 0.72) : weatherHex('#b8a47c', ruin, '#a6ab9e', 0.72);
  ctx.fillStyle = sunlitGrad(ctx, { px, py, r: plazaR, lit: shade(base, 11), dark: shade(base, -12) });
  ctx.beginPath(); ctx.ellipse(px, py, plazaR, plazaR * 0.5, 0, 0, Math.PI * 2); ctx.fill();
  drawPlazaOutline(ctx, { px, py, plazaR, ruin, isFactory, maturity });
}

function drawCourtyardJoints(ctx: CanvasRenderingContext2D, cx: number, cy: number, inner: number, ruin: number) {
  ctx.strokeStyle = ruin >= 0.45 ? 'rgba(74,84,86,.16)' : 'rgba(128,116,92,.18)';
  ctx.lineWidth = 0.85;
  ctx.beginPath();
  for (const frac of [-0.45, 0, 0.45]) {
    const a = P(cx - inner, cy + inner * frac), b = P(cx + inner, cy + inner * frac);
    ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]);
    const c = P(cx + inner * frac, cy - inner), d = P(cx + inner * frac, cy + inner);
    ctx.moveTo(c[0], c[1]); ctx.lineTo(d[0], d[1]);
  }
  ctx.stroke();
}

function drawWallCourtyardGround(ctx: CanvasRenderingContext2D, comp: Compound, px: number, py: number) {
  const { cx, cy, maturity, ruin = 0 } = comp;
  const wr = townWallR(maturity);
  if (wr <= 0 || comp.f.error) return;
  const pad = wr + 0.34;
  const outer = [P(cx - pad, cy - pad), P(cx + pad, cy - pad), P(cx + pad, cy + pad), P(cx - pad, cy + pad)];
  poly(ctx, outer.map(([x, y]) => [x - 2.2, y + 3.2]), 'rgba(34,30,22,.16)');
  const padBase = weatherHex('#ddd4be', ruin, '#b8bcb4', 0.72);
  poly(ctx, outer, sunlitGrad(ctx, { px, py, r: pad * 44, lit: shade(padBase, 10), dark: shade(padBase, -12) }),
    ruin >= 0.45 ? 'rgba(74,82,86,.48)' : 'rgba(98,88,70,.50)', 1.8);
  const inner = wr - 0.36;
  const courtBase = weatherHex('#eae3d0', ruin, '#c4c8c0', 0.72);
  poly(ctx, [P(cx - inner, cy - inner), P(cx + inner, cy - inner), P(cx + inner, cy + inner), P(cx - inner, cy + inner)],
    sunlitGrad(ctx, { px, py, r: inner * 40, lit: shade(courtBase, 9), dark: shade(courtBase, -10) }),
    ruin >= 0.45 ? 'rgba(92,100,102,.34)' : 'rgba(142,131,108,.34)', 1.15);
  drawCourtyardJoints(ctx, cx, cy, inner, ruin);
  if (maturity >= 1.35) {
    const outerR2 = 64 * (wr + 0.85);
    if (ruin >= 0.45) {
      drawBrokenStoneRim(ctx, { px, py, r: outerR2, color: 'rgba(74,82,86,.46)', width: 2.2 });
    } else {
      drawBeveledCurb(ctx, {
        px, py, r: outerR2, width: 2.1,
        lit: 'rgba(250,244,228,.46)', shadeCol: 'rgba(90,80,62,.48)',
      });
    }
  }
}

function drawDistrictPads(ctx: CanvasRenderingContext2D, comp: Compound) {
  const ruin = comp.ruin || 0;
  for (const d of comp.districts) {
    if (d.locAtT < 3500 && d.roadGrade === 0) continue;
    const [dx, dy] = P(d.x, d.y);
    const yr = 12 + d.radius * 26;
    drawSoftVerge(ctx, dx, dy, yr, ruin >= 0.4 ? 'rgba(62,84,56,.16)' : 'rgba(136,132,86,.20)');
    const base = d.roadGrade >= 2 ? weatherHex('#d6ccb4', ruin, '#b6bab2', 0.72) : weatherHex('#b8a57f', ruin, '#a6ac9f', 0.72);
    ctx.fillStyle = sunlitGrad(ctx, { px: dx, py: dy, r: yr, lit: shade(base, 9), dark: shade(base, -11) });
    ctx.beginPath(); ctx.ellipse(dx, dy, yr, yr * 0.5, 0, 0, Math.PI * 2); ctx.fill();
    drawBeveledCurb(ctx, {
      px: dx, py: dy, r: yr, width: 1.1,
      lit: d.roadGrade >= 2 ? 'rgba(255,250,236,.44)' : 'rgba(242,230,198,.30)',
      shadeCol: d.roadGrade >= 2 ? 'rgba(96,86,68,.36)' : 'rgba(104,90,62,.28)',
    });
  }
}

export function drawPlazaCracks(ctx: CanvasRenderingContext2D, comp: Compound, plazaR: number) {
  const ruin = comp.ruin || 0;
  if (ruin < 0.25) return;
  const [px, py] = P(comp.cx, comp.cy);
  const rnd = prng(strSeed(comp.f.factory + ':cracks'));
  const crackStyle = `rgba(54,60,64,${(0.28 + ruin * 0.34).toFixed(2)})`;
  ctx.save();
  ctx.strokeStyle = crackStyle;
  ctx.lineWidth = 1.25;
  ctx.lineCap = 'round';
  const count = Math.round(4 + ruin * 9);
  for (let i = 0; i < count; i++) {
    const ang = rnd() * Math.PI * 2;
    const r0 = plazaR * (0.18 + rnd() * 0.32);
    const r1 = plazaR * (0.55 + rnd() * 0.42);
    const midA = ang + (rnd() - 0.5) * 0.32;
    const rm = (r0 + r1) * 0.5;
    const xm = px + Math.cos(midA) * rm;
    const ym = py + Math.sin(midA) * rm * 0.5;
    ctx.beginPath();
    ctx.moveTo(px + Math.cos(ang) * r0, py + Math.sin(ang) * r0 * 0.5);
    ctx.lineTo(xm, ym);
    ctx.lineTo(px + Math.cos(ang + (rnd() - 0.5) * 0.2) * r1, py + Math.sin(ang) * r1 * 0.5);
    ctx.stroke();
    if (ruin >= 0.45 && i % 2 === 0) {
      ctx.strokeStyle = '#3d703b';
      ctx.beginPath();
      ctx.moveTo(xm - 2, ym + 1); ctx.lineTo(xm - 4, ym - 4);
      ctx.moveTo(xm, ym + 1); ctx.lineTo(xm + 1, ym - 5);
      ctx.moveTo(xm + 2, ym + 1); ctx.lineTo(xm + 5, ym - 3);
      ctx.stroke();
      ctx.strokeStyle = crackStyle;
    }
  }
  ctx.restore();
}

export function drawCompoundPads(ctx: CanvasRenderingContext2D, comp: Compound) {
  const { cx, cy, maturity, snap } = comp;
  const [px, py] = P(cx, cy);
  if (!snap.founded) {
    ctx.fillStyle = 'rgba(196,178,136,.32)'; ctx.beginPath(); ctx.ellipse(px, py, 36, 18, 0, 0, 7); ctx.fill();
    return;
  }
  const plazaR = townPlazaPx(maturity, !isRepo(comp.f));
  ctx.save();
  drawPlazaRings(ctx, comp, px, py, plazaR);
  drawWallCourtyardGround(ctx, comp, px, py);
  drawDistrictPads(ctx, comp);
  for (const s of comp.sites) {
    const [sx, sy] = P(s.x, s.y);
    ctx.fillStyle = 'rgba(176,144,98,.64)'; ctx.beginPath(); ctx.ellipse(sx, sy, 34, 17, 0, 0, 7); ctx.fill();
    ctx.strokeStyle = 'rgba(128,96,52,.45)'; ctx.lineWidth = 1.2; ctx.setLineDash([4, 3]); ctx.stroke(); ctx.setLineDash([]);
  }
  ctx.restore();
  drawPlazaCracks(ctx, comp, plazaR);
}
