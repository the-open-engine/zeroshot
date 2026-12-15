import { type TownId } from './repository-bindings.js';
import { createPngSnapshot } from './png-snapshot';
import { createReplayControls } from './replay-controls';
import { createZenMode } from './zen-mode';
import type { RenderLoop, WorldApp } from './app-types.js';
import { createFilterActions } from './filter-actions';
import { createCommandPalette } from './command-palette';
import type { HudActions } from './hud/hud-actions';
import { downloadRecording, showSaveStatus } from './download-recording';
import { selectOnMap } from './map-selection';
import { createRecorder } from './recorder.js';
import { AOE_BASE_HOOKS } from './render-frame.js';
import { createSkinRuntime } from './skins-runtime.js';
import { createTargetActions } from './target-actions';
import { createTimelineUI } from './timeline-ui.js';
import { createTopbar } from './topbar.js';
import type { VillageTarget } from './village-stream.js';
import { createViewport } from './viewport.js';

function bindTimelineHudActions(app: WorldApp) {
  return {
    timelineSeek: (fraction: number) => app.timeline.seek(fraction),
    timelinePlayToggle: () => app.timeline.playToggle(),
    timelineSelectWindow: (d: number) => app.timeline.selectWindow(d),
    timelineReset: () => app.timeline.resetRange(),
    replayRelease: (id: TownId) => app.timeline.replayRelease(id),
    timelineSetSpeed: (s: number) => app.timeline.setSpeed(s),
    timelineResumeFollow: () => app.replay.resume(),
    timelineToggleFollow: () => app.replay.toggleFollow(),
    timelineToggleCounters: () => app.replay.toggleCounters(),
    timelineToggleLoop: () => app.timeline.toggleLoop(),
    timelineZoomSelection: () => app.timeline.zoomSelection(),
    timelineClearTrim: () => app.timeline.clearTrim(),
    timelineSetClipLength: (seconds: number) => { app.state.recLengthS = seconds; app.hud.notifySync(); },
    timelineSetClipSize: (size: string) => { app.state.recSize = size; app.hud.notifySync(); },
    timelineStartRecording: () => {
      app.topbar.closeMenus();
      app.recorder.startRecording();
    },
    timelineStopRecording: () => app.recorder.stopRecording(),
    timelinePointerDown: (ev: Parameters<HudActions['timelinePointerDown']>[0], mode: 'in' | 'out' | 'thumb') =>
      app.timeline.pointerDown(ev, mode),
    timelinePointerMove: (ev: Parameters<HudActions['timelinePointerMove']>[0]) => app.timeline.pointerMove(ev),
    timelinePointerUp: (ev: Parameters<HudActions['timelinePointerUp']>[0]) => app.timeline.pointerUp(ev),
    timelineDoubleClick: () => app.timeline.doubleClick(),
  };
}

function navBindings(app: WorldApp) {
  return {
    fitAll: (inst?: boolean) => app.viewport.fitAll(inst),
    focusOn: (townId: TownId, inst?: boolean, st?: string) => app.viewport.focusOn(townId, inst, st),
    openInspect: (h: Parameters<HudActions['openInspect']>[0]) => selectOnMap(app, h),
    closeInspect: () => { app.state.inspect = null; app.hud.actions.redraw(); },
  };
}

function villageBindings(app: WorldApp) {
  return {
    focusWorldArea: (wx: number, wy: number, r: number, minScale?: number) => app.viewport.focusWorldArea(wx, wy, r, { minScale }),
    villageTile: (repo: string | VillageTarget, id: number) => app.state.releaseReplay ? undefined : app.village.viewTile(app.state, repo, id),
    wardByPath: (repo: string | VillageTarget, dirPath: string) => app.state.releaseReplay ? undefined : app.village.viewWard(app.state, repo, dirPath),
    jumpToSettlement: (townId: TownId) => app.viewport.jumpToSettlement(townId, app.prefs),
  };
}

