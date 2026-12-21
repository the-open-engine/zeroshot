/** Isometric ground-plane road geometry with WeakMap-cached Path2D builders for fast animation frames. */
export interface RoadSample {
  x: number;
  y: number;
  tx: number;
  ty: number;
  nx: number;
  ny: number;
  index: number;
  dist: number;
}

interface RoadCache {
  pts: number[][];
  paths: Map<string, Path2D>;
}

const roadCache = new WeakMap<number[][], RoadCache>();
const flatToCache = new WeakMap<number[][], RoadCache>();

export function withIsoGround(ctx: CanvasRenderingContext2D, draw: () => void) {
  ctx.save();
  ctx.transform(32, 16, -32, 16, 0, 0);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  try { draw(); } finally { ctx.restore(); }
}

function pushPoint(out: number[][], x: number, y: number) {
  const prev = out[out.length - 1];
  if (Math.hypot(x - prev[0], y - prev[1]) > 1e-3) out.push([x, y]);
}

function appendCornerArc(
  out: number[][],
  a: number[],
  b: number[],
  c: number[],
  maxBend: number,
) {
  const d1 = Math.hypot(b[0] - a[0], b[1] - a[1]);
  const d2 = Math.hypot(c[0] - b[0], c[1] - b[1]);
  if (d1 < 1e-4 || d2 < 1e-4) return;
  const u1x = (b[0] - a[0]) / d1, u1y = (b[1] - a[1]) / d1;
  const u2x = (c[0] - b[0]) / d2, u2y = (c[1] - b[1]) / d2;
  // Already-smooth gentle curves need no extra micro-segments.
  if (u1x * u2x + u1y * u2y > 0.996) { pushPoint(out, b[0], b[1]); return; }
  const r1 = Math.min(maxBend, d1 * 0.44), r2 = Math.min(maxBend, d2 * 0.44);
  const p0x = b[0] - u1x * r1, p0y = b[1] - u1y * r1;
  const p2x = b[0] + u2x * r2, p2y = b[1] + u2y * r2;
  for (let k = 0; k <= 7; k++) {
    const u = k / 7, inv = 1 - u;
    pushPoint(out, inv * inv * p0x + 2 * inv * u * b[0] + u * u * p2x, inv * inv * p0y + 2 * inv * u * b[1] + u * u * p2y);
  }
}

/** Expand sharp interior corners into smooth arcs so strokes, offsets, and paver seams share exact geometry. */
export function flattenMapPath(pts: number[][], maxBend = 0.82): number[][] {
  if (pts.length <= 2) return pts;
  const out: number[][] = [pts[0]];
  for (let i = 1; i < pts.length - 1; i++) appendCornerArc(out, pts[i - 1], pts[i], pts[i + 1], maxBend);
  const end = pts[pts.length - 1];
  pushPoint(out, end[0], end[1]);
  return out;
}

function getCache(raw: number[][], maxBend = 0.82): RoadCache {
  let entry = flatToCache.get(raw) ?? roadCache.get(raw);
  if (!entry) {
    const pts = flattenMapPath(raw, maxBend);
    entry = { pts, paths: new Map() };
    roadCache.set(raw, entry);
    flatToCache.set(pts, entry);
  }
  return entry;
}

/** Trace a map polyline into a Canvas2D context or Path2D without closing. */
function addPolyline(target: CanvasPath, line: number[][]) {
  if (line.length < 2) return;
  target.moveTo(line[0][0], line[0][1]);
  for (let i = 1; i < line.length; i++) target.lineTo(line[i][0], line[i][1]);
}

export function traceMapPath(ctx: CanvasRenderingContext2D, pts: number[][], smooth = false) {
  const line = smooth ? flattenMapPath(pts) : pts;
  if (line.length < 2) return;
  ctx.beginPath();
  addPolyline(ctx, line);
}

