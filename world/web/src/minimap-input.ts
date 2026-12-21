/** A captured minimap gesture owns one pointer and never reaches the map stage. */
import { minimapClickToCamera } from './minimap';
import { cancelCameraMotion, type Camera } from './camera';
import type { AppState } from './world-types';

export function createMinimapDrag() {
  let pointer: number | null = null;
  return {
    down(id: number, button: number, primary: boolean) {
      if (pointer !== null || button !== 0 || !primary) return false;
      pointer = id;
      return true;
    },
    owns: (id: number) => pointer === id,
    end(id: number) {
      if (pointer !== id) return false;
      pointer = null;
      return true;
    },
    reset() { const id = pointer; pointer = null; return id; },
  };
}

interface MinimapInput {
  canvas: HTMLCanvasElement;
  cam: Camera;
  projection(): AppState['minimapProj'];
  clearHover(): void;
  onNavigate?(): void;
  redraw(): void;
}

export function bindMinimapInput(input: MinimapInput, signal?: AbortSignal) {
  const { canvas, cam } = input;
  const drag = createMinimapDrag();
  let suppressClick = false;
  const stop = (ev: Event) => { ev.preventDefault(); ev.stopPropagation(); };
  const pan = (ev: MouseEvent) => {
    cancelCameraMotion(cam);
    const next = minimapClickToCamera(input.projection(), ev.clientX, ev.clientY, canvas.getBoundingClientRect(), cam);
    if (!next) return;
    input.onNavigate?.();
    input.clearHover();
    cam.userMoved = true;
    cam.x = cam.targetX = next.x; cam.y = cam.targetY = next.y;
    cam.targetScale = cam.scale; // Cancel any focus flight before taking over the camera.
    input.redraw();
  };
  const release = (id: number) => {
    if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
    canvas.classList.remove('dragging');
  };
  const reset = () => { suppressClick = false; const id = drag.reset(); if (id !== null) release(id); };
  canvas.addEventListener('pointerdown', ev => {
    stop(ev);
    if (!input.projection() || !drag.down(ev.pointerId, ev.button, ev.isPrimary)) return;
    suppressClick = true;
    canvas.setPointerCapture(ev.pointerId);
    canvas.classList.add('dragging');
    pan(ev);
  }, { signal });
  canvas.addEventListener('pointermove', ev => {
    stop(ev);
    if (drag.owns(ev.pointerId)) pan(ev);
  }, { signal });
  canvas.addEventListener('pointerup', ev => {
    stop(ev);
    if (!drag.end(ev.pointerId)) return;
    pan(ev); release(ev.pointerId);
  }, { signal });
  for (const type of ['pointercancel', 'lostpointercapture'] as const) {
    canvas.addEventListener(type, ev => { stop(ev); if (drag.end(ev.pointerId)) release(ev.pointerId); }, { signal });
  }
  canvas.addEventListener('click', ev => {
    stop(ev);
    if (suppressClick) { suppressClick = false; return; }
    if (input.projection()) pan(ev);
  }, { signal });
  for (const type of ['dblclick', 'contextmenu']) canvas.addEventListener(type, stop, { signal });
  window.addEventListener('blur', reset, { signal });
  signal?.addEventListener('abort', reset, { once: true });
}
