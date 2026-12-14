/** Map trackpad pinch events from browsers that expose a native gesture stream. */
import { zoomCameraAt, type ZoomResult } from './canvas-gestures';
import type { Camera } from './camera';
import { HUD_HOVER_GUARD } from './hover-tip';

type NativeGesture = MouseEvent & { scale: number };
interface GestureOptions {
  camera: Camera;
  canvas: HTMLCanvasElement;
  usingPointers(): boolean;
  onStart(): void;
  onZoom(result: ZoomResult): void;
}

export function bindTrackpadPinch(stage: HTMLElement, opts: GestureOptions, signal?: AbortSignal) {
  let last: { x: number; y: number; scale: number } | null = null;
  const options = { passive: false, signal };
  const point = (ev: NativeGesture) => {
    const rect = opts.canvas.getBoundingClientRect();
    return { x: ev.clientX - rect.left, y: ev.clientY - rect.top, scale: ev.scale };
  };
  stage.addEventListener('gesturestart', event => {
    if (event.target instanceof Element && event.target.closest(HUD_HOVER_GUARD)) return;
    event.preventDefault();
    if (opts.usingPointers()) return;
    const start = point(event as NativeGesture);
    if (!(start.scale > 0)) return;
    last = start;
    opts.onStart();
  }, options);
  stage.addEventListener('gesturechange', event => {
    if (!last) return;
    event.preventDefault();
    const next = point(event as NativeGesture);
    if (!(next.scale > 0)) return;
    const anchor = { ax: last.x, ay: last.y, tx: next.x, ty: next.y };
    const result = zoomCameraAt(opts.camera, anchor, next.scale / last.scale);
    last = next;
    opts.onZoom(result);
  }, options);
  stage.addEventListener('gestureend', event => {
    if (last) event.preventDefault();
    last = null;
  }, options);
  window.addEventListener('blur', () => { last = null; }, { signal });
  return () => last !== null;
}