function bindHudActions(
  app: WorldApp,
  loop: RenderLoop,
  applyFilters: () => void,
): HudActions {
  return {
    ...navBindings(app),
    ...villageBindings(app),
    applyFilters,
    resetFilters: () => {
      const hadFilters = app.state.onlyActive || app.state.onlyWorked24h || app.state.onlyFactories;
      if (hadFilters) app.topbar.filters.clear();
      else if (app.state.hiddenTargets.size > 0) void app.targets.clearHiddenTargets();
      else app.topbar.filters.clear();
    },
    toggleActiveFilter: () => app.topbar.filters.toggleActive(),
    toggleWorked24hFilter: () => app.topbar.filters.toggleWorked24h(),
    toggleFactoriesFilter: () => app.topbar.filters.toggleFactories(),
    loadTargetsCatalog: (force?: boolean) => app.targets.loadCatalog(force),
    setSettlementVisible: (townId: TownId, visible: boolean) => app.targets.setSettlementVisible(townId, visible),
    addTargetPath: (path: string) => app.targets.addTargetPath(path),
    removeTarget: (townId: TownId) => app.targets.removeTarget(townId),
    clearHiddenTargets: () => app.targets.clearHiddenTargets(),
    suggestTargets: (query: string) => app.targets.suggestTargets(query),
    browseTargetFolder: () => app.targets.browseTargetFolder(),
    openPalette: () => app.palette.open(),
    toggleMenu: (w) => {
      app.viewport.clearHover(true);
      app.topbar.toggleMenu(w);
      if (w === 'skin' && app.state.villageLayout === 'folders') app.village.prepareLayouts(app.state);
    },
    closeMenus: () => app.topbar.closeMenus(),
    selectSkin: (id) => void app.skins.selectSkin(id, true),
    setLabelMode: (mode) => app.topbar.filters.setLabelMode(mode),
    setVillageLayout: (mode) => app.topbar.filters.setVillageLayout(mode),
    setLightingMode: (mode) => app.topbar.filters.setLightingMode(mode),
    captureSnapshot: () => { void app.snapshot.capture(); },
    setSnapshotStamp: (enabled) => app.snapshot.setStamp(enabled),
    toggleZen: () => app.zen.toggle(),
    setTooltips: (enabled) => app.topbar.filters.setTooltips(enabled),
    reloadStatus: async () => {
      try {
        if (app.transport.refreshHistory) await app.transport.refreshHistory();
        else await app.snapshots.loadStatus();
      } catch (error) { app.hud.showError(String(error)); }
    },
    redraw: loop.redraw,
    ...bindTimelineHudActions(app),
  };
}

function wirePlaybackAndViewport(
  app: WorldApp,
  loop: RenderLoop,
  rebuildAndRender: (force: boolean) => void,
  signal?: AbortSignal,
) {
  const { dom, state, hits, still, hud, rebuildWorld } = app;
  app.timeline = createTimelineUI(dom, state, hud, {
    showRelease: (townId) => app.snapshots.showRelease(townId),
    endRelease: () => app.snapshots.endRelease(),
    resetCamera: () => app.replay.reset(),
    closeMenus: () => app.topbar.closeMenus(),
    toggleMenu: (w) => app.topbar.toggleMenu(w),
    startRecording: () => app.recorder.startRecording(),
    stopRecording: () => app.recorder.stopRecording(),
    renderPlaybackFrame: loop.renderPlaybackFrame,
    rebuildAndRender,
    cancelScheduledFrame: loop.cancelScheduledFrame,
    clearHover: (resetWarm) => app.viewport.clearHover(resetWarm),
    isReducedMotion: () => still.matches,
    redraw: loop.redraw,
  }, signal);
  const showStatus = showSaveStatus;
  const saveRecording = hud.local?.saveRecording ?? (async (blob: Blob, name: string) => downloadRecording(blob, name));
  app.recorder = createRecorder(dom.canvas, state, {
    closeMenus: () => app.topbar.closeMenus(),
    stopReplay: () => app.timeline.stopReplay(),
    startReplayLoop: (rec) => app.timeline.startReplayLoop(rec),
    syncTimelineUI: () => app.timeline.syncTimelineUI(),
    renderPlaybackFrame: loop.renderPlaybackFrame,
    redraw: loop.redraw,
    onUnsupported: showStatus,
    saveRecording,
    isReducedMotion: () => still.matches,
    resizeViewport: () => { app.viewport.resize(); },
    rebuildWorld: () => rebuildWorld(),
  });
  app.snapshot = createPngSnapshot(state, app.prefs, {
    paint: loop.paintSnapshot,
    closeMenus: () => app.topbar.closeMenus(),
    changed: () => { hud.notifySync(); app.palette?.refresh(); },
    saveRecording,
    showSaveStatus: showStatus,
  });
  app.viewport = createViewport(dom, state, hits, {
    openInspect: (h) => selectOnMap(app, h),
    closeInspect: () => { app.state.inspect = null; app.hud.actions.redraw(); },
    toggleMenu: (w) => app.topbar.toggleMenu(w),
    closeMenus: () => app.topbar.closeMenus(),
    updateNav: () => app.topbar.updateNav(),
    syncTimelineUI: () => app.timeline.syncTimelineUI(),
    togglePlay: () => app.timeline.playToggle(),
    startRecording: () => app.recorder.startRecording(),
    stopRecording: () => app.recorder.stopRecording(),
    onFilterReset() {
      rebuildWorld();
      app.topbar.updateFilters();
      app.topbar.syncEmptyState();
    },
    captureSnapshot: () => { void app.snapshot.capture(); },
    yieldCamera() {
      app.replay.yieldCamera();
      if (state.ambientAutoplay && state.tlPlaying && !state.tlRecording) {
        app.timeline.stopReplay();
      }
    },
    toggleZen: () => app.zen.toggle(),
    cycleSkin: () => app.skins.cycleSkin(),
    toggleLabels: () => app.topbar.filters.toggleLabels(),
    openPalette: () => { app.viewport.clearHover(true); app.palette.open(); },
    isReducedMotion: () => still.matches,
    redraw: loop.redraw,
  });
}

