/** Canvas viewport controller: camera focus/fit, resize, minimap, and pointer/wheel/keyboard input. */
import { type TownId, factoryById } from './repository-bindings.js';
import { createViewportResizer, resizeMinimapView, viewportMetrics, visibleMapCamera } from './viewport-size';
import { isSnapshotShortcut } from './snapshot-composite';
import { passesWorkFilter } from './recent-work.js';
import type { WorldDom } from './dom.js';
import type { PrefStore } from './store.js';
import type { Navigation, ViewportActions } from './ui-types.js';
import type { AppState, HitRegistry, Selection } from './world-types.js';
import { FIT_ALL_MAX_SCALE, FOCUS_MAX_SCALE, applyCameraGoal, cancelCameraMotion, areaToCamera, boundsToCamera, stationCamera, stepCamera, type Bounds } from './camera.js';
import { hitAt } from './hit-testing.js';
import { createMapHover } from './hover-tip.js';
import { createHudTooltip } from './hud-tooltip.js';
import type { PillHoverPoint } from './label-dom.js';
import { createMinimapPainter, shouldShowMinimap } from './minimap.js';
import { isActive, isRepo, visibleTownIds } from './selectors.js';
import { isCollapsedDiscovered, isSettlementHidden, settlementTargetKey } from './target-visibility.js';
import { timelineSpan } from './timeline-state.js';
import { districtZoomMinScale, districtZoomRadius, wardZoomMinScale } from './village-model.js';
import { bindMinimapInput } from './minimap-input';
import { radarExpiryDelay } from './minimap-radar';
import { activePulseEvents } from './layers/pipeline/events';
import { bindStageInput } from './viewport-input.js';

type MapHover = ReturnType<typeof createMapHover>;
interface FocusAreaOpts { instant?: boolean; minScale?: number }
interface ViewportContext extends Pick<Navigation, "focusOn" | "fitAll"> {
  dom: WorldDom; state: AppState; hits: HitRegistry; actions: ViewportActions; hover: MapHover;
  clearHover(resetWarm?: boolean): void;
  focusWorldArea(wx: number, wy: number, worldRadius: number, opts?: boolean | FocusAreaOpts): void; refocus(): void;
  isFocusGuarded(): boolean;
}

function handleTrimHotkey(ev: KeyboardEvent, state: AppState, actions: ViewportActions) {
  if (state.tlRecording) return false;
  if (ev.key === '[') {
    state.tlIn = Math.max(0, Math.min(state.tlOut - 0.02, state.tlLive ? 1 : state.tlFrac));
    actions.syncTimelineUI();
    return true;
  }
  if (ev.key === ']') {
    state.tlOut = Math.min(1, Math.max(state.tlIn + 0.02, state.tlLive ? 1 : state.tlFrac));
    actions.syncTimelineUI();
    return true;
  }
  return false;
}

function toggleReplayRecord(state: AppState, actions: ViewportActions) {
  if (state.tlRecording) actions.stopRecording(); else actions.startRecording();
}

function handleTimelineHotkey(ev: KeyboardEvent, state: AppState, actions: ViewportActions) {
  if (!timelineSpan(state)) return false;
  if (ev.key === ' ') {
    ev.preventDefault();
    if (!state.tlRecording) actions.togglePlay();
    return true;
  }
  const minimal = state.chromeMode === 'minimal';
  if (!minimal && handleTrimHotkey(ev, state, actions)) return true;
  if (ev.metaKey || ev.ctrlKey) return false;
  const low = ev.key.toLowerCase();
  if (low === 'l' && !state.tlLive) { state.tlLoop = !state.tlLoop; actions.syncTimelineUI(); return true; }
  if (!minimal && low === 'r') { toggleReplayRecord(state, actions); return true; }
  return false;
}

function handleArrowNavigation(ev: KeyboardEvent, state: AppState, actions: Pick<Navigation, 'focusOn' | 'openInspect'>) {
  const vis = visibleTownIds(state);
  if (!vis.length) return;
  const cur = vis.indexOf(state.focusTownId);
  if (ev.key === 'ArrowRight') {
    const next = vis[(cur + 1) % vis.length];
    actions.focusOn(next); actions.openInspect({ kind: 'factory', townId: next });
  } else if (ev.key === 'ArrowLeft') {
    const prev = vis[cur <= 0 ? vis.length - 1 : cur - 1];
    actions.focusOn(prev); actions.openInspect({ kind: 'factory', townId: prev });
  }
}

