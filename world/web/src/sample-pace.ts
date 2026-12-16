/** Keep successive visible Git trees moving at a steady cadence in automatic exports. */
import type { Factory } from './factory-types.js';
import { timelineMs } from './projection-index.js';

type Pace = (progress: number) => number;

// Most of the time belongs to successive maps. The remaining third follows activity.
const SAMPLE_SHARE = 2 / 3;

/** Find when the unmodified activity clock would reach a given sample. */
function arrival(pace: Pace, fraction: number) {
  let lo = 0, hi = 1;
  for (let i = 0; i < 36; i++) {
    const mid = (lo + hi) / 2;
    if (pace(mid) < fraction) lo = mid;
    else hi = mid;
  }
  return hi;
}

/** A shared instant across several repositories is still only one visible change. */
function boundaries(repos: Factory[], start: number, end: number) {
  const times = new Set<number>();
  for (const repo of repos) {
    const frames = repo.settlement?.timeline;
    const ms = timelineMs(frames);
    if (!frames || !ms) continue;
    for (let i = 0; i < frames.length; i++) {
      if (ms[i] >= end || (ms[i + 1] ?? Infinity) <= start) continue;
      // Keep activity pacing while history is loading and for older snapshots.
      if (!frames[i].folderFiles) return [];
      if (ms[i] > start) times.add(ms[i]);
    }
  }
  return [...times].sort((a, b) => a - b);
}

/** Blend the arrival times, keeping the original continuous clock between samples.
 * Camera, map and date all use this function. The closing hold is scheduled separately. */
export function samplePace(pace: Pace, repos: Factory[], [start, end]: readonly [number, number]): Pace {
  if (!(end > start)) return pace;
  const times = boundaries(repos, start, end);
  if (times.length < 2) return pace;
  const base = [0, ...times.map(t => arrival(pace, (t - start) / (end - start))), 1];
  const last = base.length - 1;
  const steady = base.map((t, i) => t * (1 - SAMPLE_SHARE) + SAMPLE_SHARE * i / last);
  return u => {
    if (u <= 0 || u >= 1) return pace(u);
    let lo = 0, hi = last;
    while (lo + 1 < hi) {
      const mid = (lo + hi) >> 1;
      if (steady[mid] < u) lo = mid;
      else hi = mid;
    }
    const progress = (u - steady[lo]) / (steady[hi] - steady[lo]);
    return pace(base[lo] + progress * (base[hi] - base[lo]));
  };
}
