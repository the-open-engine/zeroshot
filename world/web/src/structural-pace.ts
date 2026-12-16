/** Give a viewer time to compare the map on either side of a major change. */
import type { Factory, Frame } from './factory-types.js';
import { timelineMs } from './projection-index.js';

type Pace = (progress: number) => number;
type Counts = Record<string, number>;
interface Change { at: number; width: number; extra: number }

// Times are in seconds of the original activity-paced clip. Even in a dense
// history the surrounding footage can run at most 25% faster.
const READ_SECONDS = 0.7;
const MAX_SHARE = 0.2;

function lost(from: Counts, to: Counts) {
  let sum = 0;
  for (const [name, value] of Object.entries(from)) {
    sum += Math.max(0, value - (Object.hasOwn(to, name) ? to[name] : 0));
  }
  return sum;
}

function size(frame: Frame, files: boolean) {
  return files ? Object.values(frame.folderFiles ?? {}).reduce((a, b) => a + b, 0) : frame.totalLoc ?? 0;
}

/** Invert a monotone timeline, including trimmed ranges and activity weighting. */
function inverse(clock: Pace, value: number) {
  if (value <= 0 || value >= 1) return Math.max(0, Math.min(1, value));
  let lo = 0, hi = 1;
  for (let i = 0; i < 36; i++) {
    const mid = (lo + hi) / 2;
    if (clock(mid) < value) lo = mid;
    else hi = mid;
  }
  return hi;
}

function changesIn(repo: Factory, range: readonly [number, number], secondsAt: (ms: number) => number) {
  const frames = repo.settlement?.timeline;
  const ms = timelineMs(frames);
  if (!frames || !ms) return [];
  const [start, end] = range;
  const visible = frames.filter((_, i) => ms[i] <= end && (ms[i + 1] ?? Infinity) > start);
  const files = !visible.some(frame => size(frame, false) > 0);
  const peak = visible.reduce((max, frame) => Math.max(max, size(frame, files)), 0);
  const changes: Change[] = [];
  for (let i = 1; i < frames.length; i++) {
    if (!(ms[i] > start && ms[i] < end)) continue;
    const prev = frames[i - 1], next = frames[i];
    // Older snapshots cannot distinguish a deleted folder from unmeasured code.
    if (!prev.folderFiles || !next.folderFiles) continue;
    const a = files ? prev.folderFiles : prev.folderLoc;
    const b = files ? next.folderFiles : next.folderLoc;
    const local = Math.max(size(prev, files), size(next, files));
    if (!a || !b || !(local > 0 && peak > 0)) continue;
    // Count a move once. The geometric mean balances a change's importance
    // at the time against its size in the whole film, especially at founding.
    const share = Math.max(lost(a, b), lost(b, a)) / Math.sqrt(peak * local);
    if (share < 1 / 8) continue;
    const at = secondsAt(ms[i]);
    const shortest = Math.min(at - secondsAt(ms[i - 1]), secondsAt(ms[i + 1] ?? end) - at);
    const target = READ_SECONDS * Math.min(1, share * 3);
    if (shortest > 0 && shortest < target) {
      changes.push({ at, width: Math.min(shortest, READ_SECONDS / 2), extra: 2 * (target - shortest) });
    }
  }
  return changes;
}

/** Spend a bounded part of the running time easing through structural changes.
 * The clock, camera and labels all read the same strictly increasing map. */
export function structuralPace(pace: Pace, repos: Factory[], range: readonly [number, number], seconds: number): Pace {
  const [start, end] = range;
  if (!(end > start && seconds > 0)) return pace;
  const secondsAt = (ms: number) => seconds * inverse(pace, (ms - start) / (end - start));
  const candidates = repos.flatMap(repo => changesIn(repo, range, secondsAt));
  if (!candidates.length) return pace;

  // One slowdown for a burst, even when several repositories change together.
  const changes: Change[] = [];
  for (const change of candidates.sort((a, b) => b.extra - a.extra || a.at - b.at)) {
    if (changes.every(c => Math.abs(c.at - change.at) >= READ_SECONDS * 2)) changes.push(change);
  }
  const total = changes.reduce((n, c) => n + c.extra, 0);
  const share = Math.min(MAX_SHARE, total / seconds);
  const stretched = (t: number) => {
    let elapsed = t * (1 - share);
    for (const { at, width, extra } of changes) {
      const u = Math.max(0, Math.min(1, (seconds * t - at + width) / (2 * width)));
      elapsed += share * (extra / total) * u * u * (3 - 2 * u);
    }
    return elapsed;
  };
  return t => pace(inverse(stretched, t));
}