function segNormal(a: number[], b: number[]) {
  const dx = b[0] - a[0], dy = b[1] - a[1];
  const len = Math.hypot(dx, dy) || 1;
  return [-dy / len, dx / len];
}

function vertexOffset(pts: number[][], i: number, offset: number): [number, number] {
  const last = pts.length - 1;
  const n1 = i > 0 ? segNormal(pts[i - 1], pts[i]) : null;
  const n2 = i < last ? segNormal(pts[i], pts[i + 1]) : null;
  const ref = n1 ?? n2 ?? [0, 1];
  const bx = n1 && n2 ? n1[0] + n2[0] : ref[0];
  const by = n1 && n2 ? n1[1] + n2[1] : ref[1];
  const len = Math.hypot(bx, by) || 1;
  const nx = bx / len, ny = by / len;
  const dot = Math.max(0.55, nx * ref[0] + ny * ref[1]);
  const scale = offset * Math.min(1.45, 1 / dot);
  return [pts[i][0] + nx * scale, pts[i][1] + ny * scale];
}

/** Parallel polyline in map space with miter clamping so curbs and wheel ruts stay clean on bends. */
export function offsetPolyline(pts: number[][], offset: number) {
  if (pts.length < 2 || Math.abs(offset) < 1e-5) return pts;
  const out: number[][] = [];
  for (let i = 0; i < pts.length; i++) out.push(vertexOffset(pts, i, offset));
  return out;
}

/** Build and cache a Path2D for a road geometry key; returns null when Path2D is unavailable (stub tests). */
export function cachedRoadPath(pts: number[][], key: string, build: (path: CanvasPath) => void): Path2D | null {
  if (typeof Path2D === 'undefined') return null;
  const entry = getCache(pts);
  let path = entry.paths.get(key);
  if (!path) {
    path = new Path2D();
    build(path);
    entry.paths.set(key, path);
  }
  return path;
}

export function strokeCachedPath(
  ctx: CanvasRenderingContext2D,
  pts: number[][],
  key: string,
  spec: { width: number; color: string; cap?: CanvasLineCap; dash?: number[] },
  build: (path: CanvasPath) => void,
) {
  ctx.strokeStyle = spec.color;
  ctx.lineWidth = spec.width;
  ctx.lineCap = spec.cap ?? 'round';
  ctx.setLineDash(spec.dash ?? []);
  const cached = cachedRoadPath(pts, key, build);
  if (cached) {
    ctx.stroke(cached);
  } else {
    ctx.beginPath();
    build(ctx);
    ctx.stroke();
  }
  if (spec.dash?.length) ctx.setLineDash([]);
}

export function fillCachedPath(
  ctx: CanvasRenderingContext2D,
  pts: number[][],
  key: string,
  color: string,
  build: (path: CanvasPath) => void,
) {
  ctx.fillStyle = color;
  const cached = cachedRoadPath(pts, key, build);
  if (cached) {
    ctx.fill(cached);
  } else {
    ctx.beginPath();
    build(ctx);
    ctx.fill();
  }
}

export function strokeMapBand(
  ctx: CanvasRenderingContext2D,
  pts: number[][],
  spec: { width: number; color: string; cap?: CanvasLineCap; dash?: number[]; offset?: number; offsets?: number[] },
) {
  if (pts.length < 2) return;
  const offs = spec.offsets ?? (spec.offset ? [spec.offset] : [0]);
  const key = 'band:' + offs.join(',');
  strokeCachedPath(ctx, pts, key, spec, path => {
    for (const off of offs) addPolyline(path, off ? offsetPolyline(pts, off) : pts);
  });
}

