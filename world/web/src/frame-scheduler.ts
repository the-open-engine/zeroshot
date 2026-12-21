/** Paces map frames, with a phone budget and slower ambient motion without focus. */
import { isPhoneViewport, mapFrameInterval } from './phone-rendering';

/** Ambient motion (traffic, walkers) while another window has focus. Each frame repaints the whole map. */
export const UNFOCUSED_AMBIENT_MS = 1000 / 15;

export interface FrameHost {
  request(callback: (ms: number) => void): number;
  cancel(id: number): void;
  setTimer(callback: () => void, ms: number): ReturnType<typeof setTimeout>;
  clearTimer(id: ReturnType<typeof setTimeout>): void;
  focused(): boolean;
  hidden(): boolean;
  frameInterval?(): number;
}

export const browserFrameHost: FrameHost = {
  request: callback => requestAnimationFrame(callback),
  cancel: id => cancelAnimationFrame(id),
  setTimer: (callback, ms) => setTimeout(callback, ms),
  clearTimer: id => clearTimeout(id),
  focused: () => document.hasFocus(),
  hidden: () => document.hidden,
  frameInterval: () => mapFrameInterval(isPhoneViewport()),
};

export function createFrameScheduler(host: FrameHost, frame: (ms: number) => void) {
  let rafId: number | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let lastPaint = -Infinity;

  function clearTimer() {
    if (timer == null) return;
    host.clearTimer(timer);
    timer = null;
  }

  /** Something changed: paint on the next animation frame. */
  function redraw() {
    if (rafId != null || host.hidden()) return;
    clearTimer();
    rafId = host.request(paint);
  }

  function paint(ms: number) {
    rafId = null;
    if (host.hidden()) return;
    // RAF alignment avoids a timer plus RAF stretching a 30 FPS budget to 20 FPS.
    if (ms - lastPaint < (host.frameInterval?.() || 0) - 0.5) { redraw(); return; }
    lastPaint = ms;
    frame(ms);
  }

  /** Nothing changed but the scene moves: full rate with focus, a slow tick without it. */
  function ambient() {
    if (host.focused()) return redraw();
    wake(UNFOCUSED_AMBIENT_MS);
  }

  /** A low-frequency redraw, also used by live Auto lighting with reduced motion. */
  function wake(delayMs: number) {
    if (rafId != null || timer != null || host.hidden()) return;
    timer = host.setTimer(() => {
      timer = null;
      redraw();
    }, delayMs);
  }

  function cancel() {
    clearTimer();
    if (rafId == null) return;
    host.cancel(rafId);
    rafId = null;
  }

  return { redraw, ambient, wake, cancel };
}
