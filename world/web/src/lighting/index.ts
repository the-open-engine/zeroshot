/** Bounded light sprites with native vector rendering for close views. */
import { LIGHTING, shadowHull, shadowOffset, type LightingTheme, type ShadowSpec } from './geometry';

type Surface = HTMLCanvasElement | OffscreenCanvas;
interface Sprite { canvas: Surface; left: number; top: number; width: number; height: number }
const shadows = new Map<string, Sprite>();
let shadowPixels = 0;
const glows = new Map<string, Surface>();
const themes = new WeakMap<CanvasRenderingContext2D, LightingTheme>();
const groups = new WeakSet<CanvasRenderingContext2D>();

export function setLightingTheme(ctx: CanvasRenderingContext2D, id: string) {
  themes.set(ctx, id === 'orbital' || id === 'blueprint' ? id : 'world');
}

function surface(width: number, height: number): Surface | undefined {
  if (typeof OffscreenCanvas !== 'undefined') return new OffscreenCanvas(width, height);
  if (typeof document === 'undefined') return;
  const canvas = document.createElement('canvas');
  canvas.width = width; canvas.height = height;
  return canvas;
}
function remember<T>(cache: Map<string, T>, key: string, value: T, limit: number) {
  if (cache.size >= limit) cache.delete(cache.keys().next().value!);
  cache.set(key, value);
  return value;
}
function cacheShadow(key: string, sprite: Sprite) {
  const pixels = sprite.canvas.width * sprite.canvas.height;
  // 8M RGBA pixels bound retained shadow memory to 32 MiB, including unusually large custom art.
  while (shadows.size >= 256 || shadowPixels + pixels > 8 * 1024 * 1024) {
    const oldest = shadows.keys().next().value!;
    const removed = shadows.get(oldest)!;
    shadowPixels -= removed.canvas.width * removed.canvas.height;
    shadows.delete(oldest);
  }
  shadowPixels += pixels;
  shadows.set(key, sprite);
  return sprite;
}
function trace(ctx: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D, pts: number[][]) {
  ctx.beginPath();
  pts.forEach(([x, y], i) => i ? ctx.lineTo(x, y) : ctx.moveTo(x, y));
  ctx.closePath();
}

function pixelScale(t: DOMMatrix | undefined) {
  return t ? Math.max(Math.hypot(t.a, t.b), Math.hypot(t.c, t.d)) : 1;
}

/** True when a box in drawing coordinates lands wholly outside the canvas. Surfaces without a transform always draw. */
function offCanvas(ctx: CanvasRenderingContext2D, t: DOMMatrix | undefined, box: { x0: number; y0: number; x1: number; y1: number }) {
  const canvas = ctx.canvas;
  if (!t || !canvas) return false;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const x of [box.x0, box.x1]) for (const y of [box.y0, box.y1]) {
    const sx = t.a * x + t.c * y + t.e, sy = t.b * x + t.d * y + t.f;
    minX = Math.min(minX, sx); maxX = Math.max(maxX, sx);
    minY = Math.min(minY, sy); maxY = Math.max(maxY, sy);
  }
  return maxX < 0 || maxY < 0 || minX > canvas.width || minY > canvas.height;
}

const MAX_SPRITE_PX = 1024;
const MIN_SHADOW_RESOLUTION = 1 / 8;

/**
 * Sprite pixels per drawing unit. The blur's deviation is half the softness, and one sample per deviation keeps a
 * magnified penumbra smooth, so closer views reuse the same sprites instead of rasterising ever larger ones.
 */
function shadowResolution(scale: number, softness: number) {
  return Math.max(1, 2 ** Math.ceil(Math.log2(Math.min(scale, 2 / softness))));
}

function shadowSprite(spec: ShadowSpec, theme: LightingTheme, target: number) {
  // Reuse nearby dimensions across large villages and continuously changing ruin heights.
  const rx = Math.round(spec.rx * 16) / 16, ry = Math.round(spec.ry * 16) / 16;
  const height = Math.round(spec.height / 2) * 2;
  const key = `${theme}:${rx}:${ry}:${height}:${target}`;
  const cached = shadows.get(key);
  if (cached) return cached;
  const style = LIGHTING[theme], pts = shadowHull(rx, ry, height);
  const pad = style.softness * 4 + 4;
  const left = Math.floor(Math.min(...pts.map(p => p[0])) - pad);
  const top = Math.floor(Math.min(...pts.map(p => p[1])) - pad);
  const width = Math.ceil(Math.max(...pts.map(p => p[0])) + pad - left);
  const heightPx = Math.ceil(Math.max(...pts.map(p => p[1])) + pad - top);
  // Wide footprints such as town walls get a coarser sprite rather than a live blur over the whole screen.
  let resolution = target;
  while (resolution > MIN_SHADOW_RESOLUTION && Math.max(width, heightPx) * resolution > MAX_SPRITE_PX) resolution /= 2;
  if (Math.max(width, heightPx) * resolution > MAX_SPRITE_PX) return;
  const canvas = surface(Math.ceil(width * resolution), Math.ceil(heightPx * resolution));
  if (!canvas) return;
  const ctx = canvas.getContext('2d') as CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;
  ctx.scale(resolution, resolution); ctx.translate(-left, -top);
  ctx.fillStyle = style.color; ctx.globalAlpha = style.alpha;
  ctx.shadowColor = style.color; ctx.shadowBlur = style.softness * resolution;
  // Paint only the blurred silhouette. An opaque source at the same location would leave
  // a hard raster edge inside the penumbra when the village camera magnifies the sprite.
  const shift = width + pad * 2;
  ctx.shadowOffsetX = shift * resolution;
  ctx.translate(-shift, 0);
  trace(ctx, pts); ctx.fill();
  return cacheShadow(key, { canvas, left, top, width, height: heightPx });
}

