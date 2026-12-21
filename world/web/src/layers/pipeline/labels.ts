/** Semantic-zoom labels for pipeline landmarks (Issues and Pull requests). */
import { type TownId } from '../../repository-bindings.js';
import type { Camera } from '../../camera.js';
import { LABEL_CONFIG } from '../../constants.js';
import { esc } from '../../format.js';
import { toScreen } from '../../iso-primitives.js';
import { isAllLabels } from '../../village-labels.js';
import type { AppState, Compound, LabelCaption, Selection } from '../../world-types.js';

export interface PipelineLabelCtx {
  state: AppState;
  cam: Camera;
  add(spec: {
    id: string; html: string; cls: string; x: number; y: number; prio: number;
    selection?: Selection; onclick(): void; rec?: LabelCaption | null;
  }): void;
  openInspect(sel: Selection): void;
}

function isPin(state: AppState, kind: Selection['kind'], townId: TownId) {
  return state.inspect?.kind === kind && state.inspect.townId === townId;
}

function showLandmark(state: AppState, kind: Selection['kind'], townId: TownId, tier: number, minTier = 1) {
  if (state.labelMode === 'off') return false;
  return isPin(state, kind, townId) || (isAllLabels(state) && tier >= minTier);
}

function addIssuesLabel(ctx: PipelineLabelCtx, comp: Compound, tier: number) {
  const depot = comp.pipeline?.backlogDepot;
  const intake = comp.profiles?.length && ctx.cam.scale >= .5 && ctx.state.labelMode !== 'off';
  if (!depot || (!intake && !showLandmark(ctx.state, 'backlog', comp.townId, tier))) return;
  const pin = isPin(ctx.state, 'backlog', comp.townId);
  const [x, y] = toScreen(ctx.cam, depot.x, depot.y, 34);
  ctx.add({
    id: `bl-${comp.townId}`, cls: 'wl wl-operation', x, y, prio: pin ? LABEL_CONFIG.prio.pinned : LABEL_CONFIG.prio.detail + 4,
    html: `<span>Issues</span><span class="sub">${depot.total}</span>`,
    selection: { kind: 'backlog', townId: comp.townId }, onclick: () => ctx.openInspect({ kind: 'backlog', townId: comp.townId }),
  });
}

function addPrsLabel(ctx: PipelineLabelCtx, comp: Compound, tier: number) {
  const yard = comp.pipeline?.prYard;
  if (!yard || !showLandmark(ctx.state, 'pr', comp.townId, tier)) return;
  const pin = isPin(ctx.state, 'pr', comp.townId);
  const [x, y] = toScreen(ctx.cam, yard.x, yard.y, 32);
  const sub = yard.hasFailing ? `${yard.total} · CI fail` : yard.hasReady ? `${yard.total} · ready` : `${yard.total} open`;
  ctx.add({
    id: `pr-${comp.townId}`, cls: `wl wl-operation${yard.hasFailing ? ' failed' : ''}`, x, y,
    prio: pin ? LABEL_CONFIG.prio.pinned : yard.hasFailing ? LABEL_CONFIG.prio.alert : LABEL_CONFIG.prio.active - 2,
    html: `<span>Pull requests</span><span class="sub">${esc(sub)}</span>`,
    selection: { kind: 'pr', townId: comp.townId }, onclick: () => ctx.openInspect({ kind: 'pr', townId: comp.townId }),
  });
}

export function collectPipelineLabels(ctx: PipelineLabelCtx, comp: Compound, tier: number) {
  if (!comp.pipeline || !comp.snap.founded) return;
  addIssuesLabel(ctx, comp, tier);
  addPrsLabel(ctx, comp, tier);
}
