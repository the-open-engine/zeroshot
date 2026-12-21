/** Predictable hover-intent map tooltip controller: canonical copy, pointer settle, obstacle avoidance, and pill anchoring. */
import type { WorldDom } from './dom.js';
import { hitAt, hitChanged, hitId } from './hit-testing.js';
import type { PillHoverPoint } from './label-dom.js';
import { resolvePillTooltip, resolveTooltip, tooltipSignature } from './tooltip-content.js';
import { computeAnchoredTipPos, computePointerTipPos, type TipRect, type TipSide, type TooltipClock, type TooltipContent } from './tooltip-position.js';
import type { AppState, HitRegistry, Selection } from './world-types.js';

export const TIP_INTENT_DELAY_MS = 140;
export const TIP_HANDOFF_GRACE_MS = 180;
export const TIP_MIN_SETTLED_MS = 120;
export const TIP_SETTLE_MOVE_PX = 5;

export const HUD_HOVER_GUARD = [
  '#bar', '#hud-bar', '#depth-breadcrumb', '#timeline-bar',
  '#minimap-box', '#loading-banner', '#empty-filter', '#command-palette',
  '.stop-confirm', '.hud-surface', '[data-radix-popper-content-wrapper]',
  '.pop', '.entity-menu', '[role="menu"]', '[role="dialog"]',
].join(', ');

export interface HoverTipViewport {
  bounds: TipRect;
  obstacles: TipRect[];
}

export interface TipAnchor {
  sx: number;
  sy: number;
  anchorRect?: TipRect;
  pillText?: string;
  fromPill?: boolean;
}

export type HoverTipClock = TooltipClock;

function relativeRect(el: Element | null, origin: { left: number; top: number }, pad = 6): TipRect | null {
  if (!el) return null;
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return null;
  return {
    left: r.left - origin.left - pad,
    top: r.top - origin.top - pad,
    right: r.right - origin.left + pad,
    bottom: r.bottom - origin.top + pad,
  };
}

function topChromeBottom(origin: { left: number; top: number }, minimal: boolean) {
  if (minimal) return 10;
  const barLeft = document.getElementById('bar-left');
  const barRight = document.getElementById('bar-right');
  let bottom = 58;
  for (const el of [barLeft, barRight]) {
    const r = el?.getBoundingClientRect();
    if (r && r.height > 0) bottom = Math.max(bottom, Math.ceil(r.bottom - origin.top + 8));
  }
  return bottom;
}

export function measureTipViewport(dom: WorldDom, state: AppState): HoverTipViewport {
  const mapRect = dom.canvas.getBoundingClientRect();
  const bottomInset = dom.tlBar?.classList.contains('show') ? 62 : 10;
  const bounds: TipRect = {
    left: 10,
    top: topChromeBottom(mapRect, state.chromeMode === 'minimal'),
    right: Math.max(240, state.cam.w - 12),
    bottom: Math.max(180, state.cam.h - bottomInset - 12),
  };
  const obstacles: TipRect[] = [];
  const candidates = [
    document.getElementById('depth-breadcrumb'),
    dom.miniBox?.classList.contains('show') ? dom.miniBox : null,
  ];
  for (const el of candidates) {
    const rect = relativeRect(el, mapRect);
    if (rect) obstacles.push(rect);
  }
  return { bounds, obstacles };
}

/** A parenthetical such as `(pass 2 · 11 min)` wraps as a whole, never between its number and unit. */
function keepAsides(text: string): (string | HTMLElement)[] {
  return text.split(/(\([^()]*\))/).filter(Boolean).map(part => {
    if (!part.startsWith('(')) return part;
    const keep = document.createElement('span');
    keep.className = 'tip-keep';
    keep.textContent = part;
    return keep;
  });
}

function populateTip(tipEl: HTMLElement, content: TooltipContent) {
  const nodes: HTMLElement[] = [];
  const bold = document.createElement('b');
  bold.textContent = content.title;
  if (content.mono) bold.className = 'tip-mono';
  nodes.push(bold);
  if (content.sub) {
    const sub = document.createElement('span');
    sub.className = 'tip-sub';
    sub.append(...keepAsides(content.sub));
    nodes.push(sub);
  }
  if (content.hint) {
    const hint = document.createElement('span');
    hint.className = 'tip-hint';
    hint.textContent = content.hint;
    nodes.push(hint);
  }
  tipEl.replaceChildren(...nodes);
}