export function wireControllers(
  app: WorldApp & { snapshots: { loadStatus(): void | Promise<void> } },
  loop: RenderLoop,
  signal?: AbortSignal,
) {
  const { state, prefs, hud, rebuildWorld } = app;
  const rebuildAndRender = (forceDrawer: boolean) => {
    rebuildWorld();
    app.timeline.syncTimelineUI();
    loop.redraw();
  };
  const applyFilters = (layoutChanged = false) => {
    if (layoutChanged) {
      app.resetAuditLayout();
      // The first click has no new geometry until a tree is ready.
      if (state.villageLayout === 'dependencies' && !state.villageTrees?.size && !app.village.prepareLayouts(state)) {
        hud.notifySync();
        app.palette?.refresh();
        return;
      }
    }
    app.topbar.pruneHiddenSelection();
    rebuildWorld();
    app.timeline.syncTimelineUI();
    hud.notifySync();
    if (state.focusTownId !== '') app.viewport.focusOn(state.focusTownId, false);
    else app.viewport.fitAll(false);
    app.palette?.refresh();
  };
  app.topbar = createTopbar(state, hud, {
    filters: createFilterActions(state, prefs, applyFilters, () => {
      if (state.showTooltips === false) app.viewport?.clearHover(true);
      hud.notifySync();
      loop.redraw();
      app.palette?.refresh();
    }),
    ...navBindings(app),
  });
  app.targets = createTargetActions(state, app.transport, applyFilters);
  app.skins = createSkinRuntime(state, hud, {
    closeMenus: () => app.topbar.closeMenus(),
    clearTerrainCache: loop.clearTerrainCache,
    baseHooks: () => AOE_BASE_HOOKS,
    fetchSkins: () => app.transport.fetchSkins(),
    onCatalogChanged: () => app.palette?.refresh(),
    redraw: loop.redraw,
  });
  app.replay = createReplayControls({ state, actions: { rebuildWorld }, reducedMotion: () => app.still.matches }, prefs, () => hud.notifySync());
  app.zen = createZenMode(state, () => {
    app.topbar.closeMenus(); app.viewport.clearHover(true); hud.notifySync();
  });
  wirePlaybackAndViewport(app, loop, rebuildAndRender, signal);
  app.palette = createCommandPalette(app);
  hud.actions = bindHudActions(app, loop, applyFilters);
  return { topbar: app.topbar, targets: app.targets, viewport: app.viewport, timeline: app.timeline, skins: app.skins };
}
