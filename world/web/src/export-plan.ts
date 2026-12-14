/** Pure timelapse export plan: which replay moment each video frame shows, and the fixed video viewport. */
import type { CameraPose } from './camera.js';

export const EXPORT_FPS = 60;
export const EXPORT_LENGTHS = [15, 30, 60];
/** The replay rests on its last moment for the closing frames, long enough to read the closing totals. */
const END_HOLD_S = 2;

export interface ExportSize { id: string; label: string; w: number; h: number; dpr: number; bitrate: number }
/** Bitrates keep the longest clip under the desktop host's 256 MiB save limit. */
export const EXPORT_SIZES: ExportSize[] = [
  { id: '1080p', label: '1080p', w: 1920, h: 1080, dpr: 1, bitrate: 12_000_000 },
  { id: '4k', label: '4K', w: 1920, h: 1080, dpr: 2, bitrate: 30_000_000 },
];

export function exportSize(id: string) {
  return EXPORT_SIZES.find(size => size.id === id) || EXPORT_SIZES[0];
}

export function exportFrameCount(lengthS: number, fps = EXPORT_FPS) {
  return Math.max(2, Math.round(lengthS * fps));
}

/** How finely the range is sliced when measuring activity. */
export const PACE_BUCKETS = 512;
/** Share of the clip that passes at an even speed however quiet the range is, so the date always moves. */
const QUIET_SHARE = 0.25;
/** A clip of a day or two spends less of itself on the quiet hours: a night without work passes in a couple of seconds. */
export const CLOSE_QUIET_SHARE = 0.1;
/** Speed changes are eased across this share of the range, so the replay never lurches. */
const PACE_EASE = 0.02;

/** A moving average, run twice for a bell-shaped ease. Keeps the total. */
function eased(curve: ArrayLike<number>, radius: number) {
  let cur = Float64Array.from(curve);
  for (let pass = 0; pass < 2 && radius > 0; pass++) {
    const next = new Float64Array(cur.length);
    for (let i = 0; i < cur.length; i++) {
      let sum = 0;
      for (let k = -radius; k <= radius; k++) sum += cur[Math.max(0, Math.min(cur.length - 1, i + k))];
      next[i] = sum / (2 * radius + 1);
    }
    cur = next;
  }
  return cur;
}

/**
 * Maps clip progress (0..1) to range progress (0..1) so screen time follows activity: each slice of the range gets an
 * even share of the quiet time plus a share of the rest in proportion to what happened in it.
 */
export function paceMap(curve: ArrayLike<number>, quietShare = QUIET_SHARE): (u: number) => number {
  const n = curve.length;
  const smooth = eased(curve, Math.round((n * PACE_EASE) / 2));
  const total = smooth.reduce((sum, v) => sum + v, 0);
  if (!n || !(total > 0)) return u => Math.max(0, Math.min(1, u));
  const reached = new Float64Array(n + 1); // Clip progress at which each slice of the range begins.
  for (let i = 0; i < n; i++) reached[i + 1] = reached[i] + quietShare / n + ((1 - quietShare) * smooth[i]) / total;
  return (u) => {
    const at = Math.max(0, Math.min(1, u)) * reached[n];
    let lo = 0;
    let hi = n - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (reached[mid + 1] < at) lo = mid + 1; else hi = mid;
    }
    const width = reached[lo + 1] - reached[lo];
    return (lo + (width > 0 ? (at - reached[lo]) / width : 0)) / n;
  };
}

/** The frame on which the replay reaches its last moment; the rest of the clip holds it. */
export function movingFrames(frames: number, fps = EXPORT_FPS, endHoldS = END_HOLD_S) {
  if (endHoldS <= 0) return Math.max(1, frames - 1);
  return Math.max(1, frames - 1 - Math.min(Math.round(endHoldS * fps), Math.floor(frames / 4)));
}

/** Timeline fraction shown by frame `i`: one paced sweep from the trim start to its end, then the closing hold. */
export function exportFrac(
  i: number,
  frames: number,
  tlIn: number,
  tlOut: number,
  pace: (u: number) => number = u => u,
) {
  return tlIn + (tlOut - tlIn) * pace(Math.min(1, i / movingFrames(frames)));
}

export function exportFracWithHold(
  i: number,
  moveFrames: number,
  tlIn: number,
  tlOut: number,
  pace: (u: number) => number = u => u,
) {
  return tlIn + (tlOut - tlIn) * pace(Math.min(1, i / Math.max(1, moveFrames)));
}

/** The same map centre in a viewport of the video's size, zoomed so everything on screen stays in the picture. */
export function exportPose(cam: CameraPose & { w: number; h: number }, size: { w: number; h: number }): CameraPose {
  const k = Math.min(size.w / Math.max(1, cam.w), size.h / Math.max(1, cam.h));
  const scale = cam.scale * k;
  const cx = (cam.w / 2 - cam.x) / cam.scale;
  const cy = (cam.h / 2 - cam.y) / cam.scale;
  return { scale, x: size.w / 2 - cx * scale, y: size.h / 2 - cy * scale };
}

/** Seconds of clip that anything brief stays on screen: an agent's half hour of work would otherwise pass in under a frame. */
export const EXPOSURE_S = 0.75;

/** Replay time frame `i` keeps in view: what the clip covered in the last `exposureS` seconds. `at` gives each frame's moment in ms. */
export function exposureMs(at: (frame: number) => number, i: number, fps = EXPORT_FPS, exposureS = EXPOSURE_S) {
  if (exposureS <= 0) return 0;
  return Math.max(0, at(i) - at(Math.max(0, i - Math.round(exposureS * fps))));
}
