/** Delegated, accessible, skin-themed HUD tooltip controller for [data-tip] controls. */
import { computeAnchoredTipPos, type AnchorSide, type TooltipClock } from './tooltip-position.js';

export const HUD_TIP_DELAY_MS = 220;
export const HUD_TIP_FOCUS_DELAY_MS = 120;
export const HUD_TIP_HANDOFF_MS = 200;
export const HUD_TIP_MIN_SETTLED_MS = 120;

export type HudTooltipOptions = TooltipClock & {
  isEnabled?: () => boolean;
};

interface HudTooltipListeners {
  onPointerOver(ev: PointerEvent): void;
  onPointerOut(ev: PointerEvent): void;
  onFocusIn(ev: FocusEvent): void;
  onFocusOut(): void;
  onDismiss(): void;
  onKeyDown(ev: KeyboardEvent): void;
}

const VALID_SIDES = new Set<AnchorSide>(['top', 'bottom', 'left', 'right']);

function preferredSideFor(el: HTMLElement): AnchorSide {
  const explicit = el.dataset.tipSide as AnchorSide | undefined;
  if (explicit && VALID_SIDES.has(explicit)) return explicit;
  if (el.closest('#bar, #depth-breadcrumb')) return 'bottom';
  if (el.closest('#timeline-bar')) return 'top';
  return 'top';
}

function isElementClipped(el: HTMLElement) {
  if (el.scrollWidth > el.clientWidth + 1) return true;
  if (typeof el.querySelectorAll !== 'function') return false;
  for (const child of el.querySelectorAll<HTMLElement>('.truncate')) {
    if (child.scrollWidth > child.clientWidth + 1) return true;
  }
  return false;
}

function isTooltipSuppressed(el: HTMLElement) {
  if (el.hasAttribute('aria-haspopup') && el.getAttribute('aria-expanded') === 'true') return true;
  return el.dataset.tipOverflow === 'true' && !isElementClipped(el);
}

function isTriggerActive(el: HTMLElement | null): el is HTMLElement {
  if (!el || !el.isConnected || !el.dataset.tip?.trim()) return false;
  if (isTooltipSuppressed(el)) return false;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
}

function populateHudTip(tipEl: HTMLElement, text: string, kbd?: string) {
  const label = tipEl.ownerDocument.createElement('span');
  label.className = 'hud-tip-text';
  label.textContent = text;
  if (!kbd) { tipEl.replaceChildren(label); return; }
  const key = tipEl.ownerDocument.createElement('kbd');
  key.className = 'hud-tip-kbd';
  key.textContent = kbd;
  tipEl.replaceChildren(label, key);
}

function placeHudTip(tipEl: HTMLElement, trigger: HTMLElement) {
  const view = tipEl.ownerDocument.defaultView || window;
  const rect = trigger.getBoundingClientRect();
  const size = { w: Math.min(284, tipEl.offsetWidth || 120), h: tipEl.offsetHeight || 28 };
  const bounds = { left: 8, top: 8, right: view.innerWidth - 8, bottom: view.innerHeight - 8 };
  const pos = computeAnchoredTipPos(size, bounds, rect, { preferredSide: preferredSideFor(trigger), gap: 8 });
  tipEl.style.left = `${Math.round(pos.left)}px`;
  tipEl.style.top = `${Math.round(pos.top)}px`;
  tipEl.dataset.side = pos.placement;
}

function findTrigger(target: EventTarget | null) {
  return target instanceof Element ? target.closest<HTMLElement>('[data-tip]') : null;
}

function isFocusVisible(el: HTMLElement) {
  try { return el.matches(':focus-visible'); } catch { return false; }
}

function detachDescribedBy(el: HTMLElement | null) {
  if (el && el.getAttribute('aria-describedby') === 'hud-tip') el.removeAttribute('aria-describedby');
}