function placeTip(tipEl: HTMLElement, vp: HoverTipViewport, anchor: TipAnchor, prevSide: TipSide | null) {
  const size = { w: Math.min(284, tipEl.offsetWidth || 190), h: tipEl.offsetHeight || 44 };
  if (anchor.anchorRect) {
    const pos = computeAnchoredTipPos(size, vp.bounds, anchor.anchorRect, { preferredSide: 'top', gap: 8, obstacles: vp.obstacles });
    tipEl.style.left = `${Math.round(pos.left)}px`;
    tipEl.style.top = `${Math.round(pos.top)}px`;
    return null;
  }
  const pos = computePointerTipPos(size, vp.bounds, { x: anchor.sx, y: anchor.sy }, { prevSide, obstacles: vp.obstacles });
  tipEl.style.left = `${Math.round(pos.left)}px`;
  tipEl.style.top = `${Math.round(pos.top)}px`;
  return pos.side;
}

function resolveVisibleTip(state: AppState, hit: Selection, anchor: TipAnchor, nowMs: number) {
  if (state.showTooltips === false) return null;
  return anchor.fromPill || anchor.anchorRect
    ? resolvePillTooltip(state, hit, anchor.pillText, { nowMs })
    : resolveTooltip(state, hit, { nowMs });
}

export function createHoverTip(tipEl: HTMLElement, clock?: HoverTipClock) {
  const now = clock?.now || (() => Date.now());
  const setTimer = clock?.setTimer || ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = clock?.clearTimer || ((id) => clearTimeout(id));
  tipEl.setAttribute('role', 'tooltip');
  tipEl.style.display = 'none';

  let timer: ReturnType<typeof setTimeout> | null = null;
  let visible = false;
  let shownAt = 0;
  let hiddenAt = 0;
  let activeId = '';
  let activeSig = '';
  let placedSide: TipSide | null = null;
  let armPt: { x: number; y: number } | null = null;

  function reveal() {
    if (timer) { clearTimer(timer); timer = null; }
    if (!visible) {
      visible = true;
      shownAt = now();
      tipEl.classList.add('show');
      clock?.onShow?.();
    }
  }

  function scheduleReveal(anchor: TipAnchor, resetDelay: boolean) {
    const movedFar = armPt ? Math.hypot(anchor.sx - armPt.x, anchor.sy - armPt.y) > TIP_SETTLE_MOVE_PX : true;
    if (timer && (resetDelay || movedFar)) {
      clearTimer(timer);
      timer = null;
    }
    if (timer) return;
    armPt = { x: anchor.sx, y: anchor.sy };
    timer = setTimer(() => { timer = null; reveal(); }, TIP_INTENT_DELAY_MS);
  }

  function show(state: AppState, hit: Selection, vp: HoverTipViewport, anchor: TipAnchor) {
    const content = resolveVisibleTip(state, hit, anchor, now());
    if (!content) { hide(); return; }
    const nextId = hitId(hit);
    const nextSig = tooltipSignature(content);
    const targetChanged = nextId !== activeId;
    if (targetChanged || nextSig !== activeSig) {
      populateTip(tipEl, content);
      activeId = nextId;
      activeSig = nextSig;
      if (targetChanged) placedSide = null;
    }
    tipEl.style.display = '';
    const placeIn = content.avoid ? { ...vp, obstacles: [...vp.obstacles, ...content.avoid] } : vp;
    placedSide = placeTip(tipEl, placeIn, anchor, placedSide);
    const warm = visible || (hiddenAt > 0 && now() - hiddenAt < TIP_HANDOFF_GRACE_MS);
    if (warm) { reveal(); return; }
    scheduleReveal(anchor, targetChanged);
  }

  function hide(opts?: { resetWarm?: boolean }) {
    if (timer) { clearTimer(timer); timer = null; }
    if (visible) {
      const settled = now() - shownAt >= TIP_MIN_SETTLED_MS;
      hiddenAt = !opts?.resetWarm && settled ? now() : 0;
      visible = false;
    } else if (opts?.resetWarm) {
      hiddenAt = 0;
    }
    activeId = '';
    activeSig = '';
    placedSide = null;
    armPt = null;
    tipEl.classList.remove('show');
    tipEl.style.display = 'none';
    tipEl.replaceChildren();
  }

  return { show, hide, isVisible: () => visible };
}

