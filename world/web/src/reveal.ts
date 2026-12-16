import type { Bounds } from './camera.js';
import type { Stage, Viewport } from './director.js';
import { P } from './iso-primitives.js';

/** Keep the map between the header and closing totals, including on portrait and wide canvases. */
export function replayLayout({ w, h }: Viewport, credit: boolean) {
  const unit = Math.min(w / 1080, h / 900);
  return { unit, header: 148 * unit, footer: (credit ? 240 : 190) * unit };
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
  return { x: (left + right) / 2, y: (top + bottom) / 2, w: Math.max(1, right - left), h: Math.max(1, bottom - top) };
}

// Integrate a smooth acceleration ramp at both ends of a constant log-zoom velocity.
function travel(t: number) {
  const ramp = 0.245;
  const ease = (u: number) => u ** 4 * (2.5 + u * (u - 3));
  if (t < ramp) return ramp * ease(t / ramp) / (1 - ramp);
  if (t > 1 - ramp) return 1 - ramp * ease((1 - t) / ramp) / (1 - ramp);
  return (t - ramp / 2) / (1 - ramp);
}

/** One continuous pullback anchored on the first founded town. Stop before the card appears. */
export function reveal(stages: Stage[], view: Viewport, movingShare: number, credit: boolean) {
  const { w, h } = view;
  const { unit, header, footer } = replayLayout(view, credit);
  const first = envelope(stages[0].repositories.values());
  const last = envelope(stages[stages.length - 1].repositories.values());
  const fit = (b: typeof first, space: number, max: number) =>
    Math.min((w - 180 * unit) / b.w, (space - 120 * unit) / b.h, max * unit);
  const end = fit(last, h - header - footer, 1.3);
  const start = Math.max(end * 1.15, fit(first, h - header, 2.6));
  const distance = Math.log(start / end);
  const xShift = (first.x - last.x) * end;
  const yShift = (first.y - last.y) * end - footer / 2;
  return {
    count: stages.length,
    camera(shot: number) {
      const t = shot / (stages.length - 1) / movingShare;
      const u = travel(Math.max(0, Math.min(1, (t - 0.04) / 0.96)));
      const scale = start * Math.exp(-u * distance);
      const drift = (start - scale) / (start - end);
      return {
        scale,
        x: w / 2 + xShift * drift - first.x * scale,
        y: (h + header) / 2 + yShift * drift - first.y * scale,
      };
    },
    subject: (shot: number) => [...stages[Math.round(shot)].repositories.keys()],
  };
}
