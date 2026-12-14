import type { Compound } from '../../world-types';
import type { WorldPulseEvent } from './types';
import { deliveryRoute } from './haul';

function waitingIssues(comp: Compound) {
  const depot = comp.pipeline?.backlogDepot;
  const waiting = new Set<string>();
  if (depot && comp.profiles?.length && comp.liveMode) {
    for (const it of depot.items) waiting.add(String(it.number));
    for (const it of comp.pf.waiting ?? []) if (it.number) waiting.add(String(it.number));
    for (const it of comp.f.pipeline?.backlog?.items ?? []) waiting.add(String(it.number));
  }
  return waiting;
}

export function intake(comp: Compound) {
  const waiting = waitingIssues(comp);
  const running = new Set(comp.profiles?.flatMap(p => p.runs.map(e => e.run)));
  const road = comp.pipelineRoutes?.find(r => r.kind === 'backlog')?.pts;
  return { waiting, running, road, total: comp.pipeline?.backlogDepot?.total ?? 0 };
}

type Intake = ReturnType<typeof intake>;
type Claim = Pick<WorldPulseEvent, 'x' | 'y' | 'z' | 'text' | 'durationMs' | 'route'>;

export function issueClaims(comp: Compound, before: Intake, after: Intake) {
  const events: Claim[] = [];
  const road = after.road ?? before.road;
  if (!road?.length) return events;
  for (const p of comp.profiles ?? []) {
    if (!p.approach?.length) continue;
    for (const run of p.runs) {
      const issue = run.runDetails?.issueNumber;
      if (!issue || before.running.has(run.run) || !before.waiting.has(issue)) continue;
      events.push({ x: p.x, y: p.y, z: 58, text: '#' + issue, ...deliveryRoute(comp, road, p.approach) });
    }
  }
  return events;
}