function bindListeners(root: Document, h: HudTooltipListeners) {
  const view = root.defaultView || window;
  root.addEventListener('pointerover', h.onPointerOver, true);
  root.addEventListener('pointerout', h.onPointerOut, true);
  root.addEventListener('pointerdown', h.onDismiss, true);
  root.addEventListener('focusin', h.onFocusIn, true);
  root.addEventListener('focusout', h.onFocusOut, true);
  root.addEventListener('keydown', h.onKeyDown, true);
  root.addEventListener('scroll', h.onDismiss, true);
  root.addEventListener('wheel', h.onDismiss, { capture: true, passive: true });
  view.addEventListener('resize', h.onDismiss);
  view.addEventListener('blur', h.onDismiss);
  return () => {
    root.removeEventListener('pointerover', h.onPointerOver, true);
    root.removeEventListener('pointerout', h.onPointerOut, true);
    root.removeEventListener('pointerdown', h.onDismiss, true);
    root.removeEventListener('focusin', h.onFocusIn, true);
    root.removeEventListener('focusout', h.onFocusOut, true);
    root.removeEventListener('keydown', h.onKeyDown, true);
    root.removeEventListener('scroll', h.onDismiss, true);
    root.removeEventListener('wheel', h.onDismiss, true);
    view.removeEventListener('resize', h.onDismiss);
    view.removeEventListener('blur', h.onDismiss);
  };
}

function createHudTipElement(root: Document) {
  const tipEl = root.createElement('div');
  tipEl.id = 'hud-tip';
  tipEl.setAttribute('role', 'tooltip');
  tipEl.style.display = 'none';
  root.body.append(tipEl);
  return tipEl;
}

export function createHudTooltip(root: Document = document, opts?: HudTooltipOptions) {
  const now = opts?.now || (() => Date.now());
  const setTimer = opts?.setTimer || ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = opts?.clearTimer || ((id) => clearTimeout(id));
  const isEnabled = opts?.isEnabled || (() => true);
  const tipEl = createHudTipElement(root);

  let timer: ReturnType<typeof setTimeout> | null = null;
  let activeTrigger: HTMLElement | null = null;
  let visible = false;
  let shownAt = 0;
  let hiddenAt = 0;

  function hide(resetWarm = false) {
    if (timer) { clearTimer(timer); timer = null; }
    detachDescribedBy(activeTrigger);
    if (visible) {
      hiddenAt = !resetWarm && now() - shownAt >= HUD_TIP_MIN_SETTLED_MS ? now() : 0;
      visible = false;
    } else if (resetWarm) {
      hiddenAt = 0;
    }
    activeTrigger = null;
    tipEl.classList.remove('show');
    tipEl.style.display = 'none';
    tipEl.replaceChildren();
  }

  function reveal(trigger: HTMLElement) {
    if (!isEnabled() || !isTriggerActive(trigger)) { hide(true); return; }
    populateHudTip(tipEl, trigger.dataset.tip!.trim(), trigger.dataset.tipKbd?.trim());
    tipEl.style.display = '';
    placeHudTip(tipEl, trigger);
    if (!trigger.hasAttribute('aria-describedby')) trigger.setAttribute('aria-describedby', 'hud-tip');
    visible = true;
    shownAt = now();
    tipEl.classList.add('show');
    opts?.onShow?.();
  }

  function activate(trigger: HTMLElement, delayMs: number) {
    if (!isEnabled() || !isTriggerActive(trigger)) { hide(); return; }
    if (activeTrigger && activeTrigger !== trigger) detachDescribedBy(activeTrigger);
    activeTrigger = trigger;
    if (timer) { clearTimer(timer); timer = null; }
    if (visible || (hiddenAt > 0 && now() - hiddenAt < HUD_TIP_HANDOFF_MS)) { reveal(trigger); return; }
    timer = setTimer(() => { timer = null; if (activeTrigger === trigger) reveal(trigger); }, delayMs);
  }

  const unbind = bindListeners(root, {
    onPointerOver(ev) {
      if (ev.pointerType === 'touch') return;
      const trigger = findTrigger(ev.target);
      if (!trigger) { if (activeTrigger) hide(); return; }
      if (trigger === activeTrigger) { if (visible && isTriggerActive(trigger)) placeHudTip(tipEl, trigger); return; }
      activate(trigger, HUD_TIP_DELAY_MS);
    },
    onPointerOut(ev) {
      if (!activeTrigger) return;
      const next = findTrigger(ev.relatedTarget);
      if (!next) hide();
    },
    onFocusIn(ev) {
      const trigger = findTrigger(ev.target);
      if (trigger && isFocusVisible(trigger)) activate(trigger, HUD_TIP_FOCUS_DELAY_MS);
    },
    onFocusOut: () => { if (activeTrigger) hide(); },
    onDismiss: () => { if (activeTrigger || timer || visible) hide(true); },
    onKeyDown(ev) { if (ev.key === 'Escape' || ev.key === 'Enter' || ev.key === ' ') hide(true); },
  });

  return {
    hide,
    destroy() { hide(true); unbind(); tipEl.remove(); },
    element: tipEl,
    isVisible: () => visible,
  };
}
