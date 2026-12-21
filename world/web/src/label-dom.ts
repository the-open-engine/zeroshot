/** DOM reconciliation, link isolation, and keyboard/pointer event binding for map overlay labels. */
import { LABEL_CONFIG } from './constants';
import type { Selection } from './world-types.js';

export interface LabelDomSpec {
  id: string;
  html: string;
  cls: string;
  wx?: number;
  wy?: number;
  selection?: Selection;
  onclick(): void;
  ondblclick?(): void;
}

export interface LabelDomNode {
  node: HTMLDivElement;
  cls: string;
  html: string;
  w: number;
  h: number;
  onclick(): void;
  ondblclick?(): void;
}

export interface PillHoverPoint {
  x: number;
  y: number;
  anchorEl?: HTMLElement;
}

export interface LabelDomActions {
  openActions?(hit: Selection, x: number, y: number, anchor?: HTMLElement): void;
  setHovered?(hit: Selection | null, pt?: PillHoverPoint): void;
  leavePill?(ev: MouseEvent): void;
  clearHover?(): void;
}

/** Apply rendered HTML to a floating label node while keeping link focus and event isolation intact. */
export function setLabelHtml(node: HTMLElement, html: string) {
  const focusedUrl = node.contains(document.activeElement) ? document.activeElement?.getAttribute('href') : null;
  node.innerHTML = html;
  for (const link of node.querySelectorAll<HTMLAnchorElement>('a')) {
    link.onclick = ev => ev.stopPropagation();
    link.onkeydown = ev => ev.stopPropagation();
    if (focusedUrl === link.getAttribute('href')) link.focus({ preventScroll: true });
  }
}

function bindLabelInteraction(entry: LabelDomNode, s: LabelDomSpec, actions: LabelDomActions) {
  const node = entry.node;
  node.tabIndex = 0;
  node.setAttribute('role', 'button');
  node.onclick = ev => {
    ev.stopPropagation();
    if (ev.detail >= 2) return;
    actions.clearHover?.();
    entry.onclick();
  };
  node.ondblclick = ev => {
    if (!entry.ondblclick) return;
    ev.stopPropagation();
    ev.preventDefault();
    actions.clearHover?.();
    entry.ondblclick();
  };
  node.onkeydown = ev => {
    if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); ev.stopPropagation(); actions.clearHover?.(); entry.onclick(); }
  };
  const onHover = (ev: PointerEvent) => {
    if (ev.pointerType === 'touch' || !s.selection) return;
    actions.setHovered?.(s.selection, { x: ev.clientX, y: ev.clientY, anchorEl: node });
  };
  node.onpointerenter = onHover;
  node.onpointermove = onHover;
  node.onpointerleave = ev => {
    if (ev.pointerType === 'touch') return;
    if (ev.relatedTarget instanceof Element && ev.relatedTarget.closest('.wl')) return;
    if (actions.leavePill) actions.leavePill(ev);
    else actions.setHovered?.(null);
  };
}

export interface ExclusionBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

const HUD_ISLAND_IDS = ['bar-left', 'bar-right', 'depth-breadcrumb', 'timeline-bar', 'minimap-box'];
const hudBoxCache = new WeakMap<HTMLElement, { at: number; w: number; h: number; boxes: ExclusionBox[] }>();

/** Measure visible fixed HUD islands relative to the label overlay so map pills never clip behind them. */
export function hudExclusionBoxes(labelsEl: HTMLElement): ExclusionBox[] {
  const now = typeof performance !== 'undefined' ? performance.now() : 0;
  const vw = typeof window !== 'undefined' ? window.innerWidth : 0;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 0;
  const cached = hudBoxCache.get(labelsEl);
  if (cached && now - cached.at < 200 && cached.w === vw && cached.h === vh) {
    return cached.boxes;
  }
  const host = labelsEl.getBoundingClientRect();
  const out: ExclusionBox[] = [];
  for (const id of HUD_ISLAND_IDS) {
    const el = document.getElementById(id);
    if (!el) continue;
    const r = el.getBoundingClientRect();
    if (r.width <= 1 || r.height <= 1) continue;
    out.push({ x: r.left - host.left + r.width * 0.5, y: r.top - host.top + r.height * 0.5, w: r.width + 14, h: r.height + 10 });
  }
  hudBoxCache.set(labelsEl, { at: now, w: vw, h: vh, boxes: out });
  return out;
}

export function labelNudges(prio: number, kind?: string) {
  // A caption underneath a roof can only drop a few pixels into its own yard, never onto a neighbor.
  if (kind === 'building') return [[0, 0], [0, 7]];
  return prio >= LABEL_CONFIG.prio.town ? [...LABEL_CONFIG.nudges, ...LABEL_CONFIG.farNudges] : LABEL_CONFIG.nudges;
}

export function boxesClear(x: number, y: number, w: number, h: number, obstacles: ExclusionBox[]) {
  return obstacles.every(p => Math.abs(p.x - x) >= (p.w + w) * 0.5 || Math.abs(p.y - y) >= (p.h + h) * 0.5);
}

export function reconcileLabelDom(
  labelNodes: Map<string, LabelDomNode>,
  labelsEl: HTMLElement,
  specs: LabelDomSpec[],
  actions: LabelDomActions,
) {
  const seen = new Set<string>();
  for (const s of specs) {
    seen.add(s.id);
    let entry = labelNodes.get(s.id);
    if (!entry) {
      const div = document.createElement('div');
      div.className = s.cls;
      div.id = 'wl-' + s.id;
      setLabelHtml(div, s.html);
      div.onmousedown = ev => { if (ev.detail >= 2) ev.preventDefault(); };
      entry = { node: div, html: s.html, cls: s.cls, w: 0, h: 0, onclick: s.onclick, ondblclick: s.ondblclick };
      labelsEl.append(div);
      labelNodes.set(s.id, entry);
    }
    entry.onclick = s.onclick;
    entry.ondblclick = s.ondblclick;
    bindLabelInteraction(entry, s, actions);
    const node = entry.node;
    if (s.wx != null && s.wy != null) { node.dataset.wx = String(s.wx); node.dataset.wy = String(s.wy); }
    else { delete node.dataset.wx; delete node.dataset.wy; }
    if (entry.cls !== s.cls) { node.className = s.cls; entry.cls = s.cls; entry.w = 0; }
    if (entry.html !== s.html) { setLabelHtml(node, s.html); entry.html = s.html; entry.w = 0; }
  }
  for (const [id, entry] of labelNodes) {
    if (!seen.has(id)) { entry.node.remove(); labelNodes.delete(id); }
  }
}
