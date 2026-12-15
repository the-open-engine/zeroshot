/** Timeline replay loop, scrub drag controller, and playback state mutators (rendered by React TimelineBar). */
import { type TownId } from './repository-bindings.js';
import type * as React from 'react';
import { isPhoneViewport, mapFrameInterval } from './phone-rendering';
import type { WorldDom } from './dom.js';
import type { HudStore } from './hud/hud-store';
import { playbackClock, sectionDurationMs, timelineSpan } from './timeline-state.js';
import type { TimelineActions } from './ui-types.js';
import type { AppState } from './world-types.js';

interface LoopSlots {
  playRaf: number | null;
  scrubRaf: number | null;
  /** Monotonic time up to which replay progress has been applied. */
  playLastMs: number;
  recHoldUntil: number;
  /** When the document was hidden, or null while it is visible. */
  hiddenAtMs: number | null;
}

/** A recording advances at most this much per frame so a stalled frame never skips ahead in the video. */
const RECORDING_MAX_STEP_MS = 80;

interface TimelineRuntime {
  dom: WorldDom;
  state: AppState;
  hud: HudStore;
  actions: TimelineActions;
  loops: LoopSlots;
  stopReplay(): void;
  advanceReplayFrame(now: number): void;
}

/** How long a live recording holds its closing frame. */
const REC_HOLD_MS = 650;

function handleReplayEnd(rt: TimelineRuntime, now: number) {
  const { state, actions, loops } = rt;
  state.tlFrac = state.tlOut;
  if (state.tlRecording) {
    state.tlLive = false;
    loops.recHoldUntil = now + REC_HOLD_MS;
    // The closing hold keeps the playback clock running, so a release reached at the end still plays out.
    const clock = actions.isReducedMotion?.() ? undefined : playbackClock(state);
    state.tlClock = clock?.kind === 'rate' ? { ...clock, heldS: 0 } : undefined;
    actions.renderPlaybackFrame(now, false);
    loops.playRaf = requestAnimationFrame(rt.advanceReplayFrame);
    return;
  }
  if (state.tlLoop) {
    state.tlFrac = state.tlIn;
    state.tlLive = false;
    actions.renderPlaybackFrame(now, false);
    loops.playRaf = requestAnimationFrame(rt.advanceReplayFrame);
    return;
  }
  state.tlLive = false;
  rt.stopReplay();
  actions.renderPlaybackFrame(now, false);
}

function replayFrameDeferred(state: AppState, loops: LoopSlots, now: number) {
  // Some browsers still fire throttled frames in a hidden tab. Hidden time is excluded on resume.
  if (loops.hiddenAtMs != null) return true;
  return now - loops.playLastMs < mapFrameInterval(isPhoneViewport(), state.tlRecording) - 0.5;
}

/** A live recording's closing hold: the frame stands while the playback clock keeps running. */
function holdRecordingEnd(rt: TimelineRuntime, now: number) {
  const { state, actions, loops } = rt;
  if (state.tlClock?.kind === 'rate') state.tlClock = { ...state.tlClock, heldS: (now - (loops.recHoldUntil - REC_HOLD_MS)) / 1000 };
  actions.renderPlaybackFrame(now, false);
  if (now >= loops.recHoldUntil) { actions.stopRecording(); return; }
  loops.playRaf = requestAnimationFrame(rt.advanceReplayFrame);
}

