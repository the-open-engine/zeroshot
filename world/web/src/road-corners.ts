/** Rounded corners for roads laid across the ground: as wide as fits, and steady as the ground around them shifts. */
import type { GroundSpace } from './ground-space';

/** The clearance a road keeps from what stands beside it. */
export const GAP = 0.74;

/** The rounded corner at `b` of radius `r`, or null where it would cut through something. */
function cornerArc(space: GroundSpace, [a, b, c]: number[][], r: number, [dab, dbc]: number[]) {
  const p0 = [b[0] + (a[0] - b[0]) * (r / dab), b[1] + (a[1] - b[1]) * (r / dab)];
  const p2 = [b[0] + (c[0] - b[0]) * (r / dbc), b[1] + (c[1] - b[1]) * (r / dbc)];
  const arc: number[][] = [];
  for (let k = 0; k <= 8; k++) {
    const u = k / 8, inv = 1 - u;
    const pt = [
      inv * inv * p0[0] + 2 * inv * u * b[0] + u * u * p2[0],
      inv * inv * p0[1] + 2 * inv * u * b[1] + u * u * p2[1],
    ];
    if (k > 0 && !space.passable({ x: arc[k - 1][0], y: arc[k - 1][1] }, { x: pt[0], y: pt[1] }, GAP)) return null;
    arc.push(pt);
  }
  return arc;
}

/** How finely the widest corner that fits is searched for, as a share of the widest one there is room for. */
const FILLET_STEPS = 6;

/**
 * Round the corner at `b` as wide as fits. The radius is searched for rather than picked from a few sizes, so ground
 * that moves a hair moves the road a hair: picked from sizes, a corner that stopped fitting jumped to the next one down.
 */
export function filletCorner(space: GroundSpace, a: number[], b: number[], c: number[]) {
  const lengths = [Math.hypot(b[0] - a[0], b[1] - a[1]), Math.hypot(c[0] - b[0], c[1] - b[1])];
  const maxR = Math.min(2.1, lengths[0] * 0.44, lengths[1] * 0.44);
  if (maxR < 0.22) return [b];
  const at = (scale: number) => cornerArc(space, [a, b, c], maxR * scale, lengths);
  let best = at(1);
  if (best) return best;
  let [fits, fails] = [0.35, 1];
  best = at(fits);
  if (!best) return [b];
  for (let i = 0; i < FILLET_STEPS; i++) {
    const mid = (fits + fails) / 2;
    const arc = at(mid);
    if (arc) [fits, best] = [mid, arc];
    else fails = mid;
  }
  return best;
}

export function smoothCorners(space: GroundSpace, pts: number[][]) {
  if (pts.length < 3) return pts;
  const out = [pts[0]];
  for (let i = 1; i < pts.length - 1; i++) {
    for (const pt of filletCorner(space, pts[i - 1], pts[i], pts[i + 1])) {
      const prev = out[out.length - 1];
      if (Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) > 0.04) out.push(pt);
    }
  }
  const last = pts[pts.length - 1];
  const prev = out[out.length - 1];
  if (Math.hypot(last[0] - prev[0], last[1] - prev[1]) > 0.04) out.push(last);
  return out;
}
