/** Priority-culled canvas overlay labels (shared structured descriptors for DOM + recorder). */
import { factoryLabel } from './factory-types.js';
import { type TownId } from './repository-bindings.js';
import { isFailedOperationState } from './activity-types.js';
import { settlementLabel } from './branch-labels';
import { collectLayerLabels } from './layers/runtime';
import { type Camera } from './camera.js';
import { isPhoneViewport } from './phone-rendering';
import type { WorldDom } from './dom.js';
import type { Position } from './layout/types.js';
import { isPinnedMatch, type LabelActions, type LabelContext, type LabelSpec } from './labels/context';
import { collectCompoundSitesAndExps } from './labels/stages';
import { collectExternalLabels } from './labels/activity';
import type { World, AppState, Compound, MetaTower, PlacedLabel, Selection } from './world-types.js';
import { labelNudges, boxesClear, hudExclusionBoxes, reconcileLabelDom, type LabelDomNode } from './label-dom.js';
import { collectActiveDirLabels, collectVillageLabels, isAllLabels, labelTier, lockedFocusTownId, resolveSpotlightTownId } from './village-labels.js';
import { replayUnit } from './reveal.js';
import { usesReplayCaptions } from './replay-captions.js';
import { videoExclusionBoxes } from './timelapse-hud';
import { placeVideoFolder, type LabelBounds } from './video-label-placement';
import { videoLabelBox } from './capture-labels';
import { LABEL_CONFIG } from './constants.js';
import { esc, fmtLoc, workflowName } from './format.js';
import { hitId } from './hit-testing.js';
import { toScreen } from './iso-primitives.js';
import { townApexZ } from './math.js';
import { isRepo, overall } from './selectors.js';
import { fmtAgeDays } from './time.js';

const COG_SVG = '<svg class="cog" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M6.8 1.5h2.4l.4 1.7c.4.1.8.3 1.1.5l1.5-.9 1.7 1.7-.9 1.5c.2.3.4.7.5 1.1l1.7.4v2.4l-1.7.4c-.1.4-.3.8-.5 1.1l.9 1.5-1.7 1.7-1.5-.9c-.3.2-.7.4-1.1.5l-.4 1.7H6.8l-.4-1.7c-.4-.1-.8-.3-1.1-.5l-1.5.9-1.7-1.7.9-1.5c-.2-.3-.4-.7-.5-1.1l-1.7-.4V6.8l1.7-.4c.1-.4.3-.8.5-1.1l-.9-1.5 1.7-1.7 1.5.9c.3-.2.7-.4 1.1-.5l.4-1.7ZM8 5.6a2.4 2.4 0 1 0 0 4.8 2.4 2.4 0 0 0 0-4.8Z"/></svg>';

type LabelNode = LabelDomNode;
interface LabelBox extends Position { s: LabelSpec; node?: HTMLElement; w: number; h: number; focused?: boolean }
export { labelTier };

function stationLabelPrio(pinned: boolean, failed: boolean, idle: boolean) {
  const { prio } = LABEL_CONFIG;
  return pinned ? prio.pinned : failed ? prio.alert : idle ? prio.detail : prio.active;
}
function stationVisible(pinned: boolean, failed: boolean, idle: boolean, tier: number, showAll: boolean) {
  return pinned || (failed && tier >= 1) || (showAll && (idle ? tier >= 2 : tier >= 1));
}

function quietFailedStation(ctx: LabelContext, failed: boolean, showAll: boolean) {
  return failed && !showAll && ctx.state.tlRecording;
}

