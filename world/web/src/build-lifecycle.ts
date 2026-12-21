/** Snapshot-owned lifecycle starts. Rendering only samples these clocks. */
import { parseTsMs } from './time';
import type { WorkItem } from './activity-types';
import type { Site } from './layout/types';
import type { AppState, Compound } from './world-types';

export const BUILD_DURATION_MS = 1200;
export interface BuildEffect { x: number; y: number; progress: number; completion: boolean }
interface Entry { atMs: number; complete: boolean }
interface Ledger { entries: Map<string, Entry>; live: boolean; epoch: number | null; untilMs: number }
const LEDGERS = new WeakMap<AppState, Ledger>();
export const repoEffectKey = (comp: Compound) => comp.townId;
export const siteEffectKey = (site: Site) => `site:${site.l.lane}:${site.l.run || site.l.started || ''}`;
export const milestoneKey = (ep: WorkItem) => `milestone:${ep.id || ep.number || ep.title}`;
export function milestoneComplete(ep: WorkItem, epoch: number | null = null) {
  const closed = ep.closedMs ?? parseTsMs(ep.closedAt);
  if (epoch != null && closed != null) return closed <= epoch;
  return ep.delivered === true || ep.status === 'closed' || (ep.open === 0 && (ep.closed || 0) > 0);
}
const rewound = (epoch: number | null, previous: number | null) => epoch != null && previous != null && epoch < previous;
const keyFor = (comp: Compound, key: string) => JSON.stringify([repoEffectKey(comp), key]);

export function observeBuildLifecycle(state: AppState, compounds: Compound[], clock: { live: boolean; epoch: number | null; nowMs: number }) {
  let ledger = LEDGERS.get(state);
  if (!ledger || ledger.live !== clock.live || rewound(clock.epoch, ledger.epoch)) {
    ledger = { entries: new Map(), live: clock.live, epoch: clock.epoch, untilMs: 0 };
    LEDGERS.set(state, ledger);
  }
  ledger.epoch = clock.epoch;
  const retained = new Set<string>();
  const observe = (comp: Compound, key: string, complete: boolean) => {
    const id = keyFor(comp, key);
    retained.add(id);
    const prev = ledger.entries.get(id);
    if (!prev || prev.complete !== complete) {
      ledger.entries.set(id, { atMs: clock.nowMs, complete });
      ledger.untilMs = clock.nowMs + BUILD_DURATION_MS;
    }
  };
  for (const comp of compounds) {
    for (const site of comp.sites) observe(comp, siteEffectKey(site), false);
    for (const ep of comp.epics) observe(comp, milestoneKey(ep), milestoneComplete(ep, clock.epoch));
  }
  for (const id of ledger.entries.keys()) if (!retained.has(id)) ledger.entries.delete(id);
}

export function buildProgress(state: AppState, comp: Compound, key: string, nowMs: number, still: boolean) {
  if (still) return 1;
  const entry = LEDGERS.get(state)?.entries.get(keyFor(comp, key));
  if (!entry) return 1;
  return Math.max(0, Math.min(1, (nowMs - entry.atMs) / BUILD_DURATION_MS));
}

export const hasBuildAnimations = (state: AppState, nowMs: number) => (LEDGERS.get(state)?.untilMs || 0) > nowMs;
