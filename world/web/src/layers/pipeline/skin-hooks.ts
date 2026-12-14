/** The single per-socket dispatcher for World, native skins and legacy overrides. */
import type { TownId } from '../../repository-bindings';
import type { LayerGeometry } from '../types';
import type { PipelineItem } from './layer';
import type { BacklogDepot, PrYard } from './types';
import { drawBacklogDepot, drawPrYard } from './render';

export interface PipelineSkinHooks<G> {
  drawBacklogDepot(g: G, depot: BacklogDepot, townId: TownId, t: number): void;
  drawPrYard(g: G, yard: PrYard, townId: TownId, t: number): void;
}
export const WORLD_PIPELINE_HOOKS: PipelineSkinHooks<LayerGeometry> = Object.freeze<PipelineSkinHooks<LayerGeometry>>({
  drawBacklogDepot: (g, depot, townId, t) => drawBacklogDepot(g._env, depot, townId, t),
  drawPrYard: (g, yard, townId, t) => drawPrYard(g._env, yard, townId, t),
});
export function pipelineSkin<G>(hooks: PipelineSkinHooks<G>) {
  return (g: G, item: PipelineItem, t: number) => {
    if (!item.kind) return;
    const p = item.pipeline;
    if (item.kind === 'backlogDepot') hooks.drawBacklogDepot(g, p.backlogDepot!, item.townId, t);
    if (item.kind === 'prYard') hooks.drawPrYard(g, p.prYard!, item.townId, t);
  };
}