function stepReplayFrame(rt: TimelineRuntime, now: number) {
  const { state, actions, loops } = rt;
  if (!state.tlPlaying && !state.tlRecording) return;
  if (replayFrameDeferred(state, loops, now)) {
    loops.playRaf = requestAnimationFrame(rt.advanceReplayFrame);
    return;
  }
  // Visible playback follows the clock, including slow frames and the first render, so a 10 s replay
  // lasts 10 s. Each frame renders only the latest position.
  const elapsed = Math.max(0, now - loops.playLastMs);
  const dt = state.tlRecording ? Math.min(RECORDING_MAX_STEP_MS, elapsed) : elapsed;
  loops.playLastMs = now;
  const curSpan = timelineSpan(state);
  if (!curSpan) {
    if (state.tlRecording) actions.stopRecording();
    else rt.stopReplay();
    return;
  }
  if (loops.recHoldUntil > 0) { holdRecordingEnd(rt, now); return; }
  state.tlFrac += (dt / sectionDurationMs(state)) * Math.max(0.02, state.tlOut - state.tlIn);
  if (state.tlFrac >= state.tlOut) { handleReplayEnd(rt, now); return; }
  state.tlClock = actions.isReducedMotion?.() ? undefined : playbackClock(state);
  actions.renderPlaybackFrame(now, true);
  loops.playRaf = requestAnimationFrame(rt.advanceReplayFrame);
}

function applyTrackDragValue(rt: TimelineRuntime, clientX: number, scheduleScrubRender: () => void) {
  const { dom, state, hud } = rt;
  state.tlEpochMs = undefined;
  const track = dom.tlTrack;
  if (!track) return;
  const r = track.getBoundingClientRect();
  const u = r.width > 0 ? Math.max(0, Math.min(1, (clientX - r.left) / r.width)) : 0;
  if (state.tlDragMode === 'in') {
    state.tlIn = Math.max(0, Math.min(state.tlOut - 0.02, u));
    state.tlFrac = state.tlIn;
    state.tlLive = false;
  } else if (state.tlDragMode === 'out') {
    state.tlOut = Math.min(1, Math.max(state.tlIn + 0.02, u));
    state.tlFrac = state.tlOut;
    state.tlLive = false;
  } else {
    state.tlFrac = u;
    state.tlLive = false;
  }
  hud.notifySync();
  // A frame still catching up on town ground from the last position would be drawn twice with this one.
  rt.actions.cancelScheduledFrame();
  scheduleScrubRender();
}

function seekReplay(rt: TimelineRuntime, fraction: number, epochMs?: number) {
  const { state, actions, loops } = rt;
  rt.stopReplay();
  if (loops.scrubRaf != null) { cancelAnimationFrame(loops.scrubRaf); loops.scrubRaf = null; }
  state.tlEpochMs = epochMs;
  state.tlScrubbing = false; state.tlDragMode = null;
  state.tlFrac = Math.max(0, Math.min(1, fraction)); state.tlLive = false;
  actions.clearHover?.(true);
  actions.rebuildAndRender(true);
}

