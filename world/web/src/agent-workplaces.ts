import { treeGrouping } from './village-layouts/tree';
import { grouping } from './village-grouping.js';
/**
 * Where a working agent stands: at the wall of the building it works on, the one standing for the deepest folder that
 * holds its file, else its folder's main building, or at the edge of the town square when its folder is not known.
 * Spots fill from the side the map is seen from, so an agent stands in front of its building rather than behind it.
 */
import type { ExternalAgent } from './factory-types.js';
import type { Building, District, Position } from './layout/types.js';
import { GroundSpace, offset } from './ground-space';
import { distPtSeg } from './math.js';

/** Room a working agent takes; neighbours stand at least twice this far apart. */
export const AGENT_R = 0.4;
/** How far a street's centreline keeps from an agent's edge. */
const STREET_CLEAR = 0.4;
/** The direction the map is seen from: an agent on this side of a building stands in front of it. */
const FRONT = Math.PI / 4;
/** Rings of spots round one building before an agent is left to find ground of its own. */
const MAX_RINGS = 8;

/**
 * A building agents work on, its footprint `rx` by `ry` either side of its centre, or the town square, a round footprint
 * `pad` out from its centre. `own` is ground the building stands on that agents may enter.
 */
export interface Workplace { key: string; x: number; y: number; rx: number; ry: number; pad: number; district: District | null; own: boolean; path?: string }

/** What spots keep clear of: everything standing on the ground, and the streets near the town. */
export interface Floor { ground: GroundSpace; streets: number[][] }

/** The building `file` is in: the one standing for the deepest folder that holds it, else the folder's main building. */
export function workBuilding(d: District, file: string | undefined): Building | undefined {
  const best = file ? treeGrouping(d.layout?.parents).deepestHolder(file, d.subs, b => b.module?.path || undefined) : undefined;
  return best ?? d.subs.find(b => b.isMain) ?? d.subs[0];
}

/** `path` when it lies in `folder`. */
const inFolder = (path: string | undefined, folder: string) => (path !== undefined && grouping.contains(folder, path) ? path : undefined);

/** Where `a` works: the building of its file (in a replay, its busiest building) when its folder is here, else `square`. */
export function workplaceOf(a: Pick<ExternalAgent, 'folder' | 'workPath' | 'file'>, districtMap: Map<string, District>, square: Workplace): Workplace {
  const d = a.folder ? districtMap.get(a.folder) : undefined;
  if (!d) return square;
  const b = workBuilding(d, d.layout ? a.workPath ?? a.file : inFolder(a.workPath ?? a.file, d.name));
  if (!b) return square;
  return { key: `${d.name}:${b.module?.path ?? ''}`, x: b.x, y: b.y, rx: b.rx, ry: b.ry, pad: 0, district: d, own: true, path: b.module?.path };
}

/** How far `p` is from the walls of a building standing `rx` by `ry` either side of its centre. */
export const wallGap = (p: Position, b: { x: number; y: number; rx: number; ry: number }) =>
  Math.hypot(Math.max(Math.abs(p.x - b.x) - b.rx, 0), Math.max(Math.abs(p.y - b.y) - b.ry, 0));

function clearOf(p: Position, w: Workplace, floor: Floor) {
  // A building stands inside its folder's plot, which agents working on it may enter; nothing else is theirs.
  if (!floor.ground.clear(p, AGENT_R, w.own ? c => Math.hypot(c.x - w.x, c.y - w.y) < c.r : undefined)) return false;
  for (const s of w.district?.subs ?? []) if (wallGap(p, s) < AGENT_R) return false;
  return floor.streets.every(seg => distPtSeg(p.x, p.y, seg) >= AGENT_R + STREET_CLEAR);
}

interface Stretch { len: number; at: (t: number) => Position }

