/** Hover trace: rings, unit halos, parallel-stage pips and sightlines from a courtyard unit up to its stations. */
import { P } from '../../iso-primitives';
import { radialGlow } from '../../lighting/index';
import type { ProfileFactory } from './model';
import type { PlaqueStyle } from './plaque';
import { unitSize, type PipState, type RunUnit } from './units';
import { GANTRY_Z, YARD_Z } from './zoom';

type Canvas = CanvasRenderingContext2D;

export function drawStationRing(ctx: Canvas, size: number, style: PlaqueStyle, selected: boolean) {
  const rx = 14.5 * size, ry = 7.6 * size;
  radialGlow(ctx, { x: 0, y: 0, rx: rx * 1.4, ry: ry * 1.4, color: style.activeBorder, alpha: selected ? .32 : .2 });
  ctx.save();
  ctx.strokeStyle = style.activeBorder;
  ctx.lineWidth = (selected ? 1.8 : 1.3) * Math.max(.75, size);
  if (!selected) ctx.setLineDash([3.5 * size, 2.5 * size]);
  ctx.beginPath();
  ctx.ellipse(0, 0, rx, ry, 0, 0, Math.PI * 2);
  ctx.stroke();
  ctx.restore();
}

/** A soft ring under a traced unit, at full unit size. */
export function drawUnitHalo(ctx: Canvas, style: PlaqueStyle) {
  radialGlow(ctx, { x: 0, y: 0, rx: 16, ry: 8.5, color: style.activeBorder, alpha: .3 });
  ctx.save();
  ctx.strokeStyle = style.activeBorder;
  ctx.lineWidth = 1.3;
  ctx.beginPath();
  ctx.ellipse(0, 0, 12.5, 6.4, 0, 0, Math.PI * 2);
  ctx.stroke();
  ctx.restore();
}

function pipColor(state: PipState, style: PlaqueStyle) {
  if (state === 'rejected') return style.warnInk;
  if (state === 'accepted') return style.roleColors.verifier;
  return state === 'active' ? style.activeBorder : style.border;
}

/** One segment per station in a parallel stage, so a shared unit still shows each reviewer. */
export function drawPips(ctx: Canvas, unit: RunUnit, style: PlaqueStyle) {
  const gap = 4.5, x0 = -(unit.pips.length - 1) * gap / 2;
  ctx.save();
  ctx.strokeStyle = 'rgba(20,24,28,.55)';
  ctx.lineWidth = .5;
  unit.pips.forEach((state, i) => {
    ctx.fillStyle = pipColor(state, style);
    ctx.beginPath();
    const height = state === 'idle' ? 1 : 2;
    ctx.rect(x0 + i * gap - 1.8, -14.5 - height / 2, 3.6, height);
    ctx.fill();
    ctx.stroke();
  });
  ctx.restore();
}

/** Thin dashed sightlines from the traced unit to each station it occupies. */
export function drawSightlines(ctx: Canvas, item: ProfileFactory, unit: RunUnit, style: PlaqueStyle) {
  const [ux, uy] = P(unit.x, unit.y, YARD_Z + 15 * unitSize(item));
  const colour = unit.status === 'repairing' ? style.warnBorder : style.activeBorder;
  ctx.save();
  ctx.strokeStyle = colour;
  ctx.fillStyle = colour;
  ctx.lineWidth = 1.2;
  ctx.setLineDash([3, 2.5]);
  for (const node of item.stations) {
    if (!unit.nodes.includes(node.name)) continue;
    const [sx, sy] = P(node.x, node.y, GANTRY_Z + 3);
    ctx.beginPath();
    ctx.moveTo(ux, uy);
    ctx.lineTo(sx, sy);
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(sx, sy, 1.8, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.restore();
}
