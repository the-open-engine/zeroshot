/** DOM pointer gesture (pan, pinch-zoom, tap) and wheel zoom controller for the map stage. */
import { bindTrackpadPinch } from './trackpad-gestures';
import { cancelCameraMotion } from './camera.js';
import { clampCameraScale, createCanvasGestureSession, easeWheelZoom, zoomCameraAt, type PointerSample } from './canvas-gestures.js';
import { createScrollZoomGuard, type ScrollZoomGuard } from './embed-options.js';
import type { WorldDom } from './dom.js';
import { hitAt } from './hit-testing.js';
import { HUD_HOVER_GUARD } from './hover-tip.js';
import { toScreen } from './iso-primitives.js';
import type { ViewportActions } from './ui-types.js';
import type { AppState, HitRegistry } from './world-types.js';

const OVERVIEW_RELEASE_SCALE = 0.58;

export interface StageInputContext {
  dom: WorldDom;
  state: AppState;
  hits: HitRegistry;
  actions: ViewportActions;
  clearHover(resetWarm?: boolean): void;
  onHoverMove(ev: PointerEvent): void;
  isFocusGuarded(): boolean;
}

function canvasPointerSample(canvas: HTMLCanvasElement, ev: PointerEvent): PointerSample {
  const b = canvas.getBoundingClientRect();
  return { id: ev.pointerId, x: ev.clientX - b.left, y: ev.clientY - b.top, type: ev.pointerType || 'mouse', time: ev.timeStamp };
}

function handleCanvasTap(ctx: StageInputContext, x: number, y: number) {
  const { state, hits, actions } = ctx;
  const h = hitAt(hits, x, y, state.cam);
  if (!h) { if (state.inspect && !ctx.isFocusGuarded()) actions.closeInspect(); return; }
  ctx.clearHover(true);
  actions.openInspect(h);
}

function releaseFocusOnZoomOut(state: AppState, actions: ViewportActions, prevScale: number, nextScale: number) {
  if (nextScale < prevScale && nextScale < OVERVIEW_RELEASE_SCALE && state.focusTownId !== '' && (state.world?.compounds.length || 0) >= 2) {
    state.focusTownId = '';
    actions.updateNav();
  }
}

function wheelZoomAnchor(ev: WheelEvent, state: AppState, mx: number, my: number, ratio: number): [number, number, number, number] {
  if (ratio <= 1 || !(ev.target instanceof Element)) return [mx, my, mx, my];
  const pill = ev.target.closest<HTMLElement>('.wl[data-wx][data-wy]');
  if (!pill || !pill.matches(':hover')) return [mx, my, mx, my];
  const wx = Number(pill.dataset.wx);
  const wy = Number(pill.dataset.wy);
  if (!Number.isFinite(wx) || !Number.isFinite(wy)) return [mx, my, mx, my];
  const [gx, gy] = toScreen(state.cam, wx, wy, 0);
  if (Math.hypot(gx - mx, gy - my) > 140) return [mx, my, mx, my];
  const pull = Math.min(0.42, (ratio - 1) * 1.15);
  return [gx, gy, gx + (mx - gx) * pull, gy + (my - gy) * pull];
}

function wheelFactor(ev: WheelEvent, pageHeight: number) {
  const unit = ev.deltaMode === 1 ? 16 : ev.deltaMode === 2 ? pageHeight : 1;
  const sensitivity = ev.ctrlKey ? 0.0075 : 0.0016;
  return Math.exp(Math.max(-0.20, Math.min(0.20, -ev.deltaY * unit * sensitivity)));
}

function handleWheelZoom(ev: WheelEvent, ctx: StageInputContext) {
  const { dom, state, actions } = ctx;
  if (ev.target instanceof Element && ev.target.closest(HUD_HOVER_GUARD)) return;
  ev.preventDefault();
  state.lastMapInputMs = Date.now();
  actions.yieldCamera?.();
  const b = dom.canvas.getBoundingClientRect();
  const mx = ev.clientX - b.left;
  const my = ev.clientY - b.top;
  // Precision scrolling and trackpad pinch already deliver a stream of pixel deltas.
  // Applying another easing curve made the camera trail the fingers, especially on reversals.
  const direct = ev.deltaMode === 0 || ev.ctrlKey;
  const factor = wheelFactor(ev, b.height);
  const scale = state.cam.wheelEasing && !direct ? state.cam.targetScale : state.cam.scale;
  const ratio = clampCameraScale(scale * factor) / scale;
  const [ax, ay, tx, ty] = ev.ctrlKey ? [mx, my, mx, my] : wheelZoomAnchor(ev, state, mx, my, ratio);
  const anchor = { ax, ay, tx, ty };
  const { prevScale, nextScale } = direct ? zoomCameraAt(state.cam, anchor, factor)
    : easeWheelZoom(state.cam, anchor, factor, actions.isReducedMotion());
  ctx.clearHover(true);
  releaseFocusOnZoomOut(state, actions, prevScale, nextScale);
  actions.redraw();
}