function buildTimelineMutators(rt: TimelineRuntime, startReplayLoop: (rec?: boolean) => void) {
  const { state, hud, actions } = rt;
  return {
    playToggle() {
      if (state.tlRecording) return;
      if (state.tlPlaying) { rt.stopReplay(); actions.redraw(); return; }
      startReplayLoop(false);
    },
    seek(fraction: number) {
      if (state.tlRecording || !Number.isFinite(fraction)) return;
      seekReplay(rt, fraction);
    },
    seekEpoch(epochMs: number) {
      if (!Number.isFinite(epochMs)) throw new Error('seek requires a finite epoch in milliseconds');
      if (state.tlRecording) throw new Error('Cannot seek while recording');
      const span = timelineSpan(state);
      const fraction = span ? (epochMs - span.minT) / (span.maxT - span.minT) : 0;
      seekReplay(rt, fraction, epochMs);
    },
    selectWindow(days: number) {
      if (state.recProgress != null) return;
      if (state.tlRecording) actions.stopRecording();
      if (state.tlPlaying) rt.stopReplay();
      actions.endRelease?.();
      state.tlEpochMs = undefined;
      state.tlWinDays = days; state.tlWinStart = null; state.tlWinEnd = null;
      state.tlIn = 0; state.tlOut = 1;
      state.tlLive = false; state.tlFrac = days === 0 ? 1.0 : 0.0;
      actions.rebuildAndRender(true);
    },
    resetRange() {
      if (state.tlRecording) actions.stopRecording();
      if (state.recProgress != null) return;
      rt.stopReplay(); state.tlScrubbing = false; state.tlDragMode = null;
      actions.endRelease?.();
      if (state.tlWinEnd != null) { state.tlWinStart = null; state.tlWinEnd = null; }
      state.tlEpochMs = undefined;
      state.tlIn = 0; state.tlOut = 1;
      state.tlWinDays = 0; state.tlLive = false; state.tlFrac = 1.0;
      actions.rebuildAndRender(true);
    },
    setSpeed(speed: number) { state.tlSpeed = speed; hud.notifySync(); },
    toggleLoop() { state.tlLoop = !state.tlLoop; hud.notifySync(); },
    zoomSelection() {
      const span = timelineSpan(state);
      if (!span) return;
      actions.closeMenus();
      if (state.tlRecording) actions.stopRecording();
      if (state.tlPlaying) rt.stopReplay();
      state.tlEpochMs = undefined;
      state.tlWinStart = span.minT + (span.maxT - span.minT) * state.tlIn;
      state.tlWinEnd = span.minT + (span.maxT - span.minT) * state.tlOut;
      state.tlWinDays = 0; state.tlIn = 0; state.tlOut = 1; state.tlFrac = 0; state.tlLive = false;
      actions.rebuildAndRender(false);
    },
    clearTrim() {
      const isCustom = state.tlWinStart != null && state.tlWinEnd != null;
      actions.closeMenus();
      if (state.tlRecording) actions.stopRecording();
      if (state.tlPlaying) rt.stopReplay();
      state.tlEpochMs = undefined;
      state.tlWinStart = null; state.tlWinEnd = null; state.tlIn = 0; state.tlOut = 1;
      if (isCustom) {
        state.tlWinDays = 0; state.tlFrac = 1;
        state.tlLive = false;
      }
      actions.rebuildAndRender(false);
    },
    doubleClick() {
      if (state.tlRecording) return;
      state.tlIn = 0; state.tlOut = 1; hud.notifySync();
    },
  };
}

function replayRelease(rt: TimelineRuntime, townId: TownId) {
  const { state, actions } = rt;
  if (state.tlRecording) return;
  rt.stopReplay();
  actions.closeMenus();
  state.onlyActive = false; state.onlyFactories = false; state.onlyWorked24h = false;
  state.tlEpochMs = undefined;
  state.focusTownId = townId;
  state.tlWinDays = 0; state.tlWinStart = null; state.tlWinEnd = null;
  state.tlIn = 0; state.tlOut = 1; state.tlFrac = 0; state.tlLive = false;
  state.recLengthS = 15;
  if (!actions.showRelease?.(townId)) state.tlWinDays = 7;
  actions.rebuildAndRender(true);
}

function disposeTimelineLoops(state: AppState, loops: LoopSlots) {
  state.tlPlaying = false;
  state.tlClock = undefined;
  state.tlScrubbing = false;
  state.tlDragMode = null;
  loops.recHoldUntil = 0;
  if (loops.playRaf != null) { cancelAnimationFrame(loops.playRaf); loops.playRaf = null; }
  if (loops.scrubRaf != null) { cancelAnimationFrame(loops.scrubRaf); loops.scrubRaf = null; }
}

function finishScrub(rt: TimelineRuntime, ev?: React.PointerEvent<HTMLDivElement>) {
  const { state, loops, actions, hud } = rt;
  if (!state.tlScrubbing) return;
  state.tlScrubbing = false;
  state.tlDragMode = null;
  if (ev?.pointerId != null) { try { ev.currentTarget.releasePointerCapture(ev.pointerId); } catch {} }
  state.lastMapInputMs = Date.now();
  if (loops.scrubRaf != null) {
    cancelAnimationFrame(loops.scrubRaf);
    loops.scrubRaf = null;
    actions.rebuildAndRender(true);
  } else {
    // The last scrub frame already laid out this date. Resume animation without blocking a pan.
    hud.notifyLive();
    actions.redraw();
  }
}

