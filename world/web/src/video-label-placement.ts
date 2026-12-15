/** Folder signs can move continuously as the camera pulls back. Search the
 * edges of nearby occupied rectangles rather than hopping between preset
 * offsets. Bounds and label sizes are in logical screen pixels. */
import type { ExclusionBox } from './label-dom';

export interface LabelBounds { right: number; bottom: number; hud: ExclusionBox[]; icons: ExclusionBox[] }

export function placeVideoFolder(
  box: ExclusionBox,
  bounds: LabelBounds,
  placed: readonly ExclusionBox[],
  sideReach: number,
): [number, number] | null {
  const { w, h } = box;
  const reach = w / 2 + sideReach;
  const left = Math.ceil(Math.max(12 + w / 2, box.x - reach));
  const right = Math.floor(Math.min(bounds.right - w / 2, box.x + reach));
  const top = Math.ceil(Math.max(12 + h / 2, box.y - 2 * h));
  const bottom = Math.floor(Math.min(bounds.bottom - h / 2, box.y + 2 * h));
  if (left > right || top > bottom) return null;

  const x = Math.round(Math.max(left, Math.min(right, box.x)));
  const y = Math.round(Math.max(top, Math.min(bottom, box.y)));
  const xs = [x], ys = [y];
  const occupied: { x0: number; x1: number; y0: number; y1: number }[] = [];
  for (const group of [placed, bounds.hud, bounds.icons]) {
    for (const other of group) {
      const halfW = (w + other.w) / 2, halfH = (h + other.h) / 2;
      const x0 = Math.floor(other.x - halfW), x1 = Math.ceil(other.x + halfW);
      const y0 = Math.floor(other.y - halfH), y1 = Math.ceil(other.y + halfH);
      if (x0 >= right || x1 <= left || y0 >= bottom || y1 <= top) continue;
      occupied.push({ x0, x1, y0, y1 });
      if (x0 >= left) xs.push(x0);
      if (x1 <= right) xs.push(x1);
      if (y0 >= top) ys.push(y0);
      if (y1 <= bottom) ys.push(y1);
    }
  }

  // The closest free center either sits on the original anchor, a padded
  // edge, or the intersection of two edges.
  let best: [number, number] | null = null;
  let distance = Infinity;
  for (const cy of ys) {
    for (const cx of xs) {
      const d = (cy - y) ** 2 + (cx - x) ** 2;
      if (d >= distance) continue;
      if (occupied.some(o => cx > o.x0 && cx < o.x1 && cy > o.y0 && cy < o.y1)) continue;
      if (!d) return [cx, cy];
      best = [cx, cy];
      distance = d;
    }
  }
  return best;
}
