/** Hold the displayed replay during input or export, then apply the newest history. */
import { townIdOf, type TownId, factoryById, factoryTownId } from './repository-bindings.js';
import type { SnapshotCallbacks } from './ui-types.js';
import type { AppState } from './world-types.js';
import type { WorldSnapshot, WorldTransport } from './types.js';
import { isActive, isRepo } from './selectors.js';
import { passesWorkFilter } from './recent-work.js';
import { replayEpoch, timelineSpan } from './timeline-state.js';
import { preserveInspection } from './snapshot-selection.js';
import { releaseSnapshot, releaseView } from './release-replay.js';
import { applyStatusPayload } from './snapshot-state.js';

function applyDefaultFocus(state: AppState, defaultFocus: number | undefined) {
  if (defaultFocus == null) return;
  const df = state.factories[defaultFocus];
  if (!df || !passesWorkFilter(state, df)) return;
  state.focusTownId = townIdOf(df);
  if (state.onlyFactories && isRepo(df)) state.onlyFactories = false;
  if (state.onlyActive && !isActive(state, df)) state.onlyActive = false;
}

/** Keep a complete map's towns and roads (a saved one, or the live one a restarting server is rebuilding) together
 * until discovery has the full layout again. Live workers, runs and their observations can appear on it immediately. */
function refreshSavedMap(previous: WorldSnapshot | undefined, data: WorldSnapshot): WorldSnapshot | undefined {
  const complete = previous && !previous.loading && (previous.cached || !previous.hydrating);
  if (!complete) return data;
  if (data.loading) return;
  if (!data.hydrating) return data;
  return { ...data, cached: true, factories: previous.factories, relations: previous.relations };
}

/** New data can widen the timeline: the replay stays on the moment it showed. */
function keepReplayDate(state: AppState, epoch: number | null) {
  const span = epoch == null ? null : timelineSpan(state);
  if (span && epoch != null) state.tlFrac = Math.max(0, Math.min(1, (epoch - span.minT) / (span.maxT - span.minT)));
}

// Keep incoming layouts off the first pan frames after a scrub and off consecutive gesture frames.
const INPUT_QUIET_MS = 200;
const HOLD_CHECK_MS = 250;

/**
 * A video exported frame by frame is planned on the data it started with, and every frame must show that same world:
 * TownId makes reorderings harmless, but history backfill, new folders and changing activity would still alter
 * the planned timeline and frame contents. Hold those data revisions until export finishes, then apply the latest.
 */
function snapshotHold(state: AppState) {
  const held = new Map<string, () => void>();
  let holds = 0;
  let disposed = false;
  let timer: ReturnType<typeof setInterval> | undefined;
  const blocked = () => holds > 0 || state.recProgress != null || state.tlScrubbing
    || (state.lastMapInputMs != null && Date.now() - state.lastMapInputMs < INPUT_QUIET_MS);
  function flush() {
    if (blocked() || disposed) return;
    clearInterval(timer); timer = undefined;
    const waiting = [...held.values()];
    held.clear();
    waiting.forEach(run => run());
  }
  return {
    pendingStatus: () => held.has('status'),
    defer(kind: string, apply: () => void) {
      if (!blocked()) {
        // A newer update can beat the next timer tick. Never replay an older snapshot over it.
        held.delete(kind);
        return false;
      }
      held.set(kind, apply);
      timer ??= setInterval(flush, HOLD_CHECK_MS);
      return true;
    },
    holdLive() {
      holds++;
      let released = false;
      return () => {
        if (released || disposed) return;
        released = true; holds--; flush();
      };
    },
    dispose() { disposed = true; held.clear(); clearInterval(timer); },
  };
}

function updateRunControls(state: AppState, data: WorldSnapshot) {
  state.lastAt = data.at ?? state.lastAt;
  state.hostRevision = data.hostRevision;
  state.expeditions = data.expeditions ?? [];
  state.expeditionTimeline = data.expeditionTimeline ?? [];
}

