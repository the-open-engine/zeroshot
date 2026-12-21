import { layerSelectionId, layerHitPriority } from './layers/runtime';
/** Segregated hit-target registry with canonical identity (ISP + hover-diff bug fix). */
import type { HitRegistry, Selection } from './world-types.js';
import { distPtSeg } from './math.js';

const ID_BUILDERS: Record<string, (h: Selection) => string> = {
  factory: h => `factory:${h.townId}`,
  site: h => `site:${h.townId}:${h.k}`,
  worker: h => `worker:${h.townId}:${h.k}:${h.j}`,
  folder: h => `folder:${h.townId}:${h.quarter?.path || h.wardPath || h.folder?.name || ''}`,
  ward: h => `ward:${h.townId}:${h.wardPath || h.quarter?.path || h.wardId || ''}`,
  file: h => `file:${h.townId}:${h.filePath || ''}`,
  wait: h => `wait:${h.townId}:${h.n}`,
  done: h => `done:${h.townId}:${h.n}`,
  epic: h => `epic:${h.townId}:${h.epic?.id || h.epic?.number || ''}`,
  queue: h => `queue:${h.townId}`,
  category: h => `category:${h.townId}:${h.category || ''}`,
  operation: h => `operation:${h.townId}:${h.name || ''}`,
  expedition: h => h.step ? `expedition-step:${JSON.stringify([h.exp?.run, h.step])}` : `expedition:${h.exp?.run || ''}`,
  external: h => `external:${h.agentId || ''}`,
  road: h => `road:${h.roadId || ''}`,
};

export function hitId(hit: Selection | null) {
  if (!hit) return '';
  if (hit.id) return hit.id;
  const layerId = layerSelectionId(hit);
  if (layerId) return layerId;
  const fn = ID_BUILDERS[hit.kind];
  return fn ? fn(hit) : `${hit.kind}:${hit.townId ?? ''}`;
}

export function hitChanged(prev: Selection | null, next: Selection | null) {
  return hitId(prev) !== hitId(next);
}

export function createHitRegistry(): HitRegistry {
  const points: HitRegistry['points'] = [];
  const roads: HitRegistry['roads'] = [];
  return {
    points,
    roads,
    clear() {
      points.length = 0;
      roads.length = 0;
    },
    addPoint(hit) {
      points.push({ ...hit, id: hitId(hit) });
    },
    addRoad(hit) {
      roads.push({ ...hit, id: hitId(hit) });
    },
  };
}

function hitPriority(h: HitRegistry['points'][number]) {
  if (h.kind === 'worker' || h.kind === 'external') return 4;
  const layerPriority = layerHitPriority(h);
  if (layerPriority) return layerPriority;
  if (h.kind === 'file') return 2;
  if (h.kind === 'ward') return 1 + Math.min(0.9, (h.quarter?.depth ?? 0) * 0.05);
  return 0;
}

interface ScreenCamLike { x: number; y: number; scale: number }
type HitPoint = HitRegistry['points'][number];

function minPointRadius(kind: string, scale: number) {
  if (scale >= 0.55) return 12;
  const t = Math.max(0, Math.min(1, (scale - 0.1) / 0.45));
  const floor = kind === 'worker' || kind === 'external' ? 5.5 : 8;
  return floor + t * (12 - floor);
}

function worldRectPad(h: HitPoint, scale: number) {
  const r = h.worldRect!;
  if (h.kind === 'file') return Math.max(0.004, Math.min(r.x1 - r.x0, r.y1 - r.y0) * 0.14);
  if (r.topZ != null && r.topZ > (r.z || 0)) return Math.min(0.14, Math.max(0.08, 4 / (32 * scale)));
  return 0;
}

/** Exact isometric prism hit test over [x0..x1] × [y0..y1] × [z..topZ] (collapses to a flat z-plane when topZ is absent). */
function hitsWorldRect(h: HitPoint, sx: number, sy: number, cam: ScreenCamLike) {
  const r = h.worldRect!;
  const s = Math.max(0.05, cam.scale);
  const z0 = r.z || 0;
  const z1 = r.topZ != null && r.topZ > z0 ? r.topZ : z0;
  const pad = worldRectPad(h, s);
  const u = (sx - cam.x) / (32 * s);
  const vMin = (sy - cam.y + z0 * s) / (16 * s);
  const vMax = (sy - cam.y + z1 * s) / (16 * s);
  const lo = Math.max(vMin, 2 * (r.x0 - pad) - u, 2 * (r.y0 - pad) + u);
  const hi = Math.min(vMax, 2 * (r.x1 + pad) - u, 2 * (r.y1 + pad) + u);
  return lo <= hi;
}

function hitDistance(h: HitPoint, sx: number, sy: number, cam: ScreenCamLike | null, camScale: number) {
  if (h.worldRect && cam) {
    return hitsWorldRect(h, sx, sy, cam) ? Math.hypot(sx - h.x, sy - h.y) : Infinity;
  }
  const d = Math.hypot(sx - h.x, sy - h.y);
  return d <= Math.max(minPointRadius(h.kind, camScale), h.r) ? d : Infinity;
}

function prismDepth(h: HitPoint | null) {
  const r = h?.worldRect;
  if (!r || r.topZ == null || r.topZ <= (r.z || 0)) return null;
  return (r.x0 + r.x1 + r.y0 + r.y1) * 0.5;
}

function isBetterHit(h: HitPoint, prio: number, d: number, best: { hit: HitPoint; prio: number; d: number } | null) {
  if (!best || prio !== best.prio) return !best || prio > best.prio;
  const hDepth = prismDepth(h);
  const bDepth = prismDepth(best.hit);
  if (hDepth != null && bDepth != null && Math.abs(hDepth - bDepth) > 1e-4) return hDepth > bDepth;
  return d < best.d;
}

function closestPointHit(points: HitRegistry['points'], sx: number, sy: number, cam: ScreenCamLike | null, camScale: number) {
  let best: { hit: HitPoint; prio: number; d: number } | null = null;
  for (const h of points) {
    const d = hitDistance(h, sx, sy, cam, camScale);
    if (!Number.isFinite(d)) continue;
    const prio = hitPriority(h);
    if (isBetterHit(h, prio, d, best)) best = { hit: h, prio, d };
  }
  return best?.hit ?? null;
}

export function hitAt(registry: HitRegistry, sx: number, sy: number, camOrScale: number | ScreenCamLike = 1) {
  const cam = typeof camOrScale === 'number' ? null : camOrScale;
  const camScale = typeof camOrScale === 'number' ? camOrScale : camOrScale.scale;
  const ptHit = closestPointHit(registry.points, sx, sy, cam, camScale);
  if (ptHit) return ptHit;
  let bestR = null;
  let bestRD = Math.max(8, 7.5 * camScale);
  for (const rh of registry.roads) {
    const pts = rh.pts;
    for (let i = 0; i < pts.length - 1; i++) {
      const seg = [pts[i][0], pts[i][1], pts[i + 1][0], pts[i + 1][1]];
      const d = distPtSeg(sx, sy, seg);
      if (d < bestRD) { bestRD = d; bestR = rh; }
    }
  }
  return bestR;
}
