/** Pure on-screen feedback for timelapse videos: the closing totals, which town a close shot is on, and the "+N" that rises from a folder as commits land in it. */
import { type TownId } from './repository-bindings.js';
import type { FactoryFrame } from './layout/types.js';
import { boxesClear, type ExclusionBox } from './label-dom.js';
import type { Floater } from './replay-types.js';

/** A folder shows what landed in it at most this often, so a busy one reads as a beat instead of a blur. */
export const TICK_S = 0.75;
/** Each "+N" rises and fades over this long: gone by the folder's next beat, so two never overlap. */
export const FLOAT_S = TICK_S;
/** The closing totals fade in over this long once the replay rests on its last moment. */
export const CARD_FADE_S = 0.4;

/** How far the opening title has faded in at clip second `s`, while the clip shows everything for `openS` seconds. */
export function openingTitle(s: number, openS: number) {
  return Math.max(0, Math.min(1, s / CARD_FADE_S, (openS - CARD_FADE_S - s) / CARD_FADE_S));
}

/** Short summaries finish the fade within the available hold, even if only the last frame fits. */
export function closingOpacity(frame: number, move: number, fps: number, last = Infinity) {
  if (frame >= last) return 1;
  const fade = Math.min(CARD_FADE_S * fps, Math.max(1, last - move));
  return Math.max(0, Math.min(1, (frame - move) / fade));
}

/** How long a range is, the way the opening title says it: hours up to two days, days up to two months, then months or years. */
export function rangeLength(ms: number) {
  const hours = Math.round(ms / 3600_000);
  if (hours < 48) return `${hours} ${hours === 1 ? 'hour' : 'hours'}`;
  const days = Math.round(ms / 86400_000);
  if (days < 60) return `${days} days`;
  const months = Math.round(days / 30.44);
  return months < 24 ? `${months} months` : `${Math.round(days / 365.25)} years`;
}

export interface ClipTotals { repositories: number; files: number; lines: number; commits: number }

/** What exists at the moment the world was built for: only repositories already founded by then count. */
export function clipTotals(compounds: { snap: FactoryFrame }[]): ClipTotals {
  const totals = { repositories: 0, files: 0, lines: 0, commits: 0 };
  for (const { snap } of compounds) {
    if (!snap.founded) continue;
    totals.repositories += 1;
    totals.lines += snap.totalLoc || 0;
    totals.commits += snap.totalCommits || 0;
    for (const folder of Object.values(snap.folders || {})) totals.files += folder.files || 0;
  }
  return totals;
}

/** How much of `curve` lies before range progress `u` (0..1). */
function landedBy(sums: Float64Array, u: number) {
  const n = sums.length - 1;
  const at = Math.max(0, Math.min(1, u)) * n;
  const i = Math.min(n - 1, Math.floor(at));
  return sums[i] + (at - i) * (sums[i + 1] - sums[i]);
}

function runningSums(curve: Float64Array) {
  const sums = new Float64Array(curve.length + 1);
  for (let i = 0; i < curve.length; i++) sums[i + 1] = sums[i] + curve[i];
  return sums;
}

export interface FloaterClip {
  /** Range progress (0..1) shown by each frame. */
  progress(frame: number): number;
  frames: number;
  fps: number;
}

type Landing = Omit<Floater, 'age'>;

/** One folder's beats: whole commits since its last beat; a fraction left over is carried to the next. */
function beats(curve: Float64Array, clip: FloaterClip, first: number, each: (frame: number, amount: number) => void) {
  const sums = runningSums(curve);
  const tick = Math.max(1, Math.round(TICK_S * clip.fps));
  let before = 0;
  let owed = 0;
  for (let frame = first; frame < clip.frames; frame += tick) {
    const now = landedBy(sums, clip.progress(frame));
    owed += now - before;
    before = now;
    const amount = Math.floor(owed + 1e-9);
    if (amount < 1) continue;
    owed -= amount;
    each(frame, amount);
  }
}

/**
 * Plans every "+N" of a clip from the work per folder (in slices of the range). Returns the ones in the air at a
 * frame. Folders of one repository take turns, so they do not all tick on the same frame.
 */
export function planFloaters(folders: Map<TownId, Map<string, Float64Array>>, clip: FloaterClip): (frame: number) => Floater[] {
  const tick = Math.max(1, Math.round(TICK_S * clip.fps));
  const life = Math.max(1, Math.round(FLOAT_S * clip.fps));
  const landings = new Map<number, Landing[]>();
  for (const [townId, repository] of folders) {
    let turn = 0;
    for (const [folder, curve] of repository) {
      const first = Math.round((tick * turn++) / repository.size);
      beats(curve, clip, first, (frame, amount) => {
        const at = landings.get(frame);
        if (at) at.push({ townId, folder, amount }); else landings.set(frame, [{ townId, folder, amount }]);
      });
    }
  }
  return (frame) => {
    const air: Floater[] = [];
    for (let born = Math.max(0, frame - life + 1); born <= frame; born++) {
      for (const landing of landings.get(born) || []) air.push({ ...landing, age: (frame - born) / life });
    }
    return air;
  };
}

/** Steps a "+N" may take off its rising spot to clear a label, nearest first: up, then aside. */
const FLOATER_NUDGES: readonly (readonly [number, number])[] = [[0, 0], [0, -1], [0, -2], [-1, 0], [1, 0], [-1, -1], [1, -1]];

/**
 * Where each "+N" box can be read: its spot, or the nearest nudge that clears every map label and
 * every floater already settled. A floater with no clear nudge is dropped (null) rather than drawn
 * over a folder or town name. Boxes are centred; earlier items win.
 */
export function settleFloaters(items: readonly ExclusionBox[], labels: readonly ExclusionBox[], nudges = FLOATER_NUDGES): ({ x: number; y: number } | null)[] {
  const taken: ExclusionBox[] = [...labels];
  return items.map(item => {
    for (const [sx, sy] of nudges) {
      const x = item.x + sx * item.w, y = item.y + sy * item.h;
      if (boxesClear(x, y, item.w, item.h, taken)) {
        taken.push({ x, y, w: item.w, h: item.h });
        return { x, y };
      }
    }
    return null;
  });
}