/** Sample a polyline at uniform arc-length intervals in map units. */
export function sampleRoadPoints(pts: number[][], spacing: number, margin = 0.25): RoadSample[] {
  const samples: RoadSample[] = [];
  if (pts.length < 2 || spacing <= 0) return samples;
  const lens: number[] = [];
  let total = 0;
  for (let i = 1; i < pts.length; i++) {
    const seg = Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
    lens.push(seg);
    total += seg;
  }
  if (total <= margin * 2) return samples;
  let segIdx = 0;
  let segStart = 0;
  let index = 0;
  for (let dist = margin; dist <= total - margin; dist += spacing) {
    while (segIdx < lens.length - 1 && segStart + lens[segIdx] < dist) {
      segStart += lens[segIdx];
      segIdx++;
    }
    const segLen = lens[segIdx];
    if (segLen < 1e-4) continue;
    const u = (dist - segStart) / segLen;
    const a = pts[segIdx], b = pts[segIdx + 1];
    const tx = (b[0] - a[0]) / segLen, ty = (b[1] - a[1]) / segLen;
    samples.push({ x: a[0] + tx * segLen * u, y: a[1] + ty * segLen * u, tx, ty, nx: -ty, ny: tx, index, dist });
    index++;
  }
  return samples;
}

export function walkRoadSamples(
  pts: number[][],
  spacing: number,
  fn: (sample: RoadSample) => void,
  margin = 0.25,
) {
  for (const sample of sampleRoadPoints(pts, spacing, margin)) fn(sample);
}

/** Flatten once per road polyline and run drawing callbacks in isometric map coordinates. */
export function withFlattenedRoad(
  ctx: CanvasRenderingContext2D,
  raw: number[][] | undefined,
  draw: (pts: number[][]) => void,
  maxBend = 0.82,
) {
  if (!raw || raw.length < 2) return;
  const entry = getCache(raw, maxBend);
  withIsoGround(ctx, () => draw(entry.pts));
}

export interface JunctionFilletInput {
  x: number;
  y: number;
  tx: number;
  ty: number;
  bx: number;
  by: number;
  branchLen: number;
}

/** Fill C1-tangent concave curb turnouts on both inner corners of a T/Y road junction. */
export function fillJunctionFillets(
  ctx: CanvasRenderingContext2D,
  j: JunctionFilletInput,
  hW: number,
  bW: number,
  reach: number,
) {
  const maxReach = Math.min(reach, Math.max(0.08, j.branchLen * 0.42));
  for (const side of [1, -1] as const) {
    const hx = side * j.tx, hy = side * j.ty;
    const cross = hx * j.by - hy * j.bx;
    const sinT = Math.abs(cross);
    if (sinT < 0.24) continue;
    const cosT = hx * j.bx + hy * j.by;
    const sign = cross > 0 ? 1 : -1;
    const nHx = -hy * sign, nHy = hx * sign;
    const nBx = j.by * sign, nBy = -j.bx * sign;
    const u = (bW + hW * cosT) / sinT;
    const cx = j.x + nHx * hW + hx * u;
    const cy = j.y + nHy * hW + hy * u;
    const f = Math.min(maxReach, Math.max(0.08, maxReach * Math.min(1, sinT * 1.15)));
    const phx = cx + hx * f, phy = cy + hy * f;
    const pbx = cx + j.bx * f, pby = cy + j.by * f;
    const ih = Math.min(hW, 0.14), ib = Math.min(bW, 0.10);
    ctx.beginPath();
    ctx.moveTo(j.x, j.y);
    ctx.lineTo(phx - nHx * ih, phy - nHy * ih);
    ctx.lineTo(phx, phy);
    ctx.quadraticCurveTo(cx, cy, pbx, pby);
    ctx.lineTo(pbx - nBx * ib, pby - nBy * ib);
    ctx.closePath();
    ctx.fill();
  }
}

/** Stroke in map units so wheel tracks and road shoulders follow the isometric ground plane. */
export function paintRoadSurface(ctx: CanvasRenderingContext2D, road: number[][], color: string, width = 1.02) {
  withFlattenedRoad(ctx, road, pts => strokeMapBand(ctx, pts, { width, color }));
}
