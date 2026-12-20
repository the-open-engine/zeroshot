/** Central factory hall logic: Live Stage selection, zoom cutaway, bay placement, and cross-world attention summaries. */
import type { TownId } from '../../repository-bindings.js';
import { factoryLabel } from '../../factory-types.js';
import type { ScreenCamera } from '../../skin-types';
import { P } from '../../iso-primitives';
import { awaitingNotice, stallNotice } from '../../host/status';
import { MOOD_RANK } from '../../hud/run-live/run-story';
import type { AppState, Compound, World } from '../../world-types';
import type { ProfileFactory } from './model';
import { HALF_X, HALF_Y } from './zoom';

/** Minimum zoom scale where the central building roof begins lifting to reveal the Live Stage. */
export const HALL_CUTAWAY_START = 0.86;
/** Zoom scale where the central building roof finishes dissolving away. */
export const HALL_CUTAWAY_END = 1.38;
/** Maximum simultaneous live bays placed on the central Live Stage before overflow stays in the switcher. */
export const MAX_STAGE_BAYS = 4;

export interface BayPose {
  visible: boolean;
  inStage: boolean;
  x: number;
  y: number;
  scale: number;
  alpha: number;
  index: number;
  total: number;
}

export interface FactoryException {
  kind: 'awaiting' | 'stalled';
  townId: TownId;
  townLabel: string;
  profile: ProfileFactory;
  runId?: string;
  count: number;
}

export function isCentralProfile(item: Pick<ProfileFactory, 'central'>): boolean {
  return Boolean(item.central);
}

export function centralProfilesFor(comp?: Compound | null): ProfileFactory[] {
  return (comp?.profiles ?? []).filter(isCentralProfile);
}

function smoothstep(t: number) {
  const u = Math.max(0, Math.min(1, t));
  return u * u * (3 - 2 * u);
}

/** Smooth 0..1 roof-lift fraction for a village's central factory building based on camera zoom and framing. */
export function centralCutaway(cam: ScreenCamera | undefined, comp: Compound | undefined): number {
  if (!cam || !comp || !centralProfilesFor(comp).length) return 0;
  if (cam.scale <= HALL_CUTAWAY_START) return 0;
  const [u, v] = P(comp.cx, comp.cy);
  const sx = u * cam.scale + cam.x;
  const sy = v * cam.scale + cam.y;
  const margin = Math.max(240, Math.min(cam.w, cam.h) * 0.65);
  if (sx < -margin || sx > cam.w + margin || sy < -margin || sy > cam.h + margin) return 0;
  return smoothstep((cam.scale - HALL_CUTAWAY_START) / (HALL_CUTAWAY_END - HALL_CUTAWAY_START));
}

export function profileHasAwaiting(item: ProfileFactory): boolean {
  return awaitingNotice(item.attention) || item.units.some(u => u.status === 'awaiting');
}

export function profileHasStalled(item: ProfileFactory): boolean {
  return Boolean(item.attention && stallNotice(item.attention)) || item.units.some(u => u.status === 'stalled');
}

export function isLiveProfile(item: ProfileFactory): boolean {
  return item.active || item.runs.length > 0 || Boolean(item.attention) || item.output.length > 0;
}

function bayRank(item: ProfileFactory): number {
  if (profileHasAwaiting(item)) return 0;
  if (profileHasStalled(item)) return 1;
  if (item.units.some(u => u.status === 'repairing')) return 2;
  if (item.active || item.runs.length > 0) return 3;
  if (item.attention) return 4;
  if (item.output.length > 0) return 5;
  return 6;
}

/** Live Stage (Concept 1): only active, stalled, needs-you, shipped, or explicitly pinned factories take the floor.
 * Idle factories stay quietly in the catalog/switcher; if everything is idle, one calm unlit floor is shown. */
export function liveStageBays(profiles: readonly ProfileFactory[], pinnedKey?: string | null): ProfileFactory[] {
  if (!profiles.length) return [];
  const indexed = profiles.map((p, index) => ({ p, index, rank: bayRank(p), live: isLiveProfile(p), pinned: pinnedKey != null && p.key === pinnedKey }));
  const onStage = indexed.filter(e => e.live || e.pinned);
  if (!onStage.length) return [profiles[0]];
  onStage.sort((a, b) => a.rank - b.rank || a.index - b.index);
  if (onStage.length <= MAX_STAGE_BAYS) return onStage.map(e => e.p);
  const top = onStage.slice(0, MAX_STAGE_BAYS);
  if (pinnedKey && !top.some(e => e.pinned)) {
    const pinned = onStage.find(e => e.pinned);
    if (pinned) top[top.length - 1] = pinned;
  }
  return top.map(e => e.p);
}

