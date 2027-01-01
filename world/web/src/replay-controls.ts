/** Owns replay camera consent and persisted recording options across every UI entry point. */
import { cameraman } from './cameraman';
import { EXPORT_FPS } from './export-plan';
import { footprintSources } from './layout/world';
import { planClip, type PlanningStage } from './replay-plan';
import type { PrefStore } from './store';
import { sectionDurationMs } from './timeline-state';

export function createReplayControls(stage: PlanningStage, prefs: PrefStore, changed: () => void) {
  const { state } = stage;
  let film: ReturnType<typeof cameraman> | undefined;
  let count = 0;
  let key = '';
  let sources: unknown[] = [];
  /** What the plan is drawn from: the town footprints and the activity it follows. Any change replans, which lays out no world. */
  const sourcesOf = () => [...footprintSources(state), state.factories, state.expeditionTimeline, state.externalAgentTimeline];
  function clearPlan() { film = undefined; key = ''; state.shot = undefined; }
  function reset() { clearPlan(); state.followSuspended = false; }
  function setFollow(enabled: boolean) {
    state.followAction = enabled;
    prefs.writeBool('zf.followAction', enabled);
    reset();
    if (enabled) state.cam.userMoved = false;
    // Cancel any remaining camera interpolation before handing control to a gesture.
    state.cam.targetX = state.cam.x; state.cam.targetY = state.cam.y; state.cam.targetScale = state.cam.scale;
    changed();
  }
  function frame() {
    if (state.recProgress != null) return; // The export's cameraman owns these frames.
    if (!state.followAction || state.followSuspended || (!state.tlPlaying && !state.tlRecording)) { clearPlan(); return; }
    const signature = [state.tlIn, state.tlOut, state.tlWinDays, state.tlWinStart, state.tlWinEnd,
      state.tlSpeed, state.focusTownId, state.cam.w, state.cam.h, stage.reducedMotion?.()].join('/');
    const now = sourcesOf();
    if (signature !== key || now.some((source, i) => source !== sources[i])) {
      // Interactive plans read town footprints and activity, never a rebuilt world, so planning leaves the shown moment alone.
      const frames = Math.max(2, Math.ceil(sectionDurationMs(state) / 1000 * EXPORT_FPS));
      const plan = planClip(stage, frames, state.cam, true);
      count = plan.shots?.count || 0;
      film = plan.shots && cameraman(state, plan.shots);
      key = signature; sources = now;
    }
    const u = Math.max(0, Math.min(1, (state.tlFrac - state.tlIn) / Math.max(0.001, state.tlOut - state.tlIn)));
    film?.(u * (count - 1));
  }
  return {
    frame, reset, clearPlan,
    toggleFollow: () => setFollow(!state.followAction),
    resume() { reset(); state.cam.userMoved = false; changed(); },
    yieldCamera() {
      if (state.followSuspended || !state.followAction) return;
      if (!state.tlPlaying && !state.tlRecording && state.tlLive) return;
      clearPlan(); state.followSuspended = true;
      state.cam.targetX = state.cam.x; state.cam.targetY = state.cam.y; state.cam.targetScale = state.cam.scale;
      changed();
    },
    toggleCounters() { state.recCounters = !state.recCounters; prefs.writeBool('zf.recCounters', state.recCounters); changed(); },
  };
}
