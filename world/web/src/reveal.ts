import type { Bounds } from './camera.js';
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

// A visible rectangle in world coordinates. Interpolating its centre and span
// together keeps everything visible in both rectangles on screen throughout.
function framings(stages: Stage[], view: Viewport) {
  const { w, h } = view;
  const unit = replayUnit(view);
  let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;
  let current: Framing;
  return stages.map(stage => {
    const box = envelope(stage.plots ?? stage.repositories.values());
    left = Math.min(left, box.left);
    top = Math.min(top, box.top);
    right = Math.max(right, box.right);
    bottom = Math.max(bottom, box.bottom);
    // Leave a little slack inside the margins. A new roof or a shifting
    // street that still fits should not nudge the camera back and forth.
    if (current && Math.max(current.x - left, right - current.x) <= (w / 2 - 60 * unit) * current.pixelSize
      && Math.max(current.y - top, bottom - current.y) <= (h / 2 - 50 * unit) * current.pixelSize) return current;
    const pixelSize = Math.max((right - left) / (w - 180 * unit), (bottom - top) / (h - 160 * unit), 1 / (2.6 * unit));
    current = { x: (left + right) / 2, y: (top + bottom) / 2, pixelSize };
    return current;
  });
}

/** Ease out to meet each expansion before it appears. No motion between expansions. */
export function reveal(stages: Stage[], view: Viewport, movingShare: number) {
  const path = framings(stages, view);
  const lead = 2 * SHOTS_PER_S;
  const stop = (path.length - 1) * movingShare;
  return {
    count: stages.length,
    camera(shot: number) {
      let { x, y, pixelSize } = path[0];
      for (let i = 1; i < path.length; i++) {
        const prev = path[i - 1], next = path[i];
        if (prev === next) continue;
        // A survey point represents changes since the preceding point.
        const remaining = Math.min(i - 1, stop) - shot;
        if (remaining >= lead) break;
        if (remaining <= 0) {
          ({ x, y, pixelSize } = next);
          continue;
        }
        const t = 1 - remaining / lead;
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