function collectStationLabels(ctx: LabelContext, comp: Compound, tier: number) {
  const showAll = isAllLabels(ctx.state);
  for (const { group, x, y } of comp.stations) {
    const failed = isFailedOperationState(group.state);
    const idle = group.state === 'idle';
    const pinned = isPinnedMatch(ctx.state, o => o.kind === 'operation' && o.townId === comp.townId && o.name === group.name);
    if (!pinned && quietFailedStation(ctx, failed, showAll)) continue;
    if (!stationVisible(pinned, failed, idle, tier, showAll)) continue;
    const name = workflowName(group.name);
    const [sx, sy] = toScreen(ctx.cam, x, y, 52);
    ctx.add({
      id: `op-${comp.townId}-${group.name}`,
      html: `<span>${esc(name)}</span><span class="sub">${esc(group.state)}</span>`,
      cls: 'wl wl-operation' + (failed ? ' failed' : idle ? ' idle' : ''),
      x: sx, y: sy, prio: stationLabelPrio(pinned, failed, idle),
      selection: { kind: 'operation', townId: comp.townId, name: group.name },
      onclick: () => ctx.actions.openInspect({ kind: 'operation', townId: comp.townId, name: group.name }),
      rec: idle ? null : { kind: 'badge', title: `${name} · ${group.state}` },
    });
  }
}

function townAgeBadge(comp: Compound, isRuin: boolean) {
  if (!isRuin || (comp.ageDays ?? 0) < 60) return { label: '', html: '' };
  const label = fmtAgeDays(comp.ageDays).replace(' ago', '');
  return { label, html: `<span class="age">${esc(label)}</span>` };
}

function townWarningWord(tone: string, word: string) { return tone === 'bad' || tone === 'warn' ? word : ''; }
function townSubText(tone: string, word: string, totalLoc: number) {
  const warn = townWarningWord(tone, word);
  const loc = totalLoc > 0 ? fmtLoc(totalLoc) : '';
  return warn && loc ? `${warn} · ${loc}` : warn || loc;
}
function townPrHtml(state: AppState, comp: Compound, townPinned: boolean, tier: number) {
  const count = state.world?.compounds.length ?? 0;
  if (comp.pipeline?.prYard && count > 1) return '';
  return townPinned || tier >= 1 || count <= 1 ? settlementLabel(comp.f) : '';
}

function townCls(ctx: LabelContext, comp: Compound, townPinned: boolean, tone: string, isRuin: boolean) {
  const isFac = !isRepo(comp.f);
  const quiet = !comp.isWorking && !townPinned && ctx.spotlightTownId !== comp.townId && tone !== 'bad' && tone !== 'warn' && !isRuin;
  return `wl wl-town${isFac ? ' is-factory' : ''}${isRuin ? ' ruin' : ''}${quiet ? ' is-quiet' : ''}`;
}

function focusTopDistrict(ctx: LabelContext, comp: Compound) {
  if (ctx.state.focusTownId === comp.townId && ctx.cam.scale >= 1.0 && comp.districts.length) {
    const top = [...comp.districts].sort((a, b) => (b.locAtT - a.locAtT) || (b.filesAtT - a.filesAtT))[0];
    ctx.actions.focusWorldArea?.(top.x, top.y, Math.max(0.95, (top.radius || 1) + 0.35));
    return;
  }
  ctx.actions.focusOn(comp.townId);
}

function collectTownMainLabel(ctx: LabelContext, comp: Compound, townPinned: boolean, tier: number) {
  const { f, townId, cx, cy, maturity } = comp;
  const [word, tone] = overall(ctx.state, f, comp.epochMs);
  const isRuin = (comp.ruin || 0) >= 0.5 && !comp.isWorking;
  const subText = townSubText(tone, word, comp.snap.totalLoc || 0);
  const age = townAgeBadge(comp, isRuin);
  const isFac = !isRepo(f);
  const topZ = f.error ? 42 : Math.max(comp.peakZ || 0, townApexZ(maturity));
  const [bx, by0] = toScreen(ctx.cam, cx, cy, topZ);
  const subHtml = subText ? `<span class="sub">${esc(subText)}</span>` : '';
  const prHtml = townPrHtml(ctx.state, comp, townPinned, tier);
  ctx.add({
    id: `f-${townId}`,
    html: `${isFac ? COG_SVG : ''}<span class="label-name">${esc(factoryLabel(f))}</span>${subHtml}${age.html}${prHtml}`,
    cls: townCls(ctx, comp, townPinned, tone, isRuin),
    x: bx, y: by0 - 24, wx: cx, wy: cy, prio: townPinned ? LABEL_CONFIG.prio.pinned : LABEL_CONFIG.prio.town,
    selection: { kind: 'factory', townId, label: factoryLabel(f), sub: subText },
    onclick: () => { ctx.actions.focusOn(townId); ctx.actions.openInspect({ kind: 'factory', townId }); },
    ondblclick: () => focusTopDistrict(ctx, comp),
    rec: { kind: 'town', title: factoryLabel(f), sub: subText, age: age.label, isRuin, isFac },
  });
}

