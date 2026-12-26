/** Hosted factory industrial quarter: distinct architectural silhouettes, closed-when-idle roof lift, and cross-world attention summaries. */
import type { TownId } from '../../repository-bindings.js';
import { factoryLabel } from '../../factory-types.js';
import type { ScreenCamera } from '../../skin-types';
import { P } from '../../iso-primitives';
import { awaitingNotice, stallNotice } from '../../host/status';
import { MOOD_RANK } from '../../hud/run-live/run-story';
import type { Compound, World } from '../../world-types';
import type { ProfileFactory } from './model';
import { HALF_X, HALF_Y } from './zoom';

export type FactoryArchetype = 'assembly' | 'conservatory' | 'sorting';

/** Zoom range over which an idle factory's roof smoothly lifts off its walls when approached. */
export const IDLE_ROOF_LIFT_START = 0.92;
export const IDLE_ROOF_LIFT_END = 1.42;

export interface FactoryException {
  kind: 'awaiting' | 'stalled';
  townId: TownId;
  townLabel: string;
  profile: ProfileFactory;
  runId?: string;
  count: number;
}

export function isHostedFactory(item: Pick<ProfileFactory, 'factoryId'>): boolean {
  return Boolean(item.factoryId);
}

/** Deterministic architectural silhouette inferred from a factory's name and graph structure. */
export function factoryArchetype(item: Pick<ProfileFactory, 'name' | 'profile'>): FactoryArchetype {
  const name = item.name.toLowerCase();
  if (/(visitor|doc|intake|review|content|website|landing|site|blog)/.test(name)) return 'conservatory';
  if (/(triage|issue|support|audit|meta|route|router|screen|classify)/.test(name)) return 'sorting';
  const hasDelivery = item.profile.nodes.some(n => n.kind === 'delivery');
  if (!hasDelivery && item.profile.nodes.length >= 6) return 'sorting';
  return 'assembly';
}

export function profileHasAwaiting(item: ProfileFactory): boolean {
  return awaitingNotice(item.attention) || item.units.some(u => u.status === 'awaiting');
}

export function profileHasStalled(item: ProfileFactory): boolean {
  return Boolean(item.attention && stallNotice(item.attention)) || item.units.some(u => u.status === 'stalled');
}

/** True when a factory has active, stalled, awaiting-input, or repairing work right now. */
export function isLiveFactory(item: ProfileFactory): boolean {
  return item.active || item.runs.length > 0 || Boolean(item.attention);
}

function smoothstep(t: number) {
  const u = Math.max(0, Math.min(1, t));
  return u * u * (3 - 2 * u);
}

export function focusedProfileKey(state: { inspect?: { layerId?: string; itemId?: string } | null; hovered?: { layerId?: string; itemId?: string } | null }): string | null {
  if (state.inspect?.layerId === 'profiles' && state.inspect.itemId) return state.inspect.itemId;
  if (state.hovered?.layerId === 'profiles' && state.hovered.itemId) return state.hovered.itemId;
  return null;
}

/** 0 = roof wide open (courtyard exposed), 1 = roof solidly closed (quiet idle building).
 * Active/stalled/awaiting factories are always open on the map; idle hosted factories stay closed
 * unless explicitly focused/hovered or centered directly under the camera at close zoom. */
export function factoryRoofClosure(item: ProfileFactory, cam?: ScreenCamera, focusedKey?: string | null): number {
  if (!isHostedFactory(item) || isLiveFactory(item)) return 0;
  if (focusedKey && focusedKey === item.key) return 0;
  if (!cam || cam.scale <= IDLE_ROOF_LIFT_START) return 1;
  const [u, v] = P(item.x, item.y);
  const sx = u * cam.scale + cam.x;
  const sy = v * cam.scale + cam.y;
  const dist = Math.hypot(sx - cam.w * 0.5, sy - cam.h * 0.5);
  const innerR = Math.min(cam.w, cam.h) * 0.24;
  const outerR = Math.min(cam.w, cam.h) * 0.42;
  if (dist >= outerR) return 1;
  const zoomOpen = smoothstep((cam.scale - IDLE_ROOF_LIFT_START) / (IDLE_ROOF_LIFT_END - IDLE_ROOF_LIFT_START));
  const centerWeight = dist <= innerR ? 1 : 1 - smoothstep((dist - innerR) / Math.max(1, outerR - innerR));
  return 1 - zoomOpen * centerWeight;
}

/** Desired organized Industrial Avenue slot beside a village (up to 3 factories per row, aligned to isometric axes). */
export function industrialAvenueSlot(cx: number, cy: number, baseR: number, index: number, total: number): { x: number; y: number } {
  const cols = Math.min(3, Math.max(1, total));
  const col = index % cols;
  const row = Math.floor(index / cols);
  const stepX = HALF_X * 2 + 1.35;
  const stepY = HALF_Y * 2 + 1.45;
  const rowCount = Math.min(cols, total - row * cols);
  const xOffset = (col - (rowCount - 1) / 2) * stepX;
  const yBase = cy + baseR + HALF_Y + 0.85;
  return { x: cx + xOffset, y: yBase + row * stepY };
}

/** Aggregate hosted factory alerts for a village's Town Center roof flags at strategic island zoom. */
export function townCentralSignals(comp: Compound): { hasHosted: boolean; active: boolean; awaiting: boolean; stalled: boolean } {
  const list = (comp.profiles ?? []).filter(isHostedFactory);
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
    for (const profile of (comp.profiles ?? []).filter(isHostedFactory)) {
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
