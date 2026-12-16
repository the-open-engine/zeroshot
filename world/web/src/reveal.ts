import type { Bounds, CameraPose } from './camera.js';
import { SHOTS_PER_S, type Stage, type Viewport } from './director.js';
import { P } from './iso-primitives.js';

/** One design unit is one pixel on a 1080px square clip. */
export function replayUnit({ w, h }: Viewport) {
  return Math.min(w / 1080, h / 900);
}

// Project each town separately. The empty corners between towns on a diagonal can be enormous.
function envelope(boxes: Iterable<Bounds>) {
  let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;
  for (const b of boxes) {
    left = Math.min(left, P(b.x1, b.y2)[0]);
    right = Math.max(right, P(b.x2, b.y1)[0]);
    top = Math.min(top, P(b.x1, b.y1, b.topZ || 90)[1]);
    bottom = Math.max(bottom, P(b.x2, b.y2, -25)[1]);
  }
  return { left, top, right, bottom };
}

interface Framing { x: number; y: number; pixelSize: number }

/** Frame a single stage cleanly with tight margins so the city fills the viewport. */
export function stagePose(stage: Stage, view: Viewport): CameraPose {
  const { w, h } = view;
  const unit = replayUnit(view);
  const { left, top, right, bottom } = envelope(stage.plots ?? stage.repositories.values());
  const pixelSize = Math.max((right - left) / (w - 76 * unit), (bottom - top) / (h - 84 * unit), 1 / (2.6 * unit));
  const scale = 1 / pixelSize;
  const cx = (left + right) / 2;
  const cy = (top + bottom) / 2;
  return { scale, x: w / 2 - cx * scale, y: h / 2 - cy * scale };
}

// A visible rectangle in world coordinates. Interpolating its centre and span
// together keeps everything visible in both rectangles on screen throughout.
function framings(stages: Stage[], view: Viewport, reframe = false, stop = Infinity) {
  const { w, h } = view;
  const unit = replayUnit(view);
  const boxes = stages.map(stage => envelope(stage.plots ?? stage.repositories.values()));
  const suffix: ReturnType<typeof envelope>[] = [];
  if (reframe && boxes.length) {
    suffix.length = boxes.length;
    let sLeft = Infinity, sTop = Infinity, sRight = -Infinity, sBottom = -Infinity;
    for (let i = boxes.length - 1; i >= 0; i--) {
      const b = boxes[i];
      sLeft = Math.min(sLeft, b.left);
      sTop = Math.min(sTop, b.top);
      sRight = Math.max(sRight, b.right);
      sBottom = Math.max(sBottom, b.bottom);
      suffix[i] = { left: sLeft, top: sTop, right: sRight, bottom: sBottom };
    }
  }
  let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;
  let current: Framing;
  return boxes.map((box, i) => {
    left = Math.min(left, box.left);
    top = Math.min(top, box.top);
    right = Math.max(right, box.right);
    bottom = Math.max(bottom, box.bottom);
    if (reframe && current && i < stop) {
      const future = suffix[i];
      const futurePixelSize = Math.max(
        (future.right - future.left) / (w - 76 * unit),
        (future.bottom - future.top) / (h - 84 * unit),
        1 / (2.6 * unit),
      );
      // Only ease back in once deleted outlier folders are permanently gone from all remaining stages.
      if (futurePixelSize <= current.pixelSize * 0.75) {
        ({ left, top, right, bottom } = future);
        current = { x: (left + right) / 2, y: (top + bottom) / 2, pixelSize: futurePixelSize };
        return current;
      }
    }
    // Leave a little slack inside the margins. A new roof or a shifting
    // street that still fits should not nudge the camera back and forth.
    if (current && Math.max(current.x - left, right - current.x) <= (w / 2 - 28 * unit) * current.pixelSize
      && Math.max(current.y - top, bottom - current.y) <= (h / 2 - 26 * unit) * current.pixelSize) return current;
    const pixelSize = Math.max((right - left) / (w - 76 * unit), (bottom - top) / (h - 84 * unit), 1 / (2.6 * unit));
    current = { x: (left + right) / 2, y: (top + bottom) / 2, pixelSize };
    return current;
  });
}

/** Ease out to meet each expansion before it appears. No motion between expansions. */
export function reveal(stages: Stage[], view: Viewport, movingShare: number, options?: { reframe?: boolean }) {
  const stop = (stages.length - 1) * movingShare;
  const path = framings(stages, view, Boolean(options?.reframe), stop);
  const lead = 2 * SHOTS_PER_S;
  return {
    count: stages.length,
    camera(shot: number) {
      let { x, y, pixelSize } = path[0];
      for (let i = 1; i < path.length; i++) {
        const prev = path[i - 1], next = path[i];
        if (prev === next) continue;
        // Expansions lead ahead of appearing buildings; reframing in after a permanent deletion
        // never starts before stage `i`, shortening the transition instead if close to `stop`.
        let t: number;
        if (next.pixelSize < prev.pixelSize) {
          if (shot <= i) break;
          const endAt = Math.min(i + lead, stop);
          if (shot >= endAt) {
            ({ x, y, pixelSize } = next);
            continue;
          }
          t = (shot - i) / Math.max(1e-6, endAt - i);
        } else {
          const remaining = Math.min(i - 1, stop) - shot;
          if (remaining >= lead) break;
          if (remaining <= 0) {
            ({ x, y, pixelSize } = next);
            continue;
          }
          t = 1 - remaining / lead;
        }
        const u = t ** 3 * (10 + t * (6 * t - 15));
        x += (next.x - prev.x) * u;
        y += (next.y - prev.y) * u;
        pixelSize += (next.pixelSize - prev.pixelSize) * u;
      }
      const scale = 1 / pixelSize;
      return { scale, x: view.w / 2 - x * scale, y: view.h / 2 - y * scale };
    },
    subject: (shot: number) => [...stages[Math.round(shot)].repositories.keys()],
  };
}
