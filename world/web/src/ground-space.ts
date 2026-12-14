/** Solid footprints in map units. Layout owns this index for one world snapshot. */
import type { Circle, Position } from './layout/types';

const CELL = 4;
/** One number per cell: map coordinates stay far inside the 32,768 cells each way this leaves room for. */
const key = (i: number, j: number) => (i + 32768) * 65536 + (j + 32768);
export const offset = (p: Position, angle: number, distance: number) =>
  ({ x: p.x + Math.cos(angle) * distance, y: p.y + Math.sin(angle) * distance });

// Keep enough room at destinations for a two-way road and an approach around its edge.
export const STREET_SETBACK = 2.15;
type Plot = Circle & { access: number; reserved?: boolean };

interface SweptSeg { ax: number; ay: number; dx: number; dy: number; invLen2: number; r: number }

function cellClear(list: Circle[] | undefined, p: Position, r: number, skip?: (c: Circle) => boolean) {
  if (!list) return true;
  for (let k = 0; k < list.length; k++) {
    const c = list[k];
    const dx = p.x - c.x, dy = p.y - c.y, lim = r + c.r;
    if (dx * dx + dy * dy < lim * lim && !skip?.(c)) return false;
  }
  return true;
}

function cellFits(list: Plot[] | undefined, px: number, py: number, r: number, access: number) {
  if (!list) return true;
  for (let k = 0; k < list.length; k++) {
    const c = list[k];
    const lim = r + c.r + (access > c.access ? access : c.access);
    const dx = px - c.x, dy = py - c.y;
    if (dx * dx + dy * dy < lim * lim) return false;
  }
  return true;
}

function listBlocksSeg(list: Circle[] | undefined, seg: SweptSeg) {
  if (!list) return false;
  const { ax, ay, dx, dy, invLen2, r } = seg;
  for (let k = 0; k < list.length; k++) {
    const c = list[k];
    let u = ((c.x - ax) * dx + (c.y - ay) * dy) * invLen2;
    if (u < 0) u = 0; else if (u > 1) u = 1;
    const ex = c.x - ax - dx * u, ey = c.y - ay - dy * u, lim = r + c.r;
    if (ex * ex + ey * ey < lim * lim) return true;
  }
  return false;
}

export class GroundSpace {
  readonly circles: Circle[] = [];
  private cells = new Map<number, Plot[]>();
  /** Non-reserved solid footprints indexed by tight radius `c.r` for fast road clearance checks. */
  private solidCells = new Map<number, Circle[]>();

  private indexIn<T>(map: Map<number, T[]>, c: Circle, extent: number, item: T) {
    const x0 = Math.floor((c.x - extent) / CELL), x1 = Math.floor((c.x + extent) / CELL);
    const y0 = Math.floor((c.y - extent) / CELL), y1 = Math.floor((c.y + extent) / CELL);
    for (let i = x0; i <= x1; i++) {
      for (let j = y0; j <= y1; j++) {
        const k = key(i, j);
        const list = map.get(k);
        if (list) list.push(item);
        else map.set(k, [item]);
      }
    }
  }

  add(c: Circle, access = 0, reserved = false) {
    const plot = { ...c, access, reserved };
    if (!reserved) {
      this.circles.push(c);
      this.indexIn(this.solidCells, c, c.r, c);
    }
    this.indexIn(this.cells, c, c.r + access, plot);
    return c;
  }

  /** Independent reservations for passing layers, preserving road corridors and access setbacks. */
  fork() {
    const copy = new GroundSpace();
    copy.circles.push(...this.circles);
    for (const [k, list] of this.cells) copy.cells.set(k, list.slice());
    for (const [k, list] of this.solidCells) copy.solidCells.set(k, list.slice());
    return copy;
  }

