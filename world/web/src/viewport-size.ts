import type { WorldDom } from './dom';
import { isPhoneViewport, mapPixelRatio } from './phone-rendering';
import type { AppState } from './world-types';

interface ResizeActions { refocus(): void; redraw(): void }

function resizeCanvas(dom: WorldDom, state: AppState, actions: ResizeActions) {
  const b = dom.canvas.parentElement!.getBoundingClientRect();
  const dpr = mapPixelRatio(isPhoneViewport(), window.devicePixelRatio || 1);
  if (state.cam.w === b.width && state.cam.h === b.height && state.cam.dpr === dpr) return false;
  state.cam.w = b.width;
  state.cam.h = b.height;
  state.cam.dpr = dpr;
  dom.canvas.width = Math.round(b.width * dpr);
  dom.canvas.height = Math.round(b.height * dpr);
  if (!state.cam.userMoved) actions.refocus();
  actions.redraw();
  return true;
}

export function resizeMinimapView(dom: WorldDom, state: AppState) {
  const { width, height } = dom.mini.getBoundingClientRect();
  if (!width || !height) return false;
  const w = Math.round(width * state.cam.dpr), h = Math.round(height * state.cam.dpr);
  if (dom.mini.width === w && dom.mini.height === h) return false;
  dom.mini.width = w;
  dom.mini.height = h;
  return true;
}

export function viewportMetrics(dom: WorldDom, state: AppState) {
  return { w: state.cam.w, h: state.cam.h, rightInset: 0 };
}

/** Use the same visible focal point for spatial navigation as for camera fitting. */
export function visibleMapCamera(dom: WorldDom, state: AppState) {
  const view = viewportMetrics(dom, state);
  return { ...state.cam, w: Math.max(120, view.w - view.rightInset), h: view.h };
}

export function createViewportResizer(dom: WorldDom, state: AppState, actions: ResizeActions) {
  let lastViewHeight = 0;
  return () => {
    if (state.recProgress != null) return false; // An export owns both the canvas and its camera.
    const resized = resizeCanvas(dom, state, actions);
    const height = viewportMetrics(dom, state).h;
    if (height === lastViewHeight) return resized;
    lastViewHeight = height;
    if (!resized && !state.cam.userMoved) actions.refocus();
    return true;
  };
}
