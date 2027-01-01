/** Thin composition root for zeroshot-world frontend (Canvas engine + React HUD). */
import { replayEpoch, timelineSpan } from './timeline-state';
import { createEmbedPlaybackController } from './embed-options.js';
import { needsLightingTick } from './lighting/mood';
import type { AppControllers, RenderLoop, WorldApp } from './app-types.js';
import { wireControllers } from './controllers';
import { collectDom } from './dom.js';
import { createHitRegistry } from './hit-testing.js';
import { depthSignature } from './hud/DepthBreadcrumb';
import { HudStore } from './hud/hud-store';
import { mountWorldHud } from './hud/WorldHud';
import { createLabelController } from './labels.js';
import { buildWorld, createWorldReplay } from './layout/world.js';
import { INTERACTIVE_GROUND_WINDOW_MS, renderScene } from './render-frame';
import { buildSkinIsoKit } from './skin-geometry';
import { createSnapshotController } from './snapshot-controller';
import { browserStorage, createPrefStore, createStore } from './store.js';
import { clearTerrainTiles, createTerrainCache } from './terrain-tiles';
import type { WorldSnapshot, WorldTransport } from './types.js';
import type { RenderEnv } from './world-types.js';
import { VillageStore } from './village-store';
import { browserFrameHost, createFrameScheduler } from './frame-scheduler';

/** Repaint at export density without borrowing the visible canvas, moving its camera, or advancing actors. */
function paintSnapshot(app: WorldApp, canvas: HTMLCanvasElement, dpr: number, time: { ms: number; nowMs: number }) {
  const cache = createTerrainCache(() => document.createElement('canvas'));
  try {
    renderScene({ ctx: canvas.getContext('2d')!, canvas, state: app.state, cam: { ...app.state.cam, dpr },
      hits: createHitRegistry(), reducedMotion: app.still.matches, nowMs: time.nowMs, capture: true },
    { terrainCache: cache, t: time.ms / 1000, skin: app.skins.getActiveSkin(), buildIsoKit: buildSkinIsoKit });
  } finally {
    for (const tile of cache.tiles.values()) tile.width = tile.height = 0;
    clearTerrainTiles(cache);
  }
}

/** Nothing is settling: keep ambient motion going, or wake once a minute for lighting that follows the clock. */
function scheduleIdle(app: WorldApp, frames: ReturnType<typeof createFrameScheduler>) {
  const { state } = app;
  const world = state.world;
  const populated = world && world.compounds.length + world.freeNodes.length + world.metas.length > 0;
  if (populated && !app.still.matches) frames.ambient();
  else {
    const lighting = needsLightingTick(state.lightingMode, state.tlLive) ? 60_000 : Infinity;
    const marker = state.tlLive ? (world?.markerNextAt ?? Infinity) - Date.now() : Infinity;
    const delay = Math.min(lighting, marker);
    if (Number.isFinite(delay)) frames.wake(Math.max(1, Math.min(delay, 2_147_483_647)));
  }
}

function advanceMarkers(app: WorldApp, nowMs: number) {
  if (app.state.tlLive && nowMs >= (app.state.world?.markerNextAt ?? Infinity)) app.rebuildWorld();
}