/** Bay layout centered on `(cx, cy)`: 1 full-scale floor, 2 side-by-side bays, or a 2x2 architectural quadrant. */
export function centralBaySlot(cx: number, cy: number, index: number, total: number): { x: number; y: number; scale: number } {
  if (total <= 1) return { x: cx, y: cy, scale: 1 };
  if (total === 2) {
    const scale = 0.62;
    const dx = (HALF_X + 0.52) * scale;
    return { x: cx + (index === 0 ? -dx : dx), y: cy, scale };
  }
  const scale = 0.52;
  const dx = (HALF_X + 0.52) * scale;
  const dy = (HALF_Y + 0.36) * scale;
  const col = index % 2;
  const row = Math.floor(index / 2);
  return { x: cx + (col === 0 ? -dx : dx), y: cy + (row === 0 ? -dy : dy), scale };
}

/** Resolve live rendering/hit pose for any ProfileFactory without mutating its stable lasting coordinates. */
export function profileBayPose(item: ProfileFactory, state: AppState): BayPose {
  if (!item.central) {
    return { visible: true, inStage: true, x: item.x, y: item.y, scale: 1, alpha: 1, index: 0, total: 1 };
  }
  const comp = state.world?.compounds.find(c => c.townId === item.townId);
  if (!comp) {
    return { visible: false, inStage: false, x: item.x, y: item.y, scale: 1, alpha: 0, index: -1, total: 0 };
  }
  const all = centralProfilesFor(comp);
  const pinned = state.pinnedProfileByTown?.get(comp.townId) ?? null;
  const stage = liveStageBays(all, pinned);
  const index = stage.findIndex(p => p.key === item.key);
  if (index < 0) {
    return { visible: false, inStage: false, x: comp.cx, y: comp.cy, scale: 1, alpha: 0, index: -1, total: stage.length };
  }
  const alpha = centralCutaway(state.cam, comp);
  const slot = centralBaySlot(comp.cx, comp.cy, index, stage.length);
  return { visible: alpha > 0.02, inStage: true, ...slot, alpha, index, total: stage.length };
}

/** Aggregate central factory roof flags for a village when its roof is closed. */
export function townCentralSignals(comp: Compound): { hasHosted: boolean; active: boolean; awaiting: boolean; stalled: boolean } {
  const list = centralProfilesFor(comp);
  if (!list.length) return { hasHosted: false, active: false, awaiting: false, stalled: false };
  return {
    hasHosted: true,
    active: list.some(p => p.active || p.runs.length > 0),
    awaiting: list.some(profileHasAwaiting),
    stalled: list.some(profileHasStalled),
  };
}

/** Scan all visible villages for hosted factories needing attention (awaiting input or stalled). */
export function worldProfileExceptions(world: World | null): { awaiting: FactoryException[]; stalled: FactoryException[] } {
  const awaiting: FactoryException[] = [];
  const stalled: FactoryException[] = [];
  if (!world) return { awaiting, stalled };
  for (const comp of world.compounds) {
    for (const profile of centralProfilesFor(comp)) {
      const awaitingUnits = profile.units.filter(u => u.status === 'awaiting');
      const awaitingCount = awaitingUnits.length || (awaitingNotice(profile.attention) ? 1 : 0);
      if (awaitingCount > 0) {
        awaiting.push({
          kind: 'awaiting',
          townId: comp.townId,
          townLabel: factoryLabel(comp.f),
          profile,
          runId: awaitingUnits[0]?.run.run ?? profile.runs[0]?.run,
          count: awaitingCount,
        });
      }
      const stalledUnits = profile.units.filter(u => u.status === 'stalled');
      const stalledCount = stalledUnits.length || (profile.attention && stallNotice(profile.attention) ? 1 : 0);
      if (stalledCount > 0) {
        stalled.push({
          kind: 'stalled',
          townId: comp.townId,
          townLabel: factoryLabel(comp.f),
          profile,
          runId: stalledUnits[0]?.run.run ?? profile.runs[0]?.run,
          count: stalledCount,
        });
      }
    }
  }
  const byUrgency = (a: FactoryException, b: FactoryException) => {
    const ar = a.profile.units[0] ? MOOD_RANK[a.profile.units[0].status] : MOOD_RANK.healthy;
    const br = b.profile.units[0] ? MOOD_RANK[b.profile.units[0].status] : MOOD_RANK.healthy;
    return ar - br;
  };
  awaiting.sort(byUrgency);
  stalled.sort(byUrgency);
  return { awaiting, stalled };
}
