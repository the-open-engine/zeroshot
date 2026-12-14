/** Pure animated pipeline couriers along routed perimeter streets (Backlog -> HQ -> PR Yard -> Merge Gate -> HQ). */
import { activePulseEvents } from './events';
import type { AppState, Compound } from '../../world-types';
import { sampleRoad } from '../../ground-route';
import { haulPose } from './haul';

export interface PipelineCourier {
  id: string;
  x: number;
  y: number;
  dx: number;
  dy: number;
  haul?: ReturnType<typeof haulPose>['haul'];
  kind: 'claim' | 'pr' | 'queue' | 'merge' | 'evict';
  color: string;
  carry: 'crate' | 'wagon' | 'orb';
}

function routeFor(comp: Compound, kind: 'backlog' | 'pr' | 'merge' | 'gate'): number[][] | null {
  return comp.pipelineRoutes?.find((r) => r.kind === kind)?.pts || null;
}

interface EventCourierSpec {
  route: 'backlog' | 'pr' | 'merge' | 'gate';
  reverse?: boolean;
  kind: PipelineCourier['kind'];
  color: string;
  carry: PipelineCourier['carry'];
}

const EVENT_COURIERS: Partial<Record<string, EventCourierSpec>> = {
  merge: { route: 'gate', kind: 'merge', color: '#fde047', carry: 'orb' },
  evict: { route: 'merge', reverse: true, kind: 'evict', color: '#f87171', carry: 'wagon' },
  claim: { route: 'backlog', kind: 'claim', color: '#f59e0b', carry: 'crate' },
  pr: { route: 'pr', kind: 'pr', color: '#38bdf8', carry: 'wagon' },
  queue: { route: 'merge', kind: 'queue', color: '#4ade80', carry: 'orb' },
};

function pushEventCouriers(state: AppState, comp: Compound, nowMs: number, out: PipelineCourier[]) {
  for (const ev of activePulseEvents(state, nowMs)) {
    if (ev.townId !== comp.townId) continue;
    const spec = EVENT_COURIERS[ev.kind];
    if (!spec) continue;
    const pts = ev.route?.pts ?? routeFor(comp, spec.route);
    if (!pts) continue;
    const u = Math.max(0, Math.min(1, (nowMs - ev.atMs) / ev.durationMs));
    const pos = ev.route ? haulPose(ev.route, u) : sampleRoad(pts, u, spec.reverse);
    out.push({ id: ev.id, ...pos, kind: spec.kind, color: ev.color || spec.color, carry: spec.carry });
  }
}

export function pipelineCouriersFor(state: AppState, comp: Compound, _t: number, nowMs: number, still: boolean): PipelineCourier[] {
  if (still || !comp.liveMode || !comp.pipeline) return [];
  const out: PipelineCourier[] = [];
  pushEventCouriers(state, comp, nowMs, out);
  return out;
}
