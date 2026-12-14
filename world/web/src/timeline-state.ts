/** Pure timeline span, epoch, and playback duration selectors. */
import { factoryById } from './repository-bindings.js';
import { forEachScopedActivity, scopedFactories } from './activity-model.js';
import type { AppState } from './world-types.js';
import type { ReplayClock } from './replay-types.js';
import { markerFactory, markerTimes } from './layers/markers/model';
import { parseTsMs } from './time.js';

function clampWindow(state: AppState, fullMinT: number, fullMaxT: number) {
  let minT = fullMinT;
  let maxT = fullMaxT;
  if (state.tlWinStart != null && state.tlWinEnd != null) {
    const end = Math.min(fullMaxT, state.tlWinEnd);
    if (end - state.tlWinStart >= 60000) { minT = state.tlWinStart; maxT = end; }
  } else if (state.tlWinDays > 0) {
    minT = fullMaxT - state.tlWinDays * 86400000;
  }
  return { minT, maxT, zoomed: minT > fullMinT + 60000 || maxT < fullMaxT - 60000 };
}

/** Full recorded activity extent, without slider zoom or minimum-duration rules. */
export function timelineExtent(state: AppState) {
  const { scoped } = scopedFactories(state);
  if (!scoped.length) return null;
  const range = { min: Infinity, max: -Infinity };
  forEachScopedActivity(state, (_townId, fromMs, toMs) => {
    if (fromMs < range.min) range.min = fromMs;
    if (toMs > range.max) range.max = toMs;
  });
  for (const m of markerTimes(state.markers || [])) {
    if (!scoped.includes(factoryById(state.factories, markerFactory(state.factories, m.marker)))) continue;
    range.min = Math.min(range.min, m.from);
    range.max = Math.max(range.max, m.to);
  }
  const snapNow = parseTsMs(state.lastAt);
  if (!isFinite(range.min)) return null;
  if (snapNow != null && snapNow > range.max) range.max = snapNow;
  return { minT: range.min, maxT: range.max, scoped };
}

export function timelineSpan(state: AppState) {
  // Local saved maps retain commit frames. A compact shared preview has only filter timestamps.
  if (state.startupPreview && !state.cached) return null;
  const extent = timelineExtent(state);
  if (!extent) return null;
  const span = clampWindow(state, extent.minT, extent.maxT);
  if (span.maxT - span.minT < 60000) return null;
  return { ...span, fullMinT: extent.minT, fullMaxT: extent.maxT, scoped: extent.scoped };
}

export function replayEpoch(state: AppState, span?: ReturnType<typeof timelineSpan>) {
  if (state.tlLive) return null;
  if (state.tlEpochMs != null) return state.tlEpochMs;
  if (span === undefined) span = timelineSpan(state);
  return !span ? null : span.minT + (span.maxT - span.minT) * state.tlFrac;
}

export function currentEpochMs(state: AppState) {
  return state.world && state.world.epochMs !== undefined ? state.world.epochMs : replayEpoch(state);
}

export function viewRefNow(state: AppState, nowMs = Date.now()) {
  const ep = currentEpochMs(state);
  return ep != null ? ep : nowMs;
}

export function sectionDurationMs(state: AppState) {
  const fracSpan = Math.max(0.02, state.tlOut - state.tlIn);
  return Math.max(3800, 10000 * Math.pow(fracSpan, 0.35)) / state.tlSpeed;
}


/** The clock for interactive playback at its current step: the section's duration paces it evenly. */
export function playbackClock(state: AppState): ReplayClock | undefined {
  const span = timelineSpan(state);
  const atMs = replayEpoch(state, span);
  if (!span || atMs == null) return undefined;
  return { kind: 'rate', atMs, msPerS: ((span.maxT - span.minT) * Math.max(0.02, state.tlOut - state.tlIn) * 1000) / sectionDurationMs(state) };
}

/** Seconds since the replay reached `ms`, or null while it stands still, before it gets there, or under reduced motion. */
export function secondsSinceReached(state: AppState, ms: number): number | null {
  const clock = state.tlClock;
  if (!clock || (!state.tlPlaying && !state.tlRecording)) return null;
  // `heldS` is how long a live recording has held its closing frame since the replay stopped there.
  if (clock.kind === 'rate') return clock.msPerS > 0 && clock.atMs >= ms - 1 ? Math.max(0, clock.atMs - ms) / clock.msPerS + (clock.heldS ?? 0) : null;
  // A millisecond of slack absorbs rounding where the last moving frame lands on the moment itself.
  const reached = clock.frameMs.findIndex(t => t >= ms - 1);
  return reached < 0 || reached > clock.frame ? null : (clock.frame - reached) / clock.fps;
}
