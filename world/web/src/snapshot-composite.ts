/** Pure PNG sizing, naming and overlays. The scene is rendered separately at this pixel density. */
import { drawCaptureLabels } from './capture-labels';
import { drawCanvasRoundedRect } from './iso-primitives';
import { boundsInView, cameraViewRect, COMPOUND_PAD, NODE_PAD } from './view-cull';
import type { AppState, PlacedLabel } from './world-types';

export function snapshotSize(w: number, h: number, devicePixelRatio: number) {
  const dpr = 2 * Math.max(1, devicePixelRatio || 1);
  const width = Math.round(w * dpr), height = Math.round(h * dpr);
  if (!Number.isFinite(width + height) || width < 1 || height < 1 || width * height > 64_000_000 || Math.max(width, height) > 16384) {
    throw new Error('This view is too large to capture. Resize the view and try again.');
  }
  return { width, height, dpr };
}

/** Name the rendered view, independent of selection, hidden repositories, or offscreen focus. */
export function snapshotScope({ world, cam }: Pick<AppState, 'world' | 'cam'>) {
  if (!world) return 'world';
  const view = cameraViewRect(cam);
  const scopes = [
    ...world.compounds.filter(c => boundsInView(view, c.bounds, COMPOUND_PAD)).map(c => c.f.factory),
    ...world.freeNodes.filter(n => boundsInView(view, n.bounds, NODE_PAD)).map(n => n.repo.name),
    ...world.metas.filter(m => m.visible && boundsInView(view, m.bounds, COMPOUND_PAD)).map(m => m.f.factory),
  ];
  return scopes.length === 1 ? scopes[0] : 'world';
}

export function snapshotName(scope: string, date: string) {
  const slug = scope.replace(/[^a-z0-9_-]+/gi, '-').replace(/^-+|-+$/g, '').slice(0, 80).toLowerCase() || 'world';
  return `zeroshot-world-${slug}-${date}.png`;
}

interface Overlay {
  width: number; height: number; dpr: number;
  labels: readonly PlacedLabel[]; tokens: Readonly<Record<string, string>>; stamp?: string;
}

/** Compose only map labels and the optional corner stamp, never UI or HTML. */
export function compositeSnapshot(ctx: CanvasRenderingContext2D, overlay: Overlay) {
  ctx.save();
  try {
    ctx.setTransform(overlay.dpr, 0, 0, overlay.dpr, 0, 0);
    drawCaptureLabels(ctx, overlay.labels, overlay.tokens);
    if (overlay.stamp) drawStamp(ctx, overlay);
  } finally { ctx.restore(); }
}

function drawStamp(ctx: CanvasRenderingContext2D, { width, height, dpr, stamp, tokens }: Overlay) {
  const w = width / dpr, h = height / dpr;
  ctx.font = '500 11px -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';
  ctx.textAlign = 'left'; ctx.textBaseline = 'middle';
  const max = Math.max(1, w - 52);
  let text = stamp!;
  while (text.length > 1 && ctx.measureText(text).width > max) text = text.slice(0, -2) + '…';
  const tw = Math.min(max, ctx.measureText(text).width);
  const x = Math.max(0, w - tw - 36), y = Math.max(0, h - 38);
  drawCanvasRoundedRect(ctx, { x, y, w: tw + 20, h: 24, r: 4 });
  ctx.fillStyle = tokens.dirBg; ctx.fill();
  ctx.fillStyle = tokens.dirInk;
  ctx.fillText(text, x + 10, y + 12, max);
}

export function isSnapshotShortcut(ev: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'shiftKey' | 'altKey'>, typing = false) {
  return !typing && (ev.metaKey || ev.ctrlKey) && ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 's';
}