function createRenderLoop(app: WorldApp) {
  const { dom, ctx, state, hits, labels, still } = app;
  const terrainCache = createTerrainCache(() => document.createElement('canvas'));
  const frames = createFrameScheduler(
    { ...browserFrameHost, hidden: () => browserFrameHost.hidden() || Boolean(state.hostPaused) },
    ms => frame(ms),
  );
  let lastDepthKey = '';
  let lastFrame = { ms: 0, nowMs: 0 };
  let lastCameraMs: number | undefined;

  function frame(ms: number, nowMs = Date.now()) {
    if (app.skins && !app.skins.isInitialReady()) return;
    lastFrame = { ms, nowMs };
    advanceMarkers(app, nowMs);
    const elapsed = lastCameraMs === undefined ? 1 / 60 : (ms - lastCameraMs) / 1000;
    // Start a new flight at one frame. During motion, account for time spent drawing slow frames.
    const animatingCam = app.viewport.stepCamera(Math.min(0.25, Math.max(0, elapsed)));
    lastCameraMs = animatingCam ? ms : undefined;
    const env: RenderEnv = { ctx, canvas: dom.canvas, cam: state.cam, hits, state, nowMs, reducedMotion: still.matches };
    const groundReady = renderScene(env, {
      terrainCache,
      t: still.matches ? 0 : ms / 1000,
      skin: app.skins?.getActiveSkin(),
      buildIsoKit: buildSkinIsoKit,
      village: app.village,
    });
    const depthKey = state.cam.scale < 1.55 ? '' : depthSignature(state.villageFrames, app.viewport.visibleCamera());
    const depthChanged = depthKey !== lastDepthKey;
    if (depthChanged) {
      lastDepthKey = depthKey;
      app.hud.notifyLive();
    }
    state.lastPlacedLabels = labels.sync(state, state.cam, {
      focusOn: (townId, inst, st) => app.viewport.focusOn(townId, inst, st),
      focusWorldArea: (wx, wy, r, minScale) => app.viewport.focusWorldArea(wx, wy, r, { minScale }),
      setHovered: (h, pt) => app.viewport.setPillHover(h, pt),
      leavePill: (ev) => app.viewport.leavePill(ev),
      clearHover: () => app.viewport.clearHover(true),
      reconcileHover: () => app.viewport.reconcileHover(),
      openInspect: (h) => app.hud.actions.openInspect(h),
    });
    app.viewport.paintMinimap();
    if (state.tlRecording) app.recorder.compositeFrame();
    const interactiveWait = (state.lastMapInputMs || 0) > 0
      ? INTERACTIVE_GROUND_WINDOW_MS + 5 - (nowMs - (state.lastMapInputMs || 0))
      : 0;
    if (!animatingCam && !depthChanged && !groundReady && interactiveWait > 0) {
      frames.wake(Math.max(16, interactiveWait));
    } else {
      scheduleNext(animatingCam || depthChanged || (!groundReady && !state.tlScrubbing));
    }
  }

  function scheduleNext(settling: boolean) {
    if (document.hidden || state.hostPaused || state.tlPlaying || state.tlRecording) return;
    if (settling) frames.redraw();
    else if (!state.tlScrubbing) scheduleIdle(app, frames);
  }

  const redraw = frames.redraw;
  const cancelScheduledFrame = () => { frames.cancel(); lastCameraMs = undefined; };

  function paintNow() {
    frames.cancel();
    frame(performance.now());
  }

  function renderPlaybackFrame(ms: number, refreshDrawer: boolean, wallMs?: number) {
    app.rebuildWorld();
    app.replay.frame();
    app.timeline.syncTimelineUI();
    frames.cancel();
    frame(ms, wallMs);
  }

  return {
    redraw,
    paintNow,
    paintSnapshot: (canvas: HTMLCanvasElement, dpr: number) => paintSnapshot(app, canvas, dpr, lastFrame),
    renderPlaybackFrame,
    cancelScheduledFrame,
    clearTerrainCache: () => clearTerrainTiles(terrainCache),
  };
}

function syncVillageLayout(app: WorldApp) {
  const { state } = app;
  const focusedTree = () => state.world?.compounds.find(c => c.townId === state.focusTownId)?.f.layoutTree;
  const previousTree = focusedTree();
  if (!app.village.prepareLayouts(state)) return;
  app.resetAuditLayout();
  app.rebuildWorld();
  if (state.cam.userMoved) return;
  if (previousTree !== focusedTree()) app.viewport?.focusOn(state.focusTownId, false);
  else if (!state.cam.preserveOnRefresh && !state.focusTownId) app.viewport?.fitAll(false);
}

function syncCameraOnStatusLoad(app: WorldApp, firstLoad: boolean, hydrated = false) {
  const { state, viewport } = app;
  if ((!firstLoad && !hydrated) || state.cam.userMoved || state.cam.preserveOnRefresh || state.tlScrubbing || state.tlRecording || state.tlPlaying) return;
  if (state.focusTownId !== '') {
    viewport.focusOn(state.focusTownId, firstLoad, state.inspect?.kind === 'operation' ? state.inspect.name : undefined);
  } else {
    viewport.fitAll(firstLoad);
  }
}

