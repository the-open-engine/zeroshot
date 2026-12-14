import { sampleRoad } from '../../ground-route';
import type { Compound } from '../../world-types';
import type { WorldPulseEvent } from './types';

type Route = NonNullable<WorldPulseEvent['route']>;
type Center = Pick<Compound, 'cx' | 'cy'>;
const hitch = .67;

function aroundHall({ cx, cy }: Center, a: number[], b: number[]) {
  const angle = (p: number[]) => Math.atan2(p[1] - cy, p[0] - cx);
  const radius = (p: number[]) => Math.hypot(p[0] - cx, p[1] - cy);
  const start = angle(a), turn = angle(b) - start;
  const arc = Math.atan2(Math.sin(turn), Math.cos(turn));
  const n = Math.ceil(Math.abs(arc) / .22);
  const points: number[][] = [];
  for (let i = 1; i < n; i++) {
    const theta = start + arc * i / n;
    const r = radius(a) + (radius(b) - radius(a)) * i / n;
    points.push([cx + r * Math.cos(theta), cy + r * Math.sin(theta)]);
  }
  return points;
}

// The depot road includes a final step to the hall door. The factory
// approach starts at the ring road. Turn early if both use the same spur.
function joinRoads(c: Center, inbound: number[][], outbound: number[][]) {
  const road = inbound.slice(0, Math.max(1, inbound.length - 1));
  for (let i = 0; i < road.length; i++) {
    const j = outbound.findIndex(p => Math.hypot(p[0] - road[i][0], p[1] - road[i][1]) < .05);
    if (j >= 0) return [...road.slice(0, i), ...outbound.slice(j)];
  }
  return [...road, ...aroundHall(c, road.at(-1)!, outbound[0]), ...outbound];
}

export function deliveryRoute(c: Center, inbound: number[][], outbound: number[][]) {
  const pts = joinRoads(c, inbound, outbound);
  let length = 0;
  for (let i = 1; i < pts.length; i++) length += Math.hypot(pts[i][0] - pts[i-1][0], pts[i][1] - pts[i-1][1]);
  return { route: { pts, length }, durationMs: Math.round(Math.max(3200, Math.min(8700, length * 380 + 850))) };
}

// Integrate a trapezoidal speed profile. The team stands at the door for
// the final beat. Spokes and planted hooves advance by distance, not time.
function travel(u: number) {
  const t = Math.min(1, Math.max(0, u / .92));
  const ramp = .115;
  const pace = Math.min(1, t / ramp, (1 - t) / ramp);
  const edge = ramp * pace * pace / 2;
  if (t < ramp) return { progress: edge / (1 - ramp), pace };
  if (t > 1 - ramp) return { progress: 1 - edge / (1 - ramp), pace };
  return { progress: (t - ramp / 2) / (1 - ramp), pace };
}

export function haulPose({ pts, length }: Route, u: number) {
  const { pace, progress } = travel(u);
  const distance = Math.max(0, length - hitch) * progress;
  const at = (d: number) => sampleRoad(pts, d / Math.max(.001, length));
  const { x, y } = at(distance);
  const horse = at(distance + hitch);
  const back = at(distance + hitch - .29), next = at(distance + hitch + .29);
  return { x, y, dx: horse.x - x, dy: horse.y - y,
    haul: { distance, pace, x: horse.x, y: horse.y, dx: next.x - back.x, dy: next.y - back.y } };
}