export function createTimelineUI(
  dom: WorldDom,
  state: AppState,
  hud: HudStore,
  actions: TimelineActions,
  signal?: AbortSignal,
) {
  const loops: LoopSlots = {
    playRaf: null, scrubRaf: null, playLastMs: 0, recHoldUntil: 0,
    hiddenAtMs: document.hidden ? performance.now() : null,
  };

  function stopReplay() {
    actions.clearCameraPlan?.();
    state.tlPlaying = false;
    state.tlClock = undefined;
    loops.recHoldUntil = 0;
    if (loops.playRaf != null) { cancelAnimationFrame(loops.playRaf); loops.playRaf = null; }
    hud.notifySync();
  }

  const rt: TimelineRuntime = {
    dom, state, hud, actions, loops, stopReplay,
    advanceReplayFrame: (now) => stepReplayFrame(rt, now),
  };

  function scheduleScrubRender() {
    if (loops.scrubRaf != null) return;
    loops.scrubRaf = requestAnimationFrame((ms) => { loops.scrubRaf = null; actions.renderPlaybackFrame(ms, true); });
  }

  function startReplayLoop(forRecording = false) {
    if (!timelineSpan(state)) return;
    if (forRecording || state.tlLive || state.tlFrac < state.tlIn - 0.001 || state.tlFrac >= state.tlOut - 0.005) {
      state.tlFrac = state.tlIn;
    }
    state.tlEpochMs = undefined;
    if (forRecording) {
      actions.resetCamera?.();
    } else {
      actions.clearCameraPlan?.();
      if (state.cam.userMoved && state.followAction) state.followSuspended = true;
    }
    state.tlLive = false;
    state.tlPlaying = !forRecording;
    loops.playLastMs = performance.now();
    loops.recHoldUntil = 0;
    actions.renderPlaybackFrame(loops.playLastMs, false);
    loops.playRaf = requestAnimationFrame(rt.advanceReplayFrame);
  }

  window.addEventListener('blur', () => finishScrub(rt), { signal });
  document.addEventListener('visibilitychange', () => {
    const now = performance.now();
    if (document.hidden) { loops.hiddenAtMs ??= now; return; }
    if (loops.hiddenAtMs == null) return;
    // Resume from where playback left off. A replay started while hidden resumes from now.
    loops.playLastMs = Math.min(now, loops.playLastMs + (now - loops.hiddenAtMs));
    loops.hiddenAtMs = null;
  }, { signal });

  return {
    replayRelease: (townId: TownId) => replayRelease(rt, townId),
    syncTimelineUI: () => hud.notifyLive(),
    renderMoreMenu: () => hud.notifySync(),
    stopReplay,
    startReplayLoop,
    dispose: () => disposeTimelineLoops(state, loops),
    pointerDown(ev: React.PointerEvent<HTMLDivElement>, mode: 'in' | 'out' | 'thumb') {
      if (ev.button !== 0 || state.tlRecording) return;
      ev.preventDefault();
      if (state.tlPlaying) stopReplay();
      state.tlScrubbing = true; state.tlDragMode = mode;
      actions.clearHover?.(true);
      actions.cancelScheduledFrame();
      try { ev.currentTarget.setPointerCapture(ev.pointerId); } catch {}
      applyTrackDragValue(rt, ev.clientX, scheduleScrubRender);
    },
    pointerMove(ev: React.PointerEvent<HTMLDivElement>) {
      if (state.tlScrubbing && state.tlDragMode) applyTrackDragValue(rt, ev.clientX, scheduleScrubRender);
    },
    pointerUp: (ev?: React.PointerEvent<HTMLDivElement>) => finishScrub(rt, ev),
    ...buildTimelineMutators(rt, startReplayLoop),
  };
}