function collectCompoundLabels(ctx: LabelContext, comp: Compound) {
  if (!comp.snap.founded) return;
  const tier = labelTier(ctx.state, ctx.cam, comp.townId, ctx.spotlightTownId);
  const villageActive = Boolean(ctx.state.villageFrames?.get(comp.townId)?.shells?.length);
  const deepZoom = villageActive && ctx.cam.scale >= 7.5 && tier >= 2;
  if (!deepZoom) {
    const townPinned = isPinnedMatch(ctx.state, o => o.kind === 'factory' && o.townId === comp.townId);
    collectTownMainLabel(ctx, comp, townPinned, tier);
    collectStationLabels(ctx, comp, tier);
    collectCompoundSitesAndExps(ctx, comp, tier);
    collectExternalLabels(ctx, comp, tier);
    collectActiveDirLabels(ctx, comp, townPinned, tier);
  } else {
    collectExternalLabels(ctx, comp, tier, true);
  }
  collectVillageLabels({ ...ctx, isPinned: pred => isPinnedMatch(ctx.state, pred) }, comp, tier);
}

function metaIsRelevant(ctx: LabelContext, m: MetaTower) {
  const locked = lockedFocusTownId(ctx.state, ctx.cam);
  return Boolean(m.visible && (locked === '' || locked === m.townId || m.targets.some(t => t.townId === locked)));
}
function metaLabelPrio(pinned: boolean, on: boolean, failed: boolean) {
  return pinned ? LABEL_CONFIG.prio.pinned : (on || failed) ? LABEL_CONFIG.prio.alert : LABEL_CONFIG.prio.meta;
}
function metaVisibleForTier(pinned: boolean, failed: boolean, on: boolean, tier: number, showAll: boolean) {
  return pinned || failed || on || (showAll && tier >= 1);
}

function collectSingleMetaLabel(ctx: LabelContext, m: MetaTower) {
  const eff = m.pf || m.f;
  const failed = Boolean(eff.lastRunFailed || eff.stalled);
  const pinned = isPinnedMatch(ctx.state, o => o.kind === 'factory' && o.townId === m.townId);
  const tier = Math.max(labelTier(ctx.state, ctx.cam, m.townId, ctx.spotlightTownId), ...m.targets.map(t => labelTier(ctx.state, ctx.cam, t.townId, ctx.spotlightTownId)));
  if (!metaVisibleForTier(pinned, failed, m.on, tier, isAllLabels(ctx.state))) return;
  const [word] = overall(ctx.state, m.f, m.epochMs);
  const [mx, my] = toScreen(ctx.cam, m.x, m.y, m.depth >= 2 ? 96 + (m.depth - 2) * 10 : 70);
  const subHtml = word !== 'idle' ? ` <span class="sub">${word}</span>` : '';
  ctx.add({
    id: `mt-${m.townId}`, html: `${esc(factoryLabel(m.f))}${subHtml}`,
    cls: `wl wl-meta${failed ? ' failed' : ''}`, x: mx, y: my, prio: metaLabelPrio(pinned, m.on, failed),
    selection: { kind: 'factory', townId: m.townId },
    onclick: () => { ctx.actions.focusOn(m.townId); ctx.actions.openInspect({ kind: 'factory', townId: m.townId }); },
    rec: m.on ? { kind: 'badge', title: `${factoryLabel(m.f)} · ${word}` } : null,
  });
}