function bindStageZoom(
  stage: HTMLElement,
  ctx: StageInputContext,
  usingPointers: () => boolean,
  scrollZoom: ScrollZoomGuard,
  signal?: AbortSignal,
) {
  const { state, actions, dom } = ctx;
  const nativePinch = bindTrackpadPinch(stage, {
    camera: state.cam, canvas: dom.canvas, usingPointers,
    onStart: () => { actions.yieldCamera?.(); ctx.clearHover(true); },
    onZoom: ({ prevScale, nextScale }) => {
      state.lastMapInputMs = Date.now();
      releaseFocusOnZoomOut(state, actions, prevScale, nextScale);
      actions.redraw();
    },
  }, signal);
  stage.addEventListener('wheel', ev => {
    if (!scrollZoom.allowsWheel(ev)) return;
    if (nativePinch() && ev.ctrlKey) ev.preventDefault();
    else handleWheelZoom(ev, ctx);
  }, { passive: false, signal });
}

export function bindStageInput(ctx: StageInputContext, signal?: AbortSignal) {
  const { dom, state, actions } = ctx;
  const stage = dom.canvas.parentElement || dom.canvas;
  const gestures = createCanvasGestureSession();
  const scrollZoom = createScrollZoomGuard(state.scrollZoom ?? 'always');
  let suppressClick = false;
  let suppressTimer: ReturnType<typeof setTimeout> | undefined;

  const reset = (preserveFocus = false) => {
    clearTimeout(suppressTimer);
    suppressClick = false;
    gestures.reset();
    cancelCameraMotion(state.cam, preserveFocus);
    dom.canvas.classList.remove('dragging');
  };

  const finishPointer = (ev: PointerEvent, cancelled: boolean) => {
    const outcome = gestures.up(canvasPointerSample(dom.canvas, ev), state.cam, cancelled, actions.isReducedMotion());
    if (state.cam.panVelocity) actions.redraw();
    if (!gestures.isActive()) {
      dom.canvas.classList.remove('dragging');
      if (outcome.kind === 'end' && outcome.moved) {
        suppressClick = true;
        clearTimeout(suppressTimer);
        suppressTimer = setTimeout(() => { suppressClick = false; }, 0);
      }
    }
    if (outcome.kind === 'tap') handleCanvasTap(ctx, outcome.x, outcome.y);
  };

  stage.addEventListener('click', ev => {
    if (!suppressClick) return;
    suppressClick = false;
    ev.stopPropagation();
    ev.preventDefault();
  }, { capture: true, signal });

  // Any new interaction interrupts glide, including controls outside the canvas.
  window.addEventListener('pointerdown', () => cancelCameraMotion(state.cam, true), { capture: true, signal });
  window.addEventListener('keydown', ev => { if (ev.key === 'Escape') { scrollZoom.lock(); reset(); } }, { capture: true, signal });
  window.addEventListener('blur', () => { scrollZoom.lock(); reset(true); }, { signal });
  dom.canvas.addEventListener('focus', () => scrollZoom.unlock(), { signal });

  stage.addEventListener('pointerdown', ev => {
    const onLabel = ev.target instanceof Element && Boolean(ev.target.closest('.wl'));
    if (ev.target === dom.canvas || onLabel) scrollZoom.unlock();
    if (ev.button !== 0 || ev.ctrlKey) return;
    if (ev.target !== dom.canvas && !onLabel) return;
    state.lastMapInputMs = Date.now();
    actions.yieldCamera?.();
    suppressClick = false;
    if (!onLabel) { try { dom.canvas.setPointerCapture(ev.pointerId); } catch {} }
    gestures.down(canvasPointerSample(dom.canvas, ev), state.cam, onLabel);
    if (ev.pointerType === 'touch') ctx.clearHover(true);
    else if (!onLabel) dom.canvas.classList.add('dragging');
  }, { signal });

  window.addEventListener('pointermove', ev => {
    if (state.tlScrubbing) return;
    if (!gestures.isActive()) { ctx.onHoverMove(ev); return; }
    const outcome = gestures.move(canvasPointerSample(dom.canvas, ev), state.cam);
    if (outcome.kind === 'none') return;
    state.lastMapInputMs = Date.now();
    if (ev.pointerType !== 'touch') dom.canvas.classList.add('dragging');
    ctx.clearHover(true);
    if (outcome.kind === 'pinch') releaseFocusOnZoomOut(state, actions, outcome.prevScale, outcome.nextScale);
    actions.redraw();
  }, { signal });

  window.addEventListener('pointerup', ev => finishPointer(ev, false), { signal });
  window.addEventListener('pointercancel', ev => finishPointer(ev, true), { signal });
  window.addEventListener('wheel', ev => {
    if (!scrollZoom.allowsWheel(ev)) return;
    state.cam.panVelocity = undefined; gestures.reset(); dom.canvas.classList.remove('dragging');
  }, { capture: true, signal });
  bindStageZoom(stage, ctx, gestures.isActive, scrollZoom, signal);
  signal?.addEventListener('abort', () => reset(), { once: true });

  return () => reset();
}