function snapshotHandlers(state: AppState, callbacks: SnapshotCallbacks) {
  let receivedFactories = false;
  let latestStatus: WorldSnapshot | undefined, fromSavedMap = false; // A saved preview, not a live map held through a restart.
  const hold = snapshotHold(state);
  function onStatus(data: WorldSnapshot, preview = false) {
    if (!hold.defer('status', () => applyStatus(data, preview))) applyStatus(data, preview);
  }

  function applyStatus(data: WorldSnapshot, preview = false) {
    const next = refreshSavedMap(latestStatus, data);
    if (!next) return;
    // Repos added since the saved map would otherwise open off screen. A live map held through a restart is already framed.
    const framesCamera = fromSavedMap && !!latestStatus?.cached && !next.cached;
    fromSavedMap = data.cached ? true : fromSavedMap && !!next.cached;
    latestStatus = next;
    showStatus(next, preview, framesCamera);
  }

  function showStatus(data: WorldSnapshot, preview: boolean, framesCamera: boolean) {
    if (state.releaseReplay) data = releaseSnapshot(data, state.releaseReplay);
    const firstLoad = !receivedFactories && (data.factories?.length ?? 0) > 0;
    const epoch = state.tlFrac === 1 ? null : replayEpoch(state);
    const restore = preserveInspection(state, callbacks.closeInspect);
    state.startupPreview = preview || !!data.cached;
    applyStatusPayload(state, data);
    if (preview) {
      // Shared previews carry session times for filters, without the full replay records.
      state.expeditionTimeline = [];
      state.externalAgentTimeline = [];
    }
    restore();
    keepReplayDate(state, epoch);
    if (firstLoad) {
      receivedFactories = true;
      applyDefaultFocus(state, data.defaultFocus);
    }
    callbacks.onStatusLoaded(data, firstLoad || framesCamera);
  }

  function onPush(data: WorldSnapshot, controlsOnly = false) {
    // A controls patch includes the preceding layout. Apply both if that layout is still waiting.
    if (!controlsOnly || state.releaseReplay || !callbacks.onControls || hold.pendingStatus()) return onStatus(data);
    if (hold.defer('status', () => onStatus(data))) return;
    latestStatus = data;
    updateRunControls(state, data);
    callbacks.onControls();
  }

  return { onStatus, onPush, holdLive: hold.holdLive, dispose: hold.dispose,
    showRelease(townId: TownId) {
      const factory = factoryById(state.factories, townId);
      const view = factory && releaseView(factory);
      if (!view || !latestStatus) return false;
      state.releaseReplay = view;
      state.focusTownId = townId;
      applyStatus(latestStatus);
      return Boolean(view.release);
    },
    endRelease() {
      if (!state.releaseReplay) return;
      const repo = state.releaseReplay.factory;
      state.releaseReplay = null;
      if (latestStatus) {
        state.focusTownId = factoryTownId(latestStatus.factories || [], repo);
        applyStatus(latestStatus);
      }
    },
  };
}

// Use HTTP until hydration is complete if the stream is unavailable.
const FIRST_EVENT_WAIT_MS = 150;
const POLL_MS = 2500;

function fallbackPoll<T>(fetchData: () => Promise<T>, apply: (data: T) => void, retryAfter: (data: T) => number, offline?: () => void) {
  let timer: ReturnType<typeof setTimeout>;
  let pending: Promise<void> | undefined;
  let revision = 0;
  let streaming = false;
  let stopped = false;

  function schedule(delay: number) {
    clearTimeout(timer);
    if (!stopped && !streaming && Number.isFinite(delay)) timer = setTimeout(load, delay);
  }

  async function pull() {
    const started = revision;
    let next = POLL_MS;
    try {
      const data = await fetchData();
      if (!stopped && started === revision) {
        apply(data);
        next = retryAfter(data);
      }
    } catch {
      if (!stopped && started === revision) offline?.();
    } finally {
      pending = undefined;
      schedule(next);
    }
  }

  function load() {
    if (stopped) return;
    clearTimeout(timer);
    return pending ??= pull();
  }

  return {
    load, schedule,
    push(data: T) {
      if (stopped) return;
      revision++;
      streaming = true;
      clearTimeout(timer);
      apply(data);
    },
    disconnect() {
      if (!streaming) return;
      streaming = false;
      schedule(0);
    },
    stop() { stopped = true; clearTimeout(timer); },
  };
}

export function createSnapshotController(transport: WorldTransport, state: AppState, callbacks: SnapshotCallbacks) {
  const { onStatus, onPush, showRelease, endRelease, holdLive, dispose } = snapshotHandlers(state, callbacks);
  const status = fallbackPoll(() => transport.fetchStatus(), onStatus, data => data.loading || data.hydrating ? 250 : Infinity, callbacks.onOffline);

  function start(initial?: WorldSnapshot) {
    if (initial) onStatus(initial, true);
    if (transport.subscribePush) {
      const off = transport.subscribePush({
        onStatus: onPush,
        onCapabilities: callbacks.onCapabilities,
        onVillageAtlas: callbacks.onVillageAtlas,
        onVisibility: callbacks.onVisibility,
        onDisplay: callbacks.onDisplay,
        onError: callbacks.onOffline,
      });
      return () => { dispose(); off?.(); };
    }
    const off = transport.subscribeStatus?.(status.push, open => {
      if (!open) { status.disconnect(); }
    });
    const delay = transport.subscribeStatus ? FIRST_EVENT_WAIT_MS : 0;
    status.schedule(delay);
    return () => { dispose(); status.stop(); off?.(); };
  }

  return { loadStatus: () => transport.subscribePush ? undefined : status.load(), start, showRelease, endRelease, holdLive };
}