function handleEscapeKey(state: AppState, actions: ViewportActions, fitAll: Navigation["fitAll"]) {
  if (state.zenMode) actions.toggleZen?.();
  else if (state.tlRecording) actions.stopRecording();
  else if (state.activePop) actions.closeMenus();
  else if (state.inspect) actions.closeInspect();
  else if (state.focusTownId !== '') fitAll();
}

function resolveFolderDistrict(state: AppState, townId: TownId | undefined, name: string | undefined) {
  if (townId == null || !name) return null;
  const comp = state.world?.compounds.find(c => c.townId === townId);
  const d = comp?.districts.find(item => item.name === name);
  return comp && d ? { comp, d } : null;
}

function folderArea(state: AppState, townId: TownId | undefined, folder: unknown): [number, number, number, number] | null {
  const raw = folder as { name?: string; x?: number; y?: number; radius?: number } | undefined;
  const matched = resolveFolderDistrict(state, townId, raw?.name);
  if (matched) {
    const { comp, d } = matched;
    return [d.x, d.y, districtZoomRadius(comp, d), districtZoomMinScale(comp, d)];
  }
  return typeof raw?.x === 'number' && typeof raw?.y === 'number'
    ? [raw.x, raw.y, Math.max(1.45, (raw.radius || 1) + 0.35), 2.1]
    : null;
}

function dblClickArea(state: AppState, h: ReturnType<typeof hitAt>): [number, number, number, number] | null {
  if (!h) return null;
  if (h.quarter) {
    const q = h.quarter;
    const style = q.interior?.style;
    const mult = style === 'building' ? 0.85 : style === 'crate' ? 2.4 : q.kind === 'ward' ? 0.95 : 1.35;
    const minScale = q.kind === 'ward' ? wardZoomMinScale(q) : 3.6;
    return [q.wx, q.wy, Math.max(0.012, q.worldR * mult), minScale];
  }
  if (h.kind === 'folder') return folderArea(state, h.townId, h.folder);
  return null;
}

function primaryDistrictArea(state: AppState, townId: TownId): [number, number, number, number] | null {
  const comp = state.world?.compounds.find(c => c.townId === townId);
  if (!comp?.districts.length) return null;
  const top = [...comp.districts].sort((a, b) => (b.locAtT - a.locAtT) || (b.filesAtT - a.filesAtT))[0];
  return [top.x, top.y, districtZoomRadius(comp, top), districtZoomMinScale(comp, top)];
}

function handleDblClickHit(ctx: ViewportContext, h: ReturnType<typeof hitAt>) {
  const area = dblClickArea(ctx.state, h);
  if (area) { ctx.focusWorldArea(area[0], area[1], area[2], { minScale: area[3] }); return; }
  if (h && h.townId != null && h.townId !== '') {
    if (h.kind === 'factory' && ctx.state.focusTownId === h.townId && ctx.state.cam.scale >= 1.0) {
      const distArea = primaryDistrictArea(ctx.state, h.townId);
      if (distArea) { ctx.focusWorldArea(distArea[0], distArea[1], distArea[2], { minScale: distArea[3] }); return; }
    }
    ctx.focusOn(h.townId);
  } else {
    ctx.fitAll();
  }
}