function wireSnapshots(app: WorldApp, loop: RenderLoop, signal: AbortSignal) {
  const { hud, state, rebuildWorld } = app;
  let wasSettling = false;
  const embedPlayback = createEmbedPlaybackController({
    autoplay: Boolean(state.autoplay),
    hasTimeline: () => Boolean(timelineSpan(state)),
    isTimelineReady: () => Boolean(app.dom.tlBar),
    whenTimelineReady(onReady) {
      if (app.dom.tlBar) {
        const raf = requestAnimationFrame(onReady);
        return () => cancelAnimationFrame(raf);
      }
      let done = false;
      let raf = 0;
      const finish = () => {
        if (done || !app.dom.tlBar) return;
        done = true;
        observer?.disconnect();
        if (raf) cancelAnimationFrame(raf);
        onReady();
      };
      const observer = typeof MutationObserver !== 'undefined' && app.dom.hudRoot
        ? new MutationObserver(finish)
        : null;
      observer?.observe(app.dom.hudRoot, { childList: true, subtree: true });
      const checkFrame = () => {
        if (done) return;
        if (app.dom.tlBar) finish();
        else raf = requestAnimationFrame(checkFrame);
      };
      raf = requestAnimationFrame(checkFrame);
      return () => {
        done = true;
        observer?.disconnect();
        if (raf) cancelAnimationFrame(raf);
      };
    },
    isReducedMotion: () => app.still.matches,
    isPlaying: () => state.tlPlaying,
    isScrubbing: () => state.tlScrubbing,
    isRecording: () => state.tlRecording,
    setHostPaused(paused) { state.hostPaused = paused; },
    startFromBeginning() {
      state.tlFrac = state.tlIn;
      app.timeline.startReplayLoop(false);
    },
    resumePlayback() { app.timeline.startReplayLoop(false); },
    pausePlayback() { app.timeline.stopReplay(); },
    suspendRendering() { loop.cancelScheduledFrame(); },
    resumeRendering() { loop.redraw(); },
  });
  signal.addEventListener('abort', () => embedPlayback.dispose(), { once: true });
  return createSnapshotController(app.transport, state, {
    closeInspect: () => app.hud.actions.closeInspect(),
    rebuildWorld,
    onStatusLoaded(data, firstLoad) {
      app.resetAuditLayout();
      const hydrated = wasSettling && !state.hydrating;
      wasSettling = Boolean(state.hydrating);
      hud.offline = false;
      hud.savedMap = !!(state.startupPreview && data.cached);
      hud.hostLink = data.host?.toolbarLink;
      if (!state.tlScrubbing && !state.tlRecording) rebuildWorld();
      app.village.refreshLoaded();
      syncCameraOnStatusLoad(app, firstLoad, hydrated);
      app.palette.refresh();
      hud.notifyLive();
      loop.redraw();
      embedPlayback.onStatusLoaded(Boolean(data.loading));
    },
    onControls() {
      hud.notifyLive();
    },
    onCapabilities(caps) {
      state.capabilities = caps;
      if (!caps.recording && state.tlRecording) app.recorder.stopRecording();
      app.palette.refresh();
    },
    onVillageAtlas() {
      app.village.refreshLoaded(true);
      loop.redraw();
    },
    onVisibility(paused) {
      embedPlayback.onHostVisibility(paused);
    },
    onDisplay({ skin, lighting }) {
      if (skin) void app.skins.selectSkin(skin, false);
      if (lighting) {
        state.lightingMode = lighting;
        hud.notifySync();
        loop.redraw();
      }
    },
    onOffline() {
      hud.offline = true;
      hud.notifySync();
    },
  });
}