function collectMetaLabels(ctx: LabelContext, world: World) {
  for (const m of world.metas) if (metaIsRelevant(ctx, m)) collectSingleMetaLabel(ctx, m);
}

function labelBoxPriority(box: LabelBox) {
  return box.focused ? LABEL_CONFIG.prio.pinned + 1 : box.s.prio;
}

const folderReach = Math.max(...LABEL_CONFIG.nudges.map(([, dy]) => Math.abs(dy)));

// A gap between two signs can be narrower than the distance between preset
// offsets. Its nearest usable center touches one of the two padded boxes.
function folderGap(box: LabelBox, x: number, placed: PlacedLabel[], fits: (y: number) => boolean) {
  let best: number | undefined;
  let distance = folderReach;
  for (const other of placed) {
    if (Math.abs(x - other.x) >= (box.w + other.w) / 2) continue;
    const spacing = (box.h + other.h) / 2;
    for (const y of [other.y - spacing, other.y + spacing]) {
      const offset = Math.abs(y - box.y);
      if (offset < distance && fits(y)) { best = y; distance = offset; }
    }
  }
  return best;
}

export function placeLabelBoxes(boxes: LabelBox[], bounds: LabelBounds) {
  // Reserve room for the keyboard target before unrelated live additions can crowd it out.
  boxes.sort((a, b) => (labelBoxPriority(b) - labelBoxPriority(a)) || a.s.id.localeCompare(b.s.id));
  const placed: PlacedLabel[] = [];
  for (const b of boxes) {
    const prio = labelBoxPriority(b);
    const clampX = (x: number) => Math.max(12 + b.w * 0.5, Math.min(bounds.right - b.w * 0.5, x));
    const clampY = (y: number) => Math.max(12 + b.h * 0.5, Math.min(bounds.bottom - b.h * 0.5, y));
    const allowIconOverlap = b.s.allowIconOverlap;
    const clear = (x: number, y: number) => boxesClear(x, y, b.w, b.h, placed) && boxesClear(x, y, b.w, b.h, bounds.hud) && (allowIconOverlap || boxesClear(x, y, b.w, b.h, bounds.icons));
    let chosen: [number, number] | null = null;
    // A label anchored to a dependency cluster can disappear behind another label,
    // but should never slide over a different cluster as the replay progresses.
    const fixed = b.s.fixed && !b.focused;
    if (!fixed && b.s.rec?.kind === 'dir' && b.s.rec.videoScale) {
      chosen = placeVideoFolder(b, bounds, placed, folderReach);
    } else {
      const nudges = fixed ? [[0, 0]] : labelNudges(prio, b.s.rec?.kind);
      for (const [dx, dy] of nudges) {
        const cx = clampX(b.x + dx), cy = clampY(b.y + dy);
        if (fixed && (cx !== b.x || cy !== b.y)) continue;
        if (clear(cx, cy)) { chosen = [cx, cy]; break; }
      }
      if (!chosen && !fixed && b.s.rec?.kind === 'dir') {
        const x = clampX(b.x);
        const y = folderGap(b, x, placed, cy => cy === clampY(cy) && clear(x, cy));
        if (y !== undefined) chosen = [x, y];
      }
    }
    if (!chosen && prio >= LABEL_CONFIG.prio.pinned) {
      const cx = clampX(b.x), cy = clampY(b.y);
      if (boxesClear(cx, cy, b.w, b.h, bounds.hud)) chosen = [cx, cy];
    }
    if (chosen) {
      if (b.node) {
        b.node.style.display = ''; b.node.style.left = chosen[0].toFixed(1) + 'px'; b.node.style.top = chosen[1].toFixed(1) + 'px';
      }
      placed.push({ x: chosen[0], y: chosen[1], w: b.w, h: b.h, rec: b.s.rec || null });
    } else if (b.node) b.node.style.display = 'none';
  }
  return placed;
}