function bindPointerEvents(ctx: ViewportContext, signal?: AbortSignal) {
  const { dom, state, hits, actions } = ctx;
  const resetGestures = bindStageInput({
    dom, state, hits, actions,
    clearHover: ctx.clearHover,
    onHoverMove: ev => ctx.hover.onPointerMove(ev),
    isFocusGuarded: ctx.isFocusGuarded,
  }, signal);
  dom.canvas.addEventListener('pointerleave', ev => {
    if (ev.pointerType === 'touch') return;
    if (ev.relatedTarget instanceof Element && ev.relatedTarget.closest('.wl')) return;
    ctx.hover.clear(false);
  }, { signal });
  window.addEventListener('blur', () => { resetGestures(); ctx.clearHover(true); }, { signal });
  document.addEventListener('pointerleave', ev => { if (ev.pointerType !== 'touch') ctx.clearHover(true); }, { signal });
  dom.canvas.tabIndex = 0;
  dom.canvas.setAttribute('aria-label', 'Repository map. Use arrow keys to select a settlement.');
  dom.canvas.addEventListener('dblclick', ev => {
    if (ctx.isFocusGuarded()) return;
    const b = dom.canvas.getBoundingClientRect();
    ctx.clearHover(true);
    handleDblClickHit(ctx, hitAt(hits, ev.clientX - b.left, ev.clientY - b.top, state.cam));
  }, { signal });
  bindMinimapInput({ canvas: dom.mini, cam: state.cam, projection: () => state.minimapProj,
    clearHover: () => ctx.clearHover(true), onNavigate: () => actions.yieldCamera?.(), redraw: actions.redraw }, signal);
}

function isPaletteShortcut(ev: KeyboardEvent, typing: boolean) {
  if ((ev.metaKey || ev.ctrlKey) && ev.key.toLowerCase() === 'k') return true;
  return !typing && !ev.metaKey && !ev.ctrlKey && !ev.altKey && ev.key === '/';
}

function isSkinCycleHotkey(ev: KeyboardEvent) {
  return ev.key.toLowerCase() === 's' && !ev.metaKey && !ev.ctrlKey && !ev.altKey;
}

function isLabelToggleHotkey(ev: KeyboardEvent) {
  return ev.key.toLowerCase() === 'l' && !ev.metaKey && !ev.ctrlKey && !ev.altKey;
}

function isTyping(ev: KeyboardEvent) {
  return Boolean(ev.target instanceof Element && ev.target.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])'));
}

function handleZenHotkey(ev: KeyboardEvent, actions: ViewportActions) {
  if (ev.key.toLowerCase() !== 'z' || ev.metaKey || ev.ctrlKey || ev.altKey) return false;
  if (!ev.repeat) actions.toggleZen?.();
  return true;
}

function handleMapHotkey(ev: KeyboardEvent, ctx: ViewportContext) {
  const { state, actions, focusOn } = ctx;
  const minimal = state.chromeMode === 'minimal';
  if (!minimal && handleZenHotkey(ev, actions)) return;
  if (!minimal && isSkinCycleHotkey(ev)) { actions.cycleSkin?.(); return; }
  if (handleTimelineHotkey(ev, state, actions)) return;
  if (!minimal && isLabelToggleHotkey(ev)) { actions.toggleLabels?.(); return; }
  handleArrowNavigation(ev, state, { focusOn, openInspect: actions.openInspect });
}

function ownsSpaceKey(ev: KeyboardEvent) {
  return ev.key === ' ' && ev.target instanceof Element
    && Boolean(ev.target.closest('button, a[href], summary, [role="button"], [role="switch"], [role="tab"]'));
}

function bindKeyboardEvents(ctx: ViewportContext, signal?: AbortSignal) {
  const { state, actions, fitAll } = ctx;
  window.addEventListener('keydown', ev => {
    if (state.chromeMode === 'minimal') return;
    if (isSnapshotShortcut(ev, isTyping(ev))) {
      ev.preventDefault(); ev.stopImmediatePropagation();
      if (!ev.repeat) actions.captureSnapshot?.();
      return;
    }
    if (!isPaletteShortcut(ev, isTyping(ev))) return;
    ev.preventDefault(); ev.stopImmediatePropagation();
    if (!ev.repeat) actions.openPalette();
  }, { capture: true, signal });
  window.addEventListener('keydown', ev => {
    if (ev.defaultPrevented) return;
    const typing = isTyping(ev);
    if (ev.key === 'Escape') { ctx.clearHover(true); handleEscapeKey(state, actions, fitAll); return; }
    if (typing || ownsSpaceKey(ev)) return;
    handleMapHotkey(ev, ctx);
  }, { signal });
}

function jumpToSettlementView(ctx: ViewportContext, townId: TownId, prefs: PrefStore) {
  const { state, actions, focusOn } = ctx;
  const f = factoryById(state.factories, townId);
  if (!f) return;
  const refilter = revealSettlement(state, f, prefs);
  if (refilter) actions.onFilterReset();
  focusOn(townId);
  actions.openInspect({ kind: 'factory', townId });
}