/** The line `r` out from `w`'s footprint all round, starting at its front corner: its walls, and arcs round its corners. */
function outline(w: Workplace, r: number): Stretch[] {
  const { x, y, rx, ry } = w;
  const Q = Math.PI / 2;
  const arc = (cx: number, cy: number, a0: number, a1: number) =>
    ({ len: r * (a1 - a0), at: (t: number) => offset({ x: cx, y: cy }, a0 + t / r, r) });
  const line = (x0: number, y0: number, x1: number, y1: number) => {
    const len = Math.hypot(x1 - x0, y1 - y0);
    return { len, at: (t: number) => ({ x: x0 + ((x1 - x0) * t) / (len || 1), y: y0 + ((y1 - y0) * t) / (len || 1) }) };
  };
  return [
    arc(x + rx, y + ry, FRONT, Q), line(x + rx, y + ry + r, x - rx, y + ry + r),
    arc(x - rx, y + ry, Q, 2 * Q), line(x - rx - r, y + ry, x - rx - r, y - ry),
    arc(x - rx, y - ry, 2 * Q, 3 * Q), line(x - rx, y - ry - r, x + rx, y - ry - r),
    arc(x + rx, y - ry, 3 * Q, 4 * Q), line(x + rx + r, y - ry, x + rx + r, y + ry),
    arc(x + rx, y + ry, 0, FRONT),
  ];
}

/** The point `s` along `stretches`, either way round. */
function along(stretches: Stretch[], s: number) {
  const total = stretches.reduce((sum, st) => sum + st.len, 0);
  let t = ((s % total) + total) % total;
  for (const st of stretches) {
    if (t <= st.len) return st.at(t);
    t -= st.len;
  }
  return stretches[0].at(0);
}

/** The clear spots in ring `ring` round `w`: at its wall for the first, a step further out for each next; front first. */
function ringSpots(w: Workplace, ring: number, floor: Floor) {
  const stretches = outline(w, w.pad + AGENT_R + 0.02 + ring * 2 * AGENT_R);
  const total = stretches.reduce((sum, st) => sum + st.len, 0);
  const n = Math.max(1, Math.floor(total / (2.05 * AGENT_R)));
  const out: Position[] = [];
  for (let i = 0; i < n; i++) {
    const side = i % 2 ? (i + 1) / 2 : -i / 2;
    const p = along(stretches, (side * total) / n);
    if (clearOf(p, w, floor)) out.push(p);
  }
  return out;
}

/** The spots round each workplace, in the order agents take them, worked out as far as asked and no further. */
export class Spots {
  private lists = new Map<string, { spots: Position[]; ring: number }>();
  constructor(private floor: Floor) {}
  /** The `k`th spot round `w`, or none when its rings run out. Spots depend on what stands there, never on agents. */
  get(w: Workplace, k: number): Position | undefined {
    let e = this.lists.get(w.key);
    if (!e) this.lists.set(w.key, (e = { spots: [], ring: 0 }));
    while (e.spots.length <= k && e.ring < MAX_RINGS) {
      // Round a corner, spots an even step apart along the line stand closer than that: two agents never share one.
      for (const p of ringSpots(w, e.ring++, this.floor)) if (e.spots.every(q => Math.hypot(p.x - q.x, p.y - q.y) >= 2 * AGENT_R - 1e-9)) e.spots.push(p);
    }
    return e.spots[k];
  }
  /** Where an agent stands when every spot round `w` is taken: the nearest free ground in front of it. */
  overflow(w: Workplace, placed: GroundSpace) {
    for (let r = Math.hypot(w.rx, w.ry) + w.pad + AGENT_R + 2 * AGENT_R * MAX_RINGS; ; r += AGENT_R) {
      for (let i = 0; i < 16; i++) {
        const p = offset(w, FRONT + (i % 2 ? 1 : -1) * Math.ceil(i / 2) * 0.4, r);
        if (placed.clear(p, AGENT_R) && this.floor.ground.clear(p, AGENT_R)) return p;
      }
    }
  }
}
