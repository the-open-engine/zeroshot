/** Orbital and Blueprint skin-native renderers for timestamped map markers. */
import { toScreen } from '../../iso-primitives';
import { radialGlow } from '../../lighting/index';
import type { SkinGeometry } from '../../skin-geometry';
import type { Marker, PlacedMarker } from './model';

type Severity = NonNullable<Marker['severity']>;
type SeverityPalette = Record<Severity, string>;

function drawGlyph(ctx: CanvasRenderingContext2D, severity: Marker['severity'], color: string) {
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = 1.8;
  ctx.lineCap = 'round';
  ctx.beginPath();
  if (severity === 'ok') {
    ctx.moveTo(-3.5, 0); ctx.lineTo(-1, 2.8); ctx.lineTo(3.8, -2.8);
    ctx.stroke();
  } else if (severity === 'error') {
    ctx.moveTo(-2.8, -2.8); ctx.lineTo(2.8, 2.8); ctx.moveTo(2.8, -2.8); ctx.lineTo(-2.8, 2.8);
    ctx.stroke();
  } else {
    const warn = severity === 'warn';
    ctx.moveTo(0, warn ? -2.8 : 0); ctx.lineTo(0, warn ? 1 : 3.5);
    ctx.stroke();
    ctx.beginPath(); ctx.arc(0, warn ? 3.5 : -3.5, 1, 0, Math.PI * 2); ctx.fill();
  }
}

function withMarkerTransform(
  g: SkinGeometry,
  item: PlacedMarker,
  palette: SeverityPalette,
  draw: (ctx: CanvasRenderingContext2D, color: string) => void,
) {
  const [x, y] = toScreen(g.cam, item.x, item.y, 0);
  const ctx = g.ctx;
  const col = palette[item.marker.severity || 'info'];
  const scale = Math.max(.55, Math.min(1.3, g.cam.scale));
  ctx.save();
  ctx.setTransform(g.cam.dpr, 0, 0, g.cam.dpr, 0, 0);
  ctx.translate(x, y);
  ctx.scale(scale, scale);
  draw(ctx, col);
  drawGlyph(ctx, item.marker.severity, col);
  ctx.restore();
}

const ORBITAL_SEV: SeverityPalette = { info: '#38d9f5', ok: '#38e089', warn: '#f5b638', error: '#f25c54' };
const BLUEPRINT_SEV: SeverityPalette = { info: '#56ccff', ok: '#4ae89a', warn: '#ffc44a', error: '#ff6868' };

export function drawOrbitalMarker(g: SkinGeometry, item: PlacedMarker, t: number) {
  const pulse = g.still.matches ? 1 : .82 + .18 * Math.sin(t * 4);
  withMarkerTransform(g, item, ORBITAL_SEV, (ctx, col) => {
    radialGlow(ctx, { x: 0, y: 0, rx: 12 * pulse, ry: 6 * pulse, color: col, alpha: .34 });
    ctx.strokeStyle = col; ctx.lineWidth = 1.4;
    ctx.beginPath(); ctx.ellipse(0, 0, 8, 4, 0, 0, Math.PI * 2); ctx.stroke();
    ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(0, -24); ctx.stroke();
    ctx.translate(10, -23);
    ctx.fillStyle = 'rgba(10,17,29,.92)'; ctx.strokeStyle = col; ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.moveTo(0, -9); ctx.lineTo(9, 0); ctx.lineTo(0, 9); ctx.lineTo(-9, 0); ctx.closePath();
    ctx.fill(); ctx.stroke();
  });
}

export function drawBlueprintMarker(g: SkinGeometry, item: PlacedMarker) {
  withMarkerTransform(g, item, BLUEPRINT_SEV, (ctx, col) => {
    ctx.strokeStyle = col; ctx.lineWidth = 1.25;
    ctx.beginPath();
    ctx.moveTo(-4, 0); ctx.lineTo(4, 0);
    ctx.moveTo(0, -2); ctx.lineTo(0, -26);
    ctx.lineTo(10, -26);
    ctx.stroke();
    ctx.translate(10, -23);
    ctx.fillStyle = 'rgba(7,20,39,.94)'; ctx.strokeStyle = col; ctx.lineWidth = 1.3;
    ctx.fillRect(-8, -8, 16, 16);
    ctx.strokeRect(-8, -8, 16, 16);
  });
}