export interface MapHoverActions {
  redraw(): void;
  onMapTipShow?(): void;
}

function pillAnchorRect(anchorEl: HTMLElement | undefined, mapRect: DOMRect): TipRect | undefined {
  if (!anchorEl) return undefined;
  const r = anchorEl.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return undefined;
  return { left: r.left - mapRect.left, top: r.top - mapRect.top, right: r.right - mapRect.left, bottom: r.bottom - mapRect.top };
}

function pillLabelText(anchorEl: HTMLElement | undefined): string | undefined {
  if (!anchorEl) return undefined;
  const children = anchorEl.childNodes;
  if (!children?.length) return anchorEl.textContent?.trim() || undefined;
  const parts: string[] = [];
  for (const node of Array.from(children)) {
    const text = node.textContent?.trim();
    if (text) parts.push(text);
  }
  return parts.join(' ') || undefined;
}

/** Unified canvas + floating-pill hover coordinator backed by one hover-intent tooltip. */
export function createMapHover(dom: WorldDom, state: AppState, hits: HitRegistry, actions: MapHoverActions) {
  const tip = createHoverTip(dom.tipEl, { onShow: actions.onMapTipShow });
  let pillEl: HTMLElement | null = null;

  function clear(resetWarm = false) {
    const had = Boolean(state.hovered);
    pillEl = null;
    state.hovered = null;
    dom.canvas.classList.remove('pointer');
    tip.hide({ resetWarm });
    if (had) actions.redraw();
  }

  function evaluateCanvasAt(clientX: number, clientY: number) {
    const b = dom.canvas.getBoundingClientRect();
    const sx = clientX - b.left;
    const sy = clientY - b.top;
    if (sx < 0 || sy < 0 || sx > b.width || sy > b.height) { clear(false); return; }
    const prev = state.hovered;
    const hit = hitAt(hits, sx, sy, state.cam);
    pillEl = null;
    state.hovered = hit;
    dom.canvas.classList.toggle('pointer', Boolean(hit));
    if (hit) tip.show(state, hit, measureTipViewport(dom, state), { sx, sy });
    else tip.hide();
    if (hitChanged(prev, hit)) actions.redraw();
  }

  function onPointerMove(ev: PointerEvent) {
    if (ev.pointerType === 'touch') return;
    if (ev.target instanceof Element) {
      if (ev.target.closest('.wl')) return;
      // A `data-map-hover` row spotlights its own map target and clears it on leave.
      if (ev.target.closest(HUD_HOVER_GUARD)) { if (!ev.target.closest('[data-map-hover]')) clear(false); return; }
    }
    evaluateCanvasAt(ev.clientX, ev.clientY);
  }

  function setPillHover(hit: Selection | null, pt?: PillHoverPoint) {
    if (!hit) { clear(false); return; }
    const changed = hitChanged(state.hovered, hit);
    pillEl = pt?.anchorEl || null;
    if (changed) state.hovered = hit;
    dom.canvas.classList.remove('pointer');
    if (pt) {
      const b = dom.canvas.getBoundingClientRect();
      tip.show(state, hit, measureTipViewport(dom, state), {
        sx: pt.x - b.left,
        sy: pt.y - b.top,
        anchorRect: pillAnchorRect(pt.anchorEl, b),
        pillText: pillLabelText(pt.anchorEl),
        fromPill: true,
      });
    }
    if (changed) actions.redraw();
  }

  function leavePill(ev: MouseEvent) {
    pillEl = null;
    if ('pointerType' in ev && ev.pointerType === 'touch') { clear(false); return; }
    if (ev.relatedTarget === dom.canvas) { evaluateCanvasAt(ev.clientX, ev.clientY); return; }
    clear(false);
  }

  function reconcile() {
    if (pillEl && (!pillEl.isConnected || pillEl.style.display === 'none')) clear(false);
  }

  return { clear, onPointerMove, setPillHover, leavePill, reconcile };
}
