/** Skin hooks only paint. Shared map registration owns hit geometry. */
import type { SkinGeometry } from '../../skin-geometry';
import type { CollisionMarker } from './model';
import { toScreen } from '../../iso-primitives';

type Geometry = Pick<SkinGeometry, '_env' | 'ctx' | 'cam'>;
function stroke(ctx: CanvasRenderingContext2D, points: number[][]) {
  ctx.beginPath(); points.forEach(([x, y], i) => i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)); ctx.stroke();
}
function begin(g: Geometry, item: CollisionMarker) {
  const [x, y] = toScreen(g.cam, item.x, item.y, item.z);
  g.ctx.save(); g.ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0); g.ctx.translate(x, y);
  g.ctx.strokeStyle = item.collision.severity === 'file' && item.collision.scope !== 'crossWorktree' ? '#ec7047' : '#d6a042';
  g.ctx.lineWidth = 1.8; g.ctx.lineJoin = 'round';
  return g.ctx;
}
function links(g: Geometry, item: CollisionMarker, time: number, jagged: boolean) {
  const ctx = g.ctx;
  const anchor = toScreen(g.cam, item.x, item.y, item.z);
  ctx.save(); ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0); ctx.lineWidth = 1.3;
  ctx.strokeStyle = jagged ? '#ed8c40' : '#d9a155';
  ctx.globalAlpha = 0.65;
  item.units.forEach((unit, i) => {
    const target = toScreen(g.cam, unit.x, unit.y, 10);
    const mid = [(anchor[0] + target[0]) / 2 + (jagged ? Math.sin(time * 8 + i) * 7 : 0), (anchor[1] + target[1]) / 2];
    stroke(ctx, [anchor, mid, target]);
    ctx.fillStyle = '#ffd581';
    const p = g._env.reducedMotion ? 0.5 : (time * 0.7 + i * 0.31) % 1;
    ctx.fillRect(anchor[0] + (target[0] - anchor[0]) * p - 1.5, anchor[1] + (target[1] - anchor[1]) * p - 1.5, 3, 3);
  });
  ctx.restore();
}
function footprint(g: Geometry, item: CollisionMarker, style: string, time: number) {
  const ctx = g.ctx;
  const [x, y] = toScreen(g.cam, item.x, item.y, 12);
  const w = Math.max(30, 48 * g.cam.scale), h = Math.max(15, 25 * g.cam.scale);
  ctx.save(); ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0); ctx.translate(x, y);
  ctx.strokeStyle = style === 'aoe' ? '#dda552' : '#ef7258'; ctx.lineWidth = 1.5;
  ctx.globalAlpha = 0.65;
  if (style === 'aoe') {
    ctx.beginPath(); ctx.ellipse(0, 0, w, h, 0, 0, Math.PI * 2); ctx.stroke();
    ctx.fillStyle = '#edbd6f';
    for (let i = 0; i < 6; i++) {
      const a = i * Math.PI / 3 + time * 0.3;
      ctx.beginPath(); ctx.arc(Math.cos(a) * w, Math.sin(a) * h, 2.5, 0, Math.PI * 2); ctx.fill();
    }
  } else {
    for (const sx of [-1, 1]) for (const sy of [-1, 1])
      stroke(ctx, [[sx * (w - 10), sy * h], [sx * w, sy * h], [sx * w, sy * (h - 8)]]);
  }
  ctx.restore();
}
export function drawAoeClash(g: Geometry, item: CollisionMarker, t: number) {
  const time = g._env.reducedMotion ? 0 : t;
  footprint(g, item, 'aoe', time);
  links(g, item, time, false);
  const ctx = begin(g, item);
  ctx.fillStyle = 'rgba(104,58,22,.82)';
  ctx.beginPath(); ctx.arc(0, 0, 15, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
  ctx.strokeStyle = '#ffe1a3'; ctx.lineWidth = 3;
  stroke(ctx, [[-8, 9], [7, -8]]); stroke(ctx, [[8, 9], [-7, -8]]);
  ctx.lineWidth = 5; stroke(ctx, [[3, -11], [11, -5]]); stroke(ctx, [[-11, -5], [-3, -11]]);
  ctx.strokeStyle = '#e2a34b'; ctx.lineWidth = 1.5; ctx.globalAlpha = 0.65;
  ctx.beginPath(); ctx.ellipse(0, 20, 26 + Math.sin(time * 2) * 2, 8, 0, 0, Math.PI * 2); ctx.stroke();
  ctx.restore();
}
export function drawStarcraftClash(g: Geometry, item: CollisionMarker, t: number) {
  const time = g._env.reducedMotion ? 0 : t;
  footprint(g, item, 'starcraft', time);
  links(g, item, time, true);
  const ctx = begin(g, item);
  ctx.fillStyle = 'rgba(49,14,21,.88)'; ctx.fillRect(-17, -17, 34, 34);
  for (const sx of [-1, 1]) for (const sy of [-1, 1]) stroke(ctx, [[sx * 9, sy * 21], [sx * 21, sy * 21], [sx * 21, sy * 9]]);
  ctx.strokeStyle = '#ffbd5e';
  stroke(ctx, [[-10, -3], [-3, -10], [1, 6], [6, -5], [11, 3]]);
  ctx.restore();
}
export function drawBlueprintClash(g: Geometry, item: CollisionMarker, _t: number) {
  links(g, item, 0, false);
  const ctx = begin(g, item);
  ctx.strokeStyle = item.collision.scope === 'crossWorktree' ? '#d6a042' : '#ff727c'; ctx.fillStyle = 'rgba(81,19,40,.9)'; ctx.fillRect(-17, -14, 34, 28);
  ctx.strokeRect(-17, -14, 34, 28);
  ctx.save(); ctx.beginPath(); ctx.rect(-17, -14, 34, 28); ctx.clip(); ctx.lineWidth = 1;
  for (let x = -40; x < 36; x += 7) stroke(ctx, [[x, 14], [x + 28, -14]]);
  ctx.restore();
  stroke(ctx, [[18, 0], [28, -10], [42, -10]]);
  ctx.fillStyle = '#ff727c'; ctx.font = '12px "Spline Sans", sans-serif'; ctx.fillText(item.collision.scope === 'crossWorktree' ? 'Overlap' : 'Clash', 30, -15);
  ctx.restore();
}
