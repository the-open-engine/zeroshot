/** The two foundation phases run globally before folders or any work. */
import { factoryById } from '../repository-bindings';
import { districtSetback, reserveHighwayCorridors } from './compound';
import { townPlot } from './streets';
import { townFootprintR, townMaturity } from '../math';
import { factoryStateAt } from '../projection';
import type { StaticLayout, World } from '../world-types';
import type { DeriveContext } from '../layers/types';
import { runLayerPhase } from '../layers/runtime';
import { pipelineFor } from '../layers/pipeline/layer';
import { profilesFor } from '../layers/profiles/layer';

/** Collect the lasting buildings claimed before temporary work takes its seats. */
export function claimedBuildings(world: World, townId: string) {
  return { sockets: pipelineFor(world, townId)!, profiles: profilesFor(world, townId) };
}

export function claimFoundations(ctx: DeriveContext, layout: StaticLayout, towns: string[]) {
  const plots = towns.flatMap(townId => {
    const factory = factoryById(ctx.state.factories, townId);
    const frame = factoryStateAt(factory, ctx.world.epochMs);
    return frame.founded ? [{ ...layout.slotsByTown.get(townId)!, townId, frame, factory, maturity: townMaturity(frame.totalLoc) }] : [];
  });
  ctx = { ...ctx, towns: plots.map(({ townId, cx, cy, frame, factory }) => ({ townId, cx, cy, snap: frame, f: factory })) };
  for (const { cx, cy, maturity, factory } of plots) ctx.ground.add(townPlot(cx, cy, maturity), districtSetback(maturity, factory.folders?.length || 0));
  runLayerPhase('towns', ctx);
  for (const { cx, cy, maturity, highways } of plots) reserveHighwayCorridors(ctx.ground, { x: cx, y: cy }, townFootprintR(maturity), highways);
  runLayerPhase('highways', ctx);
  return ctx;
}