function revealSettlement(state: AppState, f: AppState['factories'][number], prefs: PrefStore) {
  let refilter = false;
  if (isSettlementHidden(state, f)) {
    if (f.repoRoot) state.hiddenTargets.delete(f.repoRoot);
    state.hiddenTargets.delete(f.factory);
    refilter = true;
  }
  if (isCollapsedDiscovered(state, f, isActive)) {
    const key = settlementTargetKey(f);
    if (key) state.shownAutoTargets.add(key);
    refilter = true;
  }
  if (!passesWorkFilter(state, f)) { state.onlyWorked24h = false; prefs.writeBool('zf.onlyWorked24h', false); refilter = true; }
  if (state.onlyFactories && isRepo(f)) { state.onlyFactories = false; prefs.writeBool('zf.onlyFactories', false); refilter = true; }
  if (state.onlyActive && !isActive(state, f)) { state.onlyActive = false; prefs.writeBool('zf.onlyActive', false); refilter = true; }
  return refilter;
}

function paintMinimapView(
  dom: WorldDom,
  state: AppState,
  paintMinimap: ReturnType<typeof createMinimapPainter>,
  reducedMotion: boolean,
) {
  if (!dom.miniBox || !dom.mini) return null;
  const visible = state.chromeMode !== 'minimal' && shouldShowMinimap(state.world, state.cam);
  const wasVisible = dom.miniBox.classList.contains('show');
  if (visible !== wasVisible) dom.miniBox.classList.toggle('show', visible);
  if (visible && (!wasVisible || !dom.mini.width || !dom.mini.height)) resizeMinimapView(dom, state);
  const nowMs = Date.now();
  const merges = state.tlLive ? activePulseEvents(state, nowMs).filter(e => e.kind === 'merge') : [];
  state.minimapProj = paintMinimap({
    world: state.world, cam: state.cam, width: dom.mini.width, height: dom.mini.height,
    visible, tokens: state.activeSkin?.tokens?.minimap, nowMs, reducedMotion,
    merges: merges.map(e => e.townId),
  });
  return visible && reducedMotion ? radarExpiryDelay(state.world, merges, nowMs) : null;
}

function initHoverPair(dom: WorldDom, state: AppState, hits: HitRegistry, actions: ViewportActions) {
  let hudTip: ReturnType<typeof createHudTooltip> | null = null;
  const hover = createMapHover(dom, state, hits, {
    redraw: actions.redraw,
    onMapTipShow: () => { hudTip?.hide(true); actions.onMapTipShow?.(); },
  });
  hudTip = createHudTooltip(document, {
    onShow: () => hover.clear(true),
    isEnabled: () => state.showTooltips !== false,
  });
  const clearHover = (resetWarm = true) => {
    hover.clear(resetWarm);
    if (resetWarm) hudTip?.hide(true);
  };
  return { hover, clearHover, destroy: () => { clearHover(true); hudTip?.destroy(); } };
}

function createMinimapRepainter(dom: WorldDom, state: AppState, actions: ViewportActions) {
  const paintMinimap = createMinimapPainter(dom.mini.getContext('2d')!);
  let expiryTimer: ReturnType<typeof setTimeout> | undefined;
  return {
    paint() {
      clearTimeout(expiryTimer);
      const delay = paintMinimapView(dom, state, paintMinimap, actions.isReducedMotion());
      if (delay != null) expiryTimer = setTimeout(actions.redraw, delay);
    },
    dispose() { clearTimeout(expiryTimer); },
  };
}