function bindAppLifecycle(
  app: WorldApp,
  loop: RenderLoop,
  lifecycle: AbortController,
  unmountHud: () => void,
  stopSnapshots?: () => void,
) {
  const { dom, hud, viewport } = app;
  const { signal } = lifecycle;
  viewport.bindEvents(signal);
  const observer = new ResizeObserver(() => {
    const resized = viewport.resize();
    const miniResized = viewport.resizeMinimap();
    if (resized) loop.paintNow();
    else if (miniResized) viewport.paintMinimap();
  });
  observer.observe(dom.canvas.parentElement!);
  observer.observe(dom.mini);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) loop.cancelScheduledFrame();
    else loop.redraw();
  }, { signal });
  app.still.addEventListener('change', loop.redraw, { signal });
  window.addEventListener('focus', loop.redraw, { signal });
  let disposed = false;
  return function dispose() {
    if (disposed) return;
    disposed = true;
    lifecycle.abort();
    observer.disconnect();
    stopSnapshots?.();
    loop.cancelScheduledFrame();
    loop.clearTerrainCache();
    app.timeline.dispose();
    app.zen.dispose();
    document.body.classList.remove('chrome-minimal');
    viewport.dispose();
    app.palette.dispose();
    app.village.dispose();
    hud.dispose();
    unmountHud();
  };
}

export function bootWorldApp(
  transport: WorldTransport, initial?: WorldSnapshot,
  onReady?: (app: WorldApp, loop: RenderLoop, signal: AbortSignal) => void,
  local?: import('./hud/hud-store').LocalPlayer,
) {
  const dom = collectDom();
  const prefs = createPrefStore(browserStorage(), window.location.search);
  const state = createStore(prefs, transport.capabilities);
  document.body.classList.toggle('chrome-minimal', state.chromeMode === 'minimal');
  const hud = new HudStore(state, transport, local);
  const lifecycle = new AbortController();
  let audit: ReturnType<typeof createWorldReplay> | undefined;
  const shell = {
    transport,
    dom,
    hud,
    ctx: dom.canvas.getContext('2d')!,
    prefs,
    state,
    hits: createHitRegistry(),
    labels: createLabelController(dom),
    still: window.matchMedia('(prefers-reduced-motion: reduce)'),
    resetAuditLayout() { audit = undefined; },
    rebuildWorld() {
      const previous = state.world;
      app.village?.prepareLayouts(state);
      const epoch = replayEpoch(state);
      audit ??= createWorldReplay(state, state.layoutCache);
      // Empty repositories and legacy snapshots without dates still show a static map.
      state.world = epoch == null ? buildWorld(state, state.layoutCache) : audit(epoch);
      app.village?.reconcileSelection(state, previous);
    },
  } satisfies Omit<WorldApp, keyof AppControllers>;
  const app = shell as WorldApp;
  const loop = createRenderLoop(app);
  // Several repositories can finish in the same turn. Route streets once
  // for that batch while ordinary zoom tiles continue streaming immediately.
  let pendingLayout: number | undefined;
  const updateVillage = () => {
    pendingLayout = undefined;
    syncVillageLayout(app);
    app.village.reconcileSelection(state, state.world);
    app.hud.notifyLive();
    app.palette?.refresh();
    loop.redraw();
    if (state.inspect && (state.inspect.kind === 'folder' || state.inspect.kind === 'ward' || state.inspect.kind === 'file')) {
    }
  };
  app.village = new VillageStore(app.transport, () => {
    if (pendingLayout !== undefined) return;
    if (state.villageLayout !== 'dependencies') return updateVillage();
    pendingLayout = requestAnimationFrame(updateVillage);
  });
  lifecycle.signal.addEventListener('abort', () => {
    if (pendingLayout !== undefined) cancelAnimationFrame(pendingLayout);
  }, { once: true });
  const snapshots = wireSnapshots(app, loop, lifecycle.signal);
  const controllers = wireControllers(Object.assign(app, { snapshots }), loop, lifecycle.signal);
  const unmountHud = mountWorldHud(hud, {
    rootEl: dom.hudRoot,
    barHost: dom.barHost,
    mapEl: dom.mapEl,
    workspaceEl: dom.workspaceEl,
  });
  controllers.viewport.resize();
  void controllers.skins.init();
  void controllers.targets.loadCatalog();
  let stopSnapshots: (() => void) | undefined;
  const startSnapshots = () => {
    if (lifecycle.signal.aborted) return;
    stopSnapshots = snapshots.start(initial);
  };
  if (controllers.skins.isInitialReady()) startSnapshots();
  else void controllers.skins.whenInitialReady().then(startSnapshots);
  onReady?.(app, loop, lifecycle.signal);
  return bindAppLifecycle(app, loop, lifecycle, unmountHud, () => stopSnapshots?.());
}