export interface GlowSpec { x: number; y: number; rx: number; ry: number; color: string; alpha?: number }
/** Screen-space ellipse with smooth falloff. Existing opacity and transforms are preserved. */
export function radialGlow(ctx: CanvasRenderingContext2D, spec: GlowSpec) {
  const { x, y, rx, ry, color, alpha = 0.25 } = spec;
  if (rx <= 0 || ry <= 0 || alpha <= 0) return;
  const t = ctx.getTransform?.();
  if (offCanvas(ctx, t, { x0: x - rx, y0: y - ry, x1: x + rx, y1: y + ry })) return;
  if (2 * Math.max(rx, ry) * pixelScale(t) > 128) {
    ctx.save();
    ctx.translate(x, y);
    ctx.scale(rx, ry);
    const gradient = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    gradient.addColorStop(0, color);
    gradient.addColorStop(0.25, `color-mix(in srgb, ${color} 72%, transparent)`);
    gradient.addColorStop(0.6, `color-mix(in srgb, ${color} 22%, transparent)`);
    gradient.addColorStop(1, 'transparent');
    ctx.fillStyle = gradient;
    ctx.globalAlpha *= alpha;
    ctx.fillRect(-1, -1, 2, 2);
    ctx.restore();
    return;
  }
  let sprite = glows.get(color);
  if (!sprite) {
    const canvas = surface(128, 128);
    if (!canvas) return;
    const gc = canvas.getContext('2d') as CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;
    // Tint an alpha mask so arbitrary CSS colors (including rgba) retain their own alpha.
    const gradient = gc.createRadialGradient(64, 64, 0, 64, 64, 64);
    gradient.addColorStop(0, '#fff'); gradient.addColorStop(0.25, 'rgba(255,255,255,.72)');
    gradient.addColorStop(0.6, 'rgba(255,255,255,.22)'); gradient.addColorStop(1, 'rgba(255,255,255,0)');
    gc.fillStyle = gradient; gc.fillRect(0, 0, 128, 128);
    gc.globalCompositeOperation = 'source-in'; gc.fillStyle = color; gc.fillRect(0, 0, 128, 128);
    sprite = remember(glows, color, canvas, 64);
  }
  ctx.save(); ctx.globalAlpha *= alpha;
  ctx.drawImage(sprite, x - rx, y - ry, rx * 2, ry * 2); ctx.restore();
}

export function groundShadow(ctx: CanvasRenderingContext2D, spec: ShadowSpec) {
  if (groups.has(ctx) || spec.height <= 0) return;
  const theme = themes.get(ctx) || 'world', style = LIGHTING[theme];
  const x = (spec.x - spec.y) * 32, y = (spec.x + spec.y) * 16 - (spec.groundZ || 0);
  const t = ctx.getTransform?.();
  // A village lists every building, and most fall outside a close view. Skipping them also keeps their sprites out of the cache.
  const [dx, dy] = shadowOffset(spec.height), span = spec.rx + spec.ry, pad = style.softness * 4 + 4;
  const reachX = Math.max(span * 32 + Math.abs(dx) + pad, span * 36 + 3);
  const reachY = Math.max(span * 16 + Math.abs(dy) + pad, span * 18 + 2);
  if (offCanvas(ctx, t, { x0: x - reachX, y0: y - reachY, x1: x + reachX, y1: y + reachY })) return;
  const scale = pixelScale(t);
  const sprite = shadowSprite(spec, theme, shadowResolution(scale, style.softness));
  if (sprite) ctx.drawImage(sprite.canvas, x + sprite.left, y + sprite.top, sprite.width, sprite.height);
  else if (ctx.canvas && typeof document !== 'undefined') {
    ctx.save();
    ctx.translate(x, y);
    ctx.filter = `blur(${style.softness * scale}px)`;
    ctx.fillStyle = style.color;
    ctx.globalAlpha *= style.alpha;
    trace(ctx, shadowHull(spec.rx, spec.ry, spec.height));
    ctx.fill();
    ctx.restore();
  }
  radialGlow(ctx, { x, y, rx: (spec.rx + spec.ry) * 36 + 3, ry: (spec.rx + spec.ry) * 18 + 2, color: style.color, alpha: style.contact });
}

/** A composite structure casts once at full height, before any of its elevated tiers. */
export function withGroundShadow<T>(ctx: CanvasRenderingContext2D, spec: ShadowSpec, draw: () => T): T {
  if (groups.has(ctx)) return draw();
  groundShadow(ctx, spec);
  groups.add(ctx);
  try { return draw(); } finally { groups.delete(ctx); }
}

/** Grounded primitives cast by default. Raised trim must never paint a shadow over lower faces. */
export function primitiveShadow(ctx: CanvasRenderingContext2D, spec: { x: number; y: number; z?: number; rx: number; ry: number; shadow?: number | false }, height: number) {
  if ((spec.z || 0) !== 0 || spec.shadow === false) return;
  groundShadow(ctx, { ...spec, height: spec.shadow ?? height });
}
