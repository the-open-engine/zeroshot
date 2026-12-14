import { registerLayer } from '../catalog';
/** Pipeline sockets own projection, early claims, drawing, picking and inspection. */
import { deriveCompoundPipeline, claimCompoundPipeline } from './model';
import { getSocketHysteresis } from './events';
import { collectPipelineLabels } from './labels';
import { addPipelineHits } from './hits';
import { pipelineSkin, WORLD_PIPELINE_HOOKS, type PipelineSkinHooks } from './skin-hooks';
import { labelTier } from '../../village-labels';
import type { World } from '../../world-types';
import type { Layer, LayerGeometry } from '../types';
import type { CompoundPipeline, SocketHysteresis } from './types';

type Socket = 'backlogDepot' | 'prYard';
export interface PipelineItem { townId: string; kind: Socket | null; primary: boolean; pipeline: Omit<CompoundPipeline, 'districtHeat'> }
const placed = new WeakMap<World, Map<string, PipelineItem>>();
export function pipelineFor(world: World, townId: string) { return placed.get(world)?.get(townId)?.pipeline; }

export const pipelineLayer: Layer<PipelineItem, ReadonlyMap<string, SocketHysteresis>> = {
  key: item => `${item.townId}:${item.kind ?? "empty"}`, position: item => (item.kind ? item.pipeline[item.kind] : null) ?? { x: 0, y: 0 },
  id: 'pipeline', lifetime: 'lasting', phase: 'metaTowers',
  capture({ state, towns, nowMs }) {
    return new Map(towns.map(town => [town.townId, getSocketHysteresis(state, town.townId, nowMs,
      (town.f.pipeline?.mergeQueue ?? []).map(e => e.prNumber), (town.f.pipeline?.pullRequests ?? []).map(p => p.number))]));
  },
  derive({ towns, at }, captured) {
    return towns.flatMap(town => {
      if (!town.folders) return [];
      const { liveOuterR, runs } = town.folders;
      const ctx = { ...town, ...town.folders };
      const hysteresis = captured.get(town.townId)!;
      const pipeline = deriveCompoundPipeline({ ctx, liveOuterR, exps: runs, nowMs: at, hysteresis });
      const sockets: Socket[] = ['backlogDepot', 'prYard'];
      const present = sockets.filter(key => pipeline[key]);
      return (present.length ? present : [null]).map((kind, i) => ({ townId: ctx.townId, pipeline, kind, primary: i === 0 }));
    });
  },
  claim(ground, items, { world }) {
    for (const item of items) if (item.primary) claimCompoundPipeline(ground, item.pipeline);
    placed.set(world, new Map(items.map(item => [item.townId, item])));
  },
  draw: pipelineSkin(WORLD_PIPELINE_HOOKS),
  legacySkin: {
    defaults: { ...WORLD_PIPELINE_HOOKS },
    resolve: hooks => pipelineSkin(hooks as unknown as PipelineSkinHooks<LayerGeometry>),
  },
  // Landmarks are submitted individually by the shared draw adapter to preserve isometric occlusion.
  depth: item => { const at = item.kind ? item.pipeline[item.kind] : null; return at ? at.x + at.y : 0; },
  townId: item => item.townId,
  hits(env, item) { if (!item.primary) return; const comp = env.state.world?.compounds.find(c => c.townId === item.townId); if (comp) addPipelineHits(env, comp); },
  labels(ctx) {
    for (const comp of ctx.state.world?.compounds ?? []) {
      const tier = labelTier(ctx.state, ctx.cam, comp.townId, ctx.spotlightTownId);
      const deep = ctx.state.villageFrames?.get(comp.townId)?.shells?.length && ctx.cam.scale >= 7.5 && tier >= 2;
      if (!deep) collectPipelineLabels({ ...ctx, openInspect: ctx.actions.openInspect }, comp, tier);
    }
    return [];
  },
  selections: { backlog: {}, pr: { id: sel => sel.prNumber != null ? `pr:${sel.townId}:${sel.prNumber}` : `pr:${sel.townId ?? ''}` }, mergequeue: {}, release: {}, scrapyard: {} },
};

registerLayer(pipelineLayer);