function isLabelHovered(hovered: Selection | null, sel: Selection | undefined, hoverKey: string) {
  if (!hoverKey || !sel) return false;
  if (hitId(sel) === hoverKey) return true;
  return Boolean(
    hovered?.kind === 'folder' && sel.kind === 'folder'
    && hovered.townId === sel.townId && !sel.quarter && !sel.wardPath
    && hovered.folder?.name === sel.folder?.name,
  );
}

export function createLabelController(dom: Pick<WorldDom, 'labelsEl' | 'tlBar'>) {
  const labelNodes = new Map<string, LabelNode>();
  let labelWidth = 0;
  let measure: CanvasRenderingContext2D | null = null;
  return {
    sync(state: AppState, cam: Camera, actions: LabelActions) {
      if (!state.world) return [];
      if (state.labelMode === 'off') { reconcileLabelDom(labelNodes, dom.labelsEl, [], actions); actions.reconcileHover?.(); return []; }
      const specs: LabelSpec[] = [];
      const rightBound = cam.w - 14;
      if (labelWidth !== rightBound) {
        labelWidth = rightBound; dom.labelsEl.style.setProperty('--label-max-width', `${Math.max(80, rightBound - 24)}px`);
        for (const entry of labelNodes.values()) entry.w = 0;
      }
      const spotlightTownId = resolveSpotlightTownId(state, cam, state.world.compounds, rightBound);
      const ctx = {
        state, cam, rightBound, spotlightTownId, actions,
        add(spec: LabelSpec) {
          if (spec.x >= 10 && spec.x <= cam.w - 10 && spec.y >= 10 && spec.y <= cam.h - 10) specs.push(spec);
        },
      };
      for (const comp of state.world.compounds) collectCompoundLabels(ctx, comp);
      const iconBoxes = collectLayerLabels(ctx);
      collectMetaLabels(ctx, state.world);
      // The movie uses canvas text, even when the interactive labels are hidden.
      // Do not reserve space for controls or labels absent from the encoded frame.
      let recorded: PlacedLabel[] | undefined;
      if (state.tlRecording) {
        const c = measure ??= document.createElement('canvas').getContext('2d');
        if (c) {
          const unit = usesReplayCaptions(state) ? replayUnit(cam) : undefined;
          const captions = specs.flatMap(s => {
            if (!s.rec) return [];
            const { w, h, rec } = videoLabelBox(c, s.rec, cam, unit);
            return [{ x: s.x, y: s.y, w, h, s: { ...s, rec } }];
          });
          recorded = placeLabelBoxes(captions, { right: rightBound, bottom: cam.h - 14, hud: videoExclusionBoxes(c, state, cam), icons: iconBoxes });
          if (cam.poseOwnedByExport) return recorded;
        }
      }
      reconcileLabelDom(labelNodes, dom.labelsEl, specs, actions);
      const hoverKey = hitId(state.hovered);
      const boxes = specs.map(s => {
        const entry = labelNodes.get(s.id)!;
        entry.node.classList.toggle('is-hovered', isLabelHovered(state.hovered, s.selection, hoverKey));
        entry.node.style.display = '';
        if (!entry.w) { entry.w = (entry.node.offsetWidth || 70) + 6; entry.h = (entry.node.offsetHeight || 18) + 4; }
        return { s, node: entry.node, x: s.x, y: s.y, w: entry.w, h: entry.h, focused: entry.node.contains(document.activeElement) };
      });
      const bottomBound = dom.tlBar?.classList.contains('show') ? cam.h - 54 : cam.h - 14;
      const placed = placeLabelBoxes(boxes, { right: rightBound, bottom: Math.min(bottomBound, cam.h - 14), hud: hudExclusionBoxes(dom.labelsEl), icons: iconBoxes });
      actions.reconcileHover?.();
      return recorded ?? placed;
    },
  };
}
