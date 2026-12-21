/** Derivation runs at world rebuilds. Frames and labels only consume the retained batches. */
import type { RenderEnv, Selection, World } from '../world-types';
import { layersInPhase, layerForKind } from './registry';
import type { DeriveContext, Layer, LayerBatch, LayerDrawHooks, LayerFrame, LayerGeometry, LayerLabelContext, LayerPhase } from './types';

// Keep executable definitions off World so dev-handle snapshots remain structured-cloneable.
const passingGround = new WeakMap<World, import('../ground-space').GroundSpace>();
const batches = new WeakMap<World, LayerBatch[]>();
export function worldLayers(world: World): readonly LayerBatch[] { return batches.get(world) ?? []; }
export function runLayerPhase(phase: LayerPhase, ctx: DeriveContext) {
  let cached = batches.get(ctx.world);
  if (!cached) batches.set(ctx.world, cached = []);
  for (const layer of layersInPhase(phase)) {
    if (cached.some(batch => batch.layer === layer)) continue;
    let ground = ctx.ground;
    if (layer.lifetime === 'passing') {
      if (!passingGround.has(ctx.world)) passingGround.set(ctx.world, ground.fork());
      ground = passingGround.get(ctx.world)!;
    }
    const input = { ...ctx, ground };
    const captured = layer.capture?.(input);
    const items = layer.derive(input, captured);
    layer.claim?.(ground, items, input);
    cached.push({ layer, items });
  }
}
export function layerSelectionId(sel: Selection) { return layerForKind(sel.kind)?.selections?.[sel.kind]?.id?.(sel); }
export function layerHitPriority(sel: Selection) { return layerForKind(sel.kind)?.selections?.[sel.kind]?.priority ?? 0; }

function visible(batch: LayerBatch, item: unknown, frame: LayerFrame) {
  if (batch.layer.visible && !batch.layer.visible(item, frame.env.state)) return false;
  const townId = batch.layer.townId?.(item);
  return !townId || frame.shown.some(c => c.townId === townId);
}
export function layerDraw<Item, G extends LayerGeometry, Captured>(layer: Layer<Item, Captured>, hooks?: LayerDrawHooks<G>): (g: G, item: Item, t: number) => void {
  return (hooks?.[layer.id] ?? layer.draw) as (g: G, item: Item, t: number) => void;
}
function layerPainter<G extends LayerGeometry>(g: G, opts: { batch: LayerBatch; item: unknown; frame: LayerFrame; draw: (g: G, item: never, t: number) => void }) {
  const { batch, item, frame, draw } = opts;
  const townId = batch.layer.townId?.(item);
  const compound = townId ? frame.shown.find(c => c.townId === townId) : undefined;
  const alpha = compound && !compound.isWorking ? 1 - compound.dormancy * 0.45 : 1;
  return () => {
    if (alpha >= 0.99) { draw(g, item as never, frame.t); return; }
    g.ctx.save(); g.ctx.globalAlpha *= alpha; draw(g, item as never, frame.t); g.ctx.restore();
  };
}
export function drawLayers<G extends LayerGeometry>(g: G, hooks: LayerDrawHooks<G> | undefined, frame: LayerFrame, things?: import('../world-types').DrawItem[]) {
  const world = frame.env.state.world;
  if (!world) return;
  for (const batch of worldLayers(world)) {
    if (Boolean(batch.layer.depth) !== Boolean(things)) continue;
    const draw = hooks?.[batch.layer.id] ?? batch.layer.draw;
    for (const item of batch.items) {
      if (!visible(batch, item, frame)) continue;
      const paint = layerPainter(g, { batch, item, frame, draw });
      if (things) things.push({ d: batch.layer.depth!(item), draw: paint });
      else paint();
    }
  }
}
export function registerLayerHits(env: RenderEnv) {
  if (!env.state.world) return;
  for (const { layer, items } of worldLayers(env.state.world)) {
    if (!layer.hits) continue;
    for (const item of items) if (!layer.visible || layer.visible(item, env.state)) layer.hits(env, item);
  }
}
export function collectLayerLabels(ctx: LayerLabelContext) {
  if (!ctx.state.world) return [];
  return worldLayers(ctx.state.world).flatMap(({ layer, items }) => layer.labels?.(ctx, items) ?? []);
}

/** Independent feature coordinates join the built-in world audit in registry contract tests. */
export function layerPositions(world: World) {
  return worldLayers(world).flatMap(({ layer, items }) => items.map(item => ({
    id: JSON.stringify([layer.id, layer.key(item)]), lifetime: layer.lifetime, x: layer.position(item).x, y: layer.position(item).y,
  })));
}