  /** Deterministic fingerprint of solid obstacles overlapping a square neighborhood, for per-town street caching. */
  localSignature(cx: number, cy: number, radius: number) {
    const x0 = Math.floor((cx - radius) / CELL), x1 = Math.floor((cx + radius) / CELL);
    const y0 = Math.floor((cy - radius) / CELL), y1 = Math.floor((cy + radius) / CELL);
    const seen = new Set<Circle>();
    let h1 = 0, h2 = 0, count = 0;
    for (let i = x0; i <= x1; i++) {
      for (let j = y0; j <= y1; j++) {
        const list = this.solidCells.get(key(i, j));
        if (!list) continue;
        for (let k = 0; k < list.length; k++) {
          const c = list[k];
          if (seen.has(c)) continue;
          seen.add(c);
          const a = Math.round(c.x * 1000) | 0;
          const b = Math.round(c.y * 1000) | 0;
          const r = Math.round(c.r * 1000) | 0;
          const mix = Math.imul(a ^ Math.imul(b, 0x85ebca6b), 0xc2b2ae35) ^ Math.imul(r, 0x27d4eb2d);
          h1 = (h1 + mix) | 0;
          h2 = (h2 ^ Math.imul(mix ^ (mix >>> 15), 0x9e3779b1)) | 0;
          count++;
        }
      }
    }
    return `${count}:${h1}:${h2}`;
  }

  /** Keep ground free for a road that has not been laid yet: later plots stay off it, roads still pass. */
  reserve(c: Circle) {
    return this.add(c, 0, true);
  }

  /** Whether a circle at `p` touches nothing standing on the ground, setbacks aside, but what `skip` lets through. */
  clear(p: Position, r: number, skip?: (c: Circle) => boolean) {
    const x0 = Math.floor((p.x - r) / CELL), x1 = Math.floor((p.x + r) / CELL);
    const y0 = Math.floor((p.y - r) / CELL), y1 = Math.floor((p.y + r) / CELL);
    for (let i = x0; i <= x1; i++) {
      for (let j = y0; j <= y1; j++) {
        if (!cellClear(this.solidCells.get(key(i, j)), p, r, skip)) return false;
      }
    }
    return true;
  }

  private fitsXY(px: number, py: number, r: number, access: number) {
    const reach = r + access;
    const x0 = Math.floor((px - reach) / CELL), x1 = Math.floor((px + reach) / CELL);
    const y0 = Math.floor((py - reach) / CELL), y1 = Math.floor((py + reach) / CELL);
    for (let i = x0; i <= x1; i++) {
      for (let j = y0; j <= y1; j++) {
        if (!cellFits(this.cells.get(key(i, j)), px, py, r, access)) return false;
      }
    }
    return true;
  }

  /** Exact distance from each nearby obstacle to the swept segment, including both ends. */
  passable(a: Position, b: Position, r: number) {
    const dx = b.x - a.x, dy = b.y - a.y;
    const seg: SweptSeg = { ax: a.x, ay: a.y, dx, dy, invLen2: 1 / (dx * dx + dy * dy || 1), r };
    const minX = Math.min(a.x, b.x) - r, maxX = Math.max(a.x, b.x) + r;
    const minY = Math.min(a.y, b.y) - r, maxY = Math.max(a.y, b.y) + r;
    // A regional avenue can span thousands of empty buckets on a sparse file map.
    const cells = (1 + (maxX - minX) / CELL) * (1 + (maxY - minY) / CELL);
    if (cells > this.circles.length) return !listBlocksSeg(this.circles, seg);
    const x0 = Math.floor(minX / CELL), x1 = Math.floor(maxX / CELL);
    const y0 = Math.floor(minY / CELL), y1 = Math.floor(maxY / CELL);
    for (let i = x0; i <= x1; i++) {
      for (let j = y0; j <= y1; j++) {
        if (listBlocksSeg(this.solidCells.get(key(i, j)), seg)) return false;
      }
    }
    return true;
  }

  /** Keep the desired spot if possible, then search rings in a stable preferred direction. */
  nearest(preferred: Position, r: number, angle = 0, access = 0) {
    const px = preferred.x, py = preferred.y;
    if (this.fitsXY(px, py, r, access)) return { x: px, y: py };
    const step = Math.max(0.45, r * 0.8);
    for (let ring = 1; ; ring++) {
      const count = ring * 8;
      const dist = ring * step;
      const dAng = (2 * Math.PI) / count;
      for (let i = 0; i < count; i++) {
        const a = angle + i * dAng;
        const x = px + Math.cos(a) * dist, y = py + Math.sin(a) * dist;
        if (this.fitsXY(x, y, r, access)) return { x, y };
      }
    }
  }

  place(preferred: Position, r: number, angle = 0, access = 0) {
    return this.add({ ...this.nearest(preferred, r, angle, access), r }, access);
  }
}
