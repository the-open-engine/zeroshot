/** The default marker flag and its shared hit registration. */
import type { Marker, PlacedMarker } from './model';
import type { SkinGeometry } from '../../skin-geometry';
import type { RenderEnv } from '../../world-types';
import { toScreen } from '../../iso-primitives';

/** High-contrast symbols keep severity legible in grayscale and at overview scale. */
function severityBadge(ctx: CanvasRenderingContext2D, severity: Marker['severity'], scale: number) {
  ctx.translate(10 * scale, -23 * scale);
  ctx.fillStyle = '#fffaf0'; ctx.strokeStyle = '#292522'; ctx.lineWidth = 1.6; ctx.lineJoin = 'round';
  ctx.beginPath();
  if (severity === 'warn') {
    ctx.moveTo(0, -9); ctx.lineTo(9, 7); ctx.lineTo(-9, 7); ctx.closePath();
  } else if (severity === 'error') {
    ctx.moveTo(-4, -8); ctx.lineTo(4, -8); ctx.lineTo(8, -4); ctx.lineTo(8, 4);
    ctx.lineTo(4, 8); ctx.lineTo(-4, 8); ctx.lineTo(-8, 4); ctx.lineTo(-8, -4); ctx.closePath();
  } else ctx.arc(0, 0, 8, 0, Math.PI * 2);
  ctx.fill(); ctx.stroke();
  severityGlyph(ctx, severity);
}
function severityGlyph(ctx: CanvasRenderingContext2D, severity: Marker['severity']) {
  ctx.lineWidth = 2; ctx.lineCap = 'round'; ctx.beginPath();
  if (severity === 'ok') {
    ctx.moveTo(-4, 0); ctx.lineTo(-1, 3); ctx.lineTo(4, -3);
  } else if (severity === 'error') {
    ctx.moveTo(-3, -3); ctx.lineTo(3, 3); ctx.moveTo(3, -3); ctx.lineTo(-3, 3);
  } else {
    const warn = severity === 'warn';
    ctx.moveTo(0, warn ? -3 : 0); ctx.lineTo(0, warn ? 1 : 4);
    ctx.stroke(); ctx.beginPath(); ctx.arc(0, warn ? 4 : -4, 1, 0, Math.PI * 2);
    ctx.fillStyle = ctx.strokeStyle; ctx.fill(); return;
  }
  ctx.stroke();
}

export function drawMarker(g: Pick<SkinGeometry, '_env' | 'ctx' | 'cam'>, item: PlacedMarker, _t: number) {
  const [x, y] = toScreen(g.cam, item.x, item.y, 0), ctx = g.ctx;
  const color = { info: '#77b9df', ok: '#77b786', warn: '#e7b651', error: '#e47761' }[item.marker.severity || 'info'];
  ctx.save(); ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0); ctx.translate(x, y);
  const scale = Math.max(0.55, Math.min(1.3, g.cam.scale)); ctx.save(); ctx.scale(scale, scale);
  ctx.strokeStyle = '#3d3430'; ctx.lineWidth = 2;
  ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(0, -27); ctx.stroke();
  ctx.fillStyle = color; ctx.beginPath(); ctx.moveTo(1, -27); ctx.lineTo(19, -24); ctx.lineTo(14, -16); ctx.lineTo(1, -18); ctx.closePath(); ctx.fill(); ctx.stroke();
  ctx.restore();
  severityBadge(ctx, item.marker.severity, scale);
  ctx.restore();
}
