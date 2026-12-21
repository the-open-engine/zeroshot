/** Pure viewport-clamped, obstacle-aware tooltip positioning for cursor and element-anchored tips. */

export interface TipRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** What a map tooltip says, and the screen rects it should not cover when another side is free, such as neighbouring plaques. */
export interface TooltipContent {
  title: string;
  sub?: string;
  hint?: string;
  mono?: boolean;
  avoid?: TipRect[];
}

export interface TipSize {
  w: number;
  h: number;
}

export interface TipSide {
  h: 'right' | 'left';
  v: 'below' | 'above';
}

export type AnchorSide = 'top' | 'bottom' | 'left' | 'right';

export interface TooltipClock {
  now?: () => number;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
  onShow?: () => void;
}

export interface PointerTipOptions {
  prevSide?: TipSide | null;
  obstacles?: TipRect[];
}

export interface AnchoredTipOptions {
  preferredSide?: AnchorSide;
  gap?: number;
  obstacles?: TipRect[];
}

function clamp(val: number, lo: number, hi: number) {
  return Math.max(lo, Math.min(hi, val));
}

function makeRect(left: number, top: number, size: TipSize): TipRect {
  return { left, top, right: left + size.w, bottom: top + size.h };
}

function overlapArea(a: TipRect, b: TipRect) {
  const ox = Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left));
  const oy = Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));
  return ox * oy;
}

function totalObstacleOverlap(rect: TipRect, obstacles: TipRect[]) {
  let area = 0;
  for (const ob of obstacles) area += overlapArea(rect, ob);
  return area;
}

function boundsOverflow(rect: TipRect, bounds: TipRect) {
  const ox = Math.max(0, bounds.left - rect.left) + Math.max(0, rect.right - bounds.right);
  const oy = Math.max(0, bounds.top - rect.top) + Math.max(0, rect.bottom - bounds.bottom);
  return ox + oy;
}

function clampToBounds(left: number, top: number, size: TipSize, bounds: TipRect) {
  const maxLeft = Math.max(bounds.left, bounds.right - size.w);
  const maxTop = Math.max(bounds.top, bounds.bottom - size.h);
  return { left: clamp(left, bounds.left, maxLeft), top: clamp(top, bounds.top, maxTop) };
}

function pickBestPlacement<T extends { left: number; top: number }>(
  candidates: T[],
  size: TipSize,
  bounds: TipRect,
  obstacles: TipRect[],
): T {
  let best: { item: T; score: number } | null = null;
  for (const cand of candidates) {
    const rect = makeRect(cand.left, cand.top, size);
    const overflow = boundsOverflow(rect, bounds);
    const hitArea = totalObstacleOverlap(rect, obstacles);
    if (overflow === 0 && hitArea === 0) return cand;
    const clamped = clampToBounds(cand.left, cand.top, size, bounds);
    const clampedOverlap = totalObstacleOverlap(makeRect(clamped.left, clamped.top, size), obstacles);
    const score = overflow * 1000 + clampedOverlap;
    if (!best || score < best.score) best = { item: { ...cand, left: clamped.left, top: clamped.top }, score };
  }
  return best!.item;
}

const DEFAULT_POINTER_SIDES: readonly TipSide[] = [
  { h: 'right', v: 'below' },
  { h: 'left', v: 'below' },
  { h: 'right', v: 'above' },
  { h: 'left', v: 'above' },
];

function orderedPointerSides(prevSide?: TipSide | null) {
  if (!prevSide) return DEFAULT_POINTER_SIDES;
  return [prevSide, ...DEFAULT_POINTER_SIDES.filter(s => s.h !== prevSide.h || s.v !== prevSide.v)];
}

function pointerCandidate(pt: { x: number; y: number }, size: TipSize, side: TipSide) {
  const left = side.h === 'right' ? pt.x + 16 : pt.x - size.w - 14;
  const top = side.v === 'below' ? pt.y + 18 : pt.y - size.h - 12;
  return { left, top, side };
}

export function computePointerTipPos(
  size: TipSize,
  bounds: TipRect,
  pt: { x: number; y: number },
  opts?: PointerTipOptions,
) {
  const candidates = orderedPointerSides(opts?.prevSide).map(side => pointerCandidate(pt, size, side));
  return pickBestPlacement(candidates, size, bounds, opts?.obstacles || []);
}

const ANCHOR_ORDERS: Record<AnchorSide, readonly AnchorSide[]> = {
  top: ['top', 'bottom', 'right', 'left'],
  bottom: ['bottom', 'top', 'right', 'left'],
  left: ['left', 'right', 'top', 'bottom'],
  right: ['right', 'left', 'top', 'bottom'],
};

function anchorCandidate(anchor: TipRect, size: TipSize, bounds: TipRect, side: AnchorSide, gap: number) {
  const maxLeft = Math.max(bounds.left, bounds.right - size.w);
  const maxTop = Math.max(bounds.top, bounds.bottom - size.h);
  const cx = clamp(anchor.left + (anchor.right - anchor.left - size.w) * 0.5, bounds.left, maxLeft);
  const cy = clamp(anchor.top + (anchor.bottom - anchor.top - size.h) * 0.5, bounds.top, maxTop);
  if (side === 'top') return { left: cx, top: anchor.top - size.h - gap, placement: side };
  if (side === 'bottom') return { left: cx, top: anchor.bottom + gap, placement: side };
  if (side === 'left') return { left: anchor.left - size.w - gap, top: cy, placement: side };
  return { left: anchor.right + gap, top: cy, placement: side };
}

export function computeAnchoredTipPos(
  size: TipSize,
  bounds: TipRect,
  anchor: TipRect,
  opts?: AnchoredTipOptions,
) {
  const gap = opts?.gap ?? 8;
  const candidates = ANCHOR_ORDERS[opts?.preferredSide || 'top'].map(side => anchorCandidate(anchor, size, bounds, side, gap));
  return pickBestPlacement(candidates, size, bounds, opts?.obstacles || []);
}