export function createViewport(dom: WorldDom, state: AppState, hits: HitRegistry, actions: ViewportActions) {
  const minimap = createMinimapRepainter(dom, state, actions);
  const { hover, clearHover, destroy: destroyHover } = initHoverPair(dom, state, hits, actions);
  let refitFocus: (() => boolean | void) | null = null;
  let focusGuardUntil = 0;

  function fitAll(instant = false) {
    refitFocus = null; state.cam.preserveOnRefresh = false;
    state.focusTownId = ''; state.cam.userMoved = false;
    clearHover(true);
    if (!state.world) return;
    const b = state.world.bounds;
    applyCameraGoal(state.cam, boundsToCamera({ x1: b.minX, y1: b.minY, x2: b.maxX, y2: b.maxY, topZ: b.topZ }, viewportMetrics(dom, state), FIT_ALL_MAX_SCALE), instant || actions.isReducedMotion());
    actions.syncTimelineUI(); actions.updateNav(); actions.redraw();
  }

  function focusOn(townId: TownId, instant = false, stationName?: string) {
    refitFocus = null; state.cam.preserveOnRefresh = false;
    clearHover(true);
    if (!state.world) return;
    const comp = state.world.compounds.find(c => c.townId === townId) || state.world.metas.find(m => m.townId === townId);
    if (!comp) { fitAll(instant); return; }
    if (!instant) focusGuardUntil = Date.now() + 450;
    state.focusTownId = townId; state.cam.userMoved = false;
    const station = 'stations' in comp ? comp.stations?.find(st => st.group.name === stationName) : undefined;
    const vp = viewportMetrics(dom, state);
    applyCameraGoal(state.cam, station ? stationCamera(station, vp) : boundsToCamera(comp.bounds, vp, FOCUS_MAX_SCALE), instant || actions.isReducedMotion());
    actions.syncTimelineUI(); actions.updateNav(); actions.redraw();
  }

  function focusWorldArea(wx: number, wy: number, worldRadius: number, opts?: boolean | FocusAreaOpts) {
    const instant = typeof opts === 'boolean' ? opts : Boolean(opts?.instant);
    const minScale = typeof opts === 'object' ? opts.minScale : undefined;
    refitFocus = () => focusWorldArea(wx, wy, worldRadius, { instant: true, minScale });
    state.cam.preserveOnRefresh = true;
    clearHover(true);
    if (!instant) focusGuardUntil = Date.now() + 450;
    state.cam.userMoved = false;
    applyCameraGoal(state.cam, areaToCamera(wx, wy, worldRadius, viewportMetrics(dom, state), { maxScale: 160, minScale }), instant || actions.isReducedMotion());
    actions.redraw();
  }

  function focusBounds(resolve: () => Bounds | undefined, instant = false) {
    const bounds = resolve();
    if (!bounds) return false;
    refitFocus = () => focusBounds(resolve, true);
    clearHover(true);
    state.cam.userMoved = false; state.cam.preserveOnRefresh = true;
    applyCameraGoal(state.cam, boundsToCamera(bounds, viewportMetrics(dom, state), 1.48), instant || actions.isReducedMotion());
    actions.redraw();
    return true;
  }

  function refocus() {
    if (refitFocus && state.cam.preserveOnRefresh && refitFocus() !== false) return;
    if (state.focusTownId !== '') focusOn(state.focusTownId, true, state.inspect?.kind === 'operation' ? state.inspect.name : undefined);
    else fitAll(true);
  }

  const manual = <A extends unknown[], R>(act: (...args: A) => R) => (...args: A): R => { actions.yieldCamera?.(); return act(...args); };
  const navigation = { focusOn: manual(focusOn), fitAll: manual(fitAll), focusWorldArea: manual(focusWorldArea), focusBounds: manual(focusBounds) };
  const ctx = { dom, state, hits, actions, hover, clearHover, ...navigation, refocus, isFocusGuarded: () => Date.now() < focusGuardUntil };
  const resize = createViewportResizer(dom, state, { refocus, redraw: actions.redraw });
  return {
    ...navigation, clearHover,
    setPillHover: (hit: Selection | null, pt?: PillHoverPoint) => hover.setPillHover(hit, pt),
    leavePill: (ev: MouseEvent) => hover.leavePill(ev),
    reconcileHover: () => hover.reconcile(),
    jumpToSettlement: (townId: TownId, prefs: PrefStore) => jumpToSettlementView(ctx, townId, prefs),
    resize,
    visibleCamera: () => visibleMapCamera(dom, state),
    resizeMinimap: () => resizeMinimapView(dom, state),
    paintMinimap: minimap.paint,
    stepCamera: (dt: number) => stepCamera(state.cam, dt, actions.isReducedMotion()),
    bindEvents(signal?: AbortSignal) { bindPointerEvents(ctx, signal); bindKeyboardEvents(ctx, signal); },
    dispose() { minimap.dispose(); destroyHover(); },
  };
}
